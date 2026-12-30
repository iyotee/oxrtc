"""The rows of the two-way audio scenarios (TW01-TW04) for bench/tables.py.

A run's `family` holds what the drivers in bench/families/talk_*.py recorded: one case per input and spelling (TW01), one per
speaker format (TW02), per-viewer gaps (TW03), four phases (TW04). A getter turns one run into one number, or into the reason it
has none: a play that put no sound at the camera says what the API answered ("codecs not matched" is go2rtc's row, not a hole).
MediaMTX has no run of these scenarios and its cells say why (family_rows.unsupported_cells).
"""

from __future__ import annotations

import talk_keys
from tables import HIGH, INFO, LOW, run_error

IDS = ("TW01", "TW02", "TW03", "TW04")


class Why(str):
    """A reason a cell has no figure (a plain value is a figure)."""


def getter(fn, missing: str = "no figure"):
    """`fn(family)` of a run as (value, None), or (None, why): a failed run, a case with no sound, a missing figure."""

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


def silent(case: dict) -> Why:
    """The cell of a case that put no sound at the camera: what the contender answered, or what the page was told."""
    answer = case.get("answer") or {}
    said = case.get("refused")
    if not said and answer and answer.get("status") != 200:
        said = (answer.get("body") or "").strip() or f"HTTP {answer.get('status')}"
    if not said and case.get("packets_sent"):  # TW02: the page is told nothing by go2rtc, it only sees its packets go
        said = f"the page sent {case['packets_sent']} packets and the server did not say why none reached the camera"
    return Why(f"no sound reached the camera: {said or 'the request was accepted and nothing was played'}")


def figure(case: dict, key: str):
    """A figure of a played case; a case with no sound is a Why."""
    figures = case.get("figures") or {}
    if not figures.get("played"):
        return silent(case)
    return figures.get(key)


def absolute(value):
    return value if isinstance(value, Why) or value is None else abs(value)


def play_rows(syn: dict, add) -> None:
    sid = "TW01"
    sample = next((r for runs in syn.get(sid, {}).values() for r in runs if r.get("scenario")), None)
    cfg = talk_keys.settings((sample or {}).get("scenario") or {})
    for spec in cfg.get("inputs", []):
        for spelling in cfg.get("spellings", []):
            case = f"{spec['name']}.{spelling}"
            at = f"{spec['name']} by {'POST /api/streams' if spelling == 'streams' else 'POST /api/ffmpeg'}"

            def c(fn, case=case):
                return lambda f: fn((f.get("cases") or {}).get(case) or Why("this case was not run"))

            add(sid, f"{at}: request to the first RTP packet at the camera", "ms", LOW, 0, getter(c(lambda x: figure(x, "start_ms"))))
            add(sid, f"{at}: pace against the audio clock (absolute)", "ppm", LOW, 0,
                getter(c(lambda x: absolute(figure(x, "pacing_ppm")))))
            add(sid, f"{at}: packets lost", "packets", LOW, 0, getter(c(lambda x: figure(x, "lost"))))
            add(sid, f"{at}: packets reordered", "packets", LOW, 0, getter(c(lambda x: figure(x, "reordered"))))
            add(sid, f"{at}: sound length error (absolute)", "%", LOW, 2, getter(c(lambda x: absolute(figure(x, "duration_error_pct")))))
            if spec["kind"] == "file":
                add(sid, f"{at}: tone signal to noise at the camera", "dB", HIGH, 1, getter(c(lambda x: figure(x, "tone_snr_db"))))
            add(sid, f"{at}: server tree CPU over the play", "% of one core", LOW, 1,
                getter(c(lambda x: (x.get("window") or {}).get("cpu_pct_core_mean"))))
            add(sid, f"{at}: server tree RSS over the play", "MiB", LOW, 1,
                getter(c(lambda x: (x.get("window") or {}).get("rss_mb_mean"))))
            add(sid, f"{at}: FFmpeg processes started", "processes", LOW, 0, getter(c(lambda x: x.get("ffmpeg_started"))))


def mic_rows(syn: dict, add) -> None:
    sid = "TW02"
    sample = next((r for runs in syn.get(sid, {}).values() for r in runs if r.get("scenario")), None)
    for mode in talk_keys.mic((sample or {}).get("scenario") or {}).get("modes", []):
        at = f"a camera that takes {mode.upper()}"

        def m(fn, mode=mode):
            return lambda f: fn((f.get("modes") or {}).get(mode) or Why("this mode was not run"))

        def latency(x, key):
            if not (x.get("figures") or {}).get("played"):
                return silent(x)
            return (x.get("latency") or {}).get(key)

        add(sid, f"{at}: microphone to camera latency (mean of the bursts; the page's own hearing to the camera's packet)", "ms",
            LOW, 0, getter(m(lambda x: latency(x, "mean_ms"))))
        add(sid, f"{at}: microphone to camera latency (first burst)", "ms", LOW, 0, getter(m(lambda x: latency(x, "first_ms"))))
        add(sid, f"{at}: bursts heard at the camera", "bursts", HIGH, 0, getter(m(lambda x: latency(x, "heard"))))
        add(sid, f"{at}: tone signal to noise inside the bursts at the camera", "dB", HIGH, 1,
            getter(m(lambda x: latency(x, "burst_snr_db"))))
        add(sid, f"{at}: packets lost", "packets", LOW, 0, getter(m(lambda x: figure(x, "lost"))))
        add(sid, f"{at}: server tree CPU", "% of one core", LOW, 1, getter(m(lambda x: (x.get("window") or {}).get("cpu_pct_core_mean"))))


