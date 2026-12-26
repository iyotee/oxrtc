"""A thousand RTSP readers of one stream (O03), over TCP, from one process (asyncio).

Each reader does what a player or a recorder does: DESCRIBE, SETUP of the video track with interleaved
frames, PLAY, then reads. It counts the RTP packets it receives and the packets it lost, found as gaps in the
RTP sequence numbers (a server that drops a slow reader's packets from its bounded queue leaves a gap; a
server that resumes at a keyframe leaves one too). Readers connect in batches so that a listener's accept
queue is not the thing measured; the figures of a run are taken once every reader that could connect has
played for `seconds`.

The parts that need no socket are tested alone (tests/test_rtsp_swarm.py): the response parser, the SDP's
video control, the sequence tracker.
"""

from __future__ import annotations

import asyncio
import time
from dataclasses import dataclass, field

#: A reader waits this long for any answer.
STEP_TIMEOUT_S = 15.0
#: The most bytes of a response a reader reads (a SDP is a few hundred bytes).
MAX_RESPONSE = 64 * 1024
READ_CHUNK = 256 * 1024
#: The pictures of the seconds after the last reader connected are not counted (as in the CPU window of O03).
SETTLE_S = 3.0


def parse_headers(block: str) -> tuple[int, dict[str, str]]:
    """(status code, lower-cased headers) of an RTSP response head; (0, {}) when it is not one."""
    lines = block.split("\r\n")
    parts = lines[0].split(" ", 2)
    if len(parts) < 2 or not parts[0].startswith("RTSP/") or not parts[1].isdigit():
        return 0, {}
    headers = {}
    for line in lines[1:]:
        name, sep, value = line.partition(":")
        if sep:
            headers[name.strip().lower()] = value.strip()
    return int(parts[1]), headers


def video_control(sdp: str, base: str) -> str | None:
    """The address to SETUP for the first video media of a SDP: its a=control, joined to the base."""
    in_video = False
    for line in sdp.replace("\r", "").split("\n"):
        if line.startswith("m="):
            in_video = line.startswith("m=video")
        elif in_video and line.startswith("a=control:"):
            control = line.split(":", 1)[1].strip()
            if control.startswith("rtsp://"):
                return control
            return base.rstrip("/") + "/" + control if control and control != "*" else base
    return None


@dataclass
class SeqTracker:
    """RTP sequence numbers seen: packets received and packets missing between them (16-bit wrap)."""

    last: int | None = None
    received: int = 0
    lost: int = 0

    def see(self, seq: int) -> None:
        self.received += 1
        if self.last is not None:
            gap = (seq - self.last - 1) & 0xFFFF
            # A small forward gap is loss; a large one is a reorder or a restart of the numbers.
            if 0 < gap < 0x8000:
                self.lost += gap
        self.last = seq


class InterleavedParser:
    """Cuts an RTSP-over-TCP byte stream into interleaved frames ("$", channel, length, payload).

    RTSP responses that arrive between frames start with "R" and are skipped to their blank line.
    """

    def __init__(self) -> None:
        self.buffer = bytearray()

    def feed(self, data: bytes):
        self.buffer += data
        out = []
        buf = self.buffer
        pos = 0
        while pos < len(buf):
            if buf[pos] == 0x24:  # "$"
                if pos + 4 > len(buf):
                    break
                length = (buf[pos + 2] << 8) | buf[pos + 3]
                if pos + 4 + length > len(buf):
                    break
                out.append((buf[pos + 1], bytes(buf[pos + 4:pos + 4 + length])))
                pos += 4 + length
            else:
                end = buf.find(b"\r\n\r\n", pos)
                if end < 0:
                    break
                pos = end + 4
        del buf[:pos]
        return out


@dataclass
class SwarmReader:
    index: int
    connected: bool = False
    played: bool = False
    status: str = "ok"
    error: str | None = None
    packets: int = 0
    lost: int = 0
    bytes: int = 0
    first_packet_ms: float | None = None
    window_pictures: int = 0  # RTP timestamps that began inside the common window
    track: SeqTracker = field(default_factory=SeqTracker)

    def as_dict(self) -> dict:
        return {"index": self.index, "connected": self.connected, "played": self.played, "status": self.status,
                "error": self.error, "packets": self.packets, "lost": self.lost, "bytes": self.bytes,
                "first_packet_ms": self.first_packet_ms, "window_pictures": self.window_pictures}


