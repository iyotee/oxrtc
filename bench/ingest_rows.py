"""The tables' rows of the scenarios with publication or RTMP (`ingest:`, `rtmp:`, `flv:`; ingest_keys.py).

A scenario is found by its keys, not by its id, so another protocol's ingest scenarios get the same rows. A
figure no run of a scenario has is no row. Packets a second are information, as for RTSP readers: a server
that packetises otherwise reads otherwise.
"""

from __future__ import annotations

import ingest_keys
import tables
from tables import HIGH, INFO, LOW

#: (report.run_metrics key, label, unit, lower is better, digits)
METRICS = (
    ("ingest_first_frame_ms", "publisher start -> first keyframe at the server's output", "ms", LOW, 0),
    ("ingest_live_ms", "publisher start -> stream described at the server's output", "ms", LOW, 0),
    ("ingest_restarts", "publisher restarts", "count", LOW, 1),
    ("latency_ms_mean", "glass-to-glass latency (mean)", "ms", LOW, 1),
    ("latency_ms_p95", "glass-to-glass latency (P95)", "ms", LOW, 1),
    ("first_frame_ms", "first frame (WebRTC)", "ms", LOW, 0),
    ("presented_fps", "frames presented", "fps", HIGH, 2),
    ("frames_dropped", "frames dropped (browser)", "frames", LOW, 1),
    ("freezes", "freezes (browser)", "count", LOW, 1),
    ("reader_per_s", "RTSP reader packets", "per s", INFO, 1),
    ("rtmp_first_packet_ms", "RTMP reader: first packet", "ms", LOW, 0),
    ("rtmp_per_s", "RTMP reader packets", "per s", INFO, 1),
    ("flv_first_packet_ms", "HTTP-FLV reader: first packet", "ms", LOW, 0),
    ("flv_per_s", "HTTP-FLV reader packets", "per s", INFO, 1),
    ("cpu_pct_core", "server tree CPU", "% of one core", LOW, 2),
    ("rss_mb", "server tree RSS (mean)", "MiB", LOW, 1),
    ("rss_mb_max", "server tree RSS (max)", "MiB", LOW, 1),
)


def _sample(runs_by_server: dict[str, list[dict]]) -> dict | None:
    return next((r["scenario"] for runs in runs_by_server.values() for r in runs if r.get("scenario")), None)


def scenario_ids(syn: dict[str, dict[str, list[dict]]]) -> list[str]:
    """The sessions' scenarios that publish or speak RTMP or FLV, in id order."""
    return sorted(sid for sid, runs in syn.items() if ingest_keys.features(_sample(runs) or {}))


def rows(syn: dict[str, dict[str, list[dict]]]) -> list[tables.Row]:
    out: list[tables.Row] = []

    def add(scenario, label, unit, lower, digits, getter, **flags):
        row = tables.Row("synthetic", scenario, "", label, unit, lower, digits, **flags)
        for name, _ in tables.CONTENDERS:
            row.per_run[name] = [getter(run) for run in syn.get(scenario, {}).get(name, [])]
        out.append(row)

    for sid in scenario_ids(syn):
        start = len(out)
        for key, label, unit, lower, digits in METRICS:
            add(sid, label, unit, lower, digits, tables.synthetic_metric(key))
        tables.work_rows(add, sid, None)
        out[start:] = [row for row in out[start:]
                       if any(v is not None for runs in row.per_run.values() for v, _ in runs)]
    return out


def unsupported_cells(syn: dict[str, dict[str, list[dict]]]) -> dict[str, dict[str, str]]:
    """scenario -> contender -> what it lacks altogether (a reference with no HTTP-FLV), for those with no run.

    Only an adapter's fixed `without` is read: what a binary under test lacked on the day is in the session's
    `skipped`, and its cells say "not run"."""
    import run as runner

    out: dict[str, dict[str, str]] = {}
    for sid in scenario_ids(syn):
        data = _sample(syn[sid]) or {}
        for name, _ in tables.CONTENDERS:
            if syn[sid].get(name):
                continue
            without = runner.adapter(name).without
            why = next((without[f] for f in ingest_keys.features(data) if f in without), None)
            if why:
                out.setdefault(sid, {})[name] = why
    return out
