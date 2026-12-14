"""Gathers the per-case results of run.py (and flac.py) into results.json and prints the table the documents quote.

    python bench/audio_refs/summarize.py [--table]
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from audio_refs import fixtures  # noqa: E402
from audio_refs.cases import all_cases  # noqa: E402
from common import REPO  # noqa: E402

WORK = REPO.parent / "codeccdaud-work" / "aud1"
FIXTURES = REPO / "crates" / "depacketize" / "tests" / "data" / "audio"


def collect() -> dict:
    camera = json.loads((WORK / "camera.json").read_text(encoding="utf-8"))
    out: dict = {"ffmpeg": "8.0.1", "references": ["MediaMTX 1.21.3", "go2rtc 1.9.15"], "cases": {}}
    for case in all_cases():
        entry = {"camera": {k: v for k, v in camera.get(case.id, {}).items() if k != "ffmpeg_log"}}
        for ref in ("mediamtx", "go2rtc"):
            path = WORK / "results" / ref / f"{case.id}.json"
            if path.exists():
                entry[ref] = json.loads(path.read_text(encoding="utf-8"))
        out["cases"][case.id] = entry
    flac = WORK / "flac" / "flac-results.json"
    if flac.exists():
        out["flac"] = json.loads(flac.read_text(encoding="utf-8"))
    return out


def rtpmap(media: dict) -> str:
    if not media:
        return "-"
    maps = media.get("rtpmap") or {}
    if maps:
        return "; ".join(f"{pt}={v}" for pt, v in maps.items())
    return f"pt{','.join(map(str, media.get('payload_types', [])))} no rtpmap" + (f" b=AS:{media['bandwidth']}" if media.get("bandwidth") else "")


def row(case_id: str, entry: dict) -> list[str]:
    cells = [case_id, rtpmap(entry["camera"].get("sdp_media", {}))]
    for ref in ("mediamtx", "go2rtc"):
        r = entry.get(ref)
        if r is None:
            cells.append("(not run)")
            continue
        if not r.get("accepted"):
            log = " | ".join(r.get("server_log", [])[-1:])
            cells.append("REFUSED " + log[-90:])
            continue
        rel = r.get("relation", {})
        edge = (r.get("edge") or {}).get("plain") or {}
        cells.append(
            f"{rtpmap(r.get('rtsp', {}).get('sdp_media', {}))} | bytes={rel.get('same_bytes_as')} "
            f"sizes_same={rel.get('same_packet_sizes')} | ff={r.get('ffprobe_rtsp', {}).get('codec_name')} "
            f"beeps={r.get('ffmpeg_decode', {}).get('beeps')} | edge={edge.get('negotiated') or (edge.get('error') or '')[:60]} "
            f"beeps={edge.get('beep_count')}")
    return cells


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--table", action="store_true")
    args = parser.parse_args()
    print(f"trimmed {fixtures.trim_tree(FIXTURES)} fixture files to the repository's size policy")
    data = collect()
    (FIXTURES / "results.json").write_text(json.dumps(data, indent=1), encoding="utf-8")
    if args.table:
        for case_id, entry in data["cases"].items():
            print(" || ".join(row(case_id, entry)))
    print(f"{len(data['cases'])} cases, results.json {(FIXTURES / 'results.json').stat().st_size} bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
