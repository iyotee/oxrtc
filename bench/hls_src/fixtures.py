"""The HLS fixtures of the reference matrix: FFmpeg 8.0.1 builds every one, once, into `hspr1-work/media/<name>/`.

    python bench/hls_src/fixtures.py [--only ts2_aac,fmp4_2_aac] [--list]

A mezzanine (a Matroska file of 100 s at 320x240, a keyframe every second, 25 pictures a second) is encoded
once per codec combination; each fixture is that file cut into HLS by FFmpeg's own muxer (`-c copy`), so what
a server reads is what a real packager writes, and the playlist the origin serves is a VOD playlist that
`replay.py` shows as a live one. A fixture is a folder with `index.m3u8` (a master when the name starts with
`master`) and whatever it names. Dolby Vision and HE-AAC have no encoder in this FFmpeg build: they have no
fixture, and the matrix says so instead of leaving the cell blank.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from common import binary  # noqa: E402

#: Fixtures, mezzanines and results (some hundred MB): `OXRTC_HLS_WORK`, else `hspr1-work/` beside the repository
WORK = Path(os.environ["OXRTC_HLS_WORK"]) if os.environ.get("OXRTC_HLS_WORK") else BENCH.parent.parent / "hspr1-work"
MEDIA = WORK / "media"
MEZZ = WORK / "mezz"
KEY = bytes(range(16))
IV = "000102030405060708090a0b0c0d0e0f"

VIDEO = {
    "h264": ["-c:v", "libx264", "-preset", "veryfast", "-profile:v", "high", "-pix_fmt", "yuv420p", "-g", "25", "-keyint_min", "25",
             "-sc_threshold", "0", "-b:v", "200k", "-maxrate", "300k", "-bufsize", "600k"],
    "h264_422": ["-c:v", "libx264", "-preset", "veryfast", "-profile:v", "high422", "-pix_fmt", "yuv422p", "-g", "25", "-keyint_min", "25",
                 "-sc_threshold", "0", "-b:v", "300k"],
    "h265": ["-c:v", "libx265", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-tag:v", "hvc1", "-b:v", "200k",
             "-x265-params", "keyint=25:min-keyint=25:scenecut=0:log-level=error"],
    "vp9": ["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-row-mt", "1", "-g", "25", "-b:v", "200k", "-pix_fmt", "yuv420p"],
    "av1": ["-c:v", "libaom-av1", "-usage", "realtime", "-cpu-used", "8", "-row-mt", "1", "-g", "25", "-b:v", "200k", "-pix_fmt", "yuv420p"],
}
AUDIO = {
    "aac": ["-c:a", "aac", "-b:a", "64k", "-ar", "44100", "-ac", "2"],
    "mp3": ["-c:a", "libmp3lame", "-b:a", "64k", "-ar", "44100", "-ac", "2"],
    "ac3": ["-c:a", "ac3", "-b:a", "96k", "-ar", "48000", "-ac", "2"],
    "opus": ["-c:a", "libopus", "-b:a", "48k", "-ar", "48000", "-ac", "2"],
    "flac": ["-c:a", "flac", "-ar", "44100", "-ac", "2"],
}


def ffmpeg(*args: str, timeout: float = 600.0, cwd: Path | None = None) -> None:
    argv = [binary("ffmpeg") or "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y", *args]
    done = subprocess.run(argv, capture_output=True, timeout=timeout, cwd=cwd)  # noqa: S603
    if done.returncode:
        raise RuntimeError("ffmpeg failed: " + done.stderr.decode("utf-8", "replace")[-600:])


def mezz(name: str, video: str | None = "h264", audio: str | None = "aac", seconds: int = 100, size: str = "320x240",
         tone: int = 440, vf: str = "") -> Path:
    """One Matroska file of `seconds` (cached): testsrc2 and a sine of `tone` Hz, encoded as asked."""
    out = MEZZ / f"{name}.mkv"
    if out.is_file():
        return out
    MEZZ.mkdir(parents=True, exist_ok=True)
    args: list[str] = []
    if video:
        args += ["-f", "lavfi", "-i", f"testsrc2=size={size}:rate=25:duration={seconds}"]
    if audio:
        args += ["-f", "lavfi", "-i", f"sine=frequency={tone}:sample_rate=48000:duration={seconds}"]
    if video:
        args += [*(["-vf", vf] if vf else []), *VIDEO[video]]
    if audio:
        args += AUDIO[audio]
    ffmpeg(*args, "-strict", "-2", str(out))
    return out


def hls(src: Path, out: Path, *, seg: int = 2, kind: str = "ts", name: str = "index.m3u8", prefix: str = "seg", flags: tuple[str, ...] = (),
        offset: float | None = None, maps: tuple[str, ...] = ("0",), vod: bool = True) -> Path:
    """`src` cut into an HLS VOD playlist `out/name` by FFmpeg's muxer (`-c copy`)."""
    out.mkdir(parents=True, exist_ok=True)
    single = "single_file" in flags
    args = ["-i", str(src)]
    for m in maps:
        args += ["-map", m]
    args += ["-c", "copy", *(["-output_ts_offset", str(offset)] if offset else []), "-f", "hls", "-hls_time", str(seg), "-hls_list_size", "0"]
    if vod:
        args += ["-hls_playlist_type", "vod"]
    if kind == "fmp4":
        args += ["-hls_segment_type", "fmp4", "-hls_fmp4_init_filename", f"{prefix}_init.mp4",
                 "-hls_segment_filename", f"{prefix}.mp4" if single else f"{prefix}_%03d.m4s"]
    else:
        args += ["-hls_segment_filename", f"{prefix}.ts" if single else f"{prefix}_%03d.ts"]
    if flags:
        args += ["-hls_flags", "+".join(flags)]
    # FFmpeg writes the fMP4 init segment relative to its working folder, not to the playlist's: run it in `out`
    ffmpeg(*args, name, cwd=out)
    return out / name


