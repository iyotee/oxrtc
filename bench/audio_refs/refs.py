"""The two reference servers of AUD1, each on free ports of its own with the protocols the measurement reads.

MediaMTX 1.21.3 and go2rtc 1.9.15 are started from their own binaries (OXRTC_MEDIAMTX, OXRTC_GO2RTC) with the
settings a camera gateway user would have: no transcoding and no conversion switched on. Neither is given a
`#audio=` or `runOnDemand` hook, so what a case shows is what the server does with the camera's audio by itself.
Every listener is bound to 127.0.0.1 on a port free for TCP and UDP; the owner's ports are never used.
"""

from __future__ import annotations

import json
import sys
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from common import Child, binary, free_port, free_udp_port, wait_until  # noqa: E402


def _get_json(url: str) -> dict:
    with urllib.request.urlopen(url, timeout=3) as resp:  # noqa: S310 - loopback
        return json.loads(resp.read().decode("utf-8"))


@dataclass
class Reference:
    """What the runner uses of a reference server."""

    workdir: Path
    paths: list[str]
    #: Extra path (MediaMTX) or stream (go2rtc) entries by name: a source address, for the cases that pull.
    extra: dict = field(default_factory=dict)
    api_port: int = field(default_factory=free_port)
    rtsp_port: int = field(default_factory=free_port)
    webrtc_port: int = field(default_factory=free_udp_port)
    child: Child | None = None

    name = ""
    host = "127.0.0.1"

    def rtsp_url(self, path: str) -> str:
        return f"rtsp://{self.host}:{self.rtsp_port}/{path}"

    def stop(self) -> None:
        if self.child is not None:
            self.child.stop()
            self.child = None


@dataclass
class Mediamtx(Reference):
    name = "mediamtx"
    http_port: int = field(default_factory=free_port)  # WebRTC signalling (WHEP)
    rtmp_port: int = field(default_factory=free_port)
    hls_port: int = field(default_factory=free_port)
    rtp_port: int = field(default_factory=free_udp_port)
    rtcp_port: int = field(default_factory=free_udp_port)

    def config(self) -> dict:
        return {
            "logLevel": "info",
            "logDestinations": ["stdout"],
            "authMethod": "internal",
            "authInternalUsers": [{"user": "any", "pass": "", "ips": ["127.0.0.1/32"],
                                   "permissions": [{"action": "publish"}, {"action": "read"}, {"action": "api"},
                                                   {"action": "playback"}]}],
            "api": True, "apiAddress": f"127.0.0.1:{self.api_port}",
            "metrics": False, "pprof": False, "playback": False,
            "rtsp": True, "rtspTransports": ["tcp"], "rtspEncryption": "no",
            "rtspAddress": f"127.0.0.1:{self.rtsp_port}",
            "rtpAddress": f"127.0.0.1:{self.rtp_port}", "rtcpAddress": f"127.0.0.1:{self.rtcp_port}",
            "rtmp": True, "rtmpAddress": f"127.0.0.1:{self.rtmp_port}", "rtmpEncryption": "no",
            "hls": True, "hlsAddress": f"127.0.0.1:{self.hls_port}", "hlsAlwaysRemux": False,
            "srt": False, "moq": False,
            "webrtc": True, "webrtcAddress": f"127.0.0.1:{self.http_port}",
            "webrtcLocalUDPAddress": f"127.0.0.1:{self.webrtc_port}", "webrtcLocalTCPAddress": "",
            "webrtcIPsFromInterfaces": False, "webrtcAdditionalHosts": ["127.0.0.1"], "webrtcICEServers2": [],
            "paths": {"all_others": {}, **self.extra},
        }

    def start(self) -> "Mediamtx":
        exe = binary("mediamtx")
        if exe is None:
            raise FileNotFoundError("mediamtx not found (set OXRTC_MEDIAMTX)")
        self.workdir.mkdir(parents=True, exist_ok=True)
        path = self.workdir / "mediamtx.yml"
        path.write_text(yaml.safe_dump(self.config(), sort_keys=False), encoding="utf-8")
        self.child = Child("mediamtx", [exe, str(path)], self.workdir / "mediamtx.log", cwd=self.workdir).start()
        if not wait_until(lambda: _ok(f"http://127.0.0.1:{self.api_port}/v3/paths/list"), 15):
            raise RuntimeError(f"mediamtx did not come up:\n{self.child.tail()}")
        return self

    def ready(self, path: str) -> bool:
        try:
            info = _get_json(f"http://127.0.0.1:{self.api_port}/v3/paths/get/{path}")
        except OSError:
            return False
        return bool(info.get("ready")) and bool(info.get("tracks"))

    def tracks(self, path: str) -> list[str]:
        try:
            return list(_get_json(f"http://127.0.0.1:{self.api_port}/v3/paths/get/{path}").get("tracks") or [])
        except OSError:
            return []


@dataclass
class Go2rtc(Reference):
    name = "go2rtc"

    def config(self) -> dict:
        return {
            "api": {"listen": f"127.0.0.1:{self.api_port}"},
            "rtsp": {"listen": f"127.0.0.1:{self.rtsp_port}"},
            "webrtc": {"listen": f":{self.webrtc_port}", "candidates": [f"127.0.0.1:{self.webrtc_port}"], "ice_servers": []},
            "srtp": {"listen": ""},
            "log": {"level": "info"},
            "streams": {**{name: None for name in self.paths}, **self.extra},
        }

    def start(self) -> "Go2rtc":
        exe = binary("go2rtc")
        if exe is None:
            raise FileNotFoundError("go2rtc not found (set OXRTC_GO2RTC)")
        self.workdir.mkdir(parents=True, exist_ok=True)
        path = self.workdir / "go2rtc.yaml"
        path.write_text(yaml.safe_dump(self.config(), sort_keys=False), encoding="utf-8")
        self.child = Child("go2rtc", [exe, "-config", str(path)], self.workdir / "go2rtc.log", cwd=self.workdir).start()
        if not wait_until(lambda: _ok(f"http://127.0.0.1:{self.api_port}/api"), 15):
            raise RuntimeError(f"go2rtc did not come up:\n{self.child.tail()}")
        return self

    def ready(self, path: str) -> bool:
        try:
            info = _get_json(f"http://127.0.0.1:{self.api_port}/api/streams?src={path}")
        except OSError:
            return False
        return any(p.get("medias") for p in info.get("producers") or [])

    def producers(self, path: str) -> list:
        try:
            return list(_get_json(f"http://127.0.0.1:{self.api_port}/api/streams?src={path}").get("producers") or [])
        except OSError:
            return []


def _ok(url: str) -> bool:
    try:
        with urllib.request.urlopen(url, timeout=2) as resp:  # noqa: S310 - loopback
            return resp.status == 200
    except OSError:
        return False
