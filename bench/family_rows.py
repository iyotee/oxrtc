"""The rows of the family scenarios (H, M, J, O) for bench/tables.py.

Each scenario's runs carry `family` (what the driver in bench/families/ recorded); a getter turns one run into
one value (or None with a reason), a row is one metric x its contenders' per-run values, and tables.py gives
them its verdicts. A server with no such output has no run: `unsupported_cells` says why, from its adapter.
"""

from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import tables  # noqa: E402
from tables import CONTENDERS, HIGH, INFO, LOW, Row, run_error  # noqa: E402

FAMILY_SCENARIOS = ("H01", "H02", "H03", "M01", "M02", "M03", "J01", "J02", "O01", "O02", "O03", "X01",
                    "OV01", "OV02", "OV03", "TW01", "TW02", "TW03", "TW04")


def _mean(values):
    values = [v for v in values if v is not None]
    return sum(values) / len(values) if values else None


def _p95(values):
    values = sorted(v for v in values if v is not None)
    return values[min(len(values) - 1, int(0.95 * (len(values) - 1) + 0.5))] if values else None


def getter(fn, missing: str = "no figure"):
    """A run's value from `fn(run["family"], run)`; a failed run, or a figure the driver did not make, says why."""

    def get(run: dict):
        err = run_error(run)
        if err:
            return None, err
        family = run.get("family") or {}
        try:
            value = fn(family, run)
        except (KeyError, TypeError, IndexError, ZeroDivisionError, AttributeError):
            value = None
        if value is None:
            return None, missing
        return float(value), None

    return get


def variant_getter(variant: str, fn):
    """A figure of one HLS variant; a variant the server does not serve is "unsupported: <why>", and one the player
    never got a picture of has no figure at all (not even its CPU: it did no work), with the player's errors."""

    def get(run: dict):
        family = run.get("family") or {}
        if run_error(run) is None:
            if variant in (family.get("unsupported") or {}):
                return None, f"unsupported: {family['unsupported'][variant]}"
            played = (family.get("variants") or {}).get(variant)
            if played is not None and played.get("first_picture_ms") is None:
                errors = sorted(set(played.get("errors") or []))
                return None, "no picture" + (f": {', '.join(errors)}" if errors else "")
        return getter(lambda f, r: fn(f["variants"][variant]), f"no {variant} figure")(run)

    return get


