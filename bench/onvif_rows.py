"""The rows of the ONVIF scenarios (OV01, OV02, OV03) for bench/tables.py.

A run's `family` holds one cell for every size the scenario asked for (bench/families/onvif_*.py). A getter turns one run
into one number, or into the reason it has none: a size that failed says so, and so does a responder the contender does not
have ("unsupported: ..."). MediaMTX has no run of these scenarios at all and its cells say why (family_rows.unsupported_cells).
"""

from __future__ import annotations

import onvif_keys
from tables import HIGH, INFO, LOW, run_error

IDS = ("OV01", "OV02", "OV03")


class Why(str):
    """A reason a cell has no figure (a plain value is a figure)."""


def getter(fn, missing: str = "no figure"):
    """`fn(family)` of a run as (value, None), or (None, why): a failed run, a cell with a `problem`, a missing figure."""

    def get(run: dict):
        err = run_error(run)
        if err:
            return None, err
        try:
            value = fn(run.get("family") or {})
        except (KeyError, TypeError, IndexError, ZeroDivisionError, AttributeError):
            value = None
        if isinstance(value, Why):
            return None, str(value)
        if value is None:
            return None, missing
        return float(value), None

    return get


def cell(family: dict, size, *path):
    """`family["sizes"][size]` followed by `path`; a cell that failed is a Why with its problem."""
    node = (family.get("sizes") or {}).get(str(size))
    if node is None:
        return Why("this size was not run")
    if node.get("problem"):
        return Why(f"{size}: {node['problem']}")
    for key in path:
        node = node[key]
    return node


def _total(counts):
    """The sum of an error count by kind; a Why (the cell's reason) passes through."""
    return counts if isinstance(counts, Why) else sum(counts.values())


def _scenario(syn: dict, sid: str) -> dict:
    sample = next((r for runs in syn.get(sid, {}).values() for r in runs if r.get("scenario")), None)
    return onvif_keys.settings((sample or {}).get("scenario") or {})


def source_rows(syn: dict, add) -> None:
    sid = "OV01"
    for n in _scenario(syn, sid).get("sizes", []):
        at = f"{n} source{'s' if n != 1 else ''}"
        g = lambda *path, n=n: (lambda f: cell(f, n, *path))  # noqa: E731
        for label, key in (("median", "median"), ("P95", "p95"), ("slowest", "max")):
            add(sid, f"{at}: first keyframe, {label} (all requested at once)", "ms", LOW, 0,
                getter(g("cold", "first_frame_ms", key)))
        add(sid, f"{at}: sources that never produced a picture", "sources", LOW, 0, getter(g("cold", "first_frame_ms", "missing")))
        add(sid, f"{at}: SOAP calls the camera counted, a source", "calls", LOW, 2, getter(g("cold", "calls_per_source")))
        add(sid, f"{at}: connections the camera counted, a source", "connections", LOW, 2,
            getter(g("cold", "connections_per_source")))
        add(sid, f"{at}: idle server tree CPU (configured, nobody reading)", "% of one core", LOW, 1, getter(g("idle", "cpu_pct_core")))
        add(sid, f"{at}: idle server tree RSS", "MiB", LOW, 1, getter(g("idle", "rss_mb")))
        add(sid, f"{at}: server tree CPU while 16 readers read", "% of one core", LOW, 1, getter(g("reading", "cpu_pct_core")))
        add(sid, f"{at}: server tree RSS while 16 readers read", "MiB", LOW, 1, getter(g("reading", "rss_mb")))
        if _scenario(syn, sid).get("recovery"):
            add(sid, f"{at}: recovery after the camera restarts (a new reader's first keyframe)", "ms", LOW, 0,
                getter(g("recovery", "recovery_ms"), "the stream never came back"))
            add(sid, f"{at}: SOAP calls the recovery cost", "calls", LOW, 0, getter(g("recovery", "soap_calls")))


def device_rows(syn: dict, add) -> None:
    sid = "OV02"
    cfg = _scenario(syn, sid)
    for n in cfg.get("streams", []):
        at = f"{n} stream{'s' if n != 1 else ''}"
        add(sid, f"{at}: idle server tree RSS", "MiB", INFO, 1, getter(lambda f, n=n: cell(f, n, "idle", "rss_mb")))
        add(sid, f"{at}: memory the load left behind (after minus idle)", "MiB", LOW, 1,
            getter(lambda f, n=n: cell(f, n, "rss_growth_mb")))
        for c in cfg.get("concurrency", []):
            by = f"{at}, {c} in flight"
            g = lambda *path, n=n, c=c: (lambda f: cell(f, n, "loads", str(c), *path))  # noqa: E731
            add(sid, f"{by}: requests a second", "requests/s", HIGH, 0, getter(g("rps")))
            add(sid, f"{by}: latency, median", "ms", LOW, 1, getter(g("p50_ms")))
            add(sid, f"{by}: latency, P99", "ms", LOW, 1, getter(g("p99_ms")))
            add(sid, f"{by}: errors", "requests", LOW, 0, getter(lambda f, g=g: _total(g("errors")(f))))
            add(sid, f"{by}: wrong answers (correctness gate)", "answers", LOW, 0, getter(g("correctness_failures")))
            add(sid, f"{by}: server tree CPU", "% of one core", LOW, 1, getter(g("cpu_pct_core")))
            add(sid, f"{by}: server tree RSS", "MiB", LOW, 1, getter(g("rss_mb")))


def discovery_rows(syn: dict, add) -> None:
    sid = "OV03"
    for n in _scenario(syn, sid).get("devices", []):
        at = f"{n} device{'s' if n != 1 else ''}"
        g = lambda key, n=n: getter(lambda f: cell(f, n, key))  # noqa: E731
        add(sid, f"{at}: time to the answer", "ms", LOW, 0, g("answer_ms"))
        add(sid, f"{at}: devices found at an address a client can reach (of {n})", "devices", HIGH, 0, g("found"))
        add(sid, f"{at}: entries with a wrong address", "entries", LOW, 0, g("wrong"))
        add(sid, f"{at}: devices missing", "devices", LOW, 0, g("missing"))
        add(sid, f"{at}: duplicate entries", "entries", LOW, 0, g("duplicates"))
        add(sid, f"{at}: entries that were not the fixture's (counted, never named)", "entries", INFO, 0, g("foreign"))

    def responder(key):
        def fn(f):
            r = f.get("responder") or {}
            if r.get("unsupported"):
                return Why(f"unsupported: {r['unsupported']}")
            if r.get("problem"):
                return Why(r["problem"])
            return r.get(key)

        return getter(fn)

    add(sid, "responder: Probes answered a second, under a flood", "answers/s", HIGH, 1, responder("answers_per_s"))
    add(sid, "responder: share of the Probes that were answered", "answers per Probe", INFO, 3, responder("probe_answer_ratio"))
    add(sid, "responder: server tree CPU under the flood", "% of one core", LOW, 1, responder("cpu_pct_core"))
    add(sid, "responder: server tree RSS under the flood", "MiB", LOW, 1, responder("rss_mb"))
    add(sid, "responder: the server was alive afterwards (1 = yes)", "1 or 0", HIGH, 0,
        getter(lambda f: None if (f.get("responder") or {}).get("alive") is None else float(f["responder"]["alive"])))


def rows(syn: dict, add) -> None:
    if "OV01" in syn:
        source_rows(syn, add)
    if "OV02" in syn:
        device_rows(syn, add)
    if "OV03" in syn:
        discovery_rows(syn, add)
