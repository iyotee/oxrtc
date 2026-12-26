"""The part of a run (run.py) for a scenario whose cameras are pulled over WebRTC (pull_keys.py).

What changes against a run that reads the cameras over RTSP:

- the camera server's WebRTC listener is on the PC's LAN address (go2rtc 1.9.15's client does not connect over
  127.0.0.1), and the camera server is a go2rtc or a MediaMTX (`upstream`);
- each contender's cameras are the source lines it pulls the camera server's WebRTC with (`pull_source`);
- the run says what it did (`record["pull"]`): the dialect, the upstream with its version, and the network's
  address with its last octet stripped.

Everything else (publishers, calibration, the contender, the viewers, the sampler) is the run's own.
"""

from __future__ import annotations

from pathlib import Path

import hass_keys
import pull_keys
from cams.mtx_server import MediamtxCameraServer
from cams.publisher import CameraServer, stream_names
from common import binary, binary_version, lan_address
from servers.base import Camera


class NoLanAddress(RuntimeError):
    """The PC has no LAN address a pulled scenario can use."""


def camera_server(data: dict, workdir: Path, count: int, lan: str | None = None):
    """The camera server of this scenario: a go2rtc (or, for `upstream: mediamtx`, a MediaMTX), its WebRTC
    listener on the LAN address when the cameras are pulled. `lan` is the address to use (None: asked of the PC)."""
    if not (pull_keys.pulled(data) or hass_keys.is_hass(data)):
        return CameraServer(workdir, count)
    host = lan or lan_address()
    if host is None:
        raise NoLanAddress("a pulled or hass scenario needs the PC's LAN address (go2rtc cannot pull over 127.0.0.1); "
                           "set OXRTC_BENCH_LAN_ADDRESS")
    cls = MediamtxCameraServer if pull_keys.upstream(data) == "mediamtx" else CameraServer
    return cls(workdir, count, host=host, tcp_only=pull_keys.tcp_only(data))


def cameras(data: dict, server_cls, cam_server, count: int) -> list[Camera]:
    """Camera N as the contender sees it: the source lines it pulls the camera server's WebRTC with."""
    dialect, upstream = pull_keys.source(data), pull_keys.upstream(data)
    return [Camera(i, *(server_cls.pull_source(dialect, upstream, cam_server.signalling_port, name)
                        for name in stream_names(i)))
            for i in range(1, count + 1)]


def facts(data: dict, cam_server) -> dict:
    """The run's `pull` record: what the contenders pulled from, at which network."""
    tool = "mediamtx" if cam_server.kind == "mediamtx" else "go2rtc"
    out = pull_keys.facts(data, cam_server.host, cam_server.kind)
    out["camera_server_version"] = binary_version(binary(tool), ["--version" if tool == "mediamtx" else "-version"])
    return out