def encrypt(playlist: Path, explicit_iv: bool) -> None:
    """AES-128 (RFC 8216 4.3.2.4) over every segment of a VOD playlist, in place: CBC, PKCS7, key `key.bin`.

    FFmpeg's `-hls_key_info_file` writes IV=0 for every segment when the info file has no IV (measured: segment
    1 only decrypts with a zero IV), so the encryption is done here. Without an explicit IV the playlist has no
    IV attribute and each segment's IV is its media sequence number, big-endian on 128 bits.
    """
    from cryptography.hazmat.primitives import padding
    from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

    folder = playlist.parent
    (folder / "key.bin").write_bytes(KEY)
    lines, number, out = playlist.read_text(encoding="utf-8").splitlines(), 0, []
    for line in lines:
        if line and not line.startswith("#"):
            iv = bytes.fromhex(IV) if explicit_iv else number.to_bytes(16, "big")
            padder = padding.PKCS7(128).padder()
            data = padder.update((folder / line).read_bytes()) + padder.finalize()
            encryptor = Cipher(algorithms.AES(KEY), modes.CBC(iv)).encryptor()
            (folder / line).write_bytes(encryptor.update(data) + encryptor.finalize())
            number += 1
        elif line.startswith("#EXTINF") and not any(x.startswith("#EXT-X-KEY") for x in out):
            out.append('#EXT-X-KEY:METHOD=AES-128,URI="key.bin"' + (f",IV=0x{IV}" if explicit_iv else ""))
        out.append(line)
    playlist.write_text("\n".join(out) + "\n", encoding="utf-8")


def probe_streams(path: Path) -> list[dict]:
    done = subprocess.run([binary("ffprobe") or "ffprobe", "-v", "error", "-show_entries", "stream=codec_name,profile,level,width,height,bit_rate",
                           "-of", "json", str(path)], capture_output=True, timeout=60)  # noqa: S603
    return json.loads(done.stdout or b"{}").get("streams", [])


def avc1(path: Path) -> str:
    """The RFC 6381 string of the H.264 stream of `path` (profile High, so 0x64, constraints 00, level as coded)."""
    video = next(s for s in probe_streams(path) if s.get("codec_name") == "h264")
    return f"avc1.{0x64 if video.get('profile') == 'High' else 0x42:02x}00{int(video.get('level', 30)):02x}"


# --- the fixtures -----------------------------------------------------------------------------------------


@dataclass(frozen=True)
class Fixture:
    name: str
    doc: str
    build: Callable[[Path], None]
    entry: str = "index.m3u8"


FIXTURES: dict[str, Fixture] = {}


