"""A small RTSP client for the differential rig: just enough to ask a server for a name.

Standard library only. It speaks interleaved TCP (no UDP port is ever bound by the rig), keeps no state beyond
one connection, and reports what the SERVER answered (status line, `Location`) rather than what a player would do
with it, because the golden is the server's behaviour.

`Reader` runs DESCRIBE, SETUP and PLAY on a name and then keeps the connection open, counting the RTP frames it
receives in a thread, so a case can ask "is the reader still alive after a reload" (plan section 2, M10).
`Publisher` runs ANNOUNCE, SETUP and RECORD with a fixed H.264 description.
"""

from __future__ import annotations

import socket
import threading
import time
from dataclasses import dataclass, field

#: One H.264 video track, the shape every RTSP server takes without looking at the pictures.
PUBLISH_SDP = (
    "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=paths-diff\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n"
    "m=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n"
    "a=fmtp:96 packetization-mode=1;sprop-parameter-sets=Z0LAHtkDxWhAAAADAEAAAAwDxYuS,aMuMsg==;profile-level-id=42C01E\r\n"
    "a=control:streamid=0\r\n"
)


@dataclass
class Response:
    status: int
    reason: str
    headers: dict[str, str]
    body: bytes = b""

    @property
    def location(self) -> str | None:
        return self.headers.get("location")

    def to_json(self) -> dict:
        out = {"status": self.status}
        if self.location:
            out["location"] = self.location
        return out


class Conn:
    """One RTSP connection: requests in, responses out, interleaved frames counted and dropped."""

    def __init__(self, host: str, port: int, timeout: float = 15.0):
        self.base = f"rtsp://{host}:{port}"
        self.sock = socket.create_connection((host, port), timeout=timeout)
        self.sock.settimeout(timeout)
        self.buf = b""
        self.cseq = 0
        self.session: str | None = None
        self.frames = 0
        self.closed = False
        self.timed_out = False

    def _fill(self, need: int) -> bool:
        while len(self.buf) < need:
            try:
                chunk = self.sock.recv(65536)
            except (socket.timeout, TimeoutError):
                raise
            except OSError:
                chunk = b""
            if not chunk:
                self.closed = True
                return False
            self.buf += chunk
        return True

    def _line_end(self) -> int:
        """Index of the blank line that ends a response header, reading until it is there; -1 on a close."""
        while b"\r\n\r\n" not in self.buf:
            if not self._fill(len(self.buf) + 1):
                return -1
        return self.buf.index(b"\r\n\r\n")

    def read_response(self) -> Response | None:
        """The next response; interleaved frames before it are counted and skipped. None when the peer closed."""
        while True:
            if not self._fill(1):
                return None
            if self.buf[:1] == b"$":
                if not self._fill(4):
                    return None
                size = int.from_bytes(self.buf[2:4], "big")
                if not self._fill(4 + size):
                    return None
                self.buf = self.buf[4 + size :]
                self.frames += 1
                continue
            end = self._line_end()
            if end < 0:
                return None
            head, self.buf = self.buf[:end].decode("latin-1"), self.buf[end + 4 :]
            lines = head.split("\r\n")
            parts = lines[0].split(" ", 2)
            if len(parts) < 2 or not parts[0].startswith("RTSP/"):
                continue
            headers = {}
            for line in lines[1:]:
                key, _, value = line.partition(":")
                headers[key.strip().lower()] = value.strip()
            length = int(headers.get("content-length", "0") or 0)
            if not self._fill(length):
                return None
            body, self.buf = self.buf[:length], self.buf[length:]
            return Response(int(parts[1]), parts[2] if len(parts) > 2 else "", headers, body)

    def request(self, method: str, url: str, headers: dict[str, str] | None = None, body: bytes = b"") -> Response | None:
        self.cseq += 1
        lines = [f"{method} {url} RTSP/1.0", f"CSeq: {self.cseq}", "User-Agent: paths-diff"]
        if self.session:
            lines.append(f"Session: {self.session}")
        for key, value in (headers or {}).items():
            lines.append(f"{key}: {value}")
        if body:
            lines.append(f"Content-Length: {len(body)}")
        data = ("\r\n".join(lines) + "\r\n\r\n").encode("latin-1") + body
        try:
            self.sock.sendall(data)
        except OSError:
            self.closed = True
            return None
        try:
            response = self.read_response()
        except (socket.timeout, TimeoutError):
            self.timed_out = True
            return None
        if response is not None and "session" in response.headers:
            self.session = response.headers["session"].split(";")[0]
        return response

    def url(self, raw_name: str) -> str:
        return f"{self.base}/{raw_name}"

    def close(self) -> None:
        self.closed = True
        try:
            self.sock.close()
        except OSError:
            pass


