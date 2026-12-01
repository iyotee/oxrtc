"""A camera for the image smoke test: an RTSP server of H.264 over TCP.

The smoke test needs a camera the container can reach on the host. FFmpeg as a
one-client RTSP server (`-rtsp_flags listen`) serves one connection and then
no more, and a source that reconnects (as oxrtc's does) meets a closed port, so
the camera here is a small server of its own: it plays the same few seconds of
FFmpeg's test picture, packetized as RFC 6184 describes, to as many readers as
come, one after the other or together. Interleaved TCP only, no authentication:
it is a test double on a machine that exists for one run.

The standard library only. The picture is `smoke_camera.h264` beside this file,
two seconds of FFmpeg's test picture made once by `make_stream` (regenerate with
`python scripts/smoke_camera.py`): a runner needs no FFmpeg, and an apt mirror
that stalls cannot stall the test.
"""

from __future__ import annotations

import base64
import secrets
import socket
import socketserver
import struct
import subprocess
import threading
import time

from pathlib import Path

START_CODE = b"\x00\x00\x01"
SAMPLE = Path(__file__).resolve().parent / "smoke_camera.h264"
PAYLOAD_TYPE = 96
CLOCK = 90000
FRAME_RATE = 15
MTU = 1200


def make_stream(ffmpeg: str = "ffmpeg", seconds: int = 4, size: str = "320x240") -> bytes:
    """An Annex B H.264 bitstream of FFmpeg's test picture: Baseline, one slice
    per picture, a keyframe every second."""
    command = [
        ffmpeg, "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", f"testsrc=size={size}:rate={FRAME_RATE}",
        "-frames:v", str(seconds * FRAME_RATE), "-c:v", "libx264", "-preset", "ultrafast", "-profile:v", "baseline",
        "-g", str(FRAME_RATE), "-pix_fmt", "yuv420p", "-threads", "1", "-x264-params", "slices=1:aud=0",
        "-f", "h264", "pipe:1",
    ]
    return subprocess.run(command, check=True, capture_output=True, timeout=120).stdout


def sample() -> bytes:
    """The committed bitstream."""
    return SAMPLE.read_bytes()


def split_annexb(data: bytes) -> list[bytes]:
    """The NAL units of an Annex B stream, start codes and padding removed."""
    positions = []
    at = data.find(START_CODE)
    while at != -1:
        positions.append(at)
        at = data.find(START_CODE, at + 3)
    units = []
    for number, position in enumerate(positions):
        end = positions[number + 1] if number + 1 < len(positions) else len(data)
        unit = data[position + 3:end].rstrip(b"\x00")
        if unit:
            units.append(unit)
    return units


def access_units(units: list[bytes]) -> list[list[bytes]]:
    """The pictures: every slice (type 1 or 5) closes one, with the parameter
    sets and the SEI that come before it."""
    pictures: list[list[bytes]] = []
    current: list[bytes] = []
    has_slice = False
    for unit in units:
        kind = unit[0] & 0x1F
        if has_slice and kind in (1, 5, 6, 7, 8, 9):
            pictures.append(current)
            current, has_slice = [], False
        current.append(unit)
        has_slice = has_slice or kind in (1, 5)
    if has_slice:
        pictures.append(current)
    return pictures


def parameter_sets(units: list[bytes]) -> tuple[bytes, bytes]:
    sps = next((unit for unit in units if unit[0] & 0x1F == 7), None)
    pps = next((unit for unit in units if unit[0] & 0x1F == 8), None)
    if sps is None or pps is None or len(sps) < 4:
        raise ValueError("the bitstream has no SPS or PPS")
    return sps, pps


def sdp(sps: bytes, pps: bytes, host: str = "0.0.0.0") -> str:
    """The session description: one H.264 video track."""
    sets = ",".join(base64.b64encode(unit).decode() for unit in (sps, pps))
    return (
        "v=0\r\n"
        f"o=- 0 0 IN IP4 {host}\r\n"
        "s=oxrtc smoke camera\r\n"
        f"c=IN IP4 {host}\r\n"
        "t=0 0\r\n"
        "m=video 0 RTP/AVP 96\r\n"
        f"a=rtpmap:{PAYLOAD_TYPE} H264/{CLOCK}\r\n"
        f"a=fmtp:{PAYLOAD_TYPE} packetization-mode=1;profile-level-id={sps[1:4].hex()};sprop-parameter-sets={sets}\r\n"
        "a=control:trackID=0\r\n"
    )


def packetize(picture: list[bytes], sequence: int, timestamp: int, ssrc: int, mtu: int = MTU) -> list[bytes]:
    """The RTP packets of one picture: a unit that fits is sent as it is, a
    larger one in fragmentation units (FU-A); the marker closes the picture."""
    parts: list[bytes] = []  # (payload) in order; the marker goes on the last
    for unit in picture:
        if len(unit) <= mtu:
            parts.append(unit)
            continue
        indicator = (unit[0] & 0xE0) | 28
        body = unit[1:]
        step = mtu - 2
        for offset in range(0, len(body), step):
            chunk = body[offset:offset + step]
            flags = (0x80 if offset == 0 else 0) | (0x40 if offset + step >= len(body) else 0) | (unit[0] & 0x1F)
            parts.append(bytes([indicator, flags]) + chunk)
    packets = []
    for number, payload in enumerate(parts):
        marker = 0x80 if number == len(parts) - 1 else 0
        header = struct.pack(">BBHII", 0x80, marker | PAYLOAD_TYPE, (sequence + number) & 0xFFFF, timestamp & 0xFFFFFFFF, ssrc)
        packets.append(header + payload)
    return packets


