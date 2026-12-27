"""The tables' rows of the scenarios with publication or RTMP (`ingest:`, `rtmp:`, `flv:`; ingest_keys.py).

A scenario is found by its keys, not by its id, so another protocol's ingest scenarios get the same rows. A
figure no run of a scenario has is no row. Packets a second are information, as for RTSP readers: a server
that packetises otherwise reads otherwise.
"""

from __future__ import annotations

import equal_bits
import ingest_keys
import tables
from tables import HIGH, INFO, LOW

#: (report.run_metrics key, label, unit, lower is better, digits)
METRICS = (
    ("ingest_first_frame_ms", "publisher start -> first keyframe at the server's output", "ms", LOW, 0),
    ("ingest_live_ms", "publisher start -> stream described at the server's output", "ms", LOW, 0),
    ("ingest_restarts", "publisher restarts", "count", LOW, 1),
    ("ingest_shown", "publications shown at the output (of those pushed)", "count", HIGH, 1),
    # Browsers that publish by WHIP (whip_run.py). Connection: from the POST of the offer (the bench's own page) or
    # from the page's own offer (a contender's publish page) to the connection. The rate is what the browser sent
    # (held to one value for every contender): information.
    ("whip_connect_ms", "WHIP publisher: connected (POST or offer to connected)", "ms", LOW, 0),
    ("whip_answer_ms", "WHIP publisher: answer (POST to response)", "ms", LOW, 0),
    ("whip_send_kbps", "WHIP publisher: video sent", "kbit/s", INFO, 0),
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


#: Rows read per publisher: the tree's figure over the publishers that were up (PW1's "per publisher").
PER_PUBLISHER = (("cpu_pct_core", "server tree CPU per publisher", "% of one core", 3),
                 ("rss_mb", "server tree RSS per publisher", "MiB", 2))


def per_publisher(key: str):
    """A run's `key` divided by the cameras that published into it (None when it had none)."""
    inner = tables.synthetic_metric(key)

    def get(run: dict):
        value, reason = inner(run)
        cameras = len(run.get("ingest") or {})
        if value is None or not cameras:
            return None, reason or "no publisher"
        return value / cameras, None

    return get


def publisher_kbps(run: dict) -> float | None:
    """The video rate a run's browser publishers sent, averaged (None: no publisher, or none read)."""
    sent = [(w.get("video") or {}).get("send_kbps") for w in ((run.get("whip") or {}).get("publishers") or {}).values()]
    sent = [v for v in sent if v is not None]
    return sum(sent) / len(sent) if sent else None


def unequal_publishers(runs_by_server: dict[str, list[dict]]) -> dict[str, equal_bits.LeftOut]:
    """The runs left out of the CPU rows of a WHIP scenario: those whose publishers did not send what the others did.

    A browser's encoder is held to the group's `bitrate_kbps` (a ceiling) and sends what the bandwidth the server
    lets it estimate allows: Edge stayed at 30 kbit/s and 320x180 against go2rtc, which gives no feedback, and at
    2 Mbit/s against MediaMTX. A server's CPU at 30 kbit/s is not its CPU at 2000, so the rule of the transcode rows
    applies (equal_bits.py: under 80 % of what can be held to, or over 125 % of the rate asked, or none read)."""
    sample = _sample(runs_by_server) or {}
    asked = next((g.get("bitrate_kbps", 2500) for g in sample.get("ingest") or [] if g.get("protocol") == "whip"), None)
    if not asked:
        return {}
    return equal_bits.left_out_of({name: [publisher_kbps(r) for r in runs] for name, runs in runs_by_server.items()}, asked)


def _faults(data: dict | None) -> list[dict]:
    return [g["fault"] for g in (data or {}).get("ingest") or [] if g.get("fault")]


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
        if any(g.get("protocol") == "whip" for g in (_sample(syn[sid]) or {}).get("ingest") or []):
            for key, label, unit, digits in PER_PUBLISHER:
                add(sid, label, unit, LOW, digits, per_publisher(key))
            left_out = unequal_publishers(syn[sid])
            for row in out[start:]:
                if "CPU" in row.label or "RSS" in row.label:
                    row.unequal = left_out
        for fault in _faults(_sample(syn[sid]))[:1]:
            add(sid, f"recovery after the publisher's {fault['down_s']} s absence (back -> next picture)", "ms", LOW, 0,
                tables.synthetic_recovery(0))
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
