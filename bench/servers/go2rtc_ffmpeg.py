"""go2rtc reading an HLS origin through `ffmpeg:`, its README's own advice for HLS ("supported quite poorly"
natively, internal/http/README.md): the reference at its best, the second go2rtc row of an HLS-origin scenario
(hls_keys.py). Everything else is the go2rtc adapter's."""

from __future__ import annotations

from servers.go2rtc import Go2rtc


def through_ffmpeg(url: str) -> str:
    """The source line that reads the playlist with the server's own FFmpeg, the picture copied."""
    return f"ffmpeg:{url}#video=copy"


class Go2rtcFfmpeg(Go2rtc):
    name = "go2rtc_ffmpeg"
    binary_name = "go2rtc"
    provenance = "go2rtc 1.9.15's README (internal/http): `ffmpeg:<url>#video=copy` for HLS"
    hls_only = True
    layouts = frozenset({"plain"})

    @staticmethod
    def source_line(url: str) -> str:
        return through_ffmpeg(url)

    @classmethod
    def hls_unsupported(cls, spec: dict) -> str | None:
        return None  # FFmpeg's demuxer reads MPEG-TS, fMP4, AES-128 and a Low-Latency playlist (its parts ignored)


ADAPTER = Go2rtcFfmpeg
