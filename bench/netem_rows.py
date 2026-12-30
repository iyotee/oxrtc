"""The rows of R03 (one WebRTC viewer behind netem) for report.py and tables.py.

R03 asks two different questions of one run, and no figure may mix them:

- are the OTHER viewers unaffected by the slow one? A netem run's ordinary viewer figures (`report.run_metrics`:
  first frame, latency, frames, freezes) are therefore read from the unshaped viewers alone (`others`);
- what does the SHAPED viewer itself get? Its figures are the `shaped_*` keys (`values`).

A run without a `netem` record has neither: its viewers are all of them, as before.
"""

from __future__ import annotations

LOW, HIGH, INFO = True, False, None

#: (run_metrics key, label, unit, lower is better, digits): what the viewers beside the slow one get.
OTHERS = (
    ("first_frame_ms", "other viewers: first frame", "ms", LOW, 0),
    ("latency_ms_mean", "other viewers: glass-to-glass latency (mean)", "ms", LOW, 1),
    ("latency_ms_p95", "other viewers: glass-to-glass latency (P95)", "ms", LOW, 1),
    ("presented_fps", "other viewers: frames presented", "fps", HIGH, 2),
    ("frames_dropped", "other viewers: frames dropped (browser)", "frames", LOW, 1),
    ("freezes", "other viewers: freezes (browser)", "count", LOW, 1),
)
#: What the viewer behind the bad link gets. The loss and the repairs are the browser's own counters and are
#: information: a server that retransmits on a second SSRC (RTX) reads "lost" otherwise than one that does not.
SHAPED = (
    ("shaped_first_frame_ms", "slow viewer: first frame", "ms", LOW, 0),
    ("shaped_latency_ms_mean", "slow viewer: glass-to-glass latency (mean)", "ms", LOW, 1),
    ("shaped_latency_ms_p95", "slow viewer: glass-to-glass latency (P95)", "ms", LOW, 1),
    ("shaped_presented_fps", "slow viewer: frames presented", "fps", HIGH, 2),
    ("shaped_freezes", "slow viewer: freezes (browser)", "count", LOW, 1),
    ("shaped_longest_gap_ms", "slow viewer: longest wait between two pictures", "ms", LOW, 0),
    ("shaped_packets_lost", "slow viewer: RTP packets counted lost", "packets", INFO, 0),
    ("shaped_nack", "slow viewer: NACKs sent", "count", INFO, 0),
)
COST = (
    ("cpu_pct_core", "server tree CPU", "% of one core", LOW, 2),
    ("rss_mb", "server tree RSS (mean)", "MiB", LOW, 1),
)


def others(record: dict, viewers: list[dict]) -> list[dict]:
    """The viewers the ordinary figures are read from: all of them, or in a netem run the unshaped ones."""
    return [v for v in viewers if not v.get("shaped")] if record.get("netem") else viewers


def _mean(values):
    values = [v for v in values if v is not None]
    return sum(values) / len(values) if values else None


def values(record: dict) -> dict:
    """The `shaped_*` figures of one run; none for a run that shaped nothing."""
    if not record.get("netem"):
        return {}
    viewers = [v for v in (record.get("browser") or {}).get("viewers") or [] if v.get("shaped")]
    stats = [v.get("video_stats_last") or {} for v in viewers]
    return {
        "shaped_first_frame_ms": _mean([f for v in viewers for f in v.get("first_frame_ms") or []]),
        "shaped_latency_ms_mean": _mean([v.get("latency_ms_mean") for v in viewers]),
        "shaped_latency_ms_p95": _mean([v.get("latency_ms_p95") for v in viewers]),
        "shaped_presented_fps": _mean([v.get("presented_fps") for v in viewers]),
        "shaped_freezes": _mean([s.get("freezeCount") for s in stats]),
        "shaped_longest_gap_ms": _mean([v.get("longest_gap_ms") for v in viewers]),
        "shaped_packets_lost": _mean([s.get("packetsLost") for s in stats]),
        "shaped_nack": _mean([s.get("nackCount") for s in stats]),
    }


def add_rows(metric, syn: dict) -> None:
    """R03's rows: the others, the slow viewer, then what the server cost."""
    if "R03" not in syn:
        return
    for key, label, unit, lower, digits in (*OTHERS, *SHAPED, *COST):
        metric("R03", key, label, unit, lower, digits)
