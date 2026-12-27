"""MPG1's clips: MPEG-4 Visual, MPEG-1/2 video, MPEG audio, AC-3, E-AC-3 and AAC encoded by FFmpeg
with the bench's frame code, flash and beep, and the oracle FFmpeg's own ffprobe gives for each.

Every clip is built once, deterministically (`-fflags +bitexact`), under `bench/media/mpeg/` (git-ignored):

- `<name>.<es>`  the elementary stream (`.m4v .m1v .m2v .mp2 .mp3 .ac3 .eac3 .aac`), what MPG2's parsers read,
- `<name>.mkv`   the same packets remuxed, what the RTP muxer and the servers read,
- `<name>.oracle.json` ffprobe's `-show_streams` and every frame's picture type, key flag, size and
  timestamps (audio: samples, size, timestamps), the facts the parsers of MPG2 are held to.

    python bench/mpeg/clips.py [--only mpeg4_bf2,mp3_cbr_44k_st] [--check]

`--check` decodes each elementary stream and reads the frame code back (video) or the beep (audio):
a clip whose code does not survive its codec is reported, never silently kept.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

import framecode  # noqa: E402
from common import binary  # noqa: E402

OUT = BENCH / "media" / "mpeg"
#: Bumped when a clip's arguments change: the oracle files carry it.
CLIP_FORMAT = 1
FPS = 25
SECONDS = 3
FRAMES = FPS * SECONDS
#: The flash and beep of the bench's media (media.py): a white square beside the code and a 1 kHz tone for
#: the first 100 ms of every second.
BEEP = "aevalsrc='if(lt(mod(t\\,1)\\,0.1)\\,0.5*sin(2*PI*1000*t)\\,0)':s={rate}:c=mono"


@dataclass(frozen=True)
class Clip:
    name: str
    kind: str  # video | audio
    codec: str  # FFmpeg's decoder name: mpeg4, mpeg2video, mpeg1video, mp2, mp3, ac3, eac3, aac
    es: str  # the elementary stream's extension
    muxer: str  # FFmpeg's raw muxer for it
    args: list[str] = field(default_factory=list)  # encoder arguments
    width: int = 352
    height: int = 288
    rate: int = 48000  # audio sample rate of the SOURCE (the encoder may resample with -ar)
    note: str = ""

    @property
    def square(self) -> int:
        """The frame code's square, so that the 12 squares fit the picture (36 px at 1920 wide)."""
        return 36 if self.width >= 640 else 24

    @property
    def reference_width(self) -> int:
        """The `reference_width` the frame-code reader needs for this picture (`thumbnail_filter`)."""
        return self.width * framecode.SQUARE // self.square


def _v(name: str, codec: str, es: str, muxer: str, *args: str, width: int = 352, height: int = 288, note: str = "") -> Clip:
    return Clip(name, "video", codec, es, muxer, ["-g", str(FPS), *args], width, height, note=note)


def _a(name: str, codec: str, es: str, muxer: str, *args: str, note: str = "") -> Clip:
    return Clip(name, "audio", codec, es, muxer, list(args), note=note)


