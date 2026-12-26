"""The WEB2 fixtures: short VP8, VP9 and AV1 elementary streams (IVF) and what FFmpeg's own tools say about each.

    python bench/web_video/fixtures.py [--only NAME ...] [--list]

`crates/codec/tests/web_video_oracle.rs` reads what this writes under `crates/depacketize/tests/data/web_video/`:

- `es/<name>.ivf`: 12 pictures (two groups of six) of `testsrc2`, encoded by FFmpeg with the real-time arguments of
  `clips.py`; the clips that change the picture size are two encodes joined frame by frame at the IVF level;
- `oracle/<name>.oracle.json`: `ffprobe -show_streams -show_frames` (`stream`, `frames`) and, for VP9 and AV1,
  the fields `-bsf:v trace_headers` reads out of every packet (`packets`: its size, the key flag FFmpeg gives it and
  the header fields that matter). The Rust parsers are held to these, field by field: the oracle is FFmpeg's, not ours.

The clips cover what a parser branches on: profiles 0 to 3 of VP9 and 0 to 2 of AV1, 8, 10 and 12 bits, 4:2:0, 4:2:2,
4:4:0, 4:4:4 and monochrome, odd picture sizes, a colour description, error resilience, hidden pictures
(alternate references), temporal layers and a change of picture size in mid-stream.
"""

from __future__ import annotations

import argparse
import json
import re
import struct
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from common import REPO, binary  # noqa: E402

DATA = REPO / "crates" / "depacketize" / "tests" / "data" / "web_video"
FPS = 25
GROUP = 6
PICTURES = 12

_VP8 = ["-c:v", "libvpx", "-deadline", "realtime", "-cpu-used", "8", "-lag-in-frames", "0", "-auto-alt-ref", "0"]
_VP9 = ["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-lag-in-frames", "0", "-row-mt", "1"]
_AV1 = ["-c:v", "libaom-av1", "-usage", "realtime", "-cpu-used", "8", "-lag-in-frames", "0", "-row-mt", "1"]
_COLOUR = ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "pc"]


@dataclass(frozen=True)
class Clip:
    name: str
    codec: str
    sizes: tuple[tuple[int, int], ...]
    args: tuple[str, ...]
    pix_fmt: str = "yuv420p"
    bitrate: str = "300k"
    pictures: int = PICTURES  # one group of pictures when it differs from the default (alternate references need room)
    two_pass: bool = False  # libvpx writes hidden alternate references only in two passes


