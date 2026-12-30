"""Raw run JSON -> markdown: means with 95 % confidence intervals, per scenario.

Usage:  python bench/report.py bench/results/<session> [--out report.md]

Each run contributes ONE value per metric (its own mean over the run, or its
first-frame times averaged); the table shows the mean of those per-run values
across repetitions, ± the half-width of the 95 % Student interval, with n.
Two contenders whose intervals overlap show "no difference" - the report says
so rather than ranking them. No median is ever summarized (BENCHMARKS.md).

The markdown is generated, never hand-edited: re-run this script instead.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import always_rows  # noqa: E402
import netem_rows  # noqa: E402
from stats import Interval, fmt, mean_ci  # noqa: E402

#: (key, label, unit, lower is better)
METRICS = [
    ("cpu_pct_core", "Server tree CPU", "% of one core", True),
    ("cpu_pct_machine", "Server tree CPU", "% of the machine", True),
    ("rss_mb", "Server tree RSS (mean)", "MiB", True),
    ("rss_mb_max", "Server tree RSS (max)", "MiB", True),
    ("private_mb", "Server tree private bytes", "MiB", True),
    ("first_frame_ms", "First frame (WHEP POST -> frame)", "ms", True),
    ("answer_ms", "First frame, decomposed: POST -> answer", "ms", True),
    ("ice_connected_ms", "First frame, decomposed: POST -> ICE connected", "ms", True),
    ("track_ms", "First frame, decomposed: POST -> first track", "ms", True),
    ("shim_setup_ms", "RTSPtoWeb shim: GET /streams and add (before the offer)", "ms", True),
    ("offer_ms", "RTSPtoWeb shim: offer POST -> answer", "ms", True),
    ("after_track_ms", "First frame, decomposed: first track -> first picture", "ms", True),
    ("latency_ms_mean", "Glass-to-glass latency (mean)", "ms", True),
    ("latency_ms_p95", "Glass-to-glass latency (P95)", "ms", True),
    ("presented_fps", "Frames presented", "fps", False),
    ("frames_dropped", "Frames dropped (browser)", "frames", True),
    ("freezes", "Freezes (browser)", "count", True),
    ("reader_per_s", "RTSP reader packets", "per s", False),
    ("recovery_ms", "Recovery (source back -> frame)", "ms", True),
    # Publication and RTMP (ingest_run.py, clients/rtmp_reader.py).
    ("ingest_live_ms", "Publisher start -> stream described at the output", "ms", True),
    ("ingest_first_frame_ms", "Publisher start -> first keyframe at the output", "ms", True),
    ("ingest_restarts", "Publisher restarts", "count", True),
    ("ingest_shown", "Publications shown at the output (partial groups)", "count", False),
    # Browsers that publish by WHIP (whip_run.py, clients/whip_browser.py).
    ("whip_connect_ms", "WHIP publisher: connected (POST or offer -> connected)", "ms", True),
    ("whip_answer_ms", "WHIP publisher: answer (POST -> response)", "ms", True),
    ("whip_send_kbps", "WHIP publisher: video sent (equal bits: information)", "kbit/s", None),
    ("rtmp_first_packet_ms", "RTMP reader: first packet", "ms", True),
    ("rtmp_per_s", "RTMP reader packets", "per s", False),
    ("flv_first_packet_ms", "HTTP-FLV reader: first packet", "ms", True),
    ("flv_per_s", "HTTP-FLV reader packets", "per s", False),
    # Always-available streams (always_rows.py): what a viewer and a reader saw across the camera's outages.
    *[(key, f"Always-available: {label}", unit, lower) for key, label, unit, lower, _digits in always_rows.ROWS + always_rows.COST_ROWS],
    # R03 (netem_rows.py): the viewer behind the bad link; the viewer rows above are then the others' alone.
    *[(key, label, unit, lower) for key, label, unit, lower, _digits in netem_rows.SHAPED],
    ("background_cpu", "Machine CPU before the run", "%", None),
    ("machine_cpu", "Machine CPU during the run", "%", None),
]


def _mean(values):
    values = [v for v in values if v is not None]
    return sum(values) / len(values) if values else None


def _shown(ingest: list[dict]) -> int | None:
    """The publications of a `partial` group that showed at the server's output (None: no such group)."""
    if not any(i.get("partial") for i in ingest):
        return None
    return sum(1 for i in ingest if i.get("first_frame_ms") is not None)


