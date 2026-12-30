"""A small blocking RTSP client that talks to a camera: ONVIF backchannel, TCP and UDP, Basic and Digest.

It is the fixture's (cams/speaker.py) client in the unit tests and a stand-in
for any NVR or gateway that sends audio to a camera: DESCRIBE with
`Require: www.onvif.org/ver20/backchannel`, SETUP of the sendonly line, PLAY,
RTP paced in real time, TEARDOWN. Every step can be bent by an argument, so a
test can send what a broken client sends. Standard library only; the framing
and the Digest arithmetic are speaker_rtsp.py's, shared with the fixture.
"""

from __future__ import annotations

import socket
import struct
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from cams.speaker_formats import sdp_media  # noqa: E402
from cams.speaker_rtsp import digest_response, frame, parse_auth_params  # noqa: E402

ONVIF = "www.onvif.org/ver20/backchannel"


@dataclass
class Reply:
    status: int
    headers: dict[str, str]
    body: bytes = b""

    @property
    def text(self) -> str:
        return self.body.decode("utf-8", "replace")

    @property
    def medias(self) -> list[dict]:
        return sdp_media(self.text)


def rtp_packet(payload: bytes, pt: int, seq: int, ts: int, ssrc: int, marker: bool = False) -> bytes:
    return struct.pack(">BBHII", 0x80, (0x80 if marker else 0) | pt, seq & 0xFFFF, ts & 0xFFFFFFFF, ssrc) + payload


def sleep_until(target_ns: int) -> None:
    """Sleep to a perf_counter_ns instant: a coarse sleep, then a spin for the last millisecond."""
    while True:
        left = target_ns - time.perf_counter_ns()
        if left <= 0:
            return
        if left > 2_000_000:
            time.sleep((left - 1_500_000) / 1e9)


