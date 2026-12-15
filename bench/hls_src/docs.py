"""Turns a session of matrix.py into the table of docs/COMPATIBILITY.md ('HLS as a source') and bench/hls_src/matrix.json.

    python bench/hls_src/docs.py SESSION [--update docs/COMPATIBILITY.md] [--json bench/hls_src/matrix.json] [--compare OTHER]

`--compare` lists the rows whose text differs between two sessions: the matrix is run twice and a row that moves is
said so beside the table instead of being quoted as if it were fixed.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from hls_src import cells, fixtures  # noqa: E402
from hls_src.rows import ROWS  # noqa: E402
from hls_src.summary import window  # noqa: E402

COLUMNS = (("go2rtc", "go2rtc 1.9.15"), ("go2rtc_ffmpeg", "go2rtc 1.9.15 through `ffmpeg:`"), ("mediamtx", "MediaMTX 1.21.3"))
MARK = re.compile(r"(<!-- hls-src-matrix -->\n)(.*?)(\n<!-- /hls-src-matrix -->)", re.S)
#: the origin second after which a row looks at what the reader still asks (the end, or the end of an outage)
AFTER = {"endlist": 14.0, "stall": 14.0, "vod": 14.0, "outage503": 22.0}


def _why(r: dict) -> str:
    if r.get("error"):
        return r["error"][:90]
    # go2rtc answers "unsupported scheme: ffmpeg:..." to every DESCRIBE while its FFmpeg has not published yet: noise
    notes = [n for n in r.get("log_notes", []) if "unsupported scheme: ffmpeg:" not in n and "dial cons=0" not in n]
    if notes:
        return notes[0][:110].replace("|", "/")
    err = r.get("readback", {}).get("stderr", "")
    return err.splitlines()[-1][:90] if err else "nothing in its log"


def tracks(r: dict) -> str:
    streams = r.get("readback", {}).get("streams", [])
    if not streams:
        return "no stream"
    out = []
    for s in streams:
        if s.get("codec_type") == "video":
            pix = s.get("pix_fmt", "yuv420p")
            out.append(f"{s.get('codec_name')} {s.get('width')}x{s.get('height')}" + ("" if pix == "yuv420p" else f" {pix}"))
        elif s.get("codec_type") == "audio":
            out.append(f"{s.get('codec_name')} {s.get('sample_rate', '?')} Hz")
        else:
            out.append(str(s.get("codec_name") or s.get("codec_type")))
    return ", ".join(out)


def plays(r: dict) -> str:
    rb = r.get("readback", {})
    if r.get("error"):
        return "run failed: " + r["error"][:80]
    streams = rb.get("streams", [])
    packets = sum(int(s.get("nb_read_packets", 0)) for s in streams)
    if not packets:
        return "no media (" + _why(r) + ")"
    return f"plays ({packets} packets, {rb.get('span_s', 0)} s of picture)" if rb.get("video_packets") else f"plays ({packets} packets, no picture)"


def first(r: dict) -> str:
    if "first_picture_ms" not in r:
        return ""
    return f"first picture {r['first_picture_ms']} ms" if r["first_picture_ms"] is not None else "no picture"


def gap(r: dict) -> str:
    rb = r.get("readback", {})
    if rb.get("max_gap_s") is None:
        return ""
    return f"longest gap {rb['max_gap_s']} s, {rb.get('backward_steps', 0)} backward steps"


def variant(r: dict) -> str:
    paths = [p.removeprefix("/live/").removesuffix("/index.m3u8") for p in r.get("origin", {}).get("playlist", {}).get("paths", [])]
    return "fetched " + (", ".join(paths) if paths else "no playlist")


def start(r: dict, run: cells.Run) -> str:
    media = r.get("origin", {}).get("media")
    if not media:
        return "no segment fetched"
    size = run.replay.get("window", 6) if run.live else None
    index = media.get("first_index")
    where = ""
    if size and index is not None:
        where = f", window of {size}: " + ("the oldest" if index == 0 else "the newest" if index == size - 1 else f"{size - 1 - index} from the newest")
    return f"first segment fetched {media['first'].rsplit('/', 1)[-1]}{where}"


def cadence(r: dict) -> str:
    p = r.get("origin", {}).get("playlist")
    if not p:
        return "no playlist request"
    return f"playlist every {p['reload_ms_median']} ms ({p['reload_ms_min']} to {p['reload_ms_max']}), {p['requests']} loads"


def requests(r: dict) -> str:
    o = r.get("origin", {})
    return f"{o.get('per_second', 0)} requests a second ({o.get('requests', 0)}: {o.get('counts', {})})".replace("'", "")


def resources(r: dict) -> str:
    x = r.get("resources", {})
    return f"CPU {x.get('cpu_pct_mean')} % of a core, RSS {x.get('rss_mib_max')} MiB" if x else ""


def hdr(key: str, label: str):  # noqa: ANN201
    def show(r: dict) -> str:
        values = r.get("origin", {}).get("headers", {}).get(key)
        if values in (None, [], 0):
            return f"{label}: none"
        return f"{label}: " + (", ".join(f"`{v}`" if v else "empty" for v in values) if isinstance(values, list) else str(values))
    return show


def after_end(r: dict, run: cells.Run, session: Path, server: str) -> str:
    moment = AFTER.get(run.id, 14.0)
    log = session / f"{run.id}.{server}.requests.jsonl"
    entries = [json.loads(ln) for ln in log.read_text(encoding="utf-8").splitlines() if ln] if log.is_file() else []
    late = window(entries, moment, 1e9)
    playlists = sum(1 for e in late if e["path"].endswith(".m3u8"))
    return f"after {moment:.0f} s: {playlists} playlist and {len(late) - playlists} other requests"


def state(r: dict) -> str:
    s = r.get("state", {})
    if "producers" in s:
        n = len(s.get("producers") or [])
        errors = [p.get("error") for p in s.get("producers") or [] if isinstance(p, dict) and p.get("error")]
        return f"{n} producer(s)" + (f", error `{errors[0][:60]}`" if errors else "")
    return f"ready={s.get('ready')}" if s else ""


SHOW = {
    "tracks": lambda r, *_: "tracks: " + tracks(r),
    "plays": lambda r, *_: plays(r),
    "first": lambda r, *_: first(r),
    "gap": lambda r, *_: gap(r),
    "variant": lambda r, *_: variant(r),
    "cadence": lambda r, *_: cadence(r),
    "requests": lambda r, *_: requests(r),
    "resources": lambda r, *_: resources(r),
    "state": lambda r, *_: state(r),
    "start": lambda r, run, *_: start(r, run),
    "after_end": lambda r, run, session, server: after_end(r, run, session, server),
    "ua": lambda r, *_: hdr("user_agent", "User-Agent")(r),
    "ae": lambda r, *_: hdr("accept_encoding", "Accept-Encoding")(r),
    "gzip": lambda r, *_: f"gzip playlists served: {r.get('origin', {}).get('gzip_served', 0)}",
    "cond": lambda r, *_: f"{r.get('origin', {}).get('headers', {}).get('conditional', 0)} conditional requests",
    "conn": lambda r, *_: f"{r.get('origin', {}).get('connections', 0)} connection(s)",
    "cookie": lambda r, *_: f"{r.get('origin', {}).get('headers', {}).get('cookie', 0)} requests carried the cookie",
    "auth": lambda r, *_: hdr("authorization", "Authorization")(r),
    "range": lambda r, *_: f"{r.get('origin', {}).get('headers', {}).get('range_requests', 0)} range requests " + str(r.get("origin", {}).get("headers", {}).get("range", [])[:2]),
    "statuses": lambda r, *_: "statuses " + str(r.get("origin", {}).get("statuses", {})),
    "refetch": lambda r, *_: f"{r.get('origin', {}).get('media', {}).get('refetched', 0)} segment fetches repeated",
    "canary": lambda r, *_: f"the other origin was called {r.get('canary_hits', 0)} time(s)",
    "alpn": lambda r, *_: f"ClientHello offers ALPN {r.get('origin', {}).get('alpn_offered') or 'none'}, {r.get('origin', {}).get('tls_handshakes', 0)} handshake(s), {r.get('origin', {}).get('requests', 0)} request(s)",
    "notes": lambda r, *_: "log: " + "; ".join(n.replace("|", "/")[:100] for n in r.get("log_notes", [])[:2]) if r.get("log_notes") else "",
}


NUMBER = re.compile(r"\d+(?:\.\d+)?")


def same(a: str, b: str) -> bool:
    """Two cells say the same: the words are equal and each number is within 25 % (or 2) of its twin.

    The matrix is run twice; a figure that moves with the machine (a time, a count of requests, a CPU) is not a
    different answer, a word that changes (plays, no media, the variant fetched) is.
    """
    if NUMBER.sub("#", a) != NUMBER.sub("#", b):
        return False
    return all(abs(float(x) - float(y)) <= max(2.0, 0.25 * max(float(x), float(y))) for x, y in zip(NUMBER.findall(a), NUMBER.findall(b)))


def cell_text(row: tuple, run: cells.Run | None, result: dict | None, session: Path, server: str) -> str:
    _id, _group, _question, _run, shows, read = row
    parts: list[str] = []
    if shows != ("static",):
        if result is None:
            parts.append("not run")
        else:
            parts += [t for key in shows if (t := SHOW[key](result, run, session, server))]
    if server in read:
        parts.append(read[server] if shows == ("static",) else f"(read: {read[server]})")
    return "; ".join(parts).replace("|", "/") or "-"


def load(session: Path) -> dict[tuple[str, str], dict]:
    out = {}
    for path in session.glob("*.json"):
        run, server = path.stem.split(".", 1)
        out[(run, server)] = json.loads(path.read_text(encoding="utf-8"))
    return out


def render(session: Path) -> tuple[str, dict]:
    runs = cells.define()
    results = load(session)
    lines = ["| Row | " + " | ".join(label for _, label in COLUMNS) + " |", "|---|" + "---|" * len(COLUMNS)]
    data: dict = {}
    group = ""
    for row in ROWS:
        rid, grp, question, run_id, _shows, _read = row
        if grp != group:
            lines.append(f"| **{grp}** | | | |")
            group = grp
        texts = {}
        for server, _label in COLUMNS:
            texts[server] = cell_text(row, runs.get(run_id), results.get((run_id, server)), session, server)
        lines.append(f"| {rid} {question} | " + " | ".join(texts[s] for s, _ in COLUMNS) + " |")
        data[rid] = {"question": question, "run": run_id, "cells": texts}
    return "\n".join(lines), data


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("session", type=Path)
    parser.add_argument("--update", type=Path)
    parser.add_argument("--json", type=Path)
    parser.add_argument("--compare", type=Path)
    args = parser.parse_args()
    table, data = render(args.session)
    if args.compare:
        _, other = render(args.compare)
        moved = [k for k in data if not all(same(data[k]["cells"][s], other[k]["cells"][s]) for s in data[k]["cells"])]
        print(f"{len(moved)} of {len(data)} rows differ beyond their figures' noise: {' '.join(moved)}")
        for k in moved:
            for s, text in data[k]["cells"].items():
                if not same(text, other[k]["cells"][s]):
                    print(f"  {k} {s}:\n    A {text}\n    B {other[k]['cells'][s]}")
        return
    if args.json:
        args.json.write_text(json.dumps({"session": args.session.name, "fixtures": {n: f.doc for n, f in fixtures.FIXTURES.items()}, "rows": data}, indent=1) + "\n", encoding="utf-8")
    if args.update:
        text = args.update.read_text(encoding="utf-8")
        args.update.write_text(MARK.sub(lambda m: m.group(1) + table + m.group(3), text), encoding="utf-8", newline="\n")
    else:
        print(table)


if __name__ == "__main__":
    fixtures.build_all()
    main()
