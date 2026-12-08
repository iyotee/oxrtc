"""When a server's output first delivers a keyframe of a stream: a raw RTSP reader over TCP.

For a publication (`ingest:`, ingest_run.py) the figure wanted is when a picture exists at the server's
output. FFmpeg cannot tell it: opening a live stream with it takes 1.4 to 2.6 s on this machine against every
server and with every probing option tried (2026-12-08), most of it its own. This reader does DESCRIBE,
SETUP of the video track, PLAY (the pieces of rtsp_swarm.py) and stops at the first RTP packet that starts a
keyframe (H.264 IDR, H.265 IRAP), asking again until the server describes the stream.
"""

from __future__ import annotations

import socket
import time

from clients.rtsp_swarm import MAX_RESPONSE, InterleavedParser, parse_headers, video_control

#: The pause before asking again for a stream the server does not have yet.
RETRY_S = 0.02


def _units(payload: bytes, at: int):
    """The NAL units of an aggregation packet (STAP-A, AP): 16-bit length, then the unit."""
    while at + 2 < len(payload):
        size = (payload[at] << 8) | payload[at + 1]
        if size == 0:
            return
        yield payload[at + 2:at + 2 + size]
        at += 2 + size


def starts_keyframe(payload: bytes, codec: str) -> bool:
    """True when this RTP payload begins (or carries whole) a keyframe's slice."""
    if len(payload) < 3:
        return False
    if codec == "h265":
        kind = (payload[0] >> 1) & 0x3F
        if kind == 48:  # aggregation
            return any(unit and 16 <= (unit[0] >> 1) & 0x3F <= 21 for unit in _units(payload, 2))
        if kind == 49:  # fragmentation: only its first fragment starts the picture
            return bool(payload[2] & 0x80) and 16 <= payload[2] & 0x3F <= 21
        return 16 <= kind <= 21
    kind = payload[0] & 0x1F
    if kind == 24:  # STAP-A
        return any(unit and unit[0] & 0x1F == 5 for unit in _units(payload, 1))
    if kind == 28:  # FU-A
        return bool(payload[1] & 0x80) and payload[1] & 0x1F == 5
    return kind == 5


def rtp_payload(packet: bytes) -> bytes:
    """What follows an RTP packet's header (its CSRCs and extension skipped, its padding cut)."""
    if len(packet) < 12:
        return b""
    start = 12 + 4 * (packet[0] & 0x0F)
    if packet[0] & 0x10:
        if len(packet) < start + 4:
            return b""
        start += 4 + 4 * ((packet[start + 2] << 8) | packet[start + 3])
    end = len(packet) - (packet[-1] if packet[0] & 0x20 else 0)
    return packet[start:end]


def _response(sock: socket.socket, buffer: bytearray) -> tuple[int, dict[str, str], str]:
    """One RTSP response off `sock`; bytes read past it stay in `buffer`."""
    while (end := buffer.find(b"\r\n\r\n")) < 0:
        if len(buffer) > MAX_RESPONSE or not (data := sock.recv(4096)):
            return 0, {}, ""
        buffer += data
    status, headers = parse_headers(buffer[:end].decode("utf-8", "replace"))
    length = min(int(headers.get("content-length", "0") or 0), MAX_RESPONSE)
    del buffer[:end + 4]
    while len(buffer) < length:
        if not (data := sock.recv(4096)):
            return 0, {}, ""
        buffer += data
    body = bytes(buffer[:length]).decode("utf-8", "replace")
    del buffer[:length]
    return status, headers, body


def _attempt(port: int, stream: str, codec: str, deadline: float, described: list[float]) -> float | None:
    """One session: the wall-clock ms of the first keyframe, or None (not there yet, or closed)."""
    url = f"rtsp://127.0.0.1:{port}/{stream}"
    buffer = bytearray()
    with socket.create_connection(("127.0.0.1", port), timeout=2.0) as sock:
        sock.settimeout(max(0.1, deadline - time.monotonic()))
        cseq = 0

        def call(method: str, target: str, extra: str = ""):
            nonlocal cseq
            cseq += 1
            sock.sendall(f"{method} {target} RTSP/1.0\r\nCSeq: {cseq}\r\nUser-Agent: oxrtc-bench\r\n{extra}\r\n".encode())
            return _response(sock, buffer)

        status, headers, sdp = call("DESCRIBE", url, "Accept: application/sdp\r\n")
        target = video_control(sdp, headers.get("content-base", url).rstrip("/")) if status == 200 else None
        if target is None:
            return None
        if not described:
            described.append(time.time() * 1000)
        status, headers, _ = call("SETUP", target, "Transport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n")
        if status != 200:
            return None
        session = headers.get("session", "").split(";")[0]
        status, _, _ = call("PLAY", url, f"Session: {session}\r\nRange: npt=0.000-\r\n")
        if status != 200:
            return None
        parser = InterleavedParser()
        data = bytes(buffer)
        while time.monotonic() < deadline:
            for channel, packet in parser.feed(data):
                if channel == 0 and starts_keyframe(rtp_payload(packet), codec):
                    return time.time() * 1000
            data = sock.recv(65536)
            if not data:
                break
    return None


def first_keyframe(port: int, stream: str, codec: str, timeout: float) -> tuple[float | None, float | None]:
    """(wall ms at which the stream was first described with video, wall ms of its first keyframe's first
    packet), each None when it never happened within `timeout` seconds."""
    deadline = time.monotonic() + timeout
    described: list[float] = []
    while time.monotonic() < deadline:
        try:
            got = _attempt(port, stream, codec, deadline, described)
        except OSError:
            got = None
        if got is not None:
            return described[0], got
        time.sleep(RETRY_S)
    return (described[0] if described else None), None