@dataclass
class RtspTalker:
    url: str
    user: str | None = None
    password: str | None = None
    timeout: float = 10.0
    sock: socket.socket | None = None
    query: str = ""  # the URL's "?...": go2rtc reads `backchannel=1` from DESCRIBE's request line, not from a header
    cseq: int = 0
    session: str | None = None
    frames: list[tuple[int, bytes]] = field(default_factory=list)
    _buf: bytes = b""
    _challenge: dict | None = None
    _nc: int = 0
    udp: dict = field(default_factory=dict)  # track -> {"rtp": socket, "rtcp": socket, "server": (host, rtp_port, rtcp_port)}

    def connect(self) -> "RtspTalker":
        parts = urlsplit(self.url)
        if parts.username and self.user is None:
            self.user, self.password = parts.username, parts.password or ""
        self.sock = socket.create_connection((parts.hostname, parts.port or 554), timeout=self.timeout)
        self.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.base = f"rtsp://{parts.hostname}:{parts.port}{parts.path}"
        self.query = f"?{parts.query}" if parts.query else ""
        return self

    def close(self) -> None:
        for pair in self.udp.values():
            pair["rtp"].close()
            pair["rtcp"].close()
        if self.sock is not None:
            self.sock.close()
            self.sock = None

    def __enter__(self) -> "RtspTalker":
        return self.connect()

    def __exit__(self, *exc) -> None:
        self.close()

    # -- requests ------------------------------------------------------------

    def _authorization(self, method: str, url: str) -> str | None:
        if self.user is None or self._challenge is None:
            return None
        import base64

        if self._challenge["scheme"] == "basic":
            return "Basic " + base64.b64encode(f"{self.user}:{self.password}".encode()).decode()
        p = self._challenge["params"]
        self._nc += 1
        nc, cnonce = f"{self._nc:08x}", "0a4f113b"
        qop = "auth" if "auth" in p.get("qop", "") else None
        response = digest_response(self.user, self.password or "", p["realm"], p["nonce"], method, url, qop, nc, cnonce)
        text = (f'Digest username="{self.user}", realm="{p["realm"]}", nonce="{p["nonce"]}", uri="{url}", '
                f'response="{response}"')
        return text + (f', qop=auth, nc={nc}, cnonce="{cnonce}"' if qop else "")

    def request(self, method: str, url: str | None = None, headers: dict[str, str] | None = None,
                body: bytes = b"", retry_auth: bool = True) -> Reply:
        url = url or self.base
        reply = self._once(method, url, headers or {}, body)
        if reply.status == 401 and retry_auth and self.user is not None:
            self._learn(reply)
            if self._challenge is not None:
                reply = self._once(method, url, headers or {}, body)
        return reply

    def _learn(self, reply: Reply) -> None:
        # Several WWW-Authenticate headers arrive folded in one value by the parser: take Digest when offered.
        text = reply.headers.get("www-authenticate", "")
        if "Digest" in text:
            self._challenge = {"scheme": "digest", "params": parse_auth_params(text.split("Digest", 1)[1])}
        elif "Basic" in text:
            self._challenge = {"scheme": "basic", "params": {}}

    def _once(self, method: str, url: str, headers: dict[str, str], body: bytes) -> Reply:
        self.cseq += 1
        lines = [f"{method} {url} RTSP/1.0", f"CSeq: {self.cseq}", "User-Agent: oxrtc-bench-talker"]
        if self.session and "Session" not in headers:
            lines.append(f"Session: {self.session}")
        auth = self._authorization(method, url)
        if auth:
            lines.append(f"Authorization: {auth}")
        lines += [f"{k}: {v}" for k, v in headers.items()]
        if body:
            lines.append(f"Content-Length: {len(body)}")
        self.send_raw(("\r\n".join(lines) + "\r\n\r\n").encode("latin-1") + body)
        return self._read_reply()

    def send_raw(self, data: bytes) -> None:
        self.sock.sendall(data)

    def _read_reply(self) -> Reply:
        deadline = time.monotonic() + self.timeout
        pending: list[bytes] = []
        while time.monotonic() < deadline:
            data = self.sock.recv(65536)
            if not data:
                raise ConnectionError("the camera closed the connection")
            pending.append(data)
            for item in self._feed_response(b"".join(pending)):
                return item
            pending = []
        raise TimeoutError("no reply")

    def _feed_response(self, data: bytes) -> list[Reply]:
        # Replies look like requests to the parser except for the start line: reuse its framing with a rewrite.
        replies = []
        buf = self._buf + data
        while buf:
            if buf[0] == 0x24:
                if len(buf) < 4:
                    break
                length = struct.unpack(">H", buf[2:4])[0]
                if len(buf) < 4 + length:
                    break
                self.frames.append((buf[1], buf[4 : 4 + length]))
                buf = buf[4 + length :]
                continue
            end = buf.find(b"\r\n\r\n")
            if end < 0:
                break
            head = buf[:end].decode("latin-1").split("\r\n")
            headers: dict[str, str] = {}
            for line in head[1:]:
                k, _, v = line.partition(":")
                key = k.strip().lower()
                headers[key] = f"{headers[key]}, {v.strip()}" if key in headers else v.strip()
            length = int(headers.get("content-length", "0"))
            if len(buf) < end + 4 + length:
                break
            replies.append(Reply(int(head[0].split(" ")[1]), headers, buf[end + 4 : end + 4 + length]))
            buf = buf[end + 4 + length :]
        self._buf = buf
        return replies

    def read_frames(self, seconds: float) -> list[tuple[int, bytes]]:
        """Interleaved frames the camera sent in the next `seconds` (video, RTCP)."""
        end = time.monotonic() + seconds
        self.sock.settimeout(0.1)
        try:
            while time.monotonic() < end:
                try:
                    data = self.sock.recv(65536)
                except (socket.timeout, TimeoutError):
                    continue
                if not data:
                    break
                self._feed_response(data)
        finally:
            self.sock.settimeout(self.timeout)
        out, self.frames = self.frames, []
        return out

    # -- the ONVIF flow ------------------------------------------------------

    def options(self) -> Reply:
        return self.request("OPTIONS")

    def describe(self, backchannel: bool = True, require: str | None = None) -> Reply:
        headers = {"Accept": "application/sdp"}
        if backchannel or require:
            headers["Require"] = require or ONVIF
        return self.request("DESCRIBE", self.base + self.query, headers=headers)

    def track_url(self, control: str) -> str:
        return control if control.startswith("rtsp://") else f"{self.base.rstrip('/')}/{control}"

    def setup(self, control: str, transport: str = "tcp", channels: tuple[int, int] = (0, 1)) -> Reply:
        """SETUP of a track; `transport` tcp (interleaved `channels`) or udp (a port pair of ours, kept in `self.udp`)."""
        if transport == "tcp":
            spec = f"RTP/AVP/TCP;unicast;interleaved={channels[0]}-{channels[1]}"
        else:
            rtp, rtcp = _udp_pair()
            spec = f"RTP/AVP;unicast;client_port={rtp.getsockname()[1]}-{rtcp.getsockname()[1]}"
            self.udp[control] = {"rtp": rtp, "rtcp": rtcp, "server": None}
        reply = self.request("SETUP", self.track_url(control), {"Transport": spec})
        if reply.status == 200:
            self.session = reply.headers.get("session", "").split(";")[0] or self.session
            if transport == "udp":
                got = dict(p.strip().partition("=")[::2] for p in reply.headers.get("transport", "").split(";"))
                first, _, second = got.get("server_port", "0-0").partition("-")
                self.udp[control]["server"] = ("127.0.0.1", int(first), int(second or int(first) + 1))
        elif transport == "udp":
            pair = self.udp.pop(control)
            pair["rtp"].close()
            pair["rtcp"].close()
        return reply

    def play(self) -> Reply:
        return self.request("PLAY", headers={"Range": "npt=0.000-"})

    def teardown(self) -> Reply:
        return self.request("TEARDOWN")

    # -- media ---------------------------------------------------------------

    def send_packet(self, packet: bytes, control: str | None = None, channel: int | None = None, rtcp: bool = False) -> None:
        if control is not None and control in self.udp:
            pair = self.udp[control]
            pair["rtcp" if rtcp else "rtp"].sendto(packet, (pair["server"][0], pair["server"][2 if rtcp else 1]))
        else:
            self.send_raw(frame(0 if channel is None else channel, packet))

    def send_audio(self, payloads: list[bytes], pt: int, samples_per_packet: int, rate: int, *, control: str | None = None,
                   channel: int = 0, ssrc: int = 0x1234ABCD, seq: int = 1000, ts: int = 0, marker_first: bool = False,
                   pace: bool = True, ts_step: int | None = None, marker_all: bool = False) -> list[int]:
        """Send payloads, one packet each, paced in real time; the perf_counter_ns instant of each send."""
        sent = []
        start = time.perf_counter_ns() + 5_000_000
        step_ns = int(samples_per_packet * 1e9 / rate)
        for i, payload in enumerate(payloads):
            if pace:
                sleep_until(start + i * step_ns)
            marker = marker_all or (marker_first and i == 0)
            packet = rtp_packet(payload, pt, seq + i, ts + (i * samples_per_packet if ts_step is None else i * ts_step),
                                ssrc, marker)
            sent.append(time.perf_counter_ns())
            self.send_packet(packet, control, channel)
        return sent


