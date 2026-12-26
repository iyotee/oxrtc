"""The rows of the recording scenarios (REC1, REC1T, REC2, REC3, REC4, REC5, S02; PLAN-F19-REC.md F19B2) for tables.py.

The columns are the three the tables have (go2rtc, oxrtc, MediaMTX). go2rtc has no recorder: its column of a recording
scenario is the FFmpeg segment muxer run beside it (servers/ffmpeg_seg.py, the form its operators record in), whose runs
are named `go2rtc_ffmpeg`; where a scenario reads a tree through a playback route, go2rtc has none and its cells say so.

Every getter is a pure function of the run's JSON (work.py's rule): a run that failed, or began on a saturated machine,
gives no figure to any row (work.run_error). A figure a contender could not produce is a cell with its reason.
"""

from __future__ import annotations

import work

LOW, HIGH, INFO = True, False, None
SCENARIOS = ("REC1", "REC1T", "REC2", "REC3", "REC4", "REC4S", "REC5", "S02")
#: The column go2rtc's cells are read from: the FFmpeg-copy contender's runs.
GO2RTC_RUNS = ("go2rtc_ffmpeg", "go2rtc")


def getter(read, reason: str = "no figure"):
    """(value, reason) of a run: `read(run)` is None when the run has no such figure."""

    def get(run: dict):
        err = work.run_error(run)
        if err:
            return None, err
        value = read(run)
        return (value, None) if value is not None else (None, reason)

    return get


def _summary(key: str):
    return lambda run: (run.get("summary") or {}).get(key)


def _rec(key: str):
    return lambda run: (run.get("record") or {}).get(key)


def _audit(run: dict) -> dict:
    return (run.get("record") or {}).get("audit") or {}


def of_run(run: dict) -> float | None:
    """Pictures recorded over every picture the cameras made in the run's whole length (a recorder that starts late, or
    stops early, is charged for it: the ratio below only counts between the first and the last picture it holds)."""
    audit = _audit(run)
    profile, scenario = run.get("profile") or {}, run.get("scenario") or {}
    try:
        fps = eval_fps(profile.get("fps"))
        cams = (scenario.get("cameras") or {}).get("count") or 1
    except (ValueError, ZeroDivisionError):
        return None
    seconds = run.get("duration_s")
    if audit.get("frames") is None or not seconds or not fps:
        return None
    return audit["frames"] / (fps * seconds * cams)


def eval_fps(value) -> float:
    """A frame rate as the profile writes it: "25" or "100/7"."""
    text = str(value)
    if "/" in text:
        num, den = text.split("/", 1)
        return float(num) / float(den)
    return float(text)


def lag(key: str):
    return lambda run: (work.durability_lag(run) or {}).get(key)


def seg_error(key: str):
    return lambda run: (work.record_segment_length_error_s(run) or {}).get(key)


def ratio_pct(run: dict) -> float | None:
    ratio = _audit(run).get("ratio")
    return None if ratio is None else 100.0 * ratio


def of_run_pct(run: dict) -> float | None:
    value = of_run(run)
    return None if value is None else 100.0 * value


def mib_per_bit(run: dict) -> float | None:
    return work.record_bytes_per_source_bit(run)


COST = (
    ("tree CPU", "% of one core", LOW, 2, _summary("cpu_pct_core_mean")),
    ("tree RSS (mean)", "MiB", LOW, 1, _summary("rss_mb_mean")),
    ("tree private bytes (mean)", "MiB", LOW, 1, _summary("private_mb_mean")),
    ("handles (max)", "count", LOW, 0, _summary("handles_max")),
    ("threads (max)", "count", LOW, 0, _summary("threads_max")),
    ("bytes written a second", "B/s", INFO, 0, _summary("write_bytes_per_s")),
    ("write operations a second", "ops/s", LOW, 1, _summary("write_ops_per_s")),
    ("bytes on disk per source bit", "bytes/bit", INFO, 3, mib_per_bit),
    ("first file's delay", "s", LOW, 2, work.record_first_file_delay_s),
    ("segment length error (mean)", "s", LOW, 3, seg_error("mean_s")),
    ("segment length error (max)", "s", LOW, 3, seg_error("max_s")),
    ("pictures recorded over pictures made, first to last held", "%", HIGH, 2, ratio_pct),
    ("pictures recorded over pictures made in the whole run", "%", HIGH, 1, of_run_pct),
    ("durability lag (mean)", "s", LOW, 2, lag("mean_s")),
    ("durability lag (P95)", "s", LOW, 2, lag("p95_s")),
    ("durability lag (max)", "s", LOW, 2, lag("max_s")),
)