def fixture(name: str, doc: str, entry: str = "index.m3u8"):  # noqa: ANN201
    def register(fn: Callable[[Path], None]):  # noqa: ANN202
        FIXTURES[name] = Fixture(name, doc, fn, entry)
        return fn

    return register


def simple(name: str, doc: str, *, video: str | None = "h264", audio: str | None = "aac", seg: int = 2, kind: str = "ts",
           flags: tuple[str, ...] = (), aes: str | None = None, offset: float | None = None, seconds: int = 100) -> None:
    def build(out: Path) -> None:
        src = mezz(f"{video or 'none'}_{audio or 'none'}_{seconds}", video, audio, seconds)
        playlist = hls(src, out, seg=seg, kind=kind, flags=flags, offset=offset)
        if aes:
            encrypt(playlist, aes == "iv")

    fixture(name, doc)(build)


def build_all() -> None:
    simple("ts2_aac", "MPEG-TS, 2 s segments, H.264 and AAC (the reference fixture)")
    simple("ts1_aac", "MPEG-TS, 1 s segments", seg=1)
    simple("ts6_aac", "MPEG-TS, 6 s segments", seg=6)
    simple("ts10_aac", "MPEG-TS, 10 s segments", seg=10)
    simple("fmp4_1_aac", "fMP4 (CMAF), 1 s segments", kind="fmp4", seg=1)
    simple("fmp4_2_aac", "fMP4 (CMAF), 2 s segments", kind="fmp4")
    simple("fmp4_6_aac", "fMP4 (CMAF), 6 s segments", kind="fmp4", seg=6)
    simple("ts2_video", "MPEG-TS, H.264 without sound", audio=None)
    simple("ts2_pdt", "MPEG-TS with EXT-X-PROGRAM-DATE-TIME", flags=("program_date_time",))
    simple("ts2_single", "MPEG-TS in one file, segments are byte ranges", flags=("single_file",))
    simple("fmp4_single", "fMP4 in one file, EXT-X-MAP and segments are byte ranges", kind="fmp4", flags=("single_file",))
    simple("ts2_aes", "AES-128, no IV in the playlist (the IV is the media sequence number; replay with base_seq 0)", aes="seq")
    simple("ts2_aes_iv", "AES-128 with an explicit IV", aes="iv")
    simple("fmp4_aes", "AES-128 on fMP4 segments", kind="fmp4", aes="iv")
    simple("ts2_h265", "MPEG-TS, H.265 and AAC", video="h265")
    simple("fmp4_h265", "fMP4, H.265 (hvc1) and AAC", video="h265", kind="fmp4")
    simple("ts2_ac3", "MPEG-TS, H.264 and AC-3", audio="ac3")
    simple("ts2_mp3", "MPEG-TS, H.264 and MP3", audio="mp3")
    simple("ts2_opus", "MPEG-TS, H.264 and Opus", audio="opus")
    simple("fmp4_opus", "fMP4, H.264 and Opus", audio="opus", kind="fmp4")
    simple("fmp4_flac", "fMP4, H.264 and FLAC", audio="flac", kind="fmp4")
    simple("fmp4_vp9_opus", "fMP4, VP9 and Opus", video="vp9", audio="opus", kind="fmp4")
    simple("fmp4_av1", "fMP4, AV1 and AAC", video="av1", kind="fmp4", seconds=60)
    simple("ts2_422", "MPEG-TS, H.264 High 4:2:2 and AAC", video="h264_422")
    simple("ts2_wrap", "MPEG-TS whose 33-bit timestamps wrap 13 s in", offset=95430)

    @fixture("ts2_sampleaes", "plaintext TS segments whose playlist declares METHOD=SAMPLE-AES")
    def _sample_aes(out: Path) -> None:
        playlist = hls(mezz("h264_aac_100"), out)
        text = playlist.read_text(encoding="utf-8").replace("#EXTINF", '#EXT-X-KEY:METHOD=SAMPLE-AES,URI="key.bin",IV=0x' + IV + "\n#EXTINF", 1)
        playlist.write_text(text, encoding="utf-8")
        (out / "key.bin").write_bytes(KEY)

    @fixture("ts2_disc", "two encodes joined by EXT-X-DISCONTINUITY (the second starts again at timestamp 0)")
    def _disc(out: Path) -> None:
        a = hls(mezz("disc_a", seconds=16), out, prefix="a", name="a.m3u8")
        b = hls(mezz("disc_b", seconds=16, tone=880, vf="hue=h=120"), out, prefix="b", name="b.m3u8")
        join(out, a, b)

    @fixture("ts2_late_audio", "12 s of video only, then (after a discontinuity) video with sound")
    def _late(out: Path) -> None:
        a = hls(mezz("late_a", audio=None, seconds=12), out, prefix="a", name="a.m3u8")
        b = hls(mezz("late_b", seconds=60), out, prefix="b", name="b.m3u8")
        join(out, a, b)

    @fixture("ts2_audio_aac", "audio only: AAC in MPEG-TS segments")
    def _audio_ts(out: Path) -> None:
        hls(mezz("none_aac_100", video=None), out)

    @fixture("packed_aac", "audio only: packed AAC (ADTS) segments as FFmpeg writes them (no ID3 timestamp)")
    def _packed_aac(out: Path) -> None:
        packed(out, "adts", "aac")

    @fixture("packed_mp3", "audio only: packed MP3 segments as FFmpeg writes them (no ID3 timestamp)")
    def _packed_mp3(out: Path) -> None:
        packed(out, "mp3", "mp3")

    @fixture("packed_aac_id3", "audio only: packed AAC with the ID3 timestamp frame the specification asks of each segment")
    def _packed_aac_id3(out: Path) -> None:
        packed(out, "adts", "aac", id3=True)

    @fixture("packed_mp3_id3", "audio only: packed MP3 with the ID3 timestamp frame")
    def _packed_mp3_id3(out: Path) -> None:
        packed(out, "mp3", "mp3", id3=True)

    @fixture("master3", "master playlist: three variants, listed 320x240, 160x120, 640x480 (the highest last)", "master.m3u8")
    def _master3(out: Path) -> None:
        write_master(out, [("r320", "320x240", 300_000), ("r160", "160x120", 150_000), ("r640", "640x480", 900_000)])

    @fixture("master_codecs", "master: an H.265 variant listed first, an H.264 one second", "master.m3u8")
    def _master_codecs(out: Path) -> None:
        write_master(out, [("r320_h265", "320x240", 400_000), ("r320", "320x240", 300_000)])

    @fixture("master_nosound", "master: a variant with sound (listed first) and one without", "master.m3u8")
    def _master_nosound(out: Path) -> None:
        write_master(out, [("r320", "320x240", 300_000), ("r160_mute", "160x120", 120_000)])

    @fixture("master_audio_group", "master: video only variants and an audio group of two languages (the default one first)", "master.m3u8")
    def _master_audio(out: Path) -> None:
        names = []
        for rendition, tone, language in (("en", 440, "en"), ("fr", 880, "fr")):
            hls(mezz(f"none_aac_{tone}", video=None, tone=tone), out / f"a_{rendition}", seg=2)
            names.append((rendition, language))
        write_master(out, [("r320_mute", "320x240", 250_000), ("r640_mute", "640x480", 850_000)], audio=names)