def _matrix() -> list[Clip]:
    s360, s720, s180, odd = (640, 360), (1280, 720), (320, 180), (322, 178)
    return [
        Clip("vp8_rt_640x360", "vp8", (s360,), tuple(_VP8)),
        Clip("vp8_rt_er_640x360", "vp8", (s360,), tuple(_VP8 + ["-error-resilient", "1"])),
        Clip("vp8_rt_1280x720", "vp8", (s720,), tuple(_VP8), bitrate="700k"),
        Clip("vp8_odd_322x178", "vp8", (odd,), tuple(_VP8), bitrate="200k"),
        Clip("vp8_arf_640x360", "vp8", (s360,), ("-c:v", "libvpx", "-deadline", "good", "-cpu-used", "1",
                                                "-lag-in-frames", "16", "-auto-alt-ref", "1"), pictures=30,
             two_pass=True),
        Clip("vp8_ressw_640x360_1280x720", "vp8", (s360, s720), tuple(_VP8)),
        Clip("vp9_p0_640x360", "vp9", (s360,), tuple(_VP9)),
        Clip("vp9_p0_1280x720", "vp9", (s720,), tuple(_VP9), bitrate="700k"),
        Clip("vp9_p0_colour_640x360", "vp9", (s360,), tuple(_VP9 + _COLOUR)),
        Clip("vp9_er_640x360", "vp9", (s360,), tuple(_VP9 + ["-error-resilient", "1"])),
        Clip("vp9_odd_322x178", "vp9", (odd,), tuple(_VP9), bitrate="200k"),
        Clip("vp9_p2_640x360", "vp9", (s360,), tuple(_VP9 + ["-profile:v", "2"]), pix_fmt="yuv420p10le"),
        Clip("vp9_p2_12bit_320x180", "vp9", (s180,), tuple(_VP9 + ["-profile:v", "2"]), pix_fmt="yuv420p12le",
             bitrate="200k"),
        Clip("vp9_p1_444_320x180", "vp9", (s180,), tuple(_VP9 + ["-profile:v", "1"]), pix_fmt="yuv444p",
             bitrate="200k"),
        Clip("vp9_p1_422_320x180", "vp9", (s180,), tuple(_VP9 + ["-profile:v", "1"]), pix_fmt="yuv422p",
             bitrate="200k"),
        Clip("vp9_p1_440_320x180", "vp9", (s180,), tuple(_VP9 + ["-profile:v", "1"]), pix_fmt="yuv440p",
             bitrate="200k"),
        Clip("vp9_p3_444_10bit_320x180", "vp9", (s180,), tuple(_VP9 + ["-profile:v", "3"]), pix_fmt="yuv444p10le",
             bitrate="200k"),
        Clip("vp9_tl2_640x360", "vp9", (s360,), tuple(_VP9 + [
            "-ts-parameters",
            "ts_number_layers=2:ts_target_bitrate=150,300:ts_rate_decimator=2,1:ts_periodicity=2:ts_layer_id=0,1"])),
        Clip("vp9_arf_640x360", "vp9", (s360,), ("-c:v", "libvpx-vp9", "-deadline", "good", "-cpu-used", "1",
                                                "-lag-in-frames", "16", "-auto-alt-ref", "1"), pictures=30,
             two_pass=True),
        Clip("vp9_ressw_640x360_1280x720", "vp9", (s360, s720), tuple(_VP9)),
        Clip("av1_640x360", "av1", (s360,), tuple(_AV1)),
        Clip("av1_1280x720", "av1", (s720,), tuple(_AV1), bitrate="700k"),
        Clip("av1_colour_640x360", "av1", (s360,), tuple(_AV1 + _COLOUR)),
        Clip("av1_odd_322x178", "av1", (odd,), tuple(_AV1), bitrate="200k"),
        Clip("av1_10bit_640x360", "av1", (s360,), tuple(_AV1), pix_fmt="yuv420p10le"),
        Clip("av1_12bit_320x180", "av1", (s180,), tuple(_AV1), pix_fmt="yuv420p12le", bitrate="200k"),
        Clip("av1_444_320x180", "av1", (s180,), tuple(_AV1), pix_fmt="yuv444p", bitrate="200k"),
        Clip("av1_422_320x180", "av1", (s180,), tuple(_AV1), pix_fmt="yuv422p", bitrate="200k"),
        Clip("av1_gray_320x180", "av1", (s180,), tuple(_AV1), pix_fmt="gray", bitrate="100k"),
        Clip("av1_lag_640x360", "av1", (s360,), ("-c:v", "libaom-av1", "-usage", "good", "-cpu-used", "8",
                                                "-lag-in-frames", "8")),
        Clip("av1_ressw_640x360_1280x720", "av1", (s360, s720), tuple(_AV1)),
    ]


MATRIX = _matrix()


def _encode(clip: Clip, ffmpeg: str, size: tuple[int, int], pictures: int, out: Path) -> None:
    group = pictures if clip.pictures != PICTURES else GROUP
    w, h = size
    graph = f"trim=end_frame={pictures},format={clip.pix_fmt}"
    argv = [ffmpeg, "-hide_banner", "-loglevel", "error", "-nostats", "-y",
            "-f", "lavfi", "-i", f"testsrc2=size={w}x{h}:rate={FPS}", "-vf", graph, "-pix_fmt", clip.pix_fmt,
            *clip.args, "-g", str(group), "-keyint_min", str(group), "-b:v", clip.bitrate, "-an"]
    if clip.two_pass:
        log = str(out.with_suffix(".passlog"))
        subprocess.run([*argv, "-pass", "1", "-passlogfile", log, "-f", "null", "-"], check=True, timeout=900)  # noqa: S603
        argv += ["-pass", "2", "-passlogfile", log]
    subprocess.run([*argv, "-f", "ivf", str(out)], check=True, timeout=900)  # noqa: S603
    for leftover in out.parent.glob(out.stem + ".passlog*"):
        leftover.unlink()