def track_controls(sdp: str, base: str) -> list[str]:
    """The SETUP URL of each media section of an SDP, resolved against the base the server gave."""
    controls, in_media = [], False
    for line in sdp.replace("\r", "").split("\n"):
        if line.startswith("m="):
            in_media = True
        elif in_media and line.startswith("a=control:"):
            control = line[len("a=control:") :].strip()
            if control.startswith("rtsp://"):
                controls.append(control)
            elif control == "*":
                controls.append(base)
            else:
                controls.append(base + ("" if base.endswith("/") else "/") + control)
    return controls


def pump(c: Conn) -> None:
    """Counts interleaved frames until the server closes the connection (an idle socket timeout just loops)."""
    while not c.closed:
        try:
            if c.read_response() is None:
                return
        except (socket.timeout, TimeoutError):
            continue
        except OSError:
            c.closed = True
            return


@dataclass
class Outcome:
    """What a reader got: the DESCRIBE answer, and when it was 200 the rest of the way to the pictures."""

    describe: Response | None
    setup: int | None = None
    play: int | None = None
    frames: int = 0
    timed_out: bool = False
    steps: list[str] = field(default_factory=list)

    @property
    def cls(self) -> str:
        if self.describe is None:
            return "timeout" if self.timed_out else "closed"
        if self.describe.status != 200:
            return "redirect" if 300 <= self.describe.status < 400 else "refused"
        if self.setup not in (None, 200):
            return "refused"
        if self.play is None:
            return "described"
        if self.play != 200:
            return "refused"
        return "plays" if self.frames else "no-frames"

    def to_json(self) -> dict:
        out: dict = {"class": self.cls}
        if self.describe is not None:
            out["describe"] = self.describe.to_json()
        if self.setup is not None:
            out["setup"] = self.setup
        if self.play is not None:
            out["play"] = self.play
        return out


class Reader:
    """DESCRIBE a name and optionally take it to PLAY; stays connected until `close`."""

    def __init__(self, host: str, port: int, raw_name: str, timeout: float = 15.0):
        self.name = raw_name
        self.conn = Conn(host, port, timeout)
        self.outcome = Outcome(None)
        self._thread: threading.Thread | None = None

    def open(self, play: bool = True, frames_wait: float = 4.0) -> Outcome:
        c = self.conn
        response = c.request("DESCRIBE", c.url(self.name), {"Accept": "application/sdp"})
        self.outcome = Outcome(response, timed_out=c.timed_out)
        if response is None:
            return self.outcome
        if response.status != 200 or not play:
            return self.outcome
        base = response.headers.get("content-base") or c.url(self.name)
        sdp = response.body.decode("utf-8", "replace")
        for i, url in enumerate(track_controls(sdp, base)):
            setup = c.request("SETUP", url, {"Transport": f"RTP/AVP/TCP;unicast;interleaved={2 * i}-{2 * i + 1}"})
            self.outcome.setup = setup.status if setup else None
            if setup is None or setup.status != 200:
                return self.outcome
        played = c.request("PLAY", base, {"Range": "npt=0.000-"})
        self.outcome.play = played.status if played else None
        if played is None or played.status != 200:
            return self.outcome
        self._thread = threading.Thread(target=pump, args=(c,), daemon=True)
        self._thread.start()
        deadline = time.monotonic() + frames_wait
        while time.monotonic() < deadline and c.frames == 0 and not c.closed:
            time.sleep(0.05)
        self.outcome.frames = c.frames
        return self.outcome

    @property
    def alive(self) -> bool:
        return not self.conn.closed

    def close(self) -> None:
        self.conn.close()


class Publisher:
    """ANNOUNCE, SETUP and RECORD a name with one H.264 track; stays connected until `close`."""

    def __init__(self, host: str, port: int, raw_name: str, timeout: float = 15.0):
        self.name = raw_name
        self.conn = Conn(host, port, timeout)
        self.steps: dict[str, int | None] = {}
        self._thread: threading.Thread | None = None

    def open(self) -> dict:
        c = self.conn
        url = c.url(self.name)
        r = c.request("ANNOUNCE", url, {"Content-Type": "application/sdp"}, PUBLISH_SDP.encode())
        self.steps["announce"] = r.status if r else None
        if r is None or r.status != 200:
            return self.steps
        base = url + "/"
        r = c.request("SETUP", base + "streamid=0", {"Transport": "RTP/AVP/TCP;unicast;interleaved=0-1;mode=record"})
        self.steps["setup"] = r.status if r else None
        if r is None or r.status != 200:
            return self.steps
        r = c.request("RECORD", url, {"Range": "npt=0.000-"})
        self.steps["record"] = r.status if r else None
        if r is not None and r.status == 200:
            self._thread = threading.Thread(target=pump, args=(c,), daemon=True)
            self._thread.start()
        return self.steps

    @property
    def conn_closed(self) -> bool:
        return self.conn.closed

    @property
    def alive(self) -> bool:
        return not self.conn.closed

    def close(self) -> None:
        self.conn.close()
