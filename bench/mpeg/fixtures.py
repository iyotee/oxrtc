"""Exports MPG1's fixtures into crates/depacketize/tests/data/mpeg/ from a matrix run and the clips.

    python bench/mpeg/fixtures.py [--work DIR] [--dest DIR]

For each feed of the run (`matrix.py`):

  sdp/<feed>.<source>.sdp        the SDP a reader is given: `camera` (FFmpeg's RTP muxer, before any server),
                                 `mediamtx` and `go2rtc` (their DESCRIBE answers)
  rtp/<feed>.<source>.json       the first packets of the capture (`rtsp_tap.corpus`: base64 payloads), at most
                                 `MAX_BYTES` of RTP, cut at a packet boundary, `truncated` says when
  es/<clip>.<ext>                the first second of the clip's elementary stream, bit-exact FFmpeg output
  oracle/<clip>.oracle.json      ffprobe's stream and frames of that excerpt (the parsers of MPG2 are held to it)
  klv/<name>.ts                  the KLV transport streams (async: with an H.264 picture; sync: KLV alone)
  manifest.json                  the sha256 and size of every file, the tool versions, the clip format

A source whose reader was refused (no packets) leaves no file: the matrix result says why.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import subprocess
import sys
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from common import binary, binary_version  # noqa: E402
from mpeg import clips  # noqa: E402

DEST = BENCH.parent / "crates" / "depacketize" / "tests" / "data" / "mpeg"
WORK = BENCH.parent.parent / "mpg1-work"
MAX_BYTES = 120_000
EXCERPT_SECONDS = 1
#: results/<feed>_<capture>_packets.json -> source name
CAPTURES = {"camera": "_camera_packets", "mediamtx": "_mtx_packets", "go2rtc": "_g2_packets"}


def _write(path: Path, data: bytes | str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data.encode("utf-8") if isinstance(data, str) else data)


def _cut(corpus: dict) -> dict:
    """The corpus cut at MAX_BYTES of base64-decoded RTP, on a packet boundary (always at least one packet)."""
    import base64

    kept, size = [], 0
    for packet in corpus["packets"]:
        size += len(base64.b64decode(packet["data"]))
        if kept and size > MAX_BYTES:
            break
        kept.append(packet)
    return {**corpus, "packets": kept, "truncated": len(kept) < len(corpus["packets"]), "packets_captured": len(corpus["packets"])}


def export_rtp(work: Path, dest: Path) -> list[Path]:
    written: list[Path] = []
    for result_file in sorted((work / "results").glob("*.json")):
        if "_" in result_file.stem and result_file.stem.endswith("_packets") or result_file.stem == "support":
            continue
        feed = result_file.stem
        result = json.loads(result_file.read_text(encoding="utf-8"))
        sdps = {
            "camera": (result.get("camera") or {}).get("sdp", ""),
            "mediamtx": (result.get("mediamtx", {}).get("rtsp") or {}).get("sdp", ""),
            "go2rtc": (result.get("go2rtc", {}).get("rtsp") or {}).get("sdp", ""),
        }
        for source, suffix in CAPTURES.items():
            if sdps[source]:
                path = dest / "sdp" / f"{feed}.{source}.sdp"
                _write(path, sdps[source].replace("\r\n", "\n"))
                written.append(path)
            packets_file = work / "results" / f"{feed}{suffix}.json"
            if not packets_file.is_file():
                continue
            corpus = json.loads(packets_file.read_text(encoding="utf-8"))
            if not corpus["packets"]:
                continue
            corpus["source"] = {"camera": "FFmpeg 8.0.1 RTP muxer", "mediamtx": "MediaMTX 1.21.3 RTSP", "go2rtc": "go2rtc 1.9.15 RTSP"}[source]
            corpus["sdp"] = sdps[source]
            path = dest / "rtp" / f"{feed}.{source}.json"
            _write(path, json.dumps(_cut(corpus), separators=(",", ":")) + "\n")
            written.append(path)
    return written


def export_clips(dest: Path) -> list[Path]:
    ffmpeg, ffprobe = binary("ffmpeg") or "ffmpeg", binary("ffprobe") or "ffprobe"
    written: list[Path] = []
    for clip in clips.CLIPS:
        source = clips.build(clip)
        out = dest / "es" / source.name
        out.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-fflags", "+bitexact", "-i", str(source),  # noqa: S603
                        "-t", str(EXCERPT_SECONDS), "-c", "copy", "-f", clip.muxer, str(out)], check=True, timeout=120)
        oracle = dest / "oracle" / f"{clip.name}.oracle.json"
        _write(oracle, json.dumps(clips.probe(clip, ffprobe, out), indent=1) + "\n")
        written += [out, oracle]
    for path in clips.build_klv():
        out = dest / "klv" / path.name
        _write(out, path.read_bytes())
        written.append(out)
    return written


def manifest(dest: Path, files: list[Path]) -> Path:
    entries = {str(f.relative_to(dest)).replace("\\", "/"): {"bytes": f.stat().st_size, "sha256": hashlib.sha256(f.read_bytes()).hexdigest()}
               for f in sorted(set(files))}
    doc = {
        "about": "MPG1 fixtures (F30): generated by bench/mpeg/fixtures.py from bench/mpeg/clips.py and bench/mpeg/matrix.py",
        "clip_format": clips.CLIP_FORMAT,
        "ffmpeg": binary_version(binary("ffmpeg"), ["-version"]),
        "total_bytes": sum(e["bytes"] for e in entries.values()),
        "files": entries,
    }
    path = dest / "manifest.json"
    _write(path, json.dumps(doc, indent=1) + "\n")
    return path


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--work", type=Path, default=WORK)
    parser.add_argument("--dest", type=Path, default=DEST)
    ns = parser.parse_args()
    files = export_rtp(ns.work, ns.dest) + export_clips(ns.dest)
    path = manifest(ns.dest, files)
    print(f"{len(files)} files, {json.loads(path.read_text(encoding='utf-8'))['total_bytes']} bytes in {ns.dest}")


if __name__ == "__main__":
    main()