def _ivf_frames(blob: bytes) -> tuple[bytes, list[bytes]]:
    header, at, frames = blob[:32], 32, []
    while at + 12 <= len(blob):
        (size,) = struct.unpack_from("<I", blob, at)
        frames.append(blob[at + 12:at + 12 + size])
        at += 12 + size
    return header, frames


def build(clip: Clip, ffmpeg: str) -> Path:
    out = DATA / "es" / f"{clip.name}.ivf"
    out.parent.mkdir(parents=True, exist_ok=True)
    per_piece = clip.pictures // len(clip.sizes)
    pieces = []
    for index, size in enumerate(clip.sizes):
        piece = out.with_suffix(f".piece{index}.ivf")
        _encode(clip, ffmpeg, size, per_piece, piece)
        pieces.append(piece)
    if len(pieces) == 1:
        pieces[0].replace(out)
        return out
    header, frames = None, []
    for piece in pieces:
        head, got = _ivf_frames(piece.read_bytes())
        header = header or head
        frames += got
        piece.unlink()
    body = b"".join(struct.pack("<IQ", len(f), n) + f for n, f in enumerate(frames))
    out.write_bytes(header[:24] + struct.pack("<I", len(frames)) + header[28:] + body)
    return out


_VALUE = re.compile(r"^\[trace_headers @ [0-9a-f]+\]\s+(\d+)\s+(\S+)\s+[01]*\s*= (-?\d+)\s*$")
_PACKET = re.compile(r"Packet: (\d+) bytes(, key frame)?")
_KEEP = {
    "seq_profile", "still_picture", "reduced_still_picture_header", "timing_info_present_flag",
    "operating_points_cnt_minus_1", "seq_level_idx[0]", "seq_tier[0]", "frame_width_bits_minus_1",
    "frame_height_bits_minus_1", "max_frame_width_minus_1", "max_frame_height_minus_1", "high_bitdepth",
    "twelve_bit", "mono_chrome", "color_description_present_flag", "color_primaries",
    "transfer_characteristics", "matrix_coefficients", "color_range", "subsampling_x", "subsampling_y",
    "chroma_sample_position", "show_existing_frame", "frame_type", "show_frame", "showable_frame",
    "error_resilient_mode", "obu_type", "frame_marker", "profile_low_bit", "profile_high_bit",
    "reserved_zero", "intra_only", "refresh_frame_flags", "color_space", "frame_width_minus_1",
    "frame_height_minus_1", "ten_or_twelve_bit", "frame_to_show_map_idx",
}


def _trace(ffmpeg: str, path: Path) -> list[dict]:
    done = subprocess.run([ffmpeg, "-hide_banner", "-y", "-i", str(path), "-c", "copy", "-bsf:v", "trace_headers",
                           "-f", "null", "-"], capture_output=True, text=True, timeout=300)  # noqa: S603
    packets: list[dict] = [{"extradata": True, "fields": {}, "obu_types": []}]
    for line in done.stderr.splitlines():
        found = _PACKET.search(line)
        if found:
            packets.append({"bytes": int(found.group(1)), "key": bool(found.group(2)), "fields": {}, "obu_types": []})
            continue
        got = _VALUE.match(line)
        if not got:
            continue
        name, value = got.group(2), int(got.group(3))
        if name == "obu_type":
            packets[-1]["obu_types"].append(value)
        elif name in _KEEP:
            packets[-1]["fields"].setdefault(name, value)
    return [p for p in packets if p.get("bytes") or p["fields"]]