def relay_lost_pct(record: dict) -> float | None:
    """The share of the datagrams the impairment relay dropped on the media's way (WR04), or None without one."""
    down = (record.get("impair") or {}).get("down")
    return 100.0 * down["dropped_total"] / down["seen"] if down and down.get("seen") else None


def run_metrics(record: dict) -> dict:
    """One value per metric for one run (None when the run has no such figure)."""
    summary = record.get("summary") or {}
    viewers = netem_rows.others(record, (record.get("browser") or {}).get("viewers") or [])
    stats = [v.get("video_stats_last") or {} for v in viewers]
    first = [f for v in viewers for f in v.get("first_frame_ms") or []]
    answer, ice, track, setup, offer = ([x for v in viewers for x in v.get(key) or []]
                                        for key in ("answer_ms", "ice_connected_ms", "track_ms", "shim_setup_ms", "offer_ms"))
    readers = record.get("readers") or []
    recovery = [r for v in viewers for r in v.get("recovery_ms") or [] if r is not None]
    sync = [v.get("lip_sync") or {} for v in viewers]
    ingest = list((record.get("ingest") or {}).values())
    rtmp, flv = record.get("rtmp_readers") or [], record.get("flv_readers") or []
    whip = list(((record.get("whip") or {}).get("publishers") or {}).values())
    return {
        **always_rows.values(record),
        **netem_rows.values(record),
        "whip_connect_ms": _mean([w.get("connect_ms") for w in whip]),
        "whip_answer_ms": _mean([w.get("answer_ms") for w in whip]),
        "whip_send_kbps": _mean([(w.get("video") or {}).get("send_kbps") for w in whip]),
        "ingest_live_ms": _mean([i.get("live_ms") for i in ingest]),
        "ingest_first_frame_ms": _mean([i.get("first_frame_ms") for i in ingest]),
        "ingest_restarts": record.get("ingest_restarts"),
        "ingest_shown": _shown(ingest),
        "rtmp_first_packet_ms": _mean([r.get("first_packet_ms") for r in rtmp]),
        "rtmp_per_s": _mean([r.get("per_s") for r in rtmp]),
        "flv_first_packet_ms": _mean([r.get("first_packet_ms") for r in flv]),
        "flv_per_s": _mean([r.get("per_s") for r in flv]),
        "sound_held_ms": _mean([s.get("sound_held_ms") for s in sync]),
        "picture_asked_ms": _mean([s.get("picture_asked_ms") for s in sync]),
        "sound_behind_ms": _mean([s.get("sound_behind_ms") for s in sync]),
        "av_offset_ms": _mean([s.get("av_offset_ms") for s in sync]),
        "sound_concealed_pct": _mean([s.get("sound_concealed_pct") for s in sync]),
        "cpu_pct_core": summary.get("cpu_pct_core_mean"),
        "cpu_pct_machine": summary.get("cpu_pct_machine_mean"),
        "rss_mb": summary.get("rss_mb_mean"),
        "rss_mb_max": summary.get("rss_mb_max"),
        "private_mb": summary.get("private_mb_mean"),
        "first_frame_ms": _mean(first),
        "answer_ms": _mean(answer),
        "ice_connected_ms": _mean(ice),
        "track_ms": _mean(track),
        "shim_setup_ms": _mean(setup),
        "offer_ms": _mean(offer),
        # What is left after the first track: the keyframe's wait and the decode (a pulled camera: the pull's own
        # wait for its first keyframe shows here when the answer does not wait for it).
        "after_track_ms": _mean(first) - _mean(track) if first and track else None,
        "latency_ms_mean": _mean([v.get("latency_ms_mean") for v in viewers]),
        "latency_ms_p95": _mean([v.get("latency_ms_p95") for v in viewers]),
        "presented_fps": _mean([v.get("presented_fps") for v in viewers]),
        "frames_dropped": _mean([s.get("framesDropped") for s in stats]),
        # What a viewer holds back to smooth what it is sent, and the keyframes it asked for (B04 to B06's trade).
        "jitter_buffer_ms": _mean([v.get("jitter_buffer_ms_mean") for v in viewers]),
        "pli_per_viewer": _mean([s.get("pliCount") for s in stats]),
        "freezes": _mean([s.get("freezeCount") for s in stats]),
        "freezes_1s": _mean([v.get("freezes_1s") for v in viewers]),
        "longest_gap_ms": max([v["longest_gap_ms"] for v in viewers if v.get("longest_gap_ms") is not None], default=None),
        "source_frames_skipped": _mean([v.get("source_frames_skipped") for v in viewers]),
        "relay_lost_pct": relay_lost_pct(record),
        "reader_per_s": _mean([r.get("per_s") for r in readers]),
        "recovery_ms": _mean(recovery),
        "background_cpu": (record.get("background") or {}).get("machine_cpu_pct"),
        "machine_cpu": summary.get("machine_cpu_pct_mean"),
    }


