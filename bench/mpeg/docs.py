"""Turns a matrix run (`matrix.py`, results/<feed>.json and support.json) into the tables of docs/COMPATIBILITY.md.

    python bench/mpeg/docs.py [--work DIR]            # prints the markdown: what each server does per codec

Four tables, each cell read from the result of the real binaries and nothing else:

  1. what a reader of each server is told (the DESCRIBE answer's rtpmap and payload type) and what FFmpeg makes of it
  2. the other outputs of each server read by ffprobe (go2rtc: stream.mp4 .ts .flv .aac and both HLS forms;
     MediaMTX: RTMP, HLS and the recorder's file)
  3. what headless Edge plays, per delivery path, with the time of the first picture and the first sound
  4. what the browser itself decodes on this PC (support.json)
"""

from __future__ import annotations

import argparse
import json
import re
from pathlib import Path

WORK = Path(__file__).resolve().parent.parent.parent.parent / "mpg1-work"


def _load(work: Path) -> dict[str, dict]:
    out: dict[str, dict] = {}
    for path in sorted((work / "results").glob("*.json")):
        if path.stem in ("support", "eac3_refusal") or re.search(r"_(camera|mtx|g2)_packets$", path.stem):
            continue
        out[path.stem] = json.loads(path.read_text(encoding="utf-8"))
    return out


def _rtpmap(rtsp: dict | None) -> str:
    """`96 MPA/90000` per media of a DESCRIBE answer, `pt 14` when the payload type is static."""
    if not rtsp or "media" not in rtsp:
        return "no answer"
    cells = []
    for media in rtsp["media"]:
        if media["rtpmap"]:
            cells.append(media["rtpmap"][0])
        else:
            cells.append(f"static {media['m'].split()[-1]}")
    return "<br>".join(cells) or "-"


def _codecs(probe: dict | None) -> str:
    """ffprobe's verdict on a URL: the codec names it found, or why it found none."""
    if not probe:
        return "-"
    streams = probe.get("streams") or []
    if streams:
        return "+".join(str(s.get("codec_name")) for s in streams)
    error = probe.get("error", "no stream")
    error = error.split(": ", 1)[-1]
    return "no: " + {"Server returned 5XX Server Error reply": "HTTP 5xx", "Invalid data found when processing input": "invalid data"}.get(error, error[:40])


def _recording(mtx: dict, variant: str) -> str:
    files = (mtx.get(f"recording_{variant}") or {}).get("files") or []
    if not files:
        return "none"
    first = files[0].get("probe") or {}
    return f"{files[0]['name'].rsplit('.', 1)[-1]}: " + _codecs(first)


def _play(play: dict | None) -> str:
    if not play:
        return "-"
    if play.get("first_picture_ms") is not None or play.get("frames"):
        return f"plays, picture {play.get('first_picture_ms')} ms"
    if play.get("first_audio_ms") is not None:
        return f"plays, sound {play['first_audio_ms']} ms"
    error = re.sub(r"\s+", " ", (play.get("errors") or ["nothing played"])[0])
    for pattern, short in (
        (r"^WHEP (\d+)", r"no: WHEP \1"),
        (r"codecs not matched", "no: codecs not matched"),
        (r"manifestParsingError", "no: empty playlist"),
        (r"manifestLoadError", "no: playlist HTTP 5xx"),
        (r"MEDIA_ELEMENT_ERROR", "no: format error"),
    ):
        found = re.search(pattern, error)
        if found:
            return found.expand(short)
    return "no: " + error[:60].replace("|", "/")


def table_rtsp(results: dict[str, dict]) -> str:
    rows = ["| clip | MediaMTX DESCRIBE | MediaMTX track name | FFmpeg on it | go2rtc DESCRIBE | FFmpeg on it |", "|---|---|---|---|---|---|"]
    for name, r in results.items():
        if "start_error" in r:
            notes = [n for n in (r.get("log_notes") or {}).get("mediamtx", []) if "ERR" in n or "doesn't" in n] or r["start_error"]
            refused = (notes[0] if isinstance(notes, list) else notes).split("] ")[-1][:110]
            rows.append(f"| {name} | refused: {refused} | - | - | - | - |")
            continue
        mtx, g2 = r.get("mediamtx", {}), r.get("go2rtc", {})
        tracks = ", ".join((r.get("mediamtx_path") or {}).get("tracks") or []) or "-"
        rows.append(f"| {name} | {_rtpmap(mtx.get('rtsp'))} | {tracks} | {_codecs(mtx.get('ffprobe_rtsp'))} | {_rtpmap(g2.get('rtsp'))} | {_codecs(g2.get('ffprobe_rtsp'))} |")
    return "\n".join(rows)