def oracle(clip: Clip, path: Path) -> dict:
    ffmpeg, ffprobe = binary("ffmpeg"), binary("ffprobe")
    out = subprocess.run([ffprobe, "-v", "error", "-show_streams", "-show_frames", "-of", "json", str(path)],
                         capture_output=True, text=True, check=True, timeout=300).stdout  # noqa: S603
    probe = json.loads(out)
    stream_keys = ("codec_name", "profile", "width", "height", "coded_width", "coded_height", "pix_fmt", "level",
                   "bits_per_raw_sample", "color_range", "color_space", "color_transfer", "color_primaries",
                   "chroma_location", "has_b_frames", "extradata_size")
    frame_keys = ("key_frame", "pict_type", "width", "height", "pix_fmt", "pts", "color_range", "color_space")
    result = {
        "clip": clip.name, "codec": clip.codec, "pix_fmt": clip.pix_fmt,
        "stream": {k: probe["streams"][0][k] for k in stream_keys if k in probe["streams"][0]},
        "frames": [{k: f[k] for k in frame_keys if k in f} for f in probe["frames"]],
    }
    if clip.codec != "vp8":
        result["packets"] = _trace(ffmpeg, path)
    return result


def seeds() -> None:
    """The seeds of the `codec_web_video` fuzz target: the first two packets of every clip (the start of a key frame is
    all a header parser reads), and every packet of a clip that is a VP9 superframe or an AV1 unit with a hidden
    frame, whole, so that the index and the OBU chain are real."""
    out = REPO / "fuzz" / "seeds" / "codec_web_video"
    out.mkdir(parents=True, exist_ok=True)
    for old in out.glob("*"):
        old.unlink()
    for clip in MATRIX:
        blob = (DATA / "es" / f"{clip.name}.ivf").read_bytes()
        _, frames = _ivf_frames(blob)
        (out / f"{clip.name}.first").write_bytes(frames[0][:512])
        (out / f"{clip.name}.second").write_bytes(frames[1][:192])
        if clip.name in ("vp9_arf_640x360", "av1_lag_640x360"):
            for n, frame in enumerate(frames):
                if len(frame) <= 9000 and (clip.codec == "av1" or frame[-1] & 0xE0 == 0xC0) and n:
                    (out / f"{clip.name}.packet{n}").write_bytes(frame)
    (out / "leb128").write_bytes(bytes([0xE5, 0x8E, 0x26]))
    (out / "vpcc").write_bytes(bytes([1, 0, 0, 0, 0, 21, 0x82, 2, 2, 2, 0, 0]))
    (out / "av1c").write_bytes(bytes([0x81, 0x01, 0x0C, 0x00, 0x0A, 0x0B, 0, 0, 0, 0x0C, 0xC4, 0xFF, 0x67, 0x36, 0xBE, 0x40, 0x10]))
    print(len(list(out.glob("*"))), "seeds")


def main() -> None:
    parser = argparse.ArgumentParser(description="Make the WEB2 fixtures.")
    parser.add_argument("--only", nargs="*", default=[])
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--seeds", action="store_true", help="write fuzz/seeds/codec_web_video from the clips")
    ns = parser.parse_args()
    if ns.seeds:
        seeds()
        return
    ffmpeg = binary("ffmpeg")
    chosen = [c for c in MATRIX if not ns.only or c.name in ns.only]
    for clip in chosen:
        if ns.list:
            print(clip.name, clip.codec, clip.sizes, clip.pix_fmt)
            continue
        path = build(clip, ffmpeg)
        (DATA / "oracle").mkdir(exist_ok=True)
        (DATA / "oracle" / f"{clip.name}.oracle.json").write_text(
            json.dumps(oracle(clip, path), indent=1) + "\n", encoding="utf-8")
        print(path.name, path.stat().st_size)


if __name__ == "__main__":
    main()
