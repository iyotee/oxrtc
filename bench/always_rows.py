"""The always-available figures (AA01-AA05; always_metrics.py) as rows of report.py and tables.py.

One value per run for each figure, the means and worst cases always_metrics.run_figures puts in `record["always"]["run"]`.
go2rtc has no slate: its slate figures are absent, and its freeze is the row (freeze_max_ms is its whole outage).
Nothing is ranked here that the scoreboard (scoreboard.py, D29) does not rank: the directions only say which way is better.
"""

from __future__ import annotations

LOW, HIGH, INFO = True, False, None

#: (key, label, unit, lower is better, digits). `slate_pictures` and `other_pictures` are information: a slate is
#: still, so a lower picture rate is not a loss (PLAN-F24-ALWAYS.md section 6).
ROWS = [
    ("slate_first_ms", "camera's stop -> first slate picture", "ms", LOW, 0),
    ("back_ms", "camera's return -> first new camera picture", "ms", LOW, 0),
    ("freeze_max_ms", "longest wait for a new picture across an outage", "ms", LOW, 0),
    ("slate_pictures", "slate pictures shown during an outage", "pictures", INFO, 1),
    ("other_pictures", "pictures during an outage that are neither the camera's nor a grey slate", "pictures", INFO, 1),
    ("decoder_errors", "decoder errors (browser)", "count", LOW, 1),
    ("connection_resets", "connections lost (viewers and readers that do not reconnect)", "count", LOW, 1),
    ("reader_packets_across", "RTSP reader: packets received during an outage", "packets", INFO, 1),
    ("reader_gap_max_ms", "RTSP reader: longest wait between two packets across an outage", "ms", LOW, 0),
]
KEYS = [row[0] for row in ROWS]


def values(record: dict) -> dict:
    """One run's always-available figures (every key, None when the run has none), for report.run_metrics."""
    run = (record.get("always") or {}).get("run") or {}
    return {key: run.get(key) for key in KEYS}


def add_rows(metric, syn: dict) -> None:
    """The rows of every AA scenario in `syn` (scenario -> contender -> runs); `metric` is tables.rows_synthetic's."""
    for sid in sorted(s for s in syn if s.startswith("AA")):
        for key, label, unit, lower, digits in ROWS:
            metric(sid, key, label, unit, lower, digits)
