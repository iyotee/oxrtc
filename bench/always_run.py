"""The part of a run (run.py) for a scenario with `always:` (always_keys.py): what the contender is told, what is read back.

- `prepare` turns the scenario's key into the settings an adapter writes (servers/mediamtx.py: `alwaysAvailable` and
  its tracks or file; servers/oxrtc.py: the `always_available:` section; servers/go2rtc.py: nothing, its viewers keep the
  last picture and that frozen picture is the row);
- `finish` reads the pictures of every viewer and the packets of every reader across the run's outages
  (always_metrics.py) and puts them in the record under `always`, with the facts of the set-up.
"""

from __future__ import annotations

import subprocess

import always_keys
import always_metrics
import scenario as scenarios
from cams import slate_media
from common import binary


def prepare(data: dict, server, count: int, profile, order: list[str] | None = None) -> dict | None:
    """The settings of this run's always-available streams for `server`, or None when the scenario has none.

    `streams`: the names (the contender's own); `tracks`: what MediaMTX is told (None with a file); `file`: the slate
    clip's path (made here, cached) or None; `order`: the camera's media sections (`camera_order`); `after_ms`, `connect_ms`, `hold`: oxrtc's (None: its defaults)."""
    always = scenarios.always(data)
    if always is None:
        return None
    return {
        "streams": always_keys.stream_names(always, server, count, scenarios.camera_list),
        "tracks": None if always["file"] else always_keys.tracks(always, profile, order),
        "file": str(slate_media.build(profile)) if always["file"] else None,
        "after_ms": always["after_ms"],
        "connect_ms": always["connect_ms"],
        "hold": always["hold"],
        "order": order,
    }


def camera_order(url: str, timeout: float = 20.0) -> list[str] | None:
    """The order of the media sections of the camera at `url` (`["audio", "video"]`), read with ffprobe, or None.

    MediaMTX is told the tracks in this order (always_keys.in_order); a camera that cannot be read here (it never
    starts: AA02, AA03) has no order, and MediaMTX is given the profile's own."""
    exe = binary("ffprobe")
    if exe is None:
        return None
    try:
        done = subprocess.run([exe, "-v", "error", "-rtsp_transport", "tcp", "-show_entries", "stream=codec_type",
                               "-of", "csv=p=0", url], capture_output=True, text=True, timeout=timeout, check=False)
    except (OSError, subprocess.TimeoutExpired):
        return None
    kinds = [line.strip() for line in done.stdout.splitlines() if line.strip() in ("video", "audio")]
    return kinds or None


def classifies(data: dict) -> bool:
    """True when the viewers of this scenario read each picture as camera, slate or other."""
    return always_keys.wanted(data)


def finish(record: dict, data: dict, profile, events: list[dict], readers: list, run_end_ms: float,
           told: dict | None = None) -> None:
    """Put the always-available figures of the run in `record["always"]`, and each viewer's under `always`.

    `readers` are the run's RtspReader objects (their arrivals are read here, before they are discarded)."""
    always = scenarios.always(data)
    if always is None:
        return
    raw = ((record.get("browser") or {}).get("raw") or {}).get("viewers") or []
    figures = [always_metrics.viewer(v, events, run_end_ms, always_keys.never_started(data), profile.frame_ms)
               for v in raw]
    by_label = {v.get("label"): f for v, f in zip(raw, figures)}
    for shown in (record.get("browser") or {}).get("viewers") or []:
        if shown.get("label") in by_label:
            shown["always"] = by_label[shown["label"]]
    heard = [always_metrics.reader(r.arrivals.arrivals, events, r.attempts) for r in readers]
    for result, figure in zip(record.get("readers") or [], heard):
        result["always"] = figure
    record["always"] = {
        "setup": always_keys.facts(always, profile, (told or {}).get("tracks"), (told or {}).get("order")),
        "viewers": figures,
        "readers": heard,
        "run": always_metrics.run_figures(figures, heard),
    }
    if always_keys.never_started(data):
        streams = len(always_keys.cameras(always, data["cameras"]["count"], scenarios.camera_list)) * (2 if always["sub"] else 1)
        spent = always_metrics.cost(record.get("summary") or {}, raw, record.get("readers") or [], streams,
                                    record.get("duration_s") or 0.0)
        record["always"]["cost"] = spent
        record["always"]["run"].update({k: v for k, v in spent.items() if k != "streams"})
        record["always"]["run"]["streams"] = streams
