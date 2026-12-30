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
    repeated_pictures  camera pictures presented twice across the outage: from the stop to 2 s past the camera's
                       return, a frame whose code was already presented (the stale keyframe shown again, AA04)
    av_after_ms        lip sync after the cutover: the beep's onset minus its flash's display, the worst of those
                       heard in the 5 s after the camera's return (None: no pair, or no camera return)
    received_mb        what the viewer received over the whole run (RTP payload bytes of every kind), MiB

An RTSP reader (clients/rtsp_reader.py) counts the video packets it receives, each stamped with its arrival (monotonic
seconds); across an outage: `packets_across` (arrived between the stop and the return), `gap_max_ms` (the longest wait
between two packets from the last one before the stop to the first one after the return) and `ended` (no packet ever
came after the return: the reader's connection was ended by the server, and it did not reconnect).

A viewer that comes and goes (AA02: `cycles`, a camera that never starts) has one attempt per arrival: `arrivals` says,
for each, the answer's status, the time to the first picture (`first_picture_ms`, None when none came within 30 s or
the offer was refused) and what that picture was (`kind`: a slate when the server made one, never the camera's here).
A run with such viewers has `first_picture_ms` and `first_picture_max_ms` (means and worst over every arrival that got
a picture) and `no_picture` (the arrivals that got none: go2rtc answers 404 at once, oxrtc without a slate 404 after
its wait). A run of `always.camera: never` streams also says what they cost (`cost`: per stream and per picture).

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


#: How long past the camera's return a repeated picture and the sound's offset are still the cutover's.
REPEAT_S, SKEW_S = 2.0, 5.0


def repeated(frames: Sequence, down_ms: float, end_ms: float) -> int:
    """Camera pictures presented again, from `down_ms` to `end_ms` + 2 s: the code was already on screen."""
    camera = [f for f in frames if kind_of(f) in (None, framecode.CAMERA) and f[1] >= 0]
    seen = {f[1] for f in camera if down_ms - 3000.0 <= f[0] <= down_ms}
    count = 0
    for f in camera:
        if down_ms < f[0] <= end_ms + 1000 * REPEAT_S:
            count += f[1] in seen
            seen.add(f[1])
    return count


def skew_after(frames: Sequence, beeps: Sequence[float], frame_ms: float, back_at_ms: float) -> float | None:
    """The worst beep-minus-flash offset heard in the 5 s after the camera came back, signed."""
    from clients.browser import av_offsets  # late: the browser module pulls the whole probe client

    heard = [b for b in beeps if back_at_ms <= b <= back_at_ms + 1000 * SKEW_S]
    camera = [f for f in frames if kind_of(f) in (None, framecode.CAMERA)]
    return av_offsets(camera, heard, frame_ms).get("av_offset_worst_ms")


def received_mb(stats: Sequence[dict]) -> float | None:
    """MiB received by one viewer: the last `bytesReceived` of each kind."""
    last: dict[str, int] = {}
    for s in stats:
        if s.get("bytesReceived") is not None:
            last[s.get("kind")] = max(last.get(s.get("kind"), 0), s["bytesReceived"])
    return sum(last.values()) / (1 << 20) if last else None


def viewer(record: dict, events: Sequence[dict], run_end_ms: float | None = None, arrived: bool = False,
           frame_ms: float = 40.0) -> dict:
    """The figures of one probe viewer record: `outages` (one dict each, in the faults' order), the errors and resets;
    with `arrived` (a camera that never starts), its `arrivals` too."""
    frames = record.get("frames") or []
    camera = int((record.get("label") or "cam0").split("-")[0][3:] or 0)
    outages = []
    for e in events:
        if "up_wall_ms" not in e or camera not in (e.get("cameras") or [camera]):
            continue
        down, up = e["down_wall_ms"], e["up_wall_ms"]
        figures = outage(frames, down, up, run_end_ms)
        back = figures["back_ms"]
        figures["repeated_pictures"] = repeated(frames, down, up + back if back is not None else up)
        figures["av_after_ms"] = (None if back is None else
                                  skew_after(frames, record.get("beeps") or [], frame_ms, up + back))
        outages.append(figures)
    return {
        "outages": outages,
        "arrivals": arrivals(record) if arrived else [],
        "decoder_errors": len(record.get("videoErrors") or []),
        "connection_resets": len(record.get("resets") or []),
        "received_mb": received_mb(record.get("stats") or []),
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


def arrivals(record: dict) -> list[dict]:
    """One cycling viewer's arrivals: `{status, first_picture_ms, kind}` for every attempt that is not a reconnection."""
    frames = record.get("frames") or []
    out = []
    for attempt in record.get("attempts") or []:
        if attempt.get("reconnect"):
            continue
        ms = attempt.get("firstFrameMs")
        kind = None
        if ms is not None:
            post = attempt.get("postAt") or 0.0
            first = _first(frames, lambda f: f[0] >= post)
            kind = kind_of(first) if first is not None else None
        out.append({"status": attempt.get("status"), "first_picture_ms": ms, "kind": kind})
    return out


def cost(summary: dict, viewers: Sequence[dict], readers: Sequence[dict], streams: int, duration_s: float) -> dict:
    """What the streams of a run cost the server tree, per stream and per picture delivered.

    `summary` is the sampler's (sample.py: `cpu_pct_core_mean`, `rss_mb_mean`, `handles_max`, `threads_max`); `viewers`
    are the probe's raw viewer records (their presented frames), `readers` the RTSP readers' results (`packets`)."""
    pictures = sum(len(v.get("frames") or []) for v in viewers) + sum(int(r.get("count") or 0) for r in readers)
    cpu = summary.get("cpu_pct_core_mean")
    n = max(1, streams)

    def per(value):
        return None if value is None else value / n

    return {
        "streams": streams,
        "pictures": pictures,
        "cpu_pct_core_per_stream": per(cpu),
        "rss_mb_per_stream": per(summary.get("rss_mb_mean")),
        "handles_per_stream": per(summary.get("handles_max")),
        "threads_per_stream": per(summary.get("threads_max")),
        # milliseconds of one core spent per picture delivered (None with no reader: a held stream delivers nothing)
        "cpu_ms_per_picture": (cpu / 100.0 * duration_s * 1000.0 / pictures) if cpu is not None and pictures else None,
    }


def _values(groups: Sequence[dict], key: str) -> list[float]:
    return [o[key] for g in groups for o in g.get("outages") or [] if o.get(key) is not None]


def run_figures(viewers: Sequence[dict], readers: Sequence[dict]) -> dict:
    """The run's figures (what report.py and tables.py print): means over every viewer and outage, the worst freeze,
    sums of errors and resets, and the same for the readers."""
    def mean(values):
        return sum(values) / len(values) if values else None

    firsts = [a["first_picture_ms"] for v in viewers for a in v.get("arrivals") or [] if a.get("first_picture_ms") is not None]
    asked = [a for v in viewers for a in v.get("arrivals") or []]
    freeze = _values(viewers, "freeze_max_ms")
    gap = _values(readers, "gap_max_ms")
    skews = _values(viewers, "av_after_ms")
    received = [v["received_mb"] for v in viewers if v.get("received_mb") is not None]
    return {
        "first_picture_ms": mean(firsts),
        "first_picture_max_ms": max(firsts) if firsts else None,
        "no_picture": (len(asked) - len(firsts)) if asked else None,
        "slate_first_ms": mean(_values(viewers, "slate_first_ms")),
        "back_ms": mean(_values(viewers, "back_ms")),
        "slate_pictures": mean(_values(viewers, "slate_pictures")),
        "other_pictures": mean(_values(viewers, "other_pictures")),
        "freeze_max_ms": max(freeze) if freeze else None,
        "repeated_pictures": mean(_values(viewers, "repeated_pictures")),
        "av_after_ms": max((abs(s) for s in skews), default=None),
        "received_mb": mean(received),
        "decoder_errors": sum(v.get("decoder_errors", 0) for v in viewers),
        "connection_resets": sum(v.get("connection_resets", 0) for v in viewers)
                             + sum(r.get("connection_resets", 0) for r in readers),
        "reader_packets_across": mean(_values(readers, "packets_across")),
        "reader_gap_max_ms": max(gap) if gap else None,
    }
