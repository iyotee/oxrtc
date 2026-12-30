"""The always-available figures (AA01-AA05; always_metrics.py) as rows of report.py and tables.py.

One value per run for each figure, the means and worst cases always_metrics.run_figures puts in `record["always"]["run"]`.
go2rtc has no slate: its slate figures are absent, and its freeze is the row (freeze_max_ms is its whole outage).
Nothing is ranked here that the scoreboard (scoreboard.py, D29) does not rank: the directions only say which way is better.
"""

from __future__ import annotations

LOW, HIGH, INFO = True, False, None
#: The scenarios that read what streams cost.
COST_SCENARIOS = ("AA03", "AA03H")
#: The scenarios whose first-picture rows are ranked: AA02's viewers arrive one at a time. AA03's twenty-five arrive at
#: once in one page, whose decoding (not the server) sets how late the last of them shows its picture: recorded, not ranked.
ARRIVAL_SCENARIOS = ("AA02",)
ARRIVAL_KEYS = ("first_picture_ms", "first_picture_max_ms")

#: (key, label, unit, lower is better, digits). `slate_pictures` and `other_pictures` are information: a slate is
#: still, so a lower picture rate is not a loss (PLAN-F24-ALWAYS.md section 6).
ROWS = [
    ("first_picture_ms", "a viewer's arrival -> first picture (a camera that never starts)", "ms", LOW, 0),
    ("first_picture_max_ms", "slowest first picture of an arrival", "ms", LOW, 0),
    ("no_picture", "arrivals shown no picture at all (404, refused, 30 s of nothing)", "arrivals", LOW, 1),
    ("slate_first_ms", "camera's stop -> first slate picture", "ms", LOW, 0),
    ("back_ms", "camera's return -> first new camera picture", "ms", LOW, 0),
    ("freeze_max_ms", "longest wait for a new picture across an outage", "ms", LOW, 0),
    ("slate_pictures", "slate pictures shown during an outage", "pictures", INFO, 1),
    ("other_pictures", "pictures during an outage that are neither the camera's nor a grey slate", "pictures", INFO, 1),
    ("repeated_pictures", "camera pictures shown twice across an outage", "pictures", LOW, 1),
    ("av_after_ms", "worst lip sync offset in the 5 s after the camera's return", "ms", LOW, 0),
    ("received_mb", "bytes a viewer received over the run", "MiB", INFO, 2),
    ("decoder_errors", "decoder errors (browser)", "count", LOW, 1),
    ("connection_resets", "connections lost (viewers and readers that do not reconnect)", "count", LOW, 1),
    ("reader_packets_across", "RTSP reader: packets received during an outage", "packets", INFO, 1),
    ("reader_gap_max_ms", "RTSP reader: longest wait between two packets across an outage", "ms", LOW, 0),
]
#: What away streams cost (AA03; always_metrics.cost): the tree's CPU, memory, handles and threads per stream, and the
#: CPU of one core per picture delivered. `streams` is the count, information.
COST_ROWS = [
    ("streams", "away streams", "streams", INFO, 0),
    ("cpu_pct_core_per_stream", "server tree CPU per stream", "% of one core", LOW, 3),
    ("rss_mb_per_stream", "server tree RSS per stream (mean)", "MiB", LOW, 2),
    ("handles_per_stream", "server tree handles per stream (max)", "handles", LOW, 1),
    ("threads_per_stream", "server tree threads per stream (max)", "threads", LOW, 2),
    ("cpu_ms_per_picture", "server tree CPU per picture delivered", "ms of one core", LOW, 3),
]
KEYS = [row[0] for row in ROWS + COST_ROWS]


def values(record: dict) -> dict:
    """One run's always-available figures (every key, None when the run has none), for report.run_metrics."""
    run = (record.get("always") or {}).get("run") or {}
    return {key: run.get(key) for key in KEYS}


def add_rows(metric, syn: dict) -> None:
    """The rows of every AA scenario in `syn` (scenario -> contender -> runs); `metric` is tables.rows_synthetic's.

    A figure no contender produced in a scenario is no row there (AA02 has no outage, AA01 no arrival), never a
    row of empty cells; one a contender lacks stays (go2rtc has no slate: that blank is the row)."""
    for sid in sorted(s for s in syn if s.startswith("AA")):
        runs = [run for contender in syn[sid].values() for run in contender]

        def seen(key):
            return any(values(run).get(key) is not None for run in runs)

        for key, label, unit, lower, digits in ROWS:
            if key in ARRIVAL_KEYS and sid not in ARRIVAL_SCENARIOS:
                continue
            if seen(key):
                metric(sid, key, label, unit, lower, digits)
        if sid in COST_SCENARIOS:
            metric(sid, "cpu_pct_core", "server tree CPU", "% of one core", LOW, 2)
            metric(sid, "rss_mb", "server tree RSS (mean)", "MiB", LOW, 1)
            for key, label, unit, lower, digits in COST_ROWS:
                if seen(key):
                    metric(sid, key, label, unit, lower, digits)
