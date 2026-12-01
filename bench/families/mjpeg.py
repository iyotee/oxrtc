"""J01: stream.mjpeg held open by 1, 5 and 10 readers - first picture, pictures a second, the server's CPU and its FFmpeg's.

One phase per reader count, one after the other on the same server with a pause between (the stream's
encoder, when the source is not Motion JPEG, ends with its last reader): the readers are plain HTTP
clients (clients/mjpeg_readers.py), and a browser's <img src> shows the stream once besides, its pictures read
against the camera's clock (clients/jpeg_probe.mjs): the latency of a Motion JPEG picture. The tree's window
is taken per phase, the server and its FFmpeg children apart (the figures every other row splits so).
"""

from __future__ import annotations

import time

from clients import mjpeg_readers
from families import probe


def drive(run, server, record) -> None:
    fam = run.fam
    path = server.output_path("mjpeg", server.stream(1))
    if path is None:
        raise RuntimeError(f"{server.name} has no Motion JPEG output")
    seconds, pause = float(fam.get("seconds", 15)), float(fam.get("pause_s", 8))
    phases = {}
    # A browser's <img> first: its pictures against the camera's clock.
    clock = run.clock(1)
    img = probe.run_node(run, probe.JPEG_PROBE, {
        "channel": run.probe_channel(), "spec": {"upstream": server.output_origin("mjpeg"), "auth": probe.auth(server), **clock},
        "img": {"name": "img", "path": path, "seconds": float(fam.get("img_seconds", 14)), "warmup_ms": 5000}},
        "mjpeg-img", float(fam.get("img_seconds", 14)) + 10)
    record["family"].update({"ua": img.get("ua"), "img": img.get("img", {}).get("img"), "phases": phases})
    if img.get("error"):
        record["family"]["problem"] = f"mjpeg probe: {img['error']}"
    img_run = record["family"].get("img") or {}
    if img_run.get("started_ms"):
        record["family"]["img_cpu"] = run.window(img_run["started_ms"], img_run["ended_ms"], 3.0)
    time.sleep(pause)
    for n in fam.get("readers", [1, 5, 10]):
        started = time.time() * 1000
        results = mjpeg_readers.run_readers(server.output_origin("mjpeg") + path, server.auth_header(), int(n), seconds)
        ended = time.time() * 1000
        shown = [r for r in results if r["pictures"] > 0]
        phases[str(n)] = {
            "readers": int(n), "with_a_picture": len(shown), "window": run.window(started, ended, 4.0),
            "first_picture_ms": [r["first_picture_ms"] for r in shown if r["first_picture_ms"] is not None],
            "pictures_per_s": [r["pictures_per_s"] for r in shown],
            "bytes_per_s": sum(r["bytes"] for r in results) / seconds,
            "statuses": sorted({r["status"] for r in results}),
            "content_types": sorted({r["content_type"] for r in results}),
            "errors": [r["error"] for r in results if r["error"]][:3],
        }
        time.sleep(pause)
    if not any(p["with_a_picture"] for p in phases.values()):
        statuses = {s for p in phases.values() for s in p["statuses"]}
        record["family"]["problem"] = f"no reader got a picture (HTTP {sorted(statuses)})"
