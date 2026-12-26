"""The frame-code audit of a recording: how many of the pictures the camera emitted are in the files (F19B2).

The camera burns a 12-bit frame number into every picture (framecode.py). Decoding the recorded files of one
stream, in order, and reading the number of each picture says how many pictures the recording holds and how
many the camera emitted between the first and the last of them: the codes are consecutive where nothing was
lost, and a step of 3 is two pictures missing. What lies before the first recorded picture and after the last
is not a loss of the recorder (it had not started, or the run ended); a hole between two files or inside one is.

    codes = decoded_codes(path, reference_width)         # [-1 where unreadable]
    audit = audit_codes(codes)                           # pure: {"frames", "missing", "emitted", "ratio", ...}
    tree = audit_tree(record_dir, reference_width)       # every stream under the directory, merged

The ratio of a stream is `frames / (frames + missing)`; 1.0 says no picture was lost between the first and the
last. `repeats` counts a picture seen twice in a row (counted once); `breaks` the jumps no loss explains (a camera that
was restarted, a file that begins again); `unreadable` counts the pictures whose code could not be read (a picture decoded before its first
keyframe, blurred by the encoder): they are not counted as lost, and a recording where they are many says so.
"""

from __future__ import annotations

import subprocess
from collections.abc import Sequence
from pathlib import Path

import framecode
from common import binary

#: A step larger than this between two readable codes is not "pictures lost" but a reader that lost its place
#: (a file that restarts the picture count, a camera that was restarted): it is counted as a break, not as loss.
MAX_STEP = framecode.MODULO // 2
#: The cell the frame-code reader asks FFmpeg for (framecode.thumbnail_filter): one CELL x CELL block per square.
_CELL_W, _CELL_H = framecode.BITS * framecode.CELL, framecode.CELL


def decoded_codes(path: Path, reference_width: int, *, timeout: float = 600.0) -> list[int]:
    """The frame code of every picture FFmpeg decodes from `path`, in order (-1 where unreadable); an empty
    list when the file cannot be opened at all (a torn file is a finding of the run, not a crash of it)."""
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        raise FileNotFoundError("ffmpeg not found (OXRTC_FFMPEG)")
    argv = [str(ffmpeg), "-hide_banner", "-loglevel", "error", "-i", str(path), "-an",
            "-vf", framecode.thumbnail_filter(reference_width), "-f", "rawvideo", "-pix_fmt", "gray", "-"]
    try:
        raw = subprocess.run(argv, capture_output=True, timeout=timeout, check=False).stdout
    except (OSError, subprocess.TimeoutExpired):
        return []
    size = _CELL_W * _CELL_H
    return [framecode.decode_gray(raw[i:i + size], _CELL_W, _CELL_H) for i in range(0, len(raw) - size + 1, size)]


def audit_codes(codes: Sequence[int]) -> dict:
    """The audit of one stream's codes, in recording order (files concatenated)."""
    ok = framecode.consistent(codes)
    readable = [c for c, good in zip(codes, ok, strict=True) if good]
    missing = breaks = repeats = 0
    for a, b in zip(readable, readable[1:]):
        gap = framecode.step(a, b)
        if gap == 0:
            repeats += 1  # the same picture twice (a muxer's duplicated first frame): one picture, not two
        elif gap > MAX_STEP:
            breaks += 1  # a jump no loss explains
        else:
            missing += gap - 1
    frames = len(readable) - repeats
    emitted = frames + missing
    return {"frames": frames, "missing": missing, "emitted": emitted, "breaks": breaks, "repeats": repeats,
            "unreadable": len(codes) - len(readable), "ratio": (frames / emitted) if emitted else None}


def stream_files(stream_dir: Path) -> list[Path]:
    """The recorded files of one stream, oldest first (the file's own mtime, then its name: both servers and the
    FFmpeg contender name a file by the wall time it started)."""
    files = [p for p in stream_dir.iterdir() if p.is_file() and not p.name.endswith((".tmp", ".keep", ".lock"))]
    return sorted(files, key=lambda p: (p.stat().st_mtime, p.name))


def audit_tree(root: Path, reference_width: int) -> dict:
    """Every stream directory under `root`, audited, and the totals: `{"streams": {name: audit}, "frames",
    "missing", "emitted", "ratio"}` (None without any stream)."""
    streams: dict[str, dict] = {}
    if root.is_dir():
        for stream_dir in sorted(p for p in root.iterdir() if p.is_dir()):
            codes: list[int] = []
            for path in stream_files(stream_dir):
                codes += decoded_codes(path, reference_width)
            streams[stream_dir.name] = audit_codes(codes)
    frames = sum(a["frames"] for a in streams.values())
    emitted = sum(a["emitted"] for a in streams.values())
    return {"streams": streams, "frames": frames, "missing": sum(a["missing"] for a in streams.values()),
            "emitted": emitted, "ratio": (frames / emitted) if emitted else None}