async def _response(reader: asyncio.StreamReader) -> tuple[int, dict[str, str], str]:
    head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), STEP_TIMEOUT_S)
    status, headers = parse_headers(head.decode("utf-8", "replace").rstrip("\r\n"))
    length = int(headers.get("content-length", "0") or 0)
    body = b""
    if 0 < length <= MAX_RESPONSE:
        body = await asyncio.wait_for(reader.readexactly(length), STEP_TIMEOUT_S)
    return status, headers, body.decode("utf-8", "replace")


async def read_one(index: int, url: str, host: str, port: int, stop_at: float, started: list[float],
                   window_from: float) -> SwarmReader:
    """One reader: connect, DESCRIBE, SETUP, PLAY, count until `stop_at` (monotonic); the pictures from
    `window_from` on, the same instant for every reader."""
    result = SwarmReader(index)
    writer = None
    began = time.monotonic()
    try:
        reader, writer = await asyncio.wait_for(asyncio.open_connection(host, port), STEP_TIMEOUT_S)
        result.connected = True

        async def call(method: str, target: str, extra: str = "") -> tuple[int, dict[str, str], str]:
            cseq = result_cseq[0] = result_cseq[0] + 1
            writer.write(f"{method} {target} RTSP/1.0\r\nCSeq: {cseq}\r\nUser-Agent: oxrtc-bench\r\n{extra}\r\n".encode())
            await writer.drain()
            return await _response(reader)

        result_cseq = [0]
        status, headers, sdp = await call("DESCRIBE", url, "Accept: application/sdp\r\n")
        if status != 200:
            result.status, result.error = "error", f"DESCRIBE {status}"
            return result
        base = headers.get("content-base", url)
        target = video_control(sdp, base.rstrip("/")) or url
        status, headers, _ = await call("SETUP", target, "Transport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n")
        if status != 200:
            result.status, result.error = "error", f"SETUP {status}"
            return result
        session = headers.get("session", "").split(";")[0]
        status, _, _ = await call("PLAY", url, f"Session: {session}\r\nRange: npt=0.000-\r\n")
        if status != 200:
            result.status, result.error = "error", f"PLAY {status}"
            return result
        result.played = True
        started.append(time.monotonic())
        parser = InterleavedParser()
        timestamp = None
        while time.monotonic() < stop_at:
            try:
                chunk = await asyncio.wait_for(reader.read(READ_CHUNK), max(0.05, stop_at - time.monotonic()))
            except asyncio.TimeoutError:
                break
            if not chunk:
                result.status, result.error = "error", "closed by the server"
                break
            for channel, payload in parser.feed(chunk):
                if channel != 0 or len(payload) < 12:
                    continue
                if result.first_packet_ms is None:
                    result.first_packet_ms = (time.monotonic() - began) * 1000
                result.bytes += len(payload)
                if payload[4:8] != timestamp:
                    timestamp = payload[4:8]
                    if time.monotonic() >= window_from:
                        result.window_pictures += 1
                result.track.see((payload[2] << 8) | payload[3])
        result.packets, result.lost = result.track.received, result.track.lost
    except (OSError, asyncio.TimeoutError, asyncio.IncompleteReadError, asyncio.LimitOverrunError) as err:
        result.status, result.error = "error", f"{type(err).__name__}: {err}"[:200]
        result.packets, result.lost = result.track.received, result.track.lost
    finally:
        if writer is not None:
            writer.close()
    return result


async def swarm(url: str, host: str, port: int, count: int, seconds: float, batch: int = 50,
                batch_gap_s: float = 0.2, on_ready=None, settle_s: float = SETTLE_S) -> list[dict]:
    """`count` readers of `url`; each plays until every reader has had `seconds` since the last batch connected.

    `on_ready(monotonic)` is called once the last batch was started (the figures' window begins). The pictures are
    counted from `settle_s` after the last batch was due, so that a late reader had as long as an early one and
    what a server sends at the join (a cached group of pictures) is not read as its pace."""
    started: list[float] = []
    ramp = (count + batch - 1) // batch * batch_gap_s
    stop_at = time.monotonic() + ramp + seconds + 2
    tasks = []
    for i in range(count):
        if i and i % batch == 0:
            await asyncio.sleep(batch_gap_s)
        tasks.append(asyncio.create_task(read_one(i, url, host, port, stop_at, started, stop_at - seconds - 2 + settle_s)))
    if on_ready:
        on_ready(time.monotonic(), stop_at)
    results = await asyncio.gather(*tasks)
    return [r.as_dict() for r in results]


def run(url: str, host: str, port: int, count: int, seconds: float, on_ready=None) -> list[dict]:
    return asyncio.run(swarm(url, host, port, count, seconds, on_ready=on_ready))