def join(out: Path, a: Path, b: Path) -> None:
    """One playlist from two: b's segments follow a's after an EXT-X-DISCONTINUITY (a's header, b's end)."""
    first = a.read_text(encoding="utf-8").splitlines()
    second = [ln for ln in b.read_text(encoding="utf-8").splitlines() if ln and not ln.startswith(("#EXTM3U", "#EXT-X-VERSION", "#EXT-X-TARGETDURATION", "#EXT-X-MEDIA-SEQUENCE", "#EXT-X-PLAYLIST-TYPE"))]
    body = [ln for ln in first if ln != "#EXT-X-ENDLIST"]
    (out / "index.m3u8").write_text("\n".join([*body, "#EXT-X-DISCONTINUITY", *second]) + "\n", encoding="utf-8")


def id3_timestamp(seconds: float, base: float = 10.0) -> bytes:
    """An ID3v2.4 tag with the PRIV frame RFC 8216 8.4 asks of packed audio: `com.apple.streaming.transportStreamTimestamp`
    and the segment's first timestamp as a 33-bit count of 90 kHz ticks in eight bytes."""

    def synchsafe(n: int) -> bytes:
        return bytes([(n >> 21) & 0x7F, (n >> 14) & 0x7F, (n >> 7) & 0x7F, n & 0x7F])

    body = b"com.apple.streaming.transportStreamTimestamp\x00" + int((base + seconds) * 90000).to_bytes(8, "big")
    frame = b"PRIV" + synchsafe(len(body)) + b"\x00\x00" + body
    return b"ID3\x04\x00\x00" + synchsafe(len(frame)) + frame


