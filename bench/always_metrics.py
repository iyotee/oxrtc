"""What a viewer or a reader saw across a camera's outages, with a slate or without one (AA01-AA05; always_keys.py).

A WebRTC viewer's frames are `[wall ms, code, presented, kind]` (clients/whep_probe.mjs with `classify`): `kind` is
`c`(amera), `s`(late), `d`(ark slate) or `o`(ther). For each outage, from the instant the camera was cut (`down`) to the instant it
was started again (`up`), the figures of one viewer are:

    slate_first_ms     the camera's stop to the first slate picture (None: no slate was shown)
    back_ms            the camera's return to the first NEW camera picture (the recovery of R01: a frozen keyframe
                       shown again is not the camera back)
    slate_pictures     slate pictures (grey or dark) presented from the stop to the camera's first new picture
    dark_pictures      how many of those are dark (MediaMTX's own default slate; grey is what a scenario asks for)
    other_pictures     pictures that are neither the camera's nor a slate (a white screen, a decode caught half way)
    freeze_max_ms      the longest time with no new picture, from the last one before the stop to the camera's return:
                       a go2rtc viewer keeps its last picture and this is the whole outage; a slate keeps it near a
                       slate picture's interval. A repeated camera code is not a new picture
    decoder_errors     errors of the browser's <video> (`videoErrors` of the probe), over the whole run
    connection_resets  sessions the viewer lost without closing them (`resets` of the probe), over the whole run:
                       0 expected - the viewers of these scenarios never reconnect

An RTSP reader (clients/rtsp_reader.py) counts the video packets it receives, each stamped with its arrival (monotonic
seconds); across an outage: `packets_across` (arrived between the stop and the return), `gap_max_ms` (the longest wait
between two packets from the last one before the stop to the first one after the return) and `ended` (no packet ever
came after the return: the reader's connection was ended by the server, and it did not reconnect).

Everything here is a pure function of the run's records (tests/test_always_metrics.py), so that a figure is tested on
recorded fixtures, never trusted from a live run alone.
"""

from __future__ import annotations

from collections.abc import Sequence

import framecode

KIND = {"c": framecode.CAMERA, "s": framecode.SLATE, "d": framecode.DARK_SLATE, "o": framecode.OTHER}
#: The kinds that are a slate: the grey one every contender can be asked for, and MediaMTX's own dark default.
SLATES = (framecode.SLATE, framecode.DARK_SLATE)


def kind_of(frame: Sequence) -> str | None:
    """The kind of a presented frame (`camera`, `slate`, `other`), or None when the probe did not classify."""
    return KIND.get(frame[3]) if len(frame) > 3 else None


def _first(items, test):
    return next((x for x in items if test(x)), None)


def new_pictures(frames: Sequence, down_ms: float, up_ms: float, end_ms: float) -> list[tuple[float, str]]:
    """The pictures that are new, `(wall ms, kind)`, from the last one before `down_ms` to `end_ms`.

    A slate or other picture is always new; a camera picture is new unless its code repeats the previous camera
    picture's, or it is, after `up_ms`, one presented from `down_ms - 3 s` on (the frozen keyframe a server shows
    again: recovery_ms's rule)."""
    frozen = {f[1] for f in frames if down_ms - 3000.0 <= f[0] <= up_ms and f[1] >= 0}
    out: list[tuple[float, str]] = []
    last_code = None
    for f in frames:
        kind = kind_of(f) or framecode.CAMERA
        if f[0] > end_ms:
            break
        if kind == framecode.CAMERA:
            repeated = f[1] == last_code
            stale = f[0] > up_ms and f[1] in frozen
            last_code = f[1]
            if repeated or stale:
                continue
        out.append((f[0], kind))
    before = [p for p in out if p[0] <= down_ms]
    return out[len(before) - 1:] if before else out