def _udp_pair() -> tuple[socket.socket, socket.socket]:
    for _ in range(50):
        a = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        a.bind(("127.0.0.1", 0))
        port = a.getsockname()[1]
        b = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            b.bind(("127.0.0.1", port + 1))
        except OSError:
            a.close()
            b.close()
            continue
        return a, b
    raise OSError("no UDP port pair")


def main(argv: list[str] | None = None) -> int:
    """`python bench/clients/rtsp_talk.py <url> --seconds 5`: talk a tone to a camera, print one JSON line of what happened."""
    import argparse
    import json

    sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
    import audio

    parser = argparse.ArgumentParser(description="Send a tone to a camera's ONVIF backchannel")
    parser.add_argument("url")
    parser.add_argument("--user")
    parser.add_argument("--password", default="")
    parser.add_argument("--seconds", type=float, default=3.0)
    parser.add_argument("--freq", type=float, default=1000.0)
    parser.add_argument("--format", choices=("pcma", "pcmu", "l16"), default="pcma")
    parser.add_argument("--transport", choices=("tcp", "udp"), default="tcp")
    parser.add_argument("--no-require", action="store_true", help="DESCRIBE without the ONVIF Require header")
    ns = parser.parse_args(argv)
    from cams.speaker_formats import FORMATS

    fmt = FORMATS[ns.format]
    step = fmt.rate // 50
    samples = audio.tone(ns.freq, ns.seconds, fmt.rate)
    encode = {"PCMA": audio.alaw_encode, "PCMU": audio.ulaw_encode, "L16": audio.l16_encode}[fmt.encoding]
    payloads = [encode(samples[i : i + step]) for i in range(0, len(samples) - step + 1, step)]
    result: dict = {"status": {}}
    with RtspTalker(ns.url, ns.user, ns.password) as client:
        reply = client.describe(backchannel=not ns.no_require)
        result["status"]["describe"] = reply.status
        media = next((m for m in reply.medias if m["direction"] == "sendonly"), None)
        if media is None:
            result["error"] = "the camera offers no sendonly line"
            print(json.dumps(result))
            return 1
        result["status"]["setup"] = client.setup(media["control"], ns.transport).status
        result["status"]["play"] = client.play().status
        result["request_wall_ns"] = time.time_ns()
        result["sends_ns"] = client.send_audio(payloads, fmt.pt, step, fmt.rate,
                                               control=media["control"] if ns.transport == "udp" else None)
        result["status"]["teardown"] = client.teardown().status
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