def table_outputs(results: dict[str, dict]) -> str:
    head = ("| clip | MediaMTX RTMP | HLS (low latency, fMP4) | HLS (mpegts) | recording fMP4 | recording MPEG-TS "
            "| go2rtc stream.mp4 | stream.ts | stream.flv | stream.aac | HLS mp4 | HLS ts |")
    rows = [head, "|" + "---|" * 12]
    for name, r in results.items():
        mtx, g2 = r.get("mediamtx", {}), r.get("go2rtc", {})
        hls = [_codecs((g2.get(k) or {}).get("ffprobe")) for k in ("hls_mp4", "hls_ts")]
        rows.append(
            f"| {name} | {_codecs(mtx.get('rtmp'))} | {_codecs(mtx.get('hls_ffprobe_lowLatency'))} | {_codecs(mtx.get('hls_ffprobe_mpegts'))} "
            f"| {_recording(mtx, 'lowLatency')} | {_recording(mtx, 'mpegts')} | "
            + " | ".join(_codecs(g2.get(k)) for k in ("stream.mp4", "stream.ts", "stream.flv", "stream.aac"))
            + f" | {hls[0]} | {hls[1]} |"
        )
    return "\n".join(rows)


def table_browser(results: dict[str, dict]) -> str:
    paths = ["go2rtc webrtc", "go2rtc mse (player list)", "go2rtc mse (no codec named)", "go2rtc hls fmp4", "go2rtc hls ts", "go2rtc stream.mp4",
             "mediamtx webrtc", "mediamtx hls (lowLatency)", "mediamtx hls (mpegts)"]
    rows = ["| clip | " + " | ".join(paths) + " |", "|" + "---|" * (len(paths) + 1)]
    for name, r in results.items():
        plays: dict[str, dict] = {}
        for key, value in r.items():
            if key.startswith("browser_") and isinstance(value, dict):
                plays |= {k: v for k, v in value.items() if isinstance(v, dict)}
        rows.append(f"| {name} | " + " | ".join(_play(plays.get(p)) for p in paths) + " |")
    return "\n".join(rows)


def table_support(work: Path) -> str:
    path = work / "results" / "support.json"
    if not path.is_file():
        return "(no support.json: run `matrix.py --support`)"
    support = json.loads(path.read_text(encoding="utf-8"))
    rows = ["| probe | answer |", "|---|---|"]
    for key, value in support.items():
        rows.append(f"| {key} | {json.dumps(value) if not isinstance(value, str) else value} |")
    return "\n".join(rows)


TABLES = {
    "rtsp": lambda results, work: table_rtsp(results),
    "outputs": lambda results, work: table_outputs(results),
    "browser": lambda results, work: table_browser(results),
    "support": lambda results, work: table_support(work),
}
MARK = re.compile(r"(<!-- mpeg-table:(\w+) -->\n)(.*?)(<!-- /mpeg-table -->)", re.S)


def update(document: Path, results: dict[str, dict], work: Path) -> int:
    """Rewrites every `<!-- mpeg-table:NAME -->` block of a document from the run; the number of blocks."""
    text = document.read_text(encoding="utf-8")
    count = 0

    def fill(found: re.Match) -> str:
        nonlocal count
        count += 1
        return f"{found.group(1)}{TABLES[found.group(2)](results, work)}\n{found.group(4)}"

    document.write_text(MARK.sub(fill, text), encoding="utf-8", newline="\n")
    return count


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--work", type=Path, default=WORK)
    parser.add_argument("--update", type=Path, help="rewrite the <!-- mpeg-table:NAME --> blocks of this document")
    ns = parser.parse_args()
    results = _load(ns.work)
    if ns.update:
        print(f"{update(ns.update, results, ns.work)} tables written into {ns.update}")
        return
    for title, name in (
        ("What a reader is told", "rtsp"),
        ("The other outputs, read by ffprobe", "outputs"),
        ("What headless Edge plays", "browser"),
        ("What the browser decodes", "support"),
    ):
        print(f"### {title}\n\n{TABLES[name](results, ns.work)}\n")


if __name__ == "__main__":
    main()