def rows_families(syn: dict[str, dict[str, list[dict]]]) -> list[Row]:
    rows: list[Row] = []

    def add(sid, label, unit, lower, digits, get):
        row = Row("synthetic", sid, "", label, unit, lower, digits)
        for name, _ in CONTENDERS:
            row.per_run[name] = [get(run) for run in syn.get(sid, {}).get(name, [])]
        rows.append(row)

    def cpu_rows(sid, prefix, window):
        """Tree, server and FFmpeg-children CPU and the tree's RSS of a window (`window` reads it from a family)."""
        for key, label in (("cpu_pct_core_mean", "server tree CPU"), ("cpu_server_pct_core_mean", "server process CPU"),
                           ("cpu_children_pct_core_mean", "its FFmpeg children's CPU")):
            add(sid, f"{prefix}{label}", "% of one core", LOW if key == "cpu_pct_core_mean" else INFO, 1,
                getter(lambda f, r, key=key: window(f).get(key)))
        add(sid, f"{prefix}server tree RSS", "MiB", LOW, 1, getter(lambda f, r: window(f).get("rss_mb_mean")))

    if "H01" in syn:
        for v, title in (("fmp4", "Low-Latency fMP4"), ("ts", "MPEG-TS")):
            add("H01", f"{title}: latency (mean)", "ms", LOW, 0, variant_getter(v, lambda p: p["latency_ms"]["mean"]))
            add("H01", f"{title}: latency (P95)", "ms", LOW, 0, variant_getter(v, lambda p: p["latency_ms"]["p95"]))
            add("H01", f"{title}: first picture", "ms", LOW, 0, variant_getter(v, lambda p: p["first_picture_ms"]))
            add("H01", f"{title}: frames dropped (browser)", "frames", LOW, 1, variant_getter(v, lambda p: p["dropped"]))
            add("H01", f"{title}: server tree CPU", "% of one core", LOW, 1,
                variant_getter(v, lambda p: p["cpu"]["cpu_pct_core_mean"]))
            add("H01", f"{title}: server tree RSS", "MiB", LOW, 1, variant_getter(v, lambda p: p["cpu"]["rss_mb_mean"]))
        add("H01", "DASH (dash.js, oxrtc only): latency (mean)", "ms", INFO, 0,
            variant_getter("dash", lambda p: p["latency_ms"]["mean"]))
        add("H01", "DASH (dash.js, oxrtc only): first picture", "ms", INFO, 0,
            variant_getter("dash", lambda p: p["first_picture_ms"]))
    if "H02" in syn:
        def pictures(f):
            return [r.get("first_picture_ms") for r in f["readers"]]

        add("H02", "cold first picture (mean of the readers)", "ms", LOW, 0, getter(lambda f, r: _mean(pictures(f))))
        add("H02", "cold first picture (P95 of the readers)", "ms", LOW, 0, getter(lambda f, r: _p95(pictures(f))))
        add("H02", "cold first picture (the slowest reader)", "ms", LOW, 0,
            getter(lambda f, r: max(v for v in pictures(f) if v is not None)))
        add("H02", "readers without a picture", "readers", LOW, 1,
            getter(lambda f, r: sum(1 for v in pictures(f) if v is None)))
    if "H03" in syn:
        add("H03", "readers served (of 100)", "readers", HIGH, 1, getter(lambda f, r: f["served"]))
        cpu_rows("H03", "100 readers: ", lambda f: f["window"])
        add("H03", "100 readers: server tree RSS (max)", "MiB", LOW, 1, getter(lambda f, r: f["window"]["rss_mb_max"]))
        add("H03", "100 readers: tree CPU per reader", "ms of one core a second", INFO, 2,
            getter(lambda f, r: 10.0 * f["window"]["cpu_pct_core_mean"] / f["served"]))
        add("H03", "segments each reader received", "segments", INFO, 1, getter(lambda f, r: f["segments_per_reader"]))
        add("H03", "bytes each reader received", "MiB", INFO, 2, getter(lambda f, r: f["mb_per_reader"]))
        add("H03", "first segment (mean of the readers)", "ms", INFO, 0, getter(lambda f, r: _mean(f["first_segment_ms"])))
    if "M03" in syn:
        for sound, title in (("flac", "A-law made FLAC"), ("opus", "Opus")):
            def starts(f, sound=sound):
                return [r.get("first_picture_ms") for r in f["readers"] if r.get("sound") == sound]

            add("M03", f"MSE cold, H.264 with {title}: first picture (mean)", "ms", LOW, 0,
                getter(lambda f, r, starts=starts: _mean(starts(f))))
            add("M03", f"MSE cold, H.264 with {title}: first picture (P95)", "ms", LOW, 0,
                getter(lambda f, r, starts=starts: _p95(starts(f))))
            add("M03", f"MSE cold, H.264 with {title}: the slowest start", "ms", LOW, 0,
                getter(lambda f, r, starts=starts: max(v for v in starts(f) if v is not None)))
        add("M03", "MSE cold: readers without a picture (of 20)", "readers", LOW, 1,
            getter(lambda f, r: sum(1 for x in f["readers"] if x.get("first_picture_ms") is None)))
    for sid in ("M01", "M02"):
        if sid not in syn:
            continue
        sample = next((r for runs in syn[sid].values() for r in runs if r.get("scenario")), None)
        cases = [c["name"] for c in ((sample or {}).get("scenario", {}).get("family") or {}).get("cases", [])]
        for case in cases:
            def figure(key, sub=None, case=case):
                return lambda f, r: (f["cases"][case][key] if sub is None else f["cases"][case][key][sub])

            add(sid, f"{case}: first picture, cold", "ms", LOW, 0, getter(figure("cold", "first_picture_ms")))
            add(sid, f"{case}: first picture, joining a running stream", "ms", LOW, 0, getter(figure("join", "first_picture_ms")))
            add(sid, f"{case}: latency (mean)", "ms", LOW, 0, getter(lambda f, r, case=case: f["cases"][case]["cold"]["latency_ms"]["mean"]))
            add(sid, f"{case}: latency (P95)", "ms", LOW, 0, getter(lambda f, r, case=case: f["cases"][case]["cold"]["latency_ms"]["p95"]))
            add(sid, f"{case}: frames dropped (browser)", "frames", LOW, 1, getter(figure("cold", "dropped")))
            add(sid, f"{case}: sound decoded (browser, last 6 s)", "KiB", INFO, 1,
                getter(lambda f, r, case=case: f["cases"][case]["cold"]["audio_bytes"] / 1024))
            cpu_rows(sid, f"{case}, one viewer: ", lambda f, case=case: f["cases"][case]["cpu"])
            add(sid, f"{case}, two viewers: server tree CPU", "% of one core", LOW, 1,
                getter(lambda f, r, case=case: f["cases"][case]["cpu_two"]["cpu_pct_core_mean"]))
    if "J01" in syn:
        add("J01", "Motion JPEG in a browser <img>: latency (mean)", "ms", LOW, 0, getter(lambda f, r: f["img"]["latency_ms"]["mean"]))
        add("J01", "Motion JPEG in a browser <img>: first picture", "ms", LOW, 0, getter(lambda f, r: f["img"]["first_picture_ms"]))
        for n in (1, 5, 10):
            key = str(n)
            who = f"{n} reader{'s' if n > 1 else ''}"
            add("J01", f"{who}: readers with a picture", "readers", HIGH, 1, getter(lambda f, r, key=key: f["phases"][key]["with_a_picture"]))
            add("J01", f"{who}: first picture (mean)", "ms", LOW, 0, getter(lambda f, r, key=key: _mean(f["phases"][key]["first_picture_ms"])))
            add("J01", f"{who}: pictures a second a reader", "pictures/s", HIGH, 2,
                getter(lambda f, r, key=key: _mean(f["phases"][key]["pictures_per_s"])))
            cpu_rows("J01", f"{who}: ", lambda f, key=key: f["phases"][key]["window"])
    if "J02" in syn:
        def times(f, v):
            return [r["time_ms"] for r in f["variants"][v] if r.get("status") == 200 and r.get("bytes")]

        def ages(f, v):
            return [r["age_ms"] for r in f["variants"][v] if r.get("status") == 200 and r.get("age_ms") is not None]

        def missed(f, v):
            return sum(1 for x in f["variants"][v] if not (x.get("status") == 200 and x.get("bytes")))

        def only_oxrtc(v, fn):
            """A figure of one variant; a server without it (go2rtc takes every still at the next keyframe: its default
            is that policy) says so instead of failing."""

            def get(run: dict):
                family = run.get("family") or {}
                if run_error(run) is None and v not in (family.get("variants") or {}):
                    return None, "unsupported: this server has no such variant (go2rtc's frame.jpeg waits for the next keyframe)"
                return getter(lambda f, r: fn(f, v))(run)

            return get

        for v, title, lower in (("default", "frame.jpeg", LOW), ("next", "frame.jpeg?start=next (oxrtc only)", INFO)):
            for what, fn, unit in (("time to the picture (mean)", lambda f, v: _mean(times(f, v)), "ms"),
                                   ("time to the picture (P95)", lambda f, v: _p95(times(f, v)), "ms"),
                                   ("the picture's age when it arrived (mean)", lambda f, v: _mean(ages(f, v)), "ms"),
                                   ("the picture's age when it arrived (P95)", lambda f, v: _p95(ages(f, v)), "ms"),
                                   ("requests not answered with a picture (of 20)", missed, "requests")):
                add("J02", f"{title}: {what}", unit, lower, 1 if unit == "requests" else 0, only_oxrtc(v, fn))
        # The same freshness on both sides: oxrtc answers from the next keyframe with start=next, as go2rtc does by
        # default, so these rows judge oxrtc's start=next against go2rtc's frame.jpeg (the default policies differ:
        # D60, the owner's answer 7 of 2026-11-30).
        for what, fn in (("time to the picture (mean)", lambda f, v: _mean(times(f, v))),
                         ("the picture's age when it arrived (mean)", lambda f, v: _mean(ages(f, v)))):
            row = Row("synthetic", "J02", "", f"frame.jpeg of the next keyframe (oxrtc: start=next; go2rtc: its default): {what}",
                      "ms", LOW, 0)
            for name, _ in CONTENDERS:
                variant = "next" if name == "oxrtc" else "default"
                row.per_run[name] = [only_oxrtc(variant, fn)(run) for run in syn.get("J02", {}).get(name, [])]
            rows.append(row)
    if "O01" in syn:
        add("O01", "start-up to a 200 on the API (mean of 5 starts)", "ms", LOW, 0, getter(lambda f, r: _mean(f["api_ms"])))
        add("O01", "start-up to the first RTSP DESCRIBE answered (mean of 5 starts)", "ms", LOW, 0,
            getter(lambda f, r: _mean(f["describe_ms"])))
        add("O01", "binary size", "MiB", INFO, 1, getter(lambda f, r: f["binary_mb"]))
    if "O02" in syn:
        for n in (0, 10, 100):
            add("O02", f"{n} idle streams: server tree RSS", "MiB", LOW, 1, getter(lambda f, r, n=n: f["sizes"][str(n)]["rss_mb"]))
        for n in (0, 100):
            add("O02", f"{n} idle streams: threads", "threads", INFO, 0, getter(lambda f, r, n=n: f["sizes"][str(n)]["threads_max"]))
            add("O02", f"{n} idle streams: handles", "handles", INFO, 0, getter(lambda f, r, n=n: f["sizes"][str(n)]["handles_max"]))
    if "O03" in syn:
        add("O03", "readers that played (of 1000)", "readers", HIGH, 0, getter(lambda f, r: f["played"]))
        cpu_rows("O03", "1000 readers: ", lambda f: f["window"])
        add("O03", "1000 readers: server tree RSS (max)", "MiB", LOW, 1, getter(lambda f, r: f["window"]["rss_mb_max"]))
        add("O03", "pictures delivered to the readers (one window for all)", "pictures", HIGH, 0,
            getter(lambda f, r: f["pictures"]))
        add("O03", "RTP packets received (each server packetises as it likes)", "packets", INFO, 0,
            getter(lambda f, r: f["packets"]))
        add("O03", "RTP packets lost (gaps in the sequence numbers)", "packets", LOW, 0, getter(lambda f, r: f["lost"]))
        add("O03", "readers that received under 90 % of the median reader's pictures", "readers", LOW, 0, getter(lambda f, r: f["short"]))
        add("O03", "first packet (mean of the readers)", "ms", INFO, 0, getter(lambda f, r: _mean(f["first_packet_ms"])))
    if "X01" in syn:
        import family_rows_x01

        family_rows_x01.rows(syn, add)
    import onvif_rows

    onvif_rows.rows(syn, add)
    import talk_rows

    talk_rows.rows(syn, add)
    return rows


def unsupported_cells(by_sid: dict[str, dict[str, list[dict]]]) -> dict[str, dict[str, str]]:
    """scenario -> contender -> why it has no such output, for the family scenarios that no run of it covers."""
    import run as runner

    out: dict[str, dict[str, str]] = {}
    for sid in FAMILY_SCENARIOS:
        runs = by_sid.get(sid) or {}
        sample = next((r for rs in runs.values() for r in rs if r.get("scenario")), None)
        if not sample:
            continue
        for name, _ in CONTENDERS:
            if runs.get(name):
                continue
            try:
                why = runner.family_unsupported(sample["scenario"], runner.adapter(name))
            except SystemExit:
                continue
            if why:
                out.setdefault(sid, {})[name] = why
    return out