#: The matrix of the plan's MPG1 line. MPEG-1 refuses 10 fps: all clips are 25 fps. MPEG-2 interlaced and
#: 4:2:2 are PAL sized (720x576). The audio clips are 3 s of the beep.
CLIPS: list[Clip] = [
    _v("mpeg4_bf0", "mpeg4", "m4v", "m4v", "-c:v", "mpeg4", "-b:v", "300k", "-bf", "0", note="MPEG-4 Part 2 ASP, no B-VOPs"),
    _v("mpeg4_bf2", "mpeg4", "m4v", "m4v", "-c:v", "mpeg4", "-b:v", "300k", "-bf", "2", note="B-VOPs: decode order differs from display"),
    _v("mpeg2_prog_bf2", "mpeg2video", "m2v", "mpeg2video", "-c:v", "mpeg2video", "-b:v", "500k", "-bf", "2",
       note="MPEG-2 Main, progressive, 4:2:0, B pictures"),
    _v("mpeg2_interlaced_bf2", "mpeg2video", "m2v", "mpeg2video", "-c:v", "mpeg2video", "-b:v", "1M", "-bf", "2",
       "-flags", "+ildct+ilme", "-top", "1", width=720, height=576, note="MPEG-2 Main, interlaced (top field first), 4:2:0"),
    _v("mpeg2_422_bf2", "mpeg2video", "m2v", "mpeg2video", "-c:v", "mpeg2video", "-b:v", "1500k", "-bf", "2",
       "-pix_fmt", "yuv422p", "-profile:v", "0", width=720, height=576, note="MPEG-2 4:2:2 Profile"),
    _v("mpeg1_bf2", "mpeg1video", "m1v", "mpeg1video", "-c:v", "mpeg1video", "-b:v", "400k", "-bf", "2",
       note="MPEG-1 video, 25 fps (MPEG-1 refuses 10 fps), 352x288"),
    _a("mp2_44k_st", "mp2", "mp2", "mp2", "-c:a", "mp2", "-ar", "44100", "-ac", "2", "-b:a", "128k", note="MPEG-1 Layer II"),
    _a("mp2_24k_mono", "mp2", "mp2", "mp2", "-c:a", "mp2", "-ar", "24000", "-ac", "1", "-b:a", "48k", note="MPEG-2 LSF Layer II"),
    _a("mp3_cbr_44k_st", "mp3", "mp3", "mp3", "-c:a", "libmp3lame", "-ar", "44100", "-ac", "2", "-b:a", "128k",
       "-write_xing", "0", note="MPEG-1 Layer III CBR"),
    _a("mp3_cbr_48k_st", "mp3", "mp3", "mp3", "-c:a", "libmp3lame", "-ar", "48000", "-ac", "2", "-b:a", "128k",
       "-write_xing", "0", note="MPEG-1 Layer III CBR 48 kHz"),
    _a("mp3_cbr_22k_mono", "mp3", "mp3", "mp3", "-c:a", "libmp3lame", "-ar", "22050", "-ac", "1", "-b:a", "48k",
       "-write_xing", "0", note="MPEG-2 LSF Layer III (576 samples a frame)"),
    _a("mp3_vbr_44k_st", "mp3", "mp3", "mp3", "-c:a", "libmp3lame", "-ar", "44100", "-ac", "2", "-q:a", "4",
       note="Layer III VBR with a Xing/Info frame first"),
    _a("ac3_st", "ac3", "ac3", "ac3", "-c:a", "ac3", "-ar", "48000", "-ac", "2", "-b:a", "192k", note="AC-3 stereo"),
    _a("ac3_51", "ac3", "ac3", "ac3", "-c:a", "ac3", "-ar", "48000", "-ac", "6", "-b:a", "384k", note="AC-3 5.1 (lfeon)"),
    _a("eac3_st", "eac3", "eac3", "eac3", "-c:a", "eac3", "-ar", "48000", "-ac", "2", "-b:a", "192k", note="E-AC-3 stereo"),
    _a("eac3_51", "eac3", "eac3", "eac3", "-c:a", "eac3", "-ar", "48000", "-ac", "6", "-b:a", "448k", note="E-AC-3 5.1"),
    _a("aac_48k_st", "aac", "aac", "adts", "-c:a", "aac", "-ar", "48000", "-ac", "2", "-b:a", "96k",
       note="AAC-LC; sent by the RTP muxer as MP4A-LATM with -rtpflags latm"),
]
BY_NAME = {c.name: c for c in CLIPS}

_BITEXACT = ["-fflags", "+bitexact", "-flags:v", "+bitexact", "-flags:a", "+bitexact"]


def _run(argv: list[str], timeout: int = 600) -> subprocess.CompletedProcess[bytes]:
    done = subprocess.run(argv, capture_output=True, timeout=timeout)  # noqa: S603
    if done.returncode:
        raise RuntimeError(f"{Path(argv[0]).stem} failed ({done.returncode}): {done.stderr.decode(errors='replace')[-600:]}")
    return done