def viewer_rows(syn: dict, add) -> None:
    sid = "TW03"

    def worst(key):
        return lambda f: max((v[key] for v in f["viewers"] if v.get(key) is not None), default=None)

    add(sid, "longest wait for a new picture before the talk (worst viewer)", "ms", INFO, 0, getter(worst("gap_before_ms")))
    add(sid, "longest wait for a new picture during the talk (worst viewer)", "ms", LOW, 0, getter(worst("gap_talk_ms")))
    add(sid, "longest wait for a new picture over the whole run (worst viewer)", "ms", LOW, 0, getter(worst("gap_all_ms")))
    add(sid, "viewers dropped (of 3)", "viewers", LOW, 0, getter(lambda f: sum(1 for v in f["viewers"] if v["dropped"])))
    add(sid, "sound reached the camera", "", HIGH, 0, getter(lambda f: 1 if f["talk"]["sounded"] else 0))
    add(sid, "camera connections before the talk", "connections", INFO, 0, getter(lambda f: f["camera_connections"]["before"]))
    add(sid, "camera connections during the talk", "connections", LOW, 0, getter(lambda f: f["camera_connections"]["during"]))
    add(sid, "camera sessions opened in all", "sessions", LOW, 0, getter(lambda f: f["camera_connections"]["sessions"]))
    add(sid, "server tree CPU before the talk", "% of one core", LOW, 1, getter(lambda f: f["window_before"]["cpu_pct_core_mean"]))
    add(sid, "server tree CPU during the talk", "% of one core", LOW, 1, getter(lambda f: f["window_talk"]["cpu_pct_core_mean"]))


def hostile_rows(syn: dict, add) -> None:
    sid = "TW04"

    def phase(name, fn):
        def read(f):
            p = f["phases"][name]
            try:
                return fn(p)
            except KeyError:
                if p.get("error"):  # the phase could not be made (go2rtc's RTSP server offers no back channel)
                    return Why(f"{name}: {p['error']}")
                raise

        return read

    add(sid, "the server is alive at the end", "", HIGH, 0, getter(lambda f: 1 if f["alive"] else 0))
    add(sid, "takeover: plays answered 200 (of 8)", "plays", INFO, 0, getter(phase("takeover", lambda p: p["statuses"].get("200", p["statuses"].get(200, 0)))))
    add(sid, "takeover: the most plays the camera heard at once", "plays", LOW, 0, getter(phase("takeover", lambda p: p["concurrent_plays"])))
    add(sid, "flood: sound that reached the camera, in times real time (sent at 20)", "x", LOW, 2,
        getter(phase("flood", lambda p: p["received_x_real_time"])))
    add(sid, "flood: the server is alive", "", HIGH, 0, getter(phase("flood", lambda p: 1 if p["alive"] else 0)))
    add(sid, "requests: latency P95", "ms", LOW, 0, getter(phase("requests", lambda p: p["latency_p95_ms"])))
    add(sid, "requests: latency, slowest", "ms", LOW, 0, getter(phase("requests", lambda p: p["latency_max_ms"])))
    add(sid, "requests: answered 200", "requests", INFO, 0, getter(phase("requests", lambda p: p["statuses"].get("200", p["statuses"].get(200, 0)))))
    add(sid, "requests: refused or failed", "requests", INFO, 0,
        getter(phase("requests", lambda p: sum(n for s, n in p["statuses"].items() if str(s) != "200"))))
    add(sid, "stuck camera: the API's slowest answer meanwhile", "ms", LOW, 0, getter(phase("stuck", lambda p: p["api_max_ms"])))
    add(sid, "stuck camera: API calls not answered", "calls", LOW, 0, getter(phase("stuck", lambda p: p["api_unanswered"])))
    add(sid, "stuck camera: the other camera still played", "", HIGH, 0, getter(phase("stuck", lambda p: 1 if p["other_camera_played"] else 0)))
    add(sid, "memory at the end minus memory at the start", "MiB", LOW, 1,
        getter(lambda f: f["tree_end"]["rss_mb"] - f["tree_start"]["rss_mb"]))
    add(sid, "handles at the end minus handles at the start", "handles", LOW, 0,
        getter(lambda f: f["tree_end"]["handles"] - f["tree_start"]["handles"]))
    add(sid, "server tree RSS (max over the run)", "MiB", LOW, 1, getter(lambda f: f["window"]["rss_mb_max"]))
    add(sid, "server tree threads (max over the run)", "threads", INFO, 0, getter(lambda f: f["window"]["threads_max"]))


def rows(syn: dict, add) -> None:
    """The rows of every TW scenario in `syn` (scenario -> contender -> runs); `add` is family_rows.rows_families's."""
    if "TW01" in syn:
        play_rows(syn, add)
    if "TW02" in syn:
        mic_rows(syn, add)
    if "TW03" in syn:
        viewer_rows(syn, add)
    if "TW04" in syn:
        hostile_rows(syn, add)
