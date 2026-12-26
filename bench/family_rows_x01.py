"""X01's rows for bench/tables.py: one group per phase of the scenario, a verdict on whether the normal viewer was served.

A phase's figures are `family["phases"][name]` (bench/families/hostile.py). The main row of a phase is "the normal viewer
kept being served"; beside it the viewer's own figures, the server tree's memory, CPU, handles and threads, and what the
attack saw (connections kept and cut, requests refused, offers accepted), as information where neither more nor less is
better. A phase a server has no listener for is "unsupported: <why>", as the family scenarios' missing outputs are.
"""

from __future__ import annotations

from tables import HIGH, INFO, LOW, run_error

SID = "X01"


def phase_getter(name: str, fn, missing: str = "no figure"):
    """A run's value for phase `name`: `fn(phase)`; a phase that was skipped, failed or unsupported says why."""

    def get(run: dict):
        err = run_error(run)
        if err:
            return None, err
        phase = ((run.get("family") or {}).get("phases") or {}).get(name)
        if phase is None:
            return None, "the phase was not run"
        if phase.get("unsupported"):
            return None, f"unsupported: {phase['unsupported']}"
        if phase.get("skipped"):
            return None, phase["skipped"]
        if phase.get("error"):
            return None, f"phase failed: {phase['error']}"
        try:
            value = fn(phase)
        except (KeyError, TypeError, IndexError, ZeroDivisionError, AttributeError):
            value = None
        if value is None:
            return None, missing
        return float(value), None

    return get


def _viewer(phase: dict) -> dict:
    return phase["viewer"]


def _window_ms(phase: dict) -> float:
    return float(phase["viewer"].get("window_s", 15)) * 1000


def _growth(phase: dict) -> float | None:
    during, before = phase["during"].get("rss_mb_max"), phase["before"].get("rss_mb_mean")
    return None if during is None or before is None else during - before


def _left(phase: dict) -> float | None:
    after, before = phase["after"].get("rss_mb_mean"), phase["before"].get("rss_mb_mean")
    return None if after is None or before is None else after - before


def _answering(phase: dict) -> float:
    """1 while the server's process is alive and answers its API after the phase, a dead server counting 0."""
    return 1.0 if phase.get("responds") else 0.0


def phase_rows(add, spec: dict) -> None:
    name, kind = spec["name"], spec["kind"]
    p = lambda fn, missing="no figure": phase_getter(name, fn, missing)  # noqa: E731
    add(SID, f"{name}: the normal viewer kept being served (1 = yes)", "1 or 0", HIGH, 0,
        p(lambda ph: 1.0 if _viewer(ph).get("kept", _viewer(ph).get("first_frame_ms") is not None) else 0.0))
    add(SID, f"{name}: normal viewer's first picture (none: the window)", "ms", LOW, 0,
        p(lambda ph: _viewer(ph)["first_frame_ms"] if _viewer(ph).get("first_frame_ms") is not None else _window_ms(ph)))
    add(SID, f"{name}: normal viewer's pictures a second", "pictures/s", HIGH, 1, p(lambda ph: _viewer(ph).get("presented_fps") or 0.0))
    add(SID, f"{name}: normal viewer's longest wait between two pictures (none: the window)", "ms", LOW, 0,
        p(lambda ph: _viewer(ph).get("max_gap_ms") if _viewer(ph).get("max_gap_ms") is not None else _window_ms(ph)))
    add(SID, f"{name}: normal RTSP reader kept being served (1 = yes)", "1 or 0", HIGH, 0,
        p(lambda ph: 1.0 if ph["reader"].get("kept", ph["reader"].get("played")) else 0.0))
    if kind == "baseline":
        return
    add(SID, f"{name}: server tree RSS, growth (largest during minus before)", "MiB", LOW, 1, p(_growth))
    add(SID, f"{name}: server tree RSS, left behind (after minus before)", "MiB", LOW, 1, p(_left))
    add(SID, f"{name}: server tree CPU during", "% of one core", LOW, 1, p(lambda ph: ph["during"]["cpu_pct_core_mean"]))
    add(SID, f"{name}: handles (largest during)", "handles", INFO, 0, p(lambda ph: ph["during"]["handles_max"]))
    add(SID, f"{name}: threads (largest during)", "threads", INFO, 0, p(lambda ph: ph["during"]["threads_max"]))
    add(SID, f"{name}: the server answers afterwards (1 = yes)", "1 or 0", HIGH, 0, p(_answering))
    if kind in ("hold", "slow"):
        for listener in spec.get("listeners") or [spec["listener"]]:
            at = f" on {listener}" if spec.get("listeners") else ""
            count = int(spec["count"])
            held = lambda ph, listener=listener: ph["attack"][listener]  # noqa: E731
            add(SID, f"{name}: connections the server kept{at} (open at the end, of {count})", "connections", INFO, 0,
                p(lambda ph, held=held: held(ph)["open_at_end"]))
            add(SID, f"{name}: connections the server cut{at} (of {count})", "connections", HIGH if kind == "slow" else INFO, 0,
                p(lambda ph, held=held: held(ph)["closed_by_server"]))
            add(SID, f"{name}: median life of a connection{at} (none cut: the whole {spec['hold_s']} s)", "s", LOW, 1,
                p(lambda ph, held=held: held(ph)["close_s_median_capped"]))
    elif kind == "oversize":
        n = int(spec.get("repeat", 8))
        add(SID, f"{name}: requests refused (of {n})", "requests", INFO, 0, p(lambda ph: ph["attack"]["refused"]))
        add(SID, f"{name}: requests taken (answered 2xx or replied to, of {n})", "requests", INFO, 0, p(lambda ph: ph["attack"]["taken"]))
        add(SID, f"{name}: requests with no answer (of {n})", "requests", INFO, 0, p(lambda ph: ph["attack"]["no_answer"]))
    else:
        add(SID, f"{name}: offers accepted", "openings", INFO, 0, p(lambda ph: ph["attack"]["accepted"]))
        add(SID, f"{name}: offers refused", "openings", INFO, 0, p(lambda ph: ph["attack"]["refused"]))
        add(SID, f"{name}: offers with no answer", "openings", INFO, 0, p(lambda ph: ph["attack"]["failed"]))


def rows(syn: dict, add) -> None:
    """The rows of every phase of the scenario, and the two of the whole run."""
    sample = next((r for runs in syn.get(SID, {}).values() for r in runs if r.get("scenario")), None)
    phases = (((sample or {}).get("scenario") or {}).get("family") or {}).get("phases") or []
    for spec in phases:
        phase_rows(add, spec)
    add(SID, "the server was still there after every phase (1 = yes)", "1 or 0", HIGH, 0,
        lambda run: (None, run_error(run)) if run_error(run) else (0.0 if (run.get("family") or {}).get("server_gone_after") else 1.0, None))
    add(SID, "phases answered before the server was gone (of the run's)", "phases", HIGH, 0,
        lambda run: (None, run_error(run)) if run_error(run) else (
            float(sum(1 for ph in (run.get("family") or {}).get("phases", {}).values() if ph.get("responds"))), None))