def build_argv(clip: Clip, ffmpeg: str, out: Path) -> list[str]:
    """The FFmpeg invocation that encodes `clip` straight into its elementary stream `out`: a raw muxer sets
    no global header, so MPEG-4 Visual keeps its VOS and VOL in band (a Matroska encode would move them to
    the extradata and leave the raw stream undecodable)."""
    if clip.kind == "video":
        graph = (
            f"[0:v]trim=end_frame={FRAMES},format=yuv420p,{framecode.ffmpeg_filter(square=clip.square)},"
            f"drawbox=x={(framecode.BITS + 1) * clip.square}:y=0:w={2 * clip.square}:h={2 * clip.square}"
            f":color=white:t=fill:enable='lt(mod(t\\,1)\\,0.1)'[v]"
        )
        src = ["-f", "lavfi", "-i", f"testsrc2=size={clip.width}x{clip.height}:rate={FPS}", "-filter_complex", graph, "-map", "[v]"]
    else:
        src = ["-f", "lavfi", "-i", BEEP.format(rate=clip.rate), "-t", str(SECONDS)]
    return [ffmpeg, "-hide_banner", "-loglevel", "error", "-nostats", "-y", *_BITEXACT, *src, *clip.args, "-f", clip.muxer, str(out)]


def build_klv(force: bool = False) -> list[Path]:
    """KLV in MPEG-TS next to a small H.264 picture: `klv_async.ts` (stream type 0x06, `KLVA` registration:
    what FFmpeg's own muxer writes) and `klv_sync.ts` (stream type 0x15 with a metadata descriptor, ST 1402; KLV alone, FFmpeg 8.0.1
    reads that stream type as no codec), ten units a second for 3 s, built by cams/klv_ts.py (FFmpeg cannot make a data stream from a file)."""
    from cams import klv_ts as klv

    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        raise FileNotFoundError("ffmpeg not found (OXRTC_FFMPEG)")
    OUT.mkdir(parents=True, exist_ok=True)
    made = []
    for name, synchronous in (("klv_async", False), ("klv_sync", True)):
        data, out = OUT / f"{name}_only.ts", OUT / f"{name}.ts"
        if force or not out.is_file():
            data.write_bytes(klv.build_ts(klv.make_units(SECONDS, 10), synchronous))
            if synchronous:  # FFmpeg 8.0.1 maps a stream type 0x15 data stream to no codec: the clip is KLV alone
                out.write_bytes(data.read_bytes())
                made.append(out)
                continue
            graph = f"[0:v]trim=end_frame={FRAMES},format=yuv420p,{framecode.ffmpeg_filter(square=24)}[v]"
            _run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *_BITEXACT, "-f", "lavfi", "-i",
                  f"testsrc2=size=352x288:rate={FPS}", "-i", str(data), "-filter_complex", graph, "-map", "[v]",
                  "-map", "1", "-c:v", "libx264", "-preset", "veryfast", "-b:v", "300k", "-g", str(FPS), "-bf", "0",
                  "-c:d", "copy", "-f", "mpegts", str(out)])
        made.append(out)
    return made


def probe(clip: Clip, ffprobe: str, path: Path) -> dict:
    """ffprobe's streams and frames of `path`, trimmed to the facts the parsers are compared with."""
    streams = json.loads(_run([ffprobe, "-v", "error", "-show_streams", "-of", "json", str(path)]).stdout)["streams"][0]
    frames = json.loads(_run([ffprobe, "-v", "error", "-show_frames", "-of", "json", str(path)]).stdout)["frames"]
    keep = ("pict_type", "key_frame", "pkt_size", "pts", "pkt_dts", "interlaced_frame", "top_field_first",
            "repeat_pict", "coded_picture_number", "nb_samples", "sample_rate", "channels", "pts_time", "pkt_pts")
    return {
        "format": CLIP_FORMAT,
        "clip": clip.name,
        "note": clip.note,
        "ffmpeg_codec": clip.codec,
        "stream": {k: v for k, v in streams.items() if k not in ("disposition", "tags")},
        "frames": [{k: f[k] for k in keep if k in f} for f in frames],
    }