def load(session: Path) -> list[dict]:
    runs = []
    for path in sorted(session.glob("*.json")):
        if path.name == "session.json":
            continue
        try:
            runs.append(json.loads(path.read_text(encoding="utf-8")))
        except (OSError, ValueError) as err:
            print(f"skip {path.name}: {err}", file=sys.stderr)
    return runs


def verdict(intervals: dict[str, Interval | None], lower_is_better: bool | None) -> str:
    """Which contender is better on this row, or "no difference" when the CIs overlap."""
    present = {k: v for k, v in intervals.items() if v is not None}
    if lower_is_better is None or len(present) < 2:
        return ""
    ranked = sorted(present.items(), key=lambda kv: kv[1].mean, reverse=not lower_is_better)
    best, runner_up = ranked[0], ranked[1]
    if best[1].half_width is None or runner_up[1].half_width is None:
        return "n<2: no conclusion"
    if best[1].overlaps(runner_up[1]):
        return "no difference"
    return f"{best[0]} better"


def render(runs: list[dict], session: Path) -> str:
    lines = [f"# Bench report - {session.name}", "",
             "Generated by `bench/report.py` from the raw JSON; do not edit by hand.",
             "Values: mean of per-run values ± 95 % CI half-width (n runs). Overlapping CIs = no difference.", ""]
    meta = session / "session.json"
    if meta.is_file():
        skipped = json.loads(meta.read_text(encoding="utf-8")).get("skipped") or []
        if skipped:
            lines += ["## Skipped", ""]
            lines += [f"- {s.get('server') or s.get('scenario')}: {s['reason']}" for s in skipped]
            lines.append("")
    by_scenario: dict[str, list[dict]] = defaultdict(list)
    for run in runs:
        by_scenario[run["scenario"]["id"]].append(run)
    for sid in sorted(by_scenario):
        group = by_scenario[sid]
        title = group[0]["scenario"].get("title", "")
        lines += [f"## {sid} - {title}", ""]
        servers = sorted({(r.get("server") or {}).get("name") or r["run_id"].split("_")[1] for r in group})
        untested = sorted({(r.get("server") or {}).get("name") for r in group
                           if r.get("server") and not r["server"].get("tested_adapter")})
        if untested:
            lines += [f"> Untested adapter(s): {', '.join(untested)} - read servers/<name>.py before trusting.", ""]
        failed = [r for r in group if r.get("status") != "ok"]
        ok = [r for r in group if r.get("status") == "ok"]
        per_server: dict[str, list[dict]] = defaultdict(list)
        for r in ok:
            per_server[r["server"]["name"]].append(run_metrics(r))
        header = "| Metric | Unit | " + " | ".join(servers) + " | Verdict |"
        lines += [header, "|" + "---|" * (len(servers) + 3)]
        for key, label, unit, lower in METRICS:
            intervals = {s: mean_ci([m[key] for m in per_server.get(s, []) if m[key] is not None])
                         for s in servers}
            if all(v is None for v in intervals.values()):
                continue
            digits = 2 if unit.startswith("% of the") else 1
            cells = " | ".join(fmt(intervals[s], digits) for s in servers)
            lines.append(f"| {label} | {unit} | {cells} | {verdict(intervals, lower)} |")
        lines.append("")
        lines += ["Runs:", ""]
        for r in group:
            bg = (r.get("background") or {}).get("machine_cpu_pct")
            status = r.get("status")
            err = f" - {r.get('error')}" if status != "ok" else ""
            lines.append(f"- `{r['run_id']}` {status}, {r.get('duration_s')} s, machine CPU before: {bg} %{err}")
        if failed:
            lines += ["", f"{len(failed)} run(s) failed and are excluded from the table."]
        lines.append("")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("session", type=Path)
    parser.add_argument("--out", type=Path)
    ns = parser.parse_args(argv)
    text = render(load(ns.session), ns.session)
    if ns.out:
        ns.out.write_text(text, encoding="utf-8")
    sys.stdout.buffer.write(text.encode("utf-8") + b"\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
