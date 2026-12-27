"""The WEB1 clips: VP8, VP9 and AV1 with the bench's 12-bit frame code, 10 s each, made by FFmpeg.

    python bench/web_video/clips.py [--only NAME ...] [--list]

Every clip is `testsrc2` with the frame code of bench/framecode.py burnt in the top-left corner (squares of 36
pixels, whatever the picture size: a reader passes the picture's own width as the reference width), a keyframe
every 2 s (GOP 50 at 25 pictures a second) and nothing else - no sound, WEB5 and WEB8 add it. Encoded once into
bench/media/web_video/ (git-ignored). The encoder arguments are the real-time ones a camera or a live encoder uses:
no look-ahead, no alternate reference frames (a frame is shown when it is coded).

The matrix is the one of PLAN-F30-CODECS.md step WEB1:
- VP8: `-deadline realtime`, with and without `-error-resilient`, at 640x360 and 1280x720;
- VP9: profile 0, profile 2 (10-bit), a clip that changes its size mid-stream (two encodes joined at the
  bitstream level), and two temporal layers (FFmpeg's libvpx wrapper has no option for spatial layers: that clip
  cannot be made with this FFmpeg and the notes say so);
- AV1: libaom, `-cpu-used 8`, 2 s GOP (libaom repeats the sequence header in every keyframe: measured, 5
  keyframes and 6 sequence headers in a 10 s clip, the sixth being the extradata's);
- the three codecs again with one keyframe in 10 s (the clips of the unanswered PLI).
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import framecode  # noqa: E402
from common import BENCH, binary  # noqa: E402

CLIPS = BENCH / "media" / "web_video"
FPS = 25
GOP = 50
SECONDS = 10
FRAMES = FPS * SECONDS
#: Bumped when a clip's arguments change: a cached clip is named after it.
CLIPS_FORMAT = 1

_VP8 = ["-c:v", "libvpx", "-deadline", "realtime", "-cpu-used", "8", "-lag-in-frames", "0",
        "-auto-alt-ref", "0", "-g", str(GOP), "-keyint_min", str(GOP)]
_VP9 = ["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-lag-in-frames", "0",
        "-row-mt", "1", "-g", str(GOP), "-keyint_min", str(GOP)]
_AV1 = ["-c:v", "libaom-av1", "-usage", "realtime", "-cpu-used", "8", "-lag-in-frames", "0",
        "-row-mt", "1", "-g", str(GOP), "-keyint_min", str(GOP)]


@dataclass(frozen=True)
class Clip:
    name: str
    codec: str  # vp8 | vp9 | av1
    sizes: tuple[tuple[int, int], ...]  # more than one size: the pieces are joined after the encode
    args: tuple[str, ...]
    pix_fmt: str = "yuv420p"
    bitrate: str = "300k"
    note: str = ""
    extra: dict = field(default_factory=dict, compare=False, hash=False)

    @property
    def width(self) -> int:
        return self.sizes[0][0]

    @property
    def height(self) -> int:
        return self.sizes[0][1]

    def path(self) -> Path:
        return CLIPS / f"{self.name}.f{CLIPS_FORMAT}.mkv"


def _with_gop(args: list[str], gop: int) -> list[str]:
    out = list(args)
    out[out.index("-g") + 1] = str(gop)
    out[out.index("-keyint_min") + 1] = str(gop)
    return out


def _matrix() -> list[Clip]:
    clips: list[Clip] = []
    for w, h, rate in ((640, 360, "300k"), (1280, 720, "700k")):
        tag = f"{w}x{h}"
        clips += [
            Clip(f"vp8_rt_{tag}", "vp8", ((w, h),), tuple(_VP8), bitrate=rate),
            Clip(f"vp8_rt_er_{tag}", "vp8", ((w, h),), tuple(_VP8 + ["-error-resilient", "1"]), bitrate=rate,
                 note="error resilient: no reference to a previous frame's probabilities"),
            Clip(f"vp9_p0_{tag}", "vp9", ((w, h),), tuple(_VP9), bitrate=rate, note="profile 0, 8-bit 4:2:0"),
            Clip(f"av1_{tag}", "av1", ((w, h),), tuple(_AV1), bitrate=rate, note="libaom, GOP 2 s"),
        ]
    clips += [
        Clip("vp9_p2_640x360", "vp9", ((640, 360),), tuple(_VP9 + ["-profile:v", "2"]), pix_fmt="yuv420p10le",
             note="profile 2, 10-bit 4:2:0"),
        Clip("vp9_ressw_640x360_1280x720", "vp9", ((640, 360), (1280, 720)), tuple(_VP9),
             note="640x360 for 5 s then 1280x720 for 5 s, two encodes joined at the bitstream level"),
        Clip("vp9_tl2_640x360", "vp9", ((640, 360),),
             tuple(_VP9 + ["-ts-parameters",
                           "ts_number_layers=2:ts_target_bitrate=150,300:ts_rate_decimator=2,1:"
                           "ts_periodicity=2:ts_layer_id=0,1"]),
             note="two temporal layers (libvpx's ts-parameters); no spatial layers in FFmpeg's wrapper"),
        # One keyframe in 10 s: nothing repeats the sequence header or the picture's reference, so a viewer that
        # joins late has to ask (PLI) or wait; this is the clip of "what happens when a PLI is not answered".
        Clip("vp8_gop250_640x360", "vp8", ((640, 360),), tuple(_with_gop(_VP8, 250)),
             note="one keyframe in 10 s (the first picture)"),
        Clip("vp9_gop250_640x360", "vp9", ((640, 360),), tuple(_with_gop(_VP9, 250)),
             note="one keyframe in 10 s (the first picture)"),
        Clip("av1_gop250_640x360", "av1", ((640, 360),), tuple(_with_gop(_AV1, 250)),
             note="one keyframe in 10 s: libaom writes the sequence header only in it"),
    ]
    return clips


MATRIX = _matrix()


def argv_for(clip: Clip, ffmpeg: str, size: tuple[int, int], seconds: int, out: Path) -> list[str]:
    """One FFmpeg encode of `seconds` seconds at `size` into `out`."""
    w, h = size
    frames = FPS * seconds
    graph = f"trim=end_frame={frames},format={clip.pix_fmt},{framecode.ffmpeg_filter()}"
    return [
        ffmpeg, "-hide_banner", "-loglevel", "error", "-nostats", "-y",
        "-f", "lavfi", "-i", f"testsrc2=size={w}x{h}:rate={FPS}",
        "-vf", graph, "-pix_fmt", clip.pix_fmt, *clip.args, "-b:v", clip.bitrate, "-an", str(out),
    ]


def build(clip: Clip, force: bool = False) -> Path:
    """The clip's file, encoded now unless cached."""
    out = clip.path()
    if out.is_file() and not force:
        return out
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG)")
    CLIPS.mkdir(parents=True, exist_ok=True)
    pieces: list[Path] = []
    seconds = SECONDS // len(clip.sizes)
    for index, size in enumerate(clip.sizes):
        piece = out.with_suffix(f".piece{index}.mkv") if len(clip.sizes) > 1 else out.with_suffix(".partial.mkv")
        subprocess.run(argv_for(clip, ffmpeg, size, seconds, piece), check=True, timeout=900)  # noqa: S603
        pieces.append(piece)
    if len(pieces) == 1:
        pieces[0].replace(out)
        return out
    listing = out.with_suffix(".concat.txt")
    listing.write_text("".join(f"file '{p.name}'\n" for p in pieces), encoding="utf-8")
    subprocess.run(  # noqa: S603
        [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i", str(listing),
         "-c", "copy", str(out)],
        check=True, timeout=300,
    )
    for p in (*pieces, listing):
        p.unlink(missing_ok=True)
    return out


def by_name(name: str) -> Clip:
    for clip in MATRIX:
        if clip.name == name:
            return clip
    raise KeyError(name)


def main() -> None:
    parser = argparse.ArgumentParser(description="Make the WEB1 clips.")
    parser.add_argument("--only", nargs="*", default=[], help="clip names")
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--force", action="store_true")
    ns = parser.parse_args()
    chosen = [by_name(n) for n in ns.only] if ns.only else MATRIX
    for clip in chosen:
        if ns.list:
            print(clip.name, clip.codec, clip.sizes, clip.pix_fmt, clip.bitrate)
        else:
            print(build(clip, force=ns.force))


if __name__ == "__main__":
    main()