class Camera:
    """The server: `Camera(stream).start(port)`, `.stop()`; port 0 picks one."""

    def __init__(self, bitstream: bytes, frame_rate: int = FRAME_RATE):
        units = split_annexb(bitstream)
        self.pictures = access_units(units)
        if not self.pictures:
            raise ValueError("the bitstream has no picture")
        self.description = sdp(*parameter_sets(units))
        self.frame_rate = frame_rate
        self.server: socketserver.ThreadingTCPServer | None = None
        self.stopped = threading.Event()

    def start(self, port: int = 0, host: str = "0.0.0.0") -> int:
        camera = self

        class Handler(socketserver.StreamRequestHandler):
            def handle(self) -> None:
                try:
                    camera.serve(self.connection, self.rfile)
                except (OSError, ValueError):
                    pass

        class Server(socketserver.ThreadingTCPServer):
            daemon_threads = True
            allow_reuse_address = True

        self.server = Server((host, port), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        return self.server.server_address[1]

    def stop(self) -> None:
        self.stopped.set()
        if self.server is not None:
            self.server.shutdown()
            self.server.server_close()

    def serve(self, connection: socket.socket, reader) -> None:
        """One RTSP connection: OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN."""
        lock = threading.Lock()
        session = secrets.token_hex(6)
        channel = 0
        gone = threading.Event()

        def answer(sequence: str, status: str = "200 OK", headers: dict[str, str] | None = None, body: str = "") -> None:
            lines = [f"RTSP/1.0 {status}", f"CSeq: {sequence}"]
            for name, value in (headers or {}).items():
                lines.append(f"{name}: {value}")
            if body:
                lines += ["Content-Type: application/sdp", f"Content-Length: {len(body.encode())}"]
            with lock:
                connection.sendall(("\r\n".join(lines) + "\r\n\r\n" + body).encode())

        while not gone.is_set() and not self.stopped.is_set():
            request = reader.readline(8192)
            if not request:
                return
            method, _, rest = request.decode("latin-1").strip().partition(" ")
            headers: dict[str, str] = {}
            while True:
                line = reader.readline(8192).decode("latin-1").strip()
                if not line:
                    break
                name, _, value = line.partition(":")
                headers[name.strip().lower()] = value.strip()
            sequence = headers.get("cseq", "0")
            url = rest.rsplit(" ", 1)[0]
            if method == "OPTIONS":
                answer(sequence, headers={"Public": "OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN, GET_PARAMETER"})
            elif method == "DESCRIBE":
                answer(sequence, headers={"Content-Base": url.rstrip("/") + "/"}, body=self.description)
            elif method == "SETUP":
                transport = headers.get("transport", "")
                if "TCP" not in transport.upper():
                    answer(sequence, "461 Unsupported Transport")
                    continue
                channel = 0
                if "interleaved=" in transport:
                    channel = int(transport.split("interleaved=")[1].split("-")[0].split(";")[0])
                answer(sequence, headers={"Transport": f"RTP/AVP/TCP;unicast;interleaved={channel}-{channel + 1}", "Session": session})
            elif method == "PLAY":
                answer(sequence, headers={"Session": session, "Range": "npt=0.000-"})
                threading.Thread(target=self.play, args=(connection, lock, channel, gone), daemon=True).start()
            elif method in ("GET_PARAMETER", "SET_PARAMETER"):
                answer(sequence, headers={"Session": session})
            elif method == "TEARDOWN":
                answer(sequence, headers={"Session": session})
                gone.set()
            else:
                answer(sequence, "501 Not Implemented")
        gone.set()

    def play(self, connection: socket.socket, lock: threading.Lock, channel: int, gone: threading.Event) -> None:
        """Pictures in real time, in a loop, as interleaved frames."""
        ssrc = secrets.randbits(32)
        sequence = secrets.randbits(16)
        timestamp = secrets.randbits(32)
        step = CLOCK // self.frame_rate
        started = time.monotonic()
        count = 0
        try:
            while not gone.is_set() and not self.stopped.is_set():
                picture = self.pictures[count % len(self.pictures)]
                packets = packetize(picture, sequence, timestamp, ssrc)
                with lock:
                    for packet in packets:
                        connection.sendall(b"$" + bytes([channel]) + struct.pack(">H", len(packet)) + packet)
                sequence = (sequence + len(packets)) & 0xFFFF
                timestamp = (timestamp + step) & 0xFFFFFFFF
                count += 1
                delay = started + count / self.frame_rate - time.monotonic()
                if delay > 0:
                    gone.wait(delay)
        except OSError:
            gone.set()


if __name__ == "__main__":
    SAMPLE.write_bytes(make_stream(seconds=2))
    print(f"wrote {SAMPLE} ({SAMPLE.stat().st_size} bytes)")
