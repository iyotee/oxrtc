"""The camera side of AUD1: FFmpeg encoding a case's source and sending it as an RTSP camera would.

Two uses of the same encoder arguments:

* `publish_argv`: pushed to a reference server over RTSP (ANNOUNCE/RECORD on TCP, as the bench's cameras do),
  looping the two-second source in real time;
* `camera_capture`: sent once, from the first sample, to a UDP socket of ours by the RTP muxer, with its SDP file:
  the camera's own packets, which are what a reference receives, and the only stream a decoder can be checked
  against from its first sample (a reader that joins later starts mid-stream).
"""

from __future__ import annotations

import socket
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from common import Child, binary, contain  # noqa: E402

from .cases import Case
from .rtsp_tap import Packet, parse_rtp

#: How many bytes of the RTP muxer's output a UDP datagram can be: FFmpeg's default packet size is 1472.
MAX_DATAGRAM = 2048


def source_input(case: Case, source: Path) -> list[str]:
    """FFmpeg's input arguments for the raw source file of a case (s16le, or s24le for 24-bit cases)."""
    fmt = "s24le" if case.source_bits == 24 else "s16le"
    return ["-f", fmt, "-ar", str(case.rate), "-ac", str(case.channels), "-i", str(source)]


def publish_argv(ffmpeg: str, case: Case, source: Path, url: str) -> list[str]:
    return [
        ffmpeg, "-hide_banner", "-loglevel", "warning", "-nostats",
        "-re", "-stream_loop", "-1", *source_input(case, source),
        *case.encode_args(), "-f", "rtsp", "-rtsp_transport", "tcp", url,
    ]


def start_publisher(case: Case, source: Path, url: str, workdir: Path) -> Child:
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG)")
    return Child(f"pub-{case.id}", publish_argv(ffmpeg, case, source, url), workdir / f"pub-{case.id}.log").start()


def camera_capture(case: Case, source: Path, workdir: Path, seconds: float = 2.0) -> tuple[str, list[Packet], str]:
    """(SDP, packets, FFmpeg's stderr) of the camera's own RTP for the first `seconds` of the source."""
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG)")
    workdir.mkdir(parents=True, exist_ok=True)
    sdp_file = workdir / f"camera-{case.id}.sdp"
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", 0))
    sock.settimeout(0.5)
    port = sock.getsockname()[1]
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
    argv = [
        ffmpeg, "-hide_banner", "-loglevel", "warning", "-nostats", "-re",
        *source_input(case, source), "-t", str(seconds),
        *case.encode_args(), "-f", "rtp", "-sdp_file", str(sdp_file), f"rtp://127.0.0.1:{port}",
    ]
    log = workdir / f"camera-{case.id}.log"
    proc = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,  # noqa: S603
                            stderr=open(log, "wb"))  # noqa: SIM115
    job = contain(proc)
    packets: list[Packet] = []
    started = time.time()
    try:
        deadline = started + seconds + 8
        while time.time() < deadline:
            try:
                data, _ = sock.recvfrom(MAX_DATAGRAM)
            except socket.timeout:
                if proc.poll() is not None:
                    break
                continue
            packet = parse_rtp((time.time() - started) * 1000, data)
            if packet is not None and len(data) >= 12 and data[1] & 0x7F != 72:  # 72..76: RTCP, not media
                packets.append(packet)
            if proc.poll() is not None and not _readable(sock):
                break
    finally:
        sock.close()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
        if job is not None:
            job.close()
    sdp = sdp_file.read_text(encoding="utf-8") if sdp_file.exists() else ""
    return sdp, packets, log.read_text(encoding="utf-8", errors="replace")


def _readable(sock: socket.socket) -> bool:
    import select

    return bool(select.select([sock], [], [], 0.2)[0])
