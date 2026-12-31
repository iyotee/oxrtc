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
from common import binary, binary_version, lan_address, lan_label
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


class Impaired:
    """The relay and the signalling proxy of a scenario with `impair` (WR04): the contenders pull through `port`."""

    def __init__(self, spec: dict, cam_server, workdir: Path) -> None:
        from clients.udp_impair import Impairment
        from clients.impair_signal import Proxy
        from clients.udp_impair import Relay

        fields = {k: v for k, v in spec.items() if k != "directions"}
        workdir.mkdir(parents=True, exist_ok=True)
        self.relay = Relay(Impairment(**fields), spec.get("directions", "both"), workdir / "drops.jsonl")
        self.proxy = Proxy(f"127.0.0.1:{cam_server.signalling_port}", self.relay, media_host=cam_server.host)
        self.port = self.proxy.port

    def stop(self) -> dict:
        """What the relay did (its `stats()`), with the signalling proxy's counts; both are down. A record never
        holds the machine's address: each session's target is its network, last octet stripped, and its port."""
        self.proxy.stop()
        out = self.relay.stop()
        for session in out["sessions"]:
            if session["target"]:
                host, _, port = session["target"].rpartition(":")
                session["target"] = f"{lan_label(host)}:{port}"
        out["answers"], out["refused"] = self.proxy.answers, self.proxy.refused
        return out


def impaired(data: dict, cam_server, workdir: Path) -> Impaired | None:
    """The relay a run puts between the contenders and the camera server (None without `impair`)."""
    spec = pull_keys.impair(data)
    return Impaired(spec, cam_server, workdir) if spec else None


def finish(record: dict, relay: Impaired) -> None:
    """Put what the relay did in the run's record. A run whose media never crossed it met no loss: it is an error,
    not the best result of the table."""
    record["impair"] = stats = relay.stop()
    crossed = ((stats.get("down") or {}).get("delivered_kinds") or {}).get("rtp")
    if record.get("status") == "ok" and not crossed:
        record["status"] = "error"
        record["error"] = "the media did not cross the impairment relay: this run says nothing about loss"


def read_at(data: dict, raw: dict) -> float | None:
    """When an impaired run's readings were taken (the probe's launch plus its seconds), or None: a viewer still
    frozen then is in its longest wait, and only the loss rows ask (other scenarios let viewers leave early)."""
    launched, seconds = raw.get("launchedAt"), raw.get("seconds")
    if not pull_keys.impair(data) or launched is None or seconds is None:
        return None
    return launched + 1000 * seconds


def cameras(data: dict, server_cls, cam_server, count: int, port: int | None = None) -> list[Camera]:
    """Camera N as the contender sees it: the source lines it pulls the camera server's WebRTC with (at `port`, the
    impairment proxy's, when there is one)."""
    dialect, upstream = pull_keys.source(data), pull_keys.upstream(data)
    return [Camera(i, *(server_cls.pull_source(dialect, upstream, port or cam_server.signalling_port, name)
                        for name in stream_names(i)))
            for i in range(1, count + 1)]


def facts(data: dict, cam_server) -> dict:
    """The run's `pull` record: what the contenders pulled from, at which network."""
    tool = "mediamtx" if cam_server.kind == "mediamtx" else "go2rtc"
    out = pull_keys.facts(data, cam_server.host, cam_server.kind)
    out["camera_server_version"] = binary_version(binary(tool), ["--version" if tool == "mediamtx" else "-version"])
    return out
