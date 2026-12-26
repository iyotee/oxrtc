"""The verdict of S02, the recording soak: is the server flat, is the disk bounded, did every probe get an answer? (F19B2)

S01's checks (soak.py) on the server tree - memory, handles and threads, the baseline window against the closing one -
plus what recording adds:

- every `probe:` (a list and a read of the newest seconds, every minute) was answered, and the probes are as many as
  the run's length asks for;
- the files on disk are bounded by the retention (`delete_after_s` and the segment length, per camera, with a margin of
  three segments) and the bytes of the closing window are not above the baseline window's (a disk that creeps up);
- something was deleted (a retention that deletes nothing in a day is not a retention).

    python bench/soak.py bench/results/<session>/S02_oxrtc_r1_<stamp>.json
"""

from __future__ import annotations

import math

import soak

#: The share of the probes the run's length asks for that must be there (a probe that overlaps a restart is late).
PROBE_COVERAGE = 0.9
#: Growth of the disk between the baseline window's peak and the closing window's that is still bounded.
DISK_SHARE = 0.10
#: Segments beyond the retention that the files may reach (the open one, the one being deleted, a late pass).
SEGMENT_MARGIN = 3


def files_bound(scenario: dict) -> int | None:
    """The most files a bounded recording may hold: per camera, the retention in segments plus the margin."""
    rec = scenario.get("record") or {}
    segment, keep = rec.get("segment_s"), rec.get("delete_after_s")
    if not segment or not keep:
        return None
    return ((scenario.get("cameras") or {}).get("count") or 1) * (math.ceil(keep / segment) + SEGMENT_MARGIN)


def probe_checks(run: dict) -> list[dict]:
    scenario = run.get("scenario") or {}
    every = (scenario.get("probe") or {}).get("every_s")
    probes = (run.get("rec") or {}).get("probes")
    if not every:
        return []
    if probes is None:
        return [soak._check("probes", False, "this contender has no playback route: no probe was asked")]
    duration = float(run.get("duration_s") or 0)
    wanted = duration / every
    bad = [p for p in probes if not (p.get("list_ok") and p.get("get_ok"))]
    out = [soak._check("probes made", len(probes) >= PROBE_COVERAGE * wanted, f"{len(probes)} of {wanted:.0f} asked"),
           soak._check("probes answered", not bad,
                       f"{len(probes) - len(bad)} of {len(probes)}"
                       + (f"; first failure at {bad[0].get('t', 0):.0f} s: {bad[0].get('error')}" if bad else ""))]
    return out


def disk_checks(run: dict) -> list[dict]:
    scenario = run.get("scenario") or {}
    series = run.get("record_durability") or []
    duration = float(run.get("duration_s") or 0)
    bound = files_bound(scenario)
    if not series:
        return [soak._check("disk", False, "no record of the directory")]
    out = []
    files = max((s.get("files") or 0) for s in series)
    if bound is not None:
        out.append(soak._check("files bounded by the retention", files <= bound, f"{files} files, bound {bound}"))
    began = (series[0].get("t") or 0)
    warm, win = soak.windows(duration)
    base = [s["bytes"] for s in series if warm <= s["t"] - began <= warm + win and s.get("bytes") is not None]
    close = [s["bytes"] for s in series if s["t"] - began >= duration - win and s.get("bytes") is not None]
    if base and close:
        limit = max(base) * (1 + DISK_SHARE)
        out.append(soak._check("disk does not creep up", max(close) <= limit,
                               f"peak {max(base) / 2**20:.1f} -> {max(close) / 2**20:.1f} MiB (limit {limit / 2**20:.1f})"))
    else:
        out.append(soak._check("disk does not creep up", False, "no samples in a window"))
    keep, segment = (scenario.get("record") or {}).get("delete_after_s"), (scenario.get("record") or {}).get("segment_s")
    if keep and segment and duration > keep + 2 * segment:
        deleted = len(run.get("record_deleted") or [])
        out.append(soak._check("the retention deletes", deleted > 0, f"{deleted} files deleted"))
    return out


def judge(run: dict) -> list[dict]:
    duration = float(run.get("duration_s") or 0)
    checks = [soak._check("run status", run.get("status") == "ok", f"status {run.get('status')!r}"),
              soak._check("server alive at the end", run.get("server_alive_at_end") is True,
                          f"server_alive_at_end {run.get('server_alive_at_end')!r}")]
    checks += soak.tree_checks(run.get("samples") or [], duration)
    checks += probe_checks(run) + disk_checks(run)
    return checks
