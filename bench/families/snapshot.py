"""J02: frame.jpeg, twenty requests on a held camera - the time, and the age of the picture it answers.

The stream is held as an NVR holds it (go2rtc's and oxrtc's preload, clients/preload.py), twenty requests are
made from a page one after the other, each `gap_ms` plus a spread of one group of pictures after the last
(the same sequence for every server), and for each the time to the whole body and the frame code read off the
picture: its age when it arrived is the wall clock minus the frame's emission (E0 + n x frame), so a fast
answer that is an old picture is told from a slow one that is fresh. `variants` are queries added to the
URL; one marked `only` runs for the servers named (oxrtc's `start=next`: go2rtc takes every still at the next
keyframe, the default there). A request is made with no `cache`, so every one is a picture of its own.
"""

from __future__ import annotations

import time

from clients.preload import Preload
from families import probe


def drive(run, server, record) -> None:
    fam = run.fam
    stream = server.stream(1)
    path = server.output_path("jpeg", stream)
    if path is None:
        raise RuntimeError(f"{server.name} has no snapshot output")
    hold = Preload("cam1", stream, run.dir / "clients", queries=[""]).start(server)
    time.sleep(float(fam.get("settle_s", 4)))
    snaps, variants = [], []
    for v in fam.get("variants", [{"name": "default", "query": ""}]):
        if v.get("only") and server.name not in v["only"]:
            continue
        variants.append(v["name"])
        snaps.append({"name": v["name"], "path": path + v.get("query", ""), "count": int(fam.get("requests", 20)),
                      "gap_ms": int(fam.get("gap_ms", 800)), "spread_ms": int(fam.get("spread_ms", 1000))})
    clock = run.clock(1)
    answer = probe.run_node(run, probe.JPEG_PROBE, {
        "channel": run.probe_channel(), "spec": {"upstream": server.output_origin("jpeg"), "auth": probe.auth(server), **clock},
        "snapshots": snaps}, "snapshots", len(snaps) * int(fam.get("requests", 20)) * 3.0 + 20)
    record["family"].update({"ua": answer.get("ua"), "variants": answer.get("snapshots", {}), "hold": hold.stop()})
    if answer.get("error"):
        record["family"]["problem"] = f"snapshot probe: {answer['error']}"
    first = (answer.get("snapshots") or {}).get(variants[0] if variants else "", [])
    if not any(r.get("status") == 200 and r.get("bytes", 0) > 0 for r in first):
        statuses = sorted({r.get("status") for r in first})
        record["family"].setdefault("problem", f"no snapshot answered 200 with a picture (HTTP {statuses})")
