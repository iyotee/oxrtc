"""A minimal RTSP reader over TCP that records what a reference server shows and sends (AUD1).

It is a measuring instrument, not a client: OPTIONS is skipped, there is no authentication, no keep-alive and no
retransmission. It asks the server for DESCRIBE, SETUP of the first audio media with interleaved TCP, PLAY, and
keeps every RTP packet (header fields and payload) it reads for a number of seconds. Both references serve the
same TCP interleaved framing (RFC 2326 10.12), so the packets of a case are directly comparable.
"""

from __future__ import annotations

import socket
import time
from dataclasses import dataclass, field

USER_AGENT = "oxrtc-aud1"
MAX_BODY = 1 << 20


@dataclass
class Packet:
    at_ms: float
    seq: int
    timestamp: int
    pt: int
    marker: bool
    ssrc: int
    payload: bytes


@dataclass
class Tap:
    status: int = 0
    describe_status: int = 0
    sdp: str = ""
    setup_status: int = 0
    play_status: int = 0
    error: str | None = None
    packets: list[Packet] = field(default_factory=list)
    other_channels: int = 0


def parse_rtp(at_ms: float, data: bytes) -> Packet | None:
    """One RTP packet (RFC 3550 5.1), its header extension and padding removed; None if it is not one."""
    if len(data) < 12 or data[0] >> 6 != 2:
        return None
    csrc = data[0] & 0x0F
    offset = 12 + 4 * csrc
    if data[0] & 0x10:
        if len(data) < offset + 4:
            return None
        offset += 4 + 4 * int.from_bytes(data[offset + 2 : offset + 4], "big")
    end = len(data)
    if data[0] & 0x20 and end > offset:
        end -= data[-1]
    if offset > end:
        return None
    return Packet(
        at_ms=at_ms,
        seq=int.from_bytes(data[2:4], "big"),
        timestamp=int.from_bytes(data[4:8], "big"),
        pt=data[1] & 0x7F,
        marker=bool(data[1] & 0x80),
        ssrc=int.from_bytes(data[8:12], "big"),
        payload=data[offset:end],
    )


def audio_control(sdp: str, base: str) -> tuple[str | None, str]:
    """The control URL of the first audio media of `sdp`, and the media's own lines (empty if there is none)."""
    in_audio = False
    lines: list[str] = []
    control = None
    for line in sdp.replace("\r\n", "\n").split("\n"):
        if line.startswith("m="):
            in_audio = line.startswith("m=audio") and not lines
            if in_audio:
                lines.append(line)
            continue
        if in_audio:
            lines.append(line)
            if line.startswith("a=control:"):
                control = line[len("a=control:") :].strip()
    if control is None:
        return None, "\n".join(lines)
    if control.startswith("rtsp://"):
        return control, "\n".join(lines)
    return base.rstrip("/") + "/" + control, "\n".join(lines)


class _Conn:
    def __init__(self, host: str, port: int, timeout: float):
        self.sock = socket.create_connection((host, port), timeout=timeout)
        self.sock.settimeout(timeout)
        self.buf = b""
        self.cseq = 0
        self.session: str | None = None

    def _fill(self) -> bool:
        data = self.sock.recv(65536)
        if not data:
            return False
        self.buf += data
        return True

    def _take(self, n: int) -> bytes | None:
        while len(self.buf) < n:
            if not self._fill():
                return None
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def request(self, method: str, url: str, headers: dict[str, str] | None = None) -> tuple[int, dict[str, str], str]:
        self.cseq += 1
        lines = [f"{method} {url} RTSP/1.0", f"CSeq: {self.cseq}", f"User-Agent: {USER_AGENT}"]
        if self.session:
            lines.append(f"Session: {self.session}")
        for key, value in (headers or {}).items():
            lines.append(f"{key}: {value}")
        self.sock.sendall(("\r\n".join(lines) + "\r\n\r\n").encode("ascii"))
        return self.read_response()

    def read_response(self) -> tuple[int, dict[str, str], str]:
        while True:
            while self.buf[:1] == b"$":  # interleaved data before a response: dropped
                head = self._take(4)
                if head is None:
                    return 0, {}, ""
                self._take(int.from_bytes(head[2:4], "big"))
            end = self.buf.find(b"\r\n\r\n")
            if end >= 0:
                break
            if len(self.buf) > MAX_BODY or not self._fill():
                return 0, {}, ""
        head = self.buf[:end].decode("latin-1")
        self.buf = self.buf[end + 4 :]
        first, *rest = head.split("\r\n")
        parts = first.split(" ", 2)
        status = int(parts[1]) if len(parts) > 1 and parts[1].isdigit() else 0
        headers = {}
        for line in rest:
            key, _, value = line.partition(":")
            headers[key.strip().lower()] = value.strip()
        length = min(int(headers.get("content-length", "0") or 0), MAX_BODY)
        body = self._take(length) if length else b""
        return status, headers, (body or b"").decode("utf-8", "replace")


def tap(host: str, port: int, path: str, seconds: float, timeout: float = 8.0, want_packets: bool = True) -> Tap:
    """DESCRIBE `path`, then play its first audio media for `seconds` and keep what arrives."""
    out = Tap()
    url = f"rtsp://{host}:{port}/{path}"
    try:
        conn = _Conn(host, port, timeout)
    except OSError as err:
        out.error = f"connect: {err}"
        return out
    try:
        status, headers, sdp = conn.request("DESCRIBE", url, {"Accept": "application/sdp"})
        out.describe_status = out.status = status
        out.sdp = sdp
        if status != 200:
            return out
        base = headers.get("content-base", url).rstrip("/")
        control, _ = audio_control(sdp, base)
        if control is None:
            out.error = "no audio media in the SDP"
            return out
        status, headers, _ = conn.request("SETUP", control, {"Transport": "RTP/AVP/TCP;unicast;interleaved=0-1"})
        out.setup_status = status
        if status != 200:
            return out
        conn.session = headers.get("session", "").split(";")[0] or None
        status, _, _ = conn.request("PLAY", url, {"Range": "npt=0.000-"})
        out.play_status = status
        if status != 200 or not want_packets:
            return out
        started = time.time()
        conn.sock.settimeout(2.0)
        while time.time() - started < seconds:
            head = conn._take(4)
            if head is None:
                break
            if head[0] != 0x24:  # an RTSP message in the middle of the stream: stop reading it as frames
                out.error = "unexpected bytes in the interleaved stream"
                break
            size = int.from_bytes(head[2:4], "big")
            data = conn._take(size)
            if data is None:
                break
            if head[1] == 0:
                packet = parse_rtp((time.time() - started) * 1000, data)
                if packet is not None:
                    out.packets.append(packet)
            else:
                out.other_channels += 1
    except (OSError, TimeoutError) as err:
        out.error = f"{type(err).__name__}: {err}"
    finally:
        try:
            conn.sock.close()
        except OSError:
            pass
    return out