def build(clip: Clip, force: bool = False) -> Path:
    ffmpeg, ffprobe = binary("ffmpeg"), binary("ffprobe")
    if ffmpeg is None or ffprobe is None:
        raise FileNotFoundError("ffmpeg/ffprobe not found (OXRTC_FFMPEG, OXRTC_FFPROBE)")
    OUT.mkdir(parents=True, exist_ok=True)
    mkv, es = OUT / f"{clip.name}.mkv", OUT / f"{clip.name}.{clip.es}"
    if force or not es.is_file():
        _run(build_argv(clip, ffmpeg, es))
    if force or not mkv.is_file():
        _run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *_BITEXACT, "-fflags", "+genpts", "-i", str(es), "-c", "copy", str(mkv)])
    oracle = OUT / f"{clip.name}.oracle.json"
    if force or not oracle.is_file():
        oracle.write_text(json.dumps(probe(clip, ffprobe, es), indent=1) + "\n", encoding="utf-8")
    return es


def decoded_codes(clip: Clip, path: Path) -> list[int]:
    """The frame code of every decoded picture of a video clip (-1 where unreadable)."""
    ffmpeg = binary("ffmpeg")
    assert ffmpeg is not None
    vf = framecode.thumbnail_filter(clip.reference_width)
    cell_w, cell_h = framecode.BITS * framecode.CELL, framecode.CELL
    raw = _run([ffmpeg, "-hide_banner", "-loglevel", "error", "-i", str(path), "-vf", vf, "-f", "rawvideo", "-pix_fmt", "gray", "-"]).stdout
    size = cell_w * cell_h
    return [framecode.decode_gray(raw[i:i + size], cell_w, cell_h) for i in range(0, len(raw) - size + 1, size)]


def beep_seconds(path: Path) -> list[float]:
    """Seconds at which the 1 kHz beep starts in an audio clip (mono 16 kHz decode, 20 ms energy windows)."""
    ffmpeg = binary("ffmpeg")
    assert ffmpeg is not None
    raw = _run([ffmpeg, "-hide_banner", "-loglevel", "error", "-i", str(path), "-ac", "1", "-ar", "16000", "-f", "s16le", "-"]).stdout
    samples = memoryview(raw).cast("h")
    win = 320
    loud = [max(abs(s) for s in samples[i:i + win]) > 3000 for i in range(0, len(samples) - win, win)]
    return [i * win / 16000 for i, on in enumerate(loud) if on and (i == 0 or not loud[i - 1])]


def check(clip: Clip) -> str:
    """'' when the clip's code (video) or beeps (audio) survive its codec, else why not."""
    es = OUT / f"{clip.name}.{clip.es}"
    if clip.kind == "video":
        codes = decoded_codes(clip, es)
        want = list(range(FRAMES))
        if len(codes) != FRAMES:
            return f"{len(codes)} pictures decoded, {FRAMES} expected"
        bad = [i for i, c in enumerate(codes) if c != want[i]]
        return f"frame code wrong in {len(bad)} of {FRAMES} pictures (first: {bad[0]} read {codes[bad[0]]})" if bad else ""
    starts = beep_seconds(es)
    ok = [round(s) for s in starts]
    return "" if ok[:SECONDS] == list(range(SECONDS)) and all(abs(s - round(s)) < 0.12 for s in starts) else f"beeps at {starts}"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--only", default="")
    parser.add_argument("--force", action="store_true")
    parser.add_argument("--check", action="store_true")
    ns = parser.parse_args()
    names = [n for n in ns.only.split(",") if n] or [c.name for c in CLIPS]
    failed = 0
    if not ns.only:
        for path in build_klv(ns.force):
            print(f"{path.stem:24} {path.stat().st_size:>8} bytes")
    for name in names:
        clip = BY_NAME[name]
        es = build(clip, ns.force)
        why = check(clip) if ns.check else ""
        failed += bool(why)
        print(f"{name:24} {es.stat().st_size:>8} bytes  {'ok' if not why else 'FAIL ' + why}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
