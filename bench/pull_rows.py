"""The rows of the pulled-camera scenarios (WR01-WR08; PLAN-F29-WEBRTCSRC.md WQ2) for tables.py.

The contenders pull each camera over WebRTC (pull_keys.py) and the browsers read them from the contender, as in every
other synthetic scenario: the figures are the browser's and the sampler's. What the pull adds is read here:

- WR01 decomposes the cold first frame of a viewer (POST -> answer -> ICE connected -> first track -> first picture,
  clients/browser.analyze_viewer): a server that answers only once its upstream is connected shows the pull in
  `answer`, one that answers at once shows it after the first track;
- WR02 and WR03 are costs: tree CPU, memory, and the CPU per picture delivered (work.py);
- WR05 and WR08 cut the upstream (`target: upstream`, fault_keys.py): the recovery is read as R01's;
- WR04 (loss), WR06 (WebSocket dialect) and WR07 (TCP-only upstream) share the common rows.

A figure no contender produced in a scenario is no row; one a contender lacks stays (that blank is the row).
"""

from __future__ import annotations

import work

LOW, HIGH, INFO = True, False, None
#: The scenarios whose rows are the first frame, whole and in its parts (WR01, WR01M, WR06, WR07, WR07M); WR03 and WR04
#: read the first frame whole. The kind of a scenario is its number, whatever its upstream or its size (WR02L, WR07M).
START = ("01", "06", "07")
WHOLE_FIRST = ("03", "04")
#: The scenarios that read the steady latency (the viewer decodes the frame code).
LATENCY = ("01", "03", "04", "06", "07")


def kind(sid: str) -> str:
    """`01` of WR01M: the scenario's number."""
    return sid[2:4]


#: (run_metrics key, label, unit, lower is better, digits): the first frame, whole and in its parts. The parts are
#: information (a server that answers late has not lost the row: its first frame is the row).
FIRST_FRAME = (
    ("first_frame_ms", "first frame of a pulled camera (POST -> picture)", "ms", LOW, 0),
    ("answer_ms", "  POST -> answer", "ms", INFO, 0),
    ("ice_connected_ms", "  POST -> ICE connected", "ms", INFO, 0),
    ("track_ms", "  POST -> first track", "ms", INFO, 0),
    ("after_track_ms", "  first track -> first picture (the keyframe's wait and the decode)", "ms", INFO, 0),
)
DELIVERY = (
    ("presented_fps", "frames presented", "fps", HIGH, 2),
    ("frames_dropped", "frames dropped (browser)", "frames", LOW, 1),
    ("freezes", "freezes (browser)", "count", LOW, 1),
)
LATENCY_ROWS = (
    ("latency_ms_mean", "glass-to-glass latency of a pulled camera (mean)", "ms", LOW, 1),
    ("latency_ms_p95", "glass-to-glass latency of a pulled camera (P95)", "ms", LOW, 1),
)
#: What loss costs the viewer (WR04): the worst wait, the waits over a second, the source pictures that never arrived,
#: and (information) the share of the media's datagrams the relay dropped, equal for every contender.
LOSS = (
    ("longest_gap_ms", "longest wait between two pictures (the worst recovery)", "ms", LOW, 0),
    ("freezes_1s", "waits over 1 s between two pictures, per viewer", "count", LOW, 1),
    ("source_frames_skipped", "source pictures that never arrived", "frames", LOW, 1),
    ("relay_lost_pct", "datagrams the relay dropped (camera server to contender)", "%", INFO, 2),
)
COST = (
    ("cpu_pct_core", "server tree CPU", "% of one core", LOW, 2),
    ("rss_mb", "server tree RSS (mean)", "MiB", LOW, 1),
    ("rss_mb_max", "server tree RSS (max)", "MiB", LOW, 1),
)


def add_rows(metric, add, work_per_frame, recovery, syn: dict) -> None:
    """The rows of every WR scenario in `syn` (scenario -> contender -> runs).

    `metric` and `add` are tables.rows_synthetic's; `work_per_frame` is work.cpu_per_frame and `recovery` is
    tables.synthetic_recovery (passed in: this module does not import tables)."""
    for sid in sorted(s for s in syn if s.startswith("WR")):
        groups = []
        if kind(sid) in START:
            groups.append(FIRST_FRAME)
        elif kind(sid) in WHOLE_FIRST:
            groups.append(FIRST_FRAME[:1])
        if kind(sid) in LATENCY:
            groups.append(LATENCY_ROWS)
        groups.append(DELIVERY)
        if kind(sid) == "04":
            groups.append(LOSS)
        for group in groups:
            for key, label, unit, lower, digits in group:
                metric(sid, key, label, unit, lower, digits)
        if kind(sid) == "05":
            for i, fault in enumerate(_faults(syn[sid])):
                add(sid, f"recovery after the upstream's {fault['down_s']} s outage (upstream back -> picture)",
                    "ms", LOW, 0, recovery(i))
        if kind(sid) == "08":
            add(sid, "recovery after an upstream restart (mean of every one)", "ms", LOW, 0, every_recovery)
        for key, label, unit, lower, digits in COST:
            metric(sid, key, label, unit, lower, digits)
        add(sid, "server tree CPU per delivered frame", "ms of one core", LOW, 3, work_per_frame("cpu_pct_core_mean"))


def every_recovery(run: dict):
    """(mean of every viewer's every recovery, None) of a run: the soak's upstream restarts, as one figure."""
    err = work.run_error(run)
    if err:
        return None, err
    values = [r for v in (run.get("browser") or {}).get("viewers") or [] for r in v.get("recovery_ms") or []
              if r is not None]
    return (sum(values) / len(values), None) if values else (None, "no frame after the upstream returned")


def _faults(by_contender: dict) -> list[dict]:
    """The faults of the scenario, in order, from any run that carries its scenario file."""
    for runs in by_contender.values():
        for run in runs:
            faults = (run.get("scenario") or {}).get("faults")
            if faults:
                return sorted(faults, key=lambda f: f["at_s"])
    return []
