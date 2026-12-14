"""The two reference servers of WEB1 as camera servers with every protocol the measurements read switched on.

    with RefServer("mediamtx", workdir) as server:
        server.publish(clip, "cam")           # FFmpeg `-c copy` over RTSP TCP, looping, in real time
        server.rtsp_url("cam"), server.http_port, ...

MediaMTX 1.21.3 (RTSP, WebRTC, HLS on free ports of their own) and go2rtc 1.9.15 (API with its WebSocket, MSE,
stream.mp4, HLS and WebRTC; RTSP) are started from an argument vector with their own log file and stopped through the
handle (bench/common.py Child). Every port is free on TCP and UDP when both are used, none is one of the owner's. The
WebRTC listeners hand out the loopback candidate only, with no STUN, so that a headless Edge on this machine reaches
them.
"""

from __future__ import annotations

import json
import sys
import time
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from common import Child, binary, free_port, free_udp_port, wait_until  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))

from clips import Clip  # noqa: E402


@dataclass
class RefServer:
    """One reference server and the FFmpeg processes publishing into it."""

    kind: str  # mediamtx | go2rtc
    workdir: Path
    streams: tuple[str, ...] = ("cam",)
    extra: dict = field(default_factory=dict)
    child: Child | None = None
    publishers: list[Child] = field(default_factory=list)
    rtsp_port: int = field(default_factory=free_port)
    http_port: int = field(default_factory=free_port)  # go2rtc: API; MediaMTX: WebRTC HTTP (WHEP)
    hls_port: int = field(default_factory=free_port)  # MediaMTX only
    api_port: int = field(default_factory=free_port)  # MediaMTX only
    media_port: int = field(default_factory=free_udp_port)  # WebRTC, TCP and UDP
    rtp_port: int = field(default_factory=free_udp_port)
    rtcp_port: int = 0  # MediaMTX wants an even RTP port and RTCP = RTP + 1: set in __post_init__

    def __post_init__(self) -> None:
        for _ in range(50):
            if self.rtp_port % 2 == 0 and _udp_free(self.rtp_port + 1):
                break
            self.rtp_port = free_udp_port()
        self.rtcp_port = self.rtp_port + 1

    def config(self) -> dict:
        if self.kind == "go2rtc":
            return {
                "api": {"listen": f"127.0.0.1:{self.http_port}"},
                "rtsp": {"listen": f"127.0.0.1:{self.rtsp_port}"},
                # every interface, as the bench's own go2rtc (servers/go2rtc.py): bound to 127.0.0.1 alone, ICE
                # never completes with Edge (measured 2026-12-14 here: 0 of 28 runs connected before the change)
                "webrtc": {"listen": f":{self.media_port}", "candidates": [f"127.0.0.1:{self.media_port}"],
                           "ice_servers": []},
                "srtp": {"listen": ""},
                "log": {"level": "debug"},
                "streams": {name: None for name in self.streams},
                **self.extra,
            }
        return {
            "logLevel": "debug",
            "logDestinations": ["stdout"],
            "authMethod": "internal",
            "authInternalUsers": [
                {"user": "any", "pass": "", "ips": ["127.0.0.1/32"],
                 "permissions": [{"action": "publish"}, {"action": "read"}, {"action": "api"},
                                 {"action": "playback"}]},
            ],
            "api": True, "apiAddress": f"127.0.0.1:{self.api_port}",
            "metrics": False, "pprof": False, "playback": False,
            "rtsp": True, "rtspTransports": ["tcp", "udp"], "rtspEncryption": "no",
            "rtspAddress": f"127.0.0.1:{self.rtsp_port}",
            "rtpAddress": f"127.0.0.1:{self.rtp_port}", "rtcpAddress": f"127.0.0.1:{self.rtcp_port}",
            "rtmp": False, "srt": False, "moq": False,
            "hls": True, "hlsAddress": f"127.0.0.1:{self.hls_port}",
            "hlsAlwaysRemux": False, "hlsAllowOrigins": ["*"],
            "webrtc": True, "webrtcAddress": f"127.0.0.1:{self.http_port}",
            "webrtcAllowOrigins": ["*"],
            "webrtcLocalUDPAddress": f"127.0.0.1:{self.media_port}",
            "webrtcLocalTCPAddress": "",
            "webrtcIPsFromInterfaces": False, "webrtcAdditionalHosts": ["127.0.0.1"],
            "webrtcICEServers2": [],
            "paths": {name: {} for name in self.streams},
            **self.extra,
        }

    def rtsp_url(self, name: str = "cam") -> str:
        return f"rtsp://127.0.0.1:{self.rtsp_port}/{name}"

    def start(self) -> "RefServer":
        exe = binary(self.kind)
        if exe is None:
            raise FileNotFoundError(f"{self.kind} not found (set OXRTC_{self.kind.upper()})")
        self.workdir.mkdir(parents=True, exist_ok=True)
        suffix = "yaml" if self.kind == "go2rtc" else "yml"
        self.workdir = self.workdir.resolve()
        path = self.workdir / f"{self.kind}.{suffix}"
        path.write_text(yaml.safe_dump(self.config(), sort_keys=False), encoding="utf-8")
        argv = [exe, "-config", str(path)] if self.kind == "go2rtc" else [exe, str(path)]
        self.child = Child(self.kind, argv, self.workdir / f"{self.kind}.log", cwd=self.workdir).start()
        probe = (f"http://127.0.0.1:{self.http_port}/api" if self.kind == "go2rtc"
                 else f"http://127.0.0.1:{self.api_port}/v3/paths/list")
        if not wait_until(lambda: _ok(probe), 45):
            raise RuntimeError(f"{self.kind} did not come up:\n{self.child.tail()}")
        return self

    def publish(self, clip: Clip, name: str = "cam", *, loop: bool = True, extra: list[str] | None = None) -> Child:
        """FFmpeg `-c copy` of the clip over RTSP TCP into the server, in real time (`-readrate 1`)."""
        ffmpeg = binary("ffmpeg")
        if ffmpeg is None:
            raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG)")
        argv = [ffmpeg, "-hide_banner", "-loglevel", "warning", "-nostats",
                "-readrate", "1", "-readrate_initial_burst", "0"]
        if loop:
            argv += ["-stream_loop", "-1"]
        argv += ["-i", str(clip.path()), "-map", "0:v:0", "-c", "copy",
                 # FFmpeg's RTP muxer refuses VP9 and AV1 without it: "Packetizing VP9 is experimental"
                 "-strict", "experimental", *(extra or []),
                 "-f", "rtsp", "-rtsp_transport", "tcp", self.rtsp_url(name)]
        child = Child(f"pub-{name}", argv, self.workdir / f"pub-{name}.log").start()
        self.publishers.append(child)
        return child

    def ready(self, name: str = "cam") -> bool:
        try:
            if self.kind == "go2rtc":
                info = _json(f"http://127.0.0.1:{self.http_port}/api/streams?src={name}")
                return any(p.get("medias") for p in info.get("producers") or [])
            info = _json(f"http://127.0.0.1:{self.api_port}/v3/paths/get/{name}")
            return bool(info.get("ready")) and bool(info.get("tracks"))
        except OSError:
            return False

    def wait_ready(self, name: str = "cam", timeout: float = 20) -> None:
        if not wait_until(lambda: self.ready(name), timeout):
            tails = "\n".join(p.tail() for p in self.publishers)
            raise RuntimeError(f"{self.kind}: {name} never became ready:\n{tails}\n{self.child.tail() if self.child else ''}")
        time.sleep(0.5)

    def stop_publishers(self) -> None:
        for child in self.publishers:
            child.stop()
        self.publishers.clear()

    def stop(self) -> None:
        self.stop_publishers()
        if self.child is not None:
            self.child.stop()

    def __enter__(self) -> "RefServer":
        return self.start()

    def __exit__(self, *_exc: object) -> None:
        self.stop()


def _udp_free(port: int) -> bool:
    import socket

    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        try:
            sock.bind(("127.0.0.1", port))
        except OSError:
            return False
    return True


def _ok(url: str) -> bool:
    try:
        with urllib.request.urlopen(url, timeout=2) as resp:  # noqa: S310 - loopback
            return resp.status == 200
    except OSError:
        return False


def _json(url: str) -> dict:
    with urllib.request.urlopen(url, timeout=3) as resp:  # noqa: S310 - loopback
        return json.loads(resp.read().decode("utf-8"))
