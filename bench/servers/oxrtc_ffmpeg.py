"""oxrtc reading an HLS origin through `ffmpeg:` (its `hls` input template, DECISIONS D223): the path for what
the native reader refuses, and the row that compares it with go2rtc's own `ffmpeg:` path (hls_keys.py)."""

from __future__ import annotations

from servers.go2rtc_ffmpeg import through_ffmpeg
from servers.oxrtc import Oxrtc


class OxrtcFfmpeg(Oxrtc):
    name = "oxrtc_ffmpeg"
    binary_name = "oxrtc"
    provenance = "docs/SOURCES.md 'HLS through FFmpeg' (HSPR2, D223)"
    hls_only = True
    layouts = frozenset({"plain"})

    @staticmethod
    def source_line(url: str) -> str:
        return through_ffmpeg(url)

    @classmethod
    def hls_unsupported(cls, spec: dict) -> str | None:
        return None


ADAPTER = OxrtcFfmpeg
