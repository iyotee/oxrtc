"""The rows of the HLS-origin scenarios (HS01 to HS08, hls_keys.py) for tables.py and its scoreboard.

The three columns are go2rtc, oxrtc and MediaMTX, each mode against its peer (the owner, 2026-11-20):

- the **native** rows: oxrtc's own HLS reader against MediaMTX's (on demand, as oxrtc's is) and against go2rtc
  **at its best**: of its own reader and its `ffmpeg:` path, the one that does better on that row (the label says
  when it is the `ffmpeg:` one; go2rtc's README advises it, and on fMP4 it is the only one);
- the **`ffmpeg:`** rows: oxrtc's `ffmpeg:` source against go2rtc's (MediaMTX has no such path for a source);
- one row of information: the first frame with MediaMTX's source connected all the time, which oxrtc's and
  go2rtc's, started by the viewer, are not.

`tables` is tables.py's module, passed in (it imports this one, and may run as `__main__`).
"""

from __future__ import annotations

import hls_keys
import work

#: (report.run_metrics key, label, unit, lower is better, digits)
METRICS = (
    ("latency_ms_mean", "glass-to-glass latency (mean)", "ms", True, 1),
    ("latency_ms_p95", "glass-to-glass latency (P95)", "ms", True, 1),
    ("first_frame_ms", "cold first frame (the source starts for the viewer)", "ms", True, 0),
    ("presented_fps", "frames presented", "fps", False, 2),
    ("frames_dropped", "frames dropped (browser)", "frames", True, 1),
    ("freezes", "freezes (browser)", "count", True, 1),
    ("cpu_pct_core", "server tree CPU", "% of one core", True, 2),
    ("rss_mb", "server tree RSS (mean)", "MiB", True, 1),
    ("rss_mb_max", "server tree RSS (max)", "MiB", True, 1),
)
NO_FFMPEG_PATH = "unsupported: MediaMTX 1.21.3 reads an HLS source with its own reader only"


def requests_per_second(run: dict) -> tuple[float | None, str | None]:
    """What the server asked of the origin during the measured window, a second (the origin's own log)."""
    if run.get("status") != "ok":
        return None, run.get("error") or "run failed"
    requests = (run.get("hls_origin") or {}).get("requests")
    if requests is None:
        return None, "the origin keeps no request log"
    return requests.get("per_second"), None


def _mean(values: list[tuple[float | None, str | None]]) -> float | None:
    got = [v for v, _ in values if v is not None]
    return sum(got) / len(got) if got else None


def best_of(native: list, ffmpeg: list, lower: bool) -> tuple[list, str]:
    """go2rtc at its best on one row: the per-run values of its reader or of its `ffmpeg:` path, and which."""
    a, b = _mean(native), _mean(ffmpeg)
    if b is None or (a is not None and (a <= b if lower else a >= b)):
        return (native, "") if a is not None or not ffmpeg else (ffmpeg, "ffmpeg:")
    return ffmpeg, "ffmpeg:"


def rows(syn: dict[str, dict[str, list[dict]]], tables) -> list:
    out: list = []
    for sid in sorted(syn):
        if not any(hls_keys.is_hls(r.get("scenario") or {}) for runs in syn[sid].values() for r in runs):
            continue
        by_server = syn[sid]
        metrics = [(label, unit, lower, digits, tables.synthetic_metric(key))
                   for key, label, unit, lower, digits in METRICS]
        metrics.append(("requests at the origin", "per s", True, 2, requests_per_second))
        metrics.insert(7, ("server tree CPU per delivered frame", "ms of one core", True, 3,
                           work.cpu_per_frame("cpu_pct_core_mean")))

        def values(name, getter, group=by_server):
            return [getter(run) for run in group.get(name, [])]

        def add(label, unit, lower, digits, per_run, scenario=sid):
            if any(v is not None for runs in per_run.values() for v, _ in runs):
                out.append(tables.Row("synthetic", scenario, "", label, unit, lower, digits, per_run=per_run))

        for label, unit, lower, digits, getter in metrics:
            go2rtc, path = best_of(values("go2rtc", getter), values("go2rtc_ffmpeg", getter), lower)
            add(f"{label} (go2rtc through {path})" if path else label, unit, lower, digits,
                {"go2rtc": go2rtc, "oxrtc": values("oxrtc", getter), "mediamtx": values("mediamtx", getter)})
        for label, unit, lower, digits, getter in metrics:
            ours, theirs = values("oxrtc_ffmpeg", getter), values("go2rtc_ffmpeg", getter)
            if ours:
                add(f"through ffmpeg:, {label}", unit, lower, digits,
                    {"go2rtc": theirs, "oxrtc": ours, "mediamtx": [(None, NO_FFMPEG_PATH)]})
        getter = tables.synthetic_metric("first_frame_ms")
        warm = values("mediamtx_always", getter)
        if warm:
            go2rtc, _ = best_of(values("go2rtc", getter), values("go2rtc_ffmpeg", getter), True)
            add("first frame, MediaMTX's source always on (the others start theirs for the viewer)", "ms", None, 0,
                {"go2rtc": go2rtc, "oxrtc": values("oxrtc", getter), "mediamtx": warm})
    return out
