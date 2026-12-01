"""H03: a hundred HLS readers of one stream - the server's CPU and memory.

Readers without a browser (clients/hls_readers.py: playlists and segments, a reload twice a second), started
over two seconds, `seconds` of reading; the tree's window skips the first `skip_s` (the ramp). A reader is
served when it fetched at least one segment and met no error. Each reader of go2rtc and oxrtc is a session
of its own (the master playlist hands one out), so oxrtc runs with the session limits raised to the count
(servers/oxrtc.py: the defaults' 16 an address would measure the cap).
"""

from __future__ import annotations

import time

from clients import hls_readers
from families import probe


def drive(run, server, record) -> None:
    fam = run.fam
    count, seconds = int(fam.get("readers", 100)), float(fam.get("seconds", 30))
    path = server.output_path("hls", server.stream(1), fam.get("variant", "fmp4"))
    if path is None:
        raise RuntimeError(f"{server.name} has no HLS output")
    url = server.output_origin("hls") + path
    started = time.time() * 1000
    results = hls_readers.run_readers(url, server.auth_header(), count, seconds, ramp_s=float(fam.get("ramp_s", 2)))
    ended = time.time() * 1000
    skip = float(fam.get("skip_s", 8))
    served = [r for r in results if r["status"] == "ok" and r["segments"] > 0]
    record["family"].update({
        "readers": count, "served": len(served), "window": run.window(started, ended, skip),
        "segments_per_reader": sum(r["segments"] for r in results) / count,
        "mb_per_reader": sum(r["bytes"] for r in results) / count / 2**20,
        "start_retries": sum(r.get("retries", 0) for r in results),
        "first_segment_ms": [r["first_segment_ms"] for r in results if r["first_segment_ms"] is not None],
        "errors": [e for r in results for e in r["errors"]][:10],
    })
    if not served:
        record["family"]["problem"] = f"no reader fetched a segment: {record['family']['errors'][:2]}"
