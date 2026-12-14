"""The part of a run (run.py) for a scenario with `always:` (always_keys.py): what the contender is told, what is read back.

- `prepare` turns the scenario's key into the settings an adapter writes (servers/mediamtx.py: `alwaysAvailable` and
  its tracks or file; servers/oxrtc.py: the `always_available:` section; servers/go2rtc.py: nothing, its viewers keep the
  last picture and that frozen picture is the row);
- `finish` reads the pictures of every viewer and the packets of every reader across the run's outages
  (always_metrics.py) and puts them in the record under `always`, with the facts of the set-up.
"""

from __future__ import annotations

import always_keys
import always_metrics
import scenario as scenarios
from cams import slate_media


def prepare(data: dict, server, count: int, profile) -> dict | None:
    """The settings of this run's always-available streams for `server`, or None when the scenario has none.

    `streams`: the names (the contender's own); `tracks`: what MediaMTX is told (None with a file); `file`: the slate
    clip's path (made here, cached) or None; `after_ms`, `connect_ms`, `hold`: oxrtc's (None: its defaults)."""
    always = scenarios.always(data)
    if always is None:
        return None
    return {
        "streams": always_keys.stream_names(always, server, count, scenarios.camera_list),
        "tracks": None if always["file"] else always_keys.tracks(always, profile),
        "file": str(slate_media.build(profile)) if always["file"] else None,
        "after_ms": always["after_ms"],
        "connect_ms": always["connect_ms"],
        "hold": always["hold"],
    }


def classifies(data: dict) -> bool:
    """True when the viewers of this scenario read each picture as camera, slate or other."""
    return always_keys.wanted(data)


def finish(record: dict, data: dict, profile, events: list[dict], readers: list, run_end_ms: float) -> None:
    """Put the always-available figures of the run in `record["always"]`, and each viewer's under `always`.

    `readers` are the run's RtspReader objects (their arrivals are read here, before they are discarded)."""
    always = scenarios.always(data)
    if always is None:
        return
    raw = ((record.get("browser") or {}).get("raw") or {}).get("viewers") or []
    figures = [always_metrics.viewer(v, events, run_end_ms) for v in raw]
    by_label = {v.get("label"): f for v, f in zip(raw, figures)}
    for shown in (record.get("browser") or {}).get("viewers") or []:
        if shown.get("label") in by_label:
            shown["always"] = by_label[shown["label"]]
    heard = [always_metrics.reader(r.arrivals.arrivals, events, r.attempts) for r in readers]
    for result, figure in zip(record.get("readers") or [], heard):
        result["always"] = figure
    record["always"] = {
        "setup": always_keys.facts(always, profile),
        "viewers": figures,
        "readers": heard,
        "run": always_metrics.run_figures(figures, heard),
    }
