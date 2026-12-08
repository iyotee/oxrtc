"""The part of a run (run.py) for `ingest:`, `rtmp:` and `flv:` scenarios (ingest_keys.py).

The order of such a run: the camera server and the pulled cameras, then the server under test; once it is
healthy the publishers start (cams/ingest.py), and the measured window waits until each publication is
described on the server's RTSP port and one picture of it has been read there. What that took is the run's
`ingest` record, from the publisher's start (FFmpeg's own start included, the same for every server):

    live_ms          the stream is described, with its video, on the server's RTSP port
    first_frame_ms   an RTSP reader there has received the start of a keyframe (clients/first_keyframe.py)
"""

from __future__ import annotations

import threading
from dataclasses import dataclass, replace
from pathlib import Path

import scenario as scenarios
from cams import media
from cams.ingest import IngestPublisher, stream_names_of
from clients.first_keyframe import first_keyframe
from clients.rtmp_reader import CopyReader, RtmpReader

#: The longest a publication may take to show at the server's output.
LIVE_TIMEOUT_S = 30.0


@dataclass
class Feed:
    """One camera's publications."""

    camera: int
    protocol: str
    profile: media.Profile
    streams: list[str]


def fed_cameras(data: dict) -> set[int]:
    """The cameras that publish into the server under test (they are not pulled)."""
    count = (data.get("cameras") or {}).get("count", 0)
    return {c for g in data.get("ingest") or [] for c in scenarios.camera_list(g, count)}


def feeds(data: dict, server, profile: media.Profile) -> dict[int, Feed]:
    count = (data.get("cameras") or {}).get("count", 0)
    out: dict[int, Feed] = {}
    for group in data.get("ingest") or []:
        pushed = replace(profile, audio=group.get("audio") or profile.audio)
        for cam in scenarios.camera_list(group, count):
            names = stream_names_of(server.stream(cam), group.get("suffix", ""), int(group.get("per_camera", 1)))
            out[cam] = Feed(cam, group["protocol"], pushed, names)
    return out


def targets(feeds_: dict[int, Feed]) -> dict[str, str]:
    """stream -> protocol, for the adapter's `ingest`."""
    return {name: feed.protocol for feed in feeds_.values() for name in feed.streams}


def publisher(feed: Feed, server, cam_server, workdir: Path) -> IngestPublisher:
    urls = [server.ingest_url(feed.protocol, name) for name in feed.streams]
    return IngestPublisher(feed.camera, media.build(feed.profile), feed.profile, cam_server, workdir,
                           protocol=feed.protocol, urls=urls)


def wait_output(server, stream: str, codec: str, started_wall_ms: float, timeout: float = LIVE_TIMEOUT_S,
                probe=first_keyframe) -> dict:
    """When `stream` was described, then delivered a keyframe, at the server's output, in ms from the
    publisher's start (None for what never happened)."""
    live, first = probe(server.rtsp_port, stream, codec, timeout)
    return {"live_ms": None if live is None else live - started_wall_ms,
            "first_frame_ms": None if first is None else first - started_wall_ms}


def start(run, feeds_: dict[int, Feed], server, cam_server) -> dict:
    """Start every publisher and wait for every publication at the server's output: the `ingest` record."""
    for cam, feed in feeds_.items():
        run.publishers[cam] = publisher(feed, server, cam_server, run.dir / "cams").start()
    out: dict[str, dict] = {}

    def watch(feed: Feed, name: str, started: float) -> None:
        out[name] = {"camera": feed.camera, "protocol": feed.protocol, "audio": feed.profile.audio,
                     **wait_output(server, name, feed.profile.codec, started)}

    watchers = [threading.Thread(target=watch, args=(feed, name, run.publishers[cam].started_wall_ms), daemon=True)
                for cam, feed in feeds_.items() for name in feed.streams]
    for t in watchers:
        t.start()
    for t in watchers:
        t.join(timeout=LIVE_TIMEOUT_S + 15)
    for cam in feeds_:
        run.publishers[cam].wait_ready()  # the camera server's copy: the emitter's clock is read there
    never = sorted(name for name in targets(feeds_) if out.get(name, {}).get("first_frame_ms") is None)
    if never:
        tails = "\n".join(run.publishers[c].child.tail(5) for c in list(feeds_)[:2])
        raise RuntimeError(f"no picture at the server's output of {', '.join(never[:5])}:\n{tails}")
    return out


def readers(data: dict, server, workdir: Path, duration: float) -> dict[str, list]:
    """The `rtmp:` and `flv:` readers, started: record key -> readers."""
    count = (data.get("cameras") or {}).get("count", 0)
    out: dict[str, list] = {}
    for key in ("rtmp", "flv"):
        for n, group in enumerate(data.get(key) or []):
            for cam in scenarios.camera_list(group, count):
                stream = server.stream(cam) + group.get("suffix", "")
                url = server.rtmp_url(stream) if key == "rtmp" else server.flv_url(stream)
                for k in range(int(group.get("per_camera", 1))):
                    cls = CopyReader if group.get("tool") == "ffmpeg" else RtmpReader
                    reader = cls(f"{key}{n + 1}-cam{cam}-{k + 1}", url, float(group.get("duration_s") or duration),
                                 workdir, frames=bool(group.get("frames")),
                                 headers=server.auth_header() if key == "flv" else {})
                    out.setdefault(f"{key}_readers", []).append(reader.start())
    return out
