"""The verdict of a soak run (S01): is the server's memory, handle count, thread count and delivery flat?

The harness samples the server tree every second (`sample.py`) and the browser reads getStats() from every
viewer (`clients/whep_probe.mjs`, thinned by `clients/ticks.js` past an hour). `summarize()` gives means and
maxima over the whole run, which hide a slow climb; this module reads the raw samples and compares two
windows of the same run - a baseline hour after the warm-up and the closing hour - so that "flat or bounded
over the 24 h window" is a number with a threshold, not a plot to be judged by eye.

    python bench/soak.py bench/results/<session>/S01_oxrtc_r1_<stamp>.json [more runs ...]

Prints one block per run and exits 1 when any run fails a check. The thresholds are the constants below;
`bench/README.md` ("The 24 h soak") says why each is what it is.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

#: The warm-up skipped, and the width of each window, for a 24 h run; a shorter run scales both down to a twelfth.
WARMUP_S = 2 * 3600
WINDOW_S = 3600
#: Growth between the baseline window and the closing one that is still "bounded": the larger of an absolute
#: figure and a share of the baseline. Memory in MiB, counts in units.
RSS_MB = 10.0
RSS_SHARE = 0.10
HANDLES = 20
HANDLES_SHARE = 0.05
THREADS = 4
THREADS_SHARE = 0.10
#: Delivery: a viewer must decode at least this share of the camera's rate over the whole run and over the
#: closing window, and lose, drop or freeze no more than this share (frames, packets, time).
DELIVERY_FLOOR = 0.98
LOSS_CEILING = 0.001
#: The samples must cover this share of the run's seconds (a stalled sampler is a hole in the evidence).
COVERAGE_FLOOR = 0.98


def windows(duration_s: float) -> tuple[float, float]:
    """(warm-up, window) in seconds for a run of this length."""
    scale = min(1.0, duration_s / (12 * WINDOW_S))
    return WARMUP_S * scale, WINDOW_S * scale


def _between(rows: list[dict], key: str, lo: float, hi: float, at: str = "t") -> list[float]:
    return [r[key] for r in rows if lo <= r.get(at, -1) <= hi and r.get(key) is not None]


def _mean(values: list[float]) -> float | None:
    return sum(values) / len(values) if values else None


def slope_per_hour(points: list[tuple[float, float]]) -> float | None:
    """Least-squares slope of (seconds, value) points, per hour."""
    n = len(points)
    if n < 2:
        return None
    mx = sum(x for x, _ in points) / n
    my = sum(y for _, y in points) / n
    var = sum((x - mx) ** 2 for x, _ in points)
    return None if var == 0 else 3600.0 * sum((x - mx) * (y - my) for x, y in points) / var


def _check(name: str, ok: bool, detail: str) -> dict:
    return {"name": name, "ok": bool(ok), "detail": detail}


def tree_checks(samples: list[dict], duration_s: float) -> list[dict]:
    warm, win = windows(duration_s)
    end = max((s.get("t", 0) for s in samples), default=0.0)
    base = (warm, warm + win)
    close = (end - win, end)
    out = [_check("sample coverage", len(samples) >= COVERAGE_FLOOR * duration_s,
                  f"{len(samples)} samples for {duration_s:.0f} s")]
    rss_base = _mean(_between(samples, "rss_mb", *base))
    rss_close = _mean(_between(samples, "rss_mb", *close))
    if rss_base is None or rss_close is None:
        out.append(_check("RSS growth", False, "no samples in a window"))
    else:
        growth = rss_close - rss_base
        slope = slope_per_hour([(s["t"], s["rss_mb"]) for s in samples if s.get("t", 0) >= warm and "rss_mb" in s])
        limit = max(RSS_MB, RSS_SHARE * rss_base)
        out.append(_check("RSS growth", growth <= limit,
                          f"{rss_base:.1f} -> {rss_close:.1f} MiB ({growth:+.1f}, limit {limit:.1f}); "
                          f"slope {slope if slope is None else round(slope, 2)} MiB/h"))
    for key, absolute, share, label in (("handles", HANDLES, HANDLES_SHARE, "handles"),
                                        ("threads", THREADS, THREADS_SHARE, "threads")):
        before = _between(samples, key, *base)
        after = _between(samples, key, *close)
        if not before or not after:
            out.append(_check(label, False, "no samples in a window"))
            continue
        growth = max(after) - max(before)
        limit = max(absolute, share * max(before))
        out.append(_check(label, growth <= limit,
                          f"peak {max(before):.0f} -> {max(after):.0f} ({growth:+.0f}, limit {limit:.0f})"))
    return out


def viewer_checks(viewers: list[dict], fps: float, duration_s: float) -> list[dict]:
    _, win = windows(duration_s)
    out = []
    for viewer in viewers:
        label = viewer.get("label", "?")
        video = sorted((s for s in viewer.get("stats") or [] if s.get("kind") == "video" and "wall" in s),
                       key=lambda s: s["wall"])
        if len(video) < 2 or any(s.get("framesDecoded") is None for s in (video[0], video[-1])):
            out.append(_check(f"delivery {label}", False, f"{len(video)} video readings"))
            continue
        first, last = video[0], video[-1]
        span = (last["wall"] - first["wall"]) / 1000.0
        decoded = last["framesDecoded"] - first["framesDecoded"]
        rate = decoded / span if span > 0 else 0.0
        tail = [s for s in video if s["wall"] >= last["wall"] - win * 1000.0]
        tail_span = (tail[-1]["wall"] - tail[0]["wall"]) / 1000.0
        tail_rate = (tail[-1]["framesDecoded"] - tail[0]["framesDecoded"]) / tail_span if tail_span > 0 else 0.0
        frozen = (last.get("totalFreezesDuration") or 0) / span if span > 0 else 1.0
        dropped = (last.get("framesDropped") or 0) / max(1, last["framesDecoded"])
        lost = (last.get("packetsLost") or 0) / max(1, last.get("packetsReceived") or 1)
        ok = (rate >= DELIVERY_FLOOR * fps and tail_rate >= DELIVERY_FLOOR * fps and frozen <= LOSS_CEILING
              and dropped <= LOSS_CEILING and lost <= LOSS_CEILING and not viewer.get("error"))
        out.append(_check(f"delivery {label}", ok,
                          f"{rate:.2f} fps overall, {tail_rate:.2f} closing (camera {fps:g}); frozen {frozen:.4%}, "
                          f"dropped {dropped:.4%}, lost {lost:.4%}; {len(video)} readings, stride "
                          f"{viewer.get('statsStride', 1)} s"))
    return out


def judge(run: dict) -> list[dict]:
    """Every check of one run's JSON, in the order they are printed."""
    if (run.get("scenario") or {}).get("id") in ("S02", "ZREC_SOAK"):
        import rec_soak  # the recording soak has no viewers: its own checks (imported here: it imports this module)

        return rec_soak.judge(run)
    duration = float(run.get("duration_s") or 0)
    checks = [_check("run status", run.get("status") == "ok", f"status {run.get('status')!r}"),
              _check("server alive at the end", run.get("server_alive_at_end") is True,
                     f"server_alive_at_end {run.get('server_alive_at_end')!r}"),
              _check("no fault left unplayed", not run.get("faults"), f"faults {run.get('faults')!r}")]
    checks += tree_checks(run.get("samples") or [], duration)
    raw = (run.get("browser") or {}).get("raw") or {}
    viewers = raw.get("viewers") or []
    fps = float((run.get("profile") or {}).get("fps") or 25)
    checks.append(_check("viewers", bool(viewers) and not raw.get("error") and not raw.get("pageError"),
                         f"{len(viewers)} viewers, error {raw.get('error')!r}, page {raw.get('pageError')!r}"))
    checks += viewer_checks(viewers, fps, duration)
    return checks


def report(path: Path) -> bool:
    run = json.loads(path.read_text(encoding="utf-8"))
    checks = judge(run)
    server = run.get("server")
    server = server.get("name") if isinstance(server, dict) else server
    print(f"{path.name}: {server or '?'}, {run.get('duration_s')} s")
    for c in checks:
        print(f"  {'ok  ' if c['ok'] else 'FAIL'} {c['name']}: {c['detail']}")
    return all(c["ok"] for c in checks)


def main(argv: list[str]) -> int:
    if not argv:
        print(__doc__)
        return 2
    results = [report(Path(a)) for a in argv]
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