def packed(out: Path, fmt: str, audio: str, seg: int = 6, id3: bool = False) -> None:
    """Packed audio segments (no container) cut by FFmpeg's segment muxer, and the playlist for them.

    FFmpeg writes none of the ID3 timestamps a packed-audio segment carries; `id3` prepends them."""
    out.mkdir(parents=True, exist_ok=True)
    src = mezz(f"none_{audio}_100", video=None, audio=audio)
    csv = out / "segments.csv"
    ffmpeg("-i", str(src), "-c", "copy", "-f", "segment", "-segment_time", str(seg), "-segment_format", fmt, "-segment_list", str(csv),
           "-segment_list_type", "csv", str(out / f"seg_%03d.{fmt if fmt != 'adts' else 'aac'}"))
    rows = [ln.split(",") for ln in csv.read_text(encoding="utf-8").splitlines() if ln]
    lines = ["#EXTM3U", "#EXT-X-VERSION:3", f"#EXT-X-TARGETDURATION:{seg + 1}", "#EXT-X-MEDIA-SEQUENCE:0", "#EXT-X-PLAYLIST-TYPE:VOD"]
    for name, start, end in rows:
        if id3:
            (out / name).write_bytes(id3_timestamp(float(start)) + (out / name).read_bytes())
        lines += [f"#EXTINF:{float(end) - float(start):.3f},", name]
    (out / "index.m3u8").write_text("\n".join([*lines, "#EXT-X-ENDLIST"]) + "\n", encoding="utf-8")


def rendition(name: str) -> tuple[Path, str, bool]:
    """(mezzanine, codecs, has sound) of a named rendition."""
    table = {
        "r160": ("h264", "aac", "160x120"), "r320": ("h264", "aac", "320x240"), "r640": ("h264", "aac", "640x480"),
        "r320_h265": ("h265", "aac", "320x240"), "r160_mute": ("h264", None, "160x120"),
        "r320_mute": ("h264", None, "320x240"), "r640_mute": ("h264", None, "640x480"),
    }
    video, audio, size = table[name]
    src = mezz(f"{name}", video, audio, size=size)
    if video == "h265":
        codecs = "hvc1.1.6.L60.B0"
    else:
        codecs = avc1(src)
    return src, codecs + (",mp4a.40.2" if audio else ""), audio is not None


def write_master(out: Path, variants: list[tuple[str, str, int]], audio: list[tuple[str, str]] | None = None) -> None:
    lines = ["#EXTM3U", "#EXT-X-VERSION:6", "#EXT-X-INDEPENDENT-SEGMENTS"]
    for rend, language in audio or []:
        default = "YES" if language == "en" else "NO"
        lines.append(f'#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aud",NAME="{language}",LANGUAGE="{language}",DEFAULT={default},AUTOSELECT=YES,'
                     f'URI="a_{rend}/index.m3u8"')
    for name, resolution, bandwidth in variants:
        src, codecs, _sound = rendition(name)
        hls(src, out / name)
        group = ',AUDIO="aud"' if audio else ""
        lines += [f'#EXT-X-STREAM-INF:BANDWIDTH={bandwidth},RESOLUTION={resolution},CODECS="{codecs}"{group}', f"{name}/index.m3u8"]
    (out / "master.m3u8").write_text("\n".join(lines) + "\n", encoding="utf-8")


def ensure(name: str) -> Path:
    """The folder of fixture `name`, built when it is not (a `.done` file marks a complete one)."""
    if not FIXTURES:
        build_all()
    out = MEDIA / name
    if not (out / ".done").is_file():
        import shutil

        shutil.rmtree(out, ignore_errors=True)
        FIXTURES[name].build(out)
        (out / ".done").write_text("ok\n", encoding="utf-8")
    return out


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--only", help="comma list of fixture names")
    parser.add_argument("--list", action="store_true")
    args = parser.parse_args()
    build_all()
    names = args.only.split(",") if args.only else list(FIXTURES)
    for name in names:
        if args.list:
            print(f"{name:22} {FIXTURES[name].doc}")
            continue
        print(f"build {name}", flush=True)
        ensure(name)


if __name__ == "__main__":
    main()