def outage(frames: Sequence, down_ms: float, up_ms: float, run_end_ms: float | None = None) -> dict:
    """One viewer's figures across one outage (see the module docstring); `run_end_ms`: when the run ended (a camera
    that never came back is frozen to there)."""
    from run import recovery_ms  # late: run.py imports this module

    camera = [f for f in frames if kind_of(f) in (None, framecode.CAMERA)]
    back = recovery_ms(camera, down_ms, up_ms)
    last = frames[-1][0] if frames else up_ms
    end_ms = up_ms + back if back is not None else max(run_end_ms or 0.0, last)
    slate = [f for f in frames if kind_of(f) in SLATES and down_ms < f[0] <= end_ms]
    other = [f for f in frames if kind_of(f) == framecode.OTHER and down_ms < f[0] <= end_ms]
    first = _first(slate, lambda f: f[0] <= up_ms) or (slate[0] if slate else None)
    pictures = new_pictures(frames, down_ms, up_ms, end_ms)
    gaps = [b[0] - a[0] for a, b in zip(pictures, pictures[1:])]
    # the wait still going on when the window ends: from the last new picture to the camera's return (or the run's end)
    if pictures:
        gaps.append(end_ms - pictures[-1][0])
    return {
        "slate_first_ms": first[0] - down_ms if first else None,
        "back_ms": back,
        "slate_pictures": len(slate),
        "dark_pictures": sum(1 for f in slate if kind_of(f) == framecode.DARK_SLATE),
        "other_pictures": len(other),
        "freeze_max_ms": max(gaps) if gaps else None,
    }


def viewer(record: dict, events: Sequence[dict], run_end_ms: float | None = None) -> dict:
    """The figures of one probe viewer record: `outages` (one dict each, in the faults' order), the errors and resets."""
    frames = record.get("frames") or []
    camera = int((record.get("label") or "cam0").split("-")[0][3:] or 0)
    outages = [outage(frames, e["down_wall_ms"], e["up_wall_ms"], run_end_ms) for e in events
               if "up_wall_ms" in e and camera in (e.get("cameras") or [camera])]
    return {
        "outages": outages,
        "decoder_errors": len(record.get("videoErrors") or []),
        "connection_resets": len(record.get("resets") or []),
    }


def reader_outage(arrivals: Sequence[float], down_s: float, up_s: float) -> dict:
    """One RTSP reader's figures across one outage; `arrivals` are monotonic seconds, `down_s`/`up_s` the same clock."""
    before = [t for t in arrivals if t <= down_s]
    after = [t for t in arrivals if t > up_s]
    inside = [t for t in arrivals if down_s < t <= up_s]
    span = ([before[-1]] if before else []) + inside + (after[:1])
    gaps = [b - a for a, b in zip(span, span[1:])]
    return {
        "packets_across": len(inside),
        "gap_max_ms": 1000 * max(gaps) if gaps and after else None,
        "ended": bool(arrivals) and not after,
    }


def reader(arrivals: Sequence[float], events: Sequence[dict], attempts: int = 1) -> dict:
    """The figures of one reader: `outages`, and `connection_resets` (reconnections made, plus one when it was
    ended at an outage and never heard again)."""
    outages = [reader_outage(arrivals, e["down_mono_s"], e["up_mono_s"]) for e in events if "up_mono_s" in e]
    return {
        "outages": outages,
        "connection_resets": max(0, attempts - 1) + (1 if any(o["ended"] for o in outages) else 0),
    }


def _values(groups: Sequence[dict], key: str) -> list[float]:
    return [o[key] for g in groups for o in g.get("outages") or [] if o.get(key) is not None]


def run_figures(viewers: Sequence[dict], readers: Sequence[dict]) -> dict:
    """The run's figures (what report.py and tables.py print): means over every viewer and outage, the worst freeze,
    sums of errors and resets, and the same for the readers."""
    def mean(values):
        return sum(values) / len(values) if values else None

    freeze = _values(viewers, "freeze_max_ms")
    gap = _values(readers, "gap_max_ms")
    return {
        "slate_first_ms": mean(_values(viewers, "slate_first_ms")),
        "back_ms": mean(_values(viewers, "back_ms")),
        "slate_pictures": mean(_values(viewers, "slate_pictures")),
        "other_pictures": mean(_values(viewers, "other_pictures")),
        "freeze_max_ms": max(freeze) if freeze else None,
        "decoder_errors": sum(v.get("decoder_errors", 0) for v in viewers),
        "connection_resets": sum(v.get("connection_resets", 0) for v in viewers)
                             + sum(r.get("connection_resets", 0) for r in readers),
        "reader_packets_across": mean(_values(readers, "packets_across")),
        "reader_gap_max_ms": max(gap) if gap else None,
    }
