"""O03: a thousand RTSP readers of one stream - CPU, memory, packets delivered, packets lost.

The readers are one asyncio process (clients/rtsp_swarm.py) reading the camera's substream over TCP,
connecting in batches of 50 every 0.2 s; the server tree is sampled from the moment the last batch started for
`seconds`. A reader's gaps in the RTP sequence numbers (a gap is a packet the server did not deliver: its
bounded queue dropped it, or it resumed at a keyframe) are summed over its whole connection. The pictures
delivered are the RTP timestamps that began in one window, the same for every reader (3 s after the last
batch to the end): packets are not comparable between servers (each packetises as it likes), and a reader's
total holds what a server sends at the join and the extra seconds of the early batches. `short` counts the
readers that received under 90 % of the median reader's pictures of the window. A reader a server refused (its connection limit) is a
reader that did not connect, counted apart.
"""

from __future__ import annotations

import statistics
import time

from clients import rtsp_swarm
from families import probe  # noqa: F401 - kept for the shared helpers' import side effects


def drive(run, server, record) -> None:
    fam = run.fam
    count, seconds = int(fam.get("readers", 1000)), float(fam.get("seconds", 30))
    stream = server.stream(1, sub=bool(fam.get("sub", True)))
    window = {}

    def ready(now: float, stop_at: float) -> None:
        window["start"] = time.time() * 1000
        window["end"] = window["start"] + (stop_at - now) * 1000

    results = rtsp_swarm.run(server.rtsp_url(stream), "127.0.0.1", server.rtsp_port, count, seconds, on_ready=ready)
    played = [r for r in results if r["played"]]
    pictures = [r["window_pictures"] for r in played]
    median = statistics.median(pictures) if pictures else 0
    streams_info = server.streams_info()
    record["family"].update({
        "readers": count, "connected": sum(1 for r in results if r["connected"]), "played": len(played),
        "window": run.window(window.get("start", 0) + 3000, window.get("end", 0) - 1500) if window else {},
        "packets": sum(r["packets"] for r in played), "lost": sum(r["lost"] for r in played),
        "pictures": sum(pictures), "median_pictures": median,
        "short": sum(1 for v in pictures if median and v < 0.9 * median),
        "refused": sorted({r["error"] for r in results if r["error"]})[:5],
        "first_packet_ms": [r["first_packet_ms"] for r in played if r["first_packet_ms"] is not None],
        "consumers_listed": _consumers(streams_info, stream),
    })
    if not played:
        record["family"]["problem"] = f"no reader played: {record['family']['refused']}"


def _consumers(info, stream: str) -> int | None:
    """How many consumers the server's own API lists for the stream (go2rtc and oxrtc), None when it says none."""
    try:
        entry = info.get(stream) if isinstance(info, dict) else None
        return len(entry.get("consumers") or []) if isinstance(entry, dict) else None
    except (AttributeError, TypeError):
        return None
