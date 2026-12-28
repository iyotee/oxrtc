"""The rows of the RTSPtoWeb shim scenarios (HA02, HA02W, HA02L, HA02K; PLAN-N-HASS.md HASRIG3) for bench/tables.py.

HA02 and HA02W are WebRTC scenarios (a browser's viewers, the first frame decomposed into the shim's own calls);
HA02L and HA02K are families: the library's 50 offers and the registry checks, whose figures the drivers
(families/shim_library.py, families/shim_leak.py) recorded under `run["family"]`. A contender with no run says why
(its adapter: shim_keys.unsupported), a reference that cannot do it is a row without verdict, with its cause.
"""

from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import shim_keys  # noqa: E402
import work  # noqa: E402

LOW, HIGH, INFO = True, False, None
SCENARIOS = ("HA02", "HA02W", "HA02L", "HA02K")

#: (run_metrics key, label, unit, lower is better, digits) of the WebRTC scenarios: the first frame whole, then the
#: shim's own calls (information: a server that answers late has not lost the row, its first frame is the row).
FIRST_FRAME = (
    ("first_frame_ms", "first frame through the shim (first request -> picture)", "ms", LOW, 0),
    ("shim_setup_ms", "  GET /streams and add, before the offer", "ms", INFO, 0),
    ("offer_ms", "  offer POST -> answer", "ms", INFO, 0),
    ("answer_ms", "  first request -> answer", "ms", INFO, 0),
    ("ice_connected_ms", "  first request -> ICE connected", "ms", INFO, 0),
    ("track_ms", "  first request -> first track", "ms", INFO, 0),
    ("after_track_ms", "  first track -> first picture (the keyframe's wait and the decode)", "ms", INFO, 0),
    ("latency_ms_mean", "glass-to-glass latency (mean)", "ms", INFO, 1),
    ("presented_fps", "frames presented", "fps", HIGH, 2),
    ("cpu_pct_core", "server tree CPU", "% of one core", LOW, 2),
    ("rss_mb", "server tree RSS (mean)", "MiB", LOW, 1),
    ("rss_mb_max", "server tree RSS (max)", "MiB", LOW, 1),
)


def family_value(fn):
    """A run's value from `fn(run["family"])`; a failed run, or a figure the driver did not make, says why."""

    def get(run: dict):
        err = work.run_error(run)
        if err:
            return None, err
        try:
            value = fn(run.get("family") or {})
        except (KeyError, TypeError, IndexError, ZeroDivisionError, AttributeError):
            value = None
        return (None, "no figure") if value is None else (float(value), None)

    return get


def _library(f: dict) -> dict:
    return f["library"]


def _managed(f: dict, step: str, wanted) -> float | None:
    got = _library(f)["management"].get(step)
    return None if got is None else float(wanted(got))


#: (label, unit, lower, digits, fn over run["family"]) of the library's rows (HA02L).
LIBRARY_ROWS = (
    ("offers the library failed (of 50)", "count", LOW, 0, lambda f: _library(f)["failed"]),
    ("offer through the library, whole (mean)", "ms", LOW, 1, lambda f: _library(f)["time_ms_mean"]),
    ("offer through the library, whole (P95)", "ms", LOW, 1, lambda f: _library(f)["time_ms_p95"]),
    ("offer through the library, whole (max)", "ms", LOW, 1, lambda f: _library(f)["time_ms_max"]),
    ("list_streams shows the stream the library made (1 yes, 0 no)", "yes/no", HIGH, 0,
     lambda f: _managed(f, "list", lambda got: isinstance(got, dict) and "ha_cam1" in got)),
    ("update_stream answered (1 yes, 0 refused)", "yes/no", HIGH, 0,
     lambda f: _managed(f, "update", lambda got: not str(got).startswith("ERR"))),
    ("delete_stream left no stream listed (1 yes, 0 no)", "yes/no", HIGH, 0,
     lambda f: _managed(f, "list_after_delete", lambda got: isinstance(got, dict) and not got)),
    ("server tree CPU over the run", "% of one core", LOW, 2, lambda f: f["cpu_pct_core"]),
    ("server tree RSS (mean)", "MiB", LOW, 1, lambda f: f["rss_mb"]),
)
#: The registry rows (HA02K): oxrtc only, so information with no rival; a failure is the run's error.
LEAK_ROWS = (
    ("streams accepted of the cap asked", "count", HIGH, 0, lambda f: f["cap"]["accepted"]),
    ("status of the stream past the cap", "HTTP status", INFO, 0, lambda f: f["cap"]["over_status"]),
    ("status of an ephemeral stream past the cap", "HTTP status", INFO, 0, lambda f: f["cap"]["ephemeral_over_status"]),
    ("add and delete, one cycle", "ms", LOW, 2, lambda f: f["cycles"]["ms_per_cycle"]),
    ("RSS growth over the cycles", "MiB", LOW, 1, lambda f: f["cycles"]["rss_growth_mb"]),
    ("open handles growth over the cycles", "count", LOW, 0, lambda f: f["cycles"]["handles_growth"]),
    ("streams left after the cycles", "count", LOW, 0, lambda f: f["cycles"]["left_in_shim"] + f["cycles"]["left_in_hub"]),
    ("ephemeral stream gone after", "s", INFO, 1, lambda f: f["ephemeral"]["gone_after_s"]),
)


def add_rows(metric, add, syn: dict) -> None:
    """The rows of every shim scenario in `syn` (scenario -> contender -> runs); `metric` and `add` are
    tables.rows_synthetic's."""
    for sid in ("HA02", "HA02W"):
        if sid in syn:
            for key, label, unit, lower, digits in FIRST_FRAME:
                metric(sid, key, label, unit, lower, digits)
    for sid, rows in (("HA02L", LIBRARY_ROWS), ("HA02K", LEAK_ROWS)):
        if sid in syn:
            for label, unit, lower, digits, fn in rows:
                add(sid, label, unit, lower, digits, family_value(fn))


def unsupported_cells(by_sid: dict[str, dict[str, list[dict]]], adapter, contenders) -> dict[str, dict[str, str]]:
    """scenario -> contender -> why it has no run of a shim scenario (its adapter's reason, the reference's said as such)."""
    out: dict[str, dict[str, str]] = {}
    for sid in SCENARIOS:
        runs = by_sid.get(sid) or {}
        sample = next((r for rs in runs.values() for r in rs if r.get("scenario")), None)
        if not sample:
            continue
        for name, _ in contenders:
            if runs.get(name):
                continue
            try:
                why = shim_keys.reason(sample["scenario"], adapter(name))
            except SystemExit:
                continue
            if why:
                out.setdefault(sid, {})[name] = why
    return out
