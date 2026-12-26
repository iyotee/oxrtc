"""The speaker camera's picture: a real FFmpeg, a looping H.264 clip copied to RTP.

`ffmpeg -re -stream_loop -1 -i clip.mkv -c copy -f rtp rtp://127.0.0.1:<port>`
sends the clip in real time, for ever; the fixture owns the receiving UDP
socket and relays each datagram, unchanged, to every session that is playing
(interleaved on its video channel, or to its UDP port). The SDP's fmtp line
(profile-level-id, sprop-parameter-sets) is FFmpeg's own, read from the file
`-sdp_file` writes, so a client decodes the picture as it would a camera's.
The clip is a 4 second 320x240 test pattern with a keyframe each second,
built once into bench/media/ (git-ignored).
"""

from __future__ import annotations

import asyncio
import socket
import subprocess
from pathlib import Path
from typing import Callable

from cams.speaker_formats import VideoLine, parse_ffmpeg_sdp
from common import BENCH, Child, binary

CLIP = BENCH / "media" / "speaker-video-v1.mkv"
CLIP_ARGS = ["-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25", "-frames:v", "100", "-c:v", "libx264", "-preset",
             "veryfast", "-profile:v", "baseline", "-pix_fmt", "yuv420p", "-g", "25", "-keyint_min", "25",
             "-sc_threshold", "0", "-bf", "0", "-b:v", "200k"]


def ensure_clip(ffmpeg: str, path: Path = CLIP) -> Path:
    """The clip, encoded now when it is not there yet."""
    if path.is_file():
        return path
    path.parent.mkdir(parents=True, exist_ok=True)
    partial = path.with_name(path.stem + f".{id(path)}.partial.mkv")
    subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *CLIP_ARGS, str(partial)],  # noqa: S603
                   check=True, timeout=300)
    partial.replace(path)
    return path


def feed_argv(ffmpeg: str, clip: Path, rtp_port: int, rtcp_port: int, sdp_file: Path) -> list[str]:
    return [ffmpeg, "-hide_banner", "-loglevel", "error", "-nostdin", "-re", "-stream_loop", "-1", "-i", str(clip),
            "-map", "0:v:0", "-c", "copy", "-bsf:v", "h264_mp4toannexb", "-f", "rtp", "-payload_type", "96",
            "-sdp_file", str(sdp_file), f"rtp://127.0.0.1:{rtp_port}?rtcpport={rtcp_port}"]


class _Sink(asyncio.DatagramProtocol):
    def __init__(self, on_datagram: Callable[[bytes], None] | None):
        self.on_datagram = on_datagram

    def datagram_received(self, data: bytes, addr) -> None:  # noqa: ANN001
        if self.on_datagram is not None:
            self.on_datagram(data)


class VideoFeed:
    """One FFmpeg and its two receiving sockets; `subscribers` get every RTP datagram."""

    def __init__(self, workdir: Path, ffmpeg: str | None = None):
        self.workdir = workdir
        self.ffmpeg = ffmpeg or binary("ffmpeg")
        self.line: VideoLine | None = None
        self.subscribers: set[Callable[[bytes], None]] = set()
        self.packets = 0
        self._child: Child | None = None
        self._transports: list[asyncio.DatagramTransport] = []
        self._starting: asyncio.Lock | None = None

    def _on_rtp(self, data: bytes) -> None:
        self.packets += 1
        for send in list(self.subscribers):
            send(data)

    async def start(self) -> VideoLine:
        """Start FFmpeg (once) and wait for its SDP."""
        if self._starting is None:
            self._starting = asyncio.Lock()
        async with self._starting:
            if self.line is not None:
                return self.line
            if self.ffmpeg is None:
                raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG)")
            loop = asyncio.get_running_loop()
            clip = await asyncio.to_thread(ensure_clip, self.ffmpeg)
            rtp_t, _ = await loop.create_datagram_endpoint(lambda: _Sink(self._on_rtp), local_addr=("127.0.0.1", 0))
            rtcp_t, _ = await loop.create_datagram_endpoint(lambda: _Sink(None), local_addr=("127.0.0.1", 0))
            self._transports += [rtp_t, rtcp_t]
            rtp_port = rtp_t.get_extra_info("sockname")[1]
            rtcp_port = rtcp_t.get_extra_info("sockname")[1]
            self.workdir.mkdir(parents=True, exist_ok=True)
            sdp_file = self.workdir / "video.sdp"
            sdp_file.unlink(missing_ok=True)
            self._child = Child("speaker-video", feed_argv(self.ffmpeg, clip, rtp_port, rtcp_port, sdp_file),
                                self.workdir / "video-ffmpeg.log").start()
            for _ in range(150):
                if sdp_file.is_file():
                    line = parse_ffmpeg_sdp(sdp_file.read_text(encoding="utf-8", errors="replace"))
                    if line is not None:
                        self.line = line
                        return line
                if not self._child.alive():
                    raise RuntimeError(f"the video feed's FFmpeg ended:\n{self._child.tail()}")
                await asyncio.sleep(0.1)
            raise RuntimeError(f"the video feed's FFmpeg wrote no SDP:\n{self._child.tail()}")

    def stop(self) -> None:
        for transport in self._transports:
            transport.close()
        self._transports.clear()
        if self._child is not None:
            self._child.stop()
            self._child = None
        self.line = None


def pair_free(port: int) -> bool:
    """True when UDP `port` and `port + 1` can be bound on 127.0.0.1."""
    socks = []
    try:
        for p in (port, port + 1):
            s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            socks.append(s)
            s.bind(("127.0.0.1", p))
        return True
    except OSError:
        return False
    finally:
        for s in socks:
            s.close()