def _playback(run: dict) -> dict:
    return (run.get("rec") or {}).get("playback") or {}


def _mean(values) -> float | None:
    values = [v for v in values if v is not None]
    return sum(values) / len(values) if values else None


def _window(run: dict, key: str, fn):
    """`fn` over the samples taken while the concurrent gets ran (the windows are on the samples' own clock)."""
    windows = _playback(run).get("windows") or []
    values = [s[key] for lo, hi in windows for s in run.get("samples") or []
              if lo <= s.get("t", -1) <= hi and s.get(key) is not None]
    return fn(values) if values else None


def _batches(run: dict, key: str):
    return _mean(b.get(key) for b in _playback(run).get("batches") or [])


def _median(values):
    values = sorted(v for v in values if v is not None)
    return values[len(values) // 2] if values else None


PLAYBACK = (
    ("list, cold (first after start)", "s", LOW, 4, lambda r: (_playback(r).get("cold_list") or {}).get("seconds")),
    ("list, warm (median of twenty)", "ms", LOW, 2,
     lambda r: None if not _playback(r).get("warm_list_s") else 1000 * _median(_playback(r)["warm_list_s"])),
    ("get, first byte of 10 minutes from the start", "ms", LOW, 1,
     lambda r: None if not _playback(r).get("ttfb_start_s") else 1000 * _mean(_playback(r)["ttfb_start_s"])),
    ("get, first byte of 10 minutes from the middle", "ms", LOW, 1,
     lambda r: None if not _playback(r).get("ttfb_middle_s") else 1000 * _mean(_playback(r)["ttfb_middle_s"])),
    ("eight gets at once: bytes a second", "MiB/s", HIGH, 1,
     lambda r: None if _batches(r, "bytes_per_s") is None else _batches(r, "bytes_per_s") / 2**20),
    ("eight gets at once: gets that failed", "count", LOW, 0,
     lambda r: sum(1 for b in _playback(r).get("batches") or [] if not b.get("ok"))),
    ("tree CPU while eight gets run", "% of one core", LOW, 1, lambda r: _window(r, "cpu_pct_core", _mean)),
    ("tree RSS while eight gets run (max)", "MiB", LOW, 1, lambda r: _window(r, "rss_mb", max)),
)


def _crash(run: dict) -> dict:
    return ((run.get("rec") or {}).get("crash") or {}).get("summary") or {}


def _crash_of(key: str, scale: float = 1.0):
    return lambda run: None if _crash(run).get(key) is None else scale * _crash(run)[key]


CRASH = (
    ("files FFmpeg opens after a kill (of the kills)", "count", HIGH, 1, _crash_of("files_valid")),
    ("files FFmpeg opens without a word (of the kills)", "count", HIGH, 1, _crash_of("files_clean")),
    ("data lost at a kill (mean)", "s", LOW, 2, _crash_of("lost_s_mean")),
    ("data lost at a kill (worst)", "s", LOW, 2, _crash_of("lost_s_max")),
    ("time to write again after a restart (mean)", "s", LOW, 2, _crash_of("resume_s_mean")),
    ("time to write again after a restart (worst)", "s", LOW, 2, _crash_of("resume_s_max")),
    ("time to list the 1000-segment store after a restart (mean)", "s", LOW, 2, _crash_of("list_s_mean")),
    ("time to list the 1000-segment store after a restart (worst)", "s", LOW, 2, _crash_of("list_s_max")),
)


def retention(run: dict) -> dict | None:
    """The deletions of a retention run: how old, against the age asked, each file was when it went."""
    asked = ((run.get("scenario") or {}).get("record") or {}).get("delete_after_s")
    series = run.get("record_durability") or []
    deleted = run.get("record_deleted")
    if asked is None or not series or deleted is None:
        return None
    over = [d["deleted_at"] - d["mtime"] - asked for d in deleted]
    files = [s["files"] for s in series if s.get("files") is not None]
    return {"deleted": len(deleted), "over_mean_s": _mean(over), "over_max_s": max(over) if over else None,
            "files_max": max(files) if files else None, "files_end": files[-1] if files else None,
            "bytes_max": max((s.get("bytes") or 0) for s in series)}


def _ret(key: str, scale: float = 1.0):
    return lambda run: None if (retention(run) or {}).get(key) is None else scale * retention(run)[key]


RETENTION = (
    ("files held (max)", "count", LOW, 0, _ret("files_max")),
    ("files held at the end", "count", LOW, 0, _ret("files_end")),
    ("files deleted", "count", HIGH, 0, _ret("deleted")),
    ("age of a deleted file past the asked age (mean)", "s", LOW, 2, _ret("over_mean_s")),
    ("age of a deleted file past the asked age (worst)", "s", LOW, 2, _ret("over_max_s")),
    ("bytes on disk (max)", "MiB", LOW, 2, _ret("bytes_max", 1 / 2**20)),
    ("tree CPU", "% of one core", LOW, 2, _summary("cpu_pct_core_mean")),
)


def _disk(run: dict) -> dict:
    return (run.get("rec") or {}).get("disk") or {}


DISK = (
    ("server still running at the end", "1 = yes", HIGH, 0, lambda r: None if "alive_at_end" not in _disk(r) else int(bool(_disk(r)["alive_at_end"]))),
    ("volume filled after", "s", INFO, 1, lambda r: _disk(r).get("full_at_s")),
    ("space left free (min)", "MiB", HIGH, 2, lambda r: _disk(r).get("min_free_mib")),
    ("log lines a second after it filled", "lines/s", LOW, 2, lambda r: _disk(r).get("log_lines_per_s_after_full")),
    ("tree CPU after it filled", "% of one core", LOW, 2, lambda r: _disk(r).get("cpu_pct_core_after_full")),
)


def _probes(run: dict) -> list[dict]:
    return (run.get("rec") or {}).get("probes") or []


def _answered(run: dict) -> float | None:
    probes = _probes(run)
    if not probes:
        return None
    return 100.0 * sum(1 for p in probes if p.get("list_ok") and p.get("get_ok")) / len(probes)


SOAK = (
    ("list and get answered", "% of the probes", HIGH, 1, _answered),
    ("list latency (worst)", "ms", LOW, 1, lambda r: _worst(r, "list_s")),
    ("get first byte (worst)", "ms", LOW, 1, lambda r: _worst(r, "ttfb_s")),
    ("files held (max)", "count", LOW, 0, _ret("files_max")),
    ("bytes on disk (max)", "MiB", LOW, 1, _ret("bytes_max", 1 / 2**20)),
    ("tree RSS (max)", "MiB", LOW, 1, _summary("rss_mb_max")),
    ("handles (max)", "count", LOW, 0, _summary("handles_max")),
    ("threads (max)", "count", LOW, 0, _summary("threads_max")),
)


def _worst(run: dict, key: str) -> float | None:
    values = [p[key] for p in _probes(run) if p.get(key) is not None]
    return 1000 * max(values) if values else None


GROUPS = {"REC1": COST, "REC1T": COST, "REC2": PLAYBACK, "REC3": CRASH, "REC4": RETENTION, "REC4S": RETENTION, "REC5": DISK, "S02": SOAK}

def runs_of(syn: dict, sid: str, name: str) -> list[dict]:
    """The runs of a column: go2rtc's is the FFmpeg-copy contender's."""
    if name == "go2rtc":
        return [r for key in GO2RTC_RUNS for r in syn.get(sid, {}).get(key, [])]
    return syn.get(sid, {}).get(name, [])


def rows(syn: dict[str, dict[str, list[dict]]], tables) -> list:
    """Every row of every recording scenario `syn` holds."""
    out = []
    for sid in SCENARIOS:
        if sid not in syn:
            continue
        for label, unit, lower, digits, read in GROUPS[sid]:
            row = tables.Row("synthetic", sid, "", label, unit, lower, digits)
            for name, _ in tables.CONTENDERS:
                row.per_run[name] = [getter(read)(run) for run in runs_of(syn, sid, name)]
            # a figure no contender produced is no row (REC5 where nothing could mount a volume); one a contender
            # lacks stays: that blank is the row
            if any(v is not None for runs in row.per_run.values() for v, _ in runs):
                out.append(row)
    return out


def unsupported_cells(syn: dict, adapter) -> dict[str, dict[str, str]]:
    """scenario -> contender -> what it lacks altogether, for the cells of a contender with no run of the scenario."""
    out: dict[str, dict[str, str]] = {}
    for sid in SCENARIOS:
        if sid not in syn:
            continue
        sample = next((r for runs in syn[sid].values() for r in runs if r.get("scenario")), None) or {}
        data = sample.get("scenario") or {}
        for name in ("go2rtc", "oxrtc", "mediamtx"):
            if runs_of(syn, sid, name):
                continue
            needs = []
            if data.get("record_tree") is not None or data.get("playback") is True:
                needs.append("playback")
            if data.get("record") is not None:
                needs.append("record")
            without = adapter("go2rtc" if name == "go2rtc" else name).without
            why = next((without[f] for f in needs if f in without), None)
            if why:
                out.setdefault(sid, {})[name] = why
    return out

