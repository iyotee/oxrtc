"""A MediaMTX acting as the cameras' server: the second upstream kind of a pulled scenario (pull_keys.py).

The same role as cams/publisher.CameraServer (a go2rtc), so that the pull rows are not go2rtc-to-go2rtc alone: the
same FFmpeg per camera publishes the same two streams by RTSP (`ANNOUNCE`/`RECORD` over TCP, a path of MediaMTX's
own for each), and a contender pulls them over WHEP at `/<path>/whep` on the WebRTC HTTP listener.

It has the interface the runner and the publishers use of a camera server: `url`, `start`, `stop`,
`producers_ready`, `rtsp_port`, `signalling_port`, `host`, `workdir`. Every listener is on a free port of its own and
every protocol the bench does not use is off (MediaMTX's defaults 8554, 8000, 8189, 1935, 8888, 8890 include ports
the owner's NVR uses). The WebRTC UDP listener is on `host` only (the LAN address of a pulled scenario) with that one
address as its candidate: MediaMTX would otherwise offer the address of every interface, the Hyper-V and Docker ones
included.
"""

from __future__ import annotations

import json
import sys
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from cams.publisher import _http_ok, stream_names  # noqa: E402
from common import Child, binary, free_port, free_udp_port, wait_until  # noqa: E402


@dataclass
class MediamtxCameraServer:
    """MediaMTX serving the synthetic cameras' publications."""

    workdir: Path
    cameras: int
    host: str = "127.0.0.1"
    api_port: int = field(default_factory=free_port)
    rtsp_port: int = field(default_factory=free_port)
    webrtc_http_port: int = field(default_factory=free_port)
    webrtc_port: int = field(default_factory=free_udp_port)
    rtp_port: int = field(default_factory=free_udp_port)
    rtcp_port: int = field(default_factory=free_udp_port)
    child: Child | None = None
    #: The WebRTC listener takes TCP only (`webrtcLocalUDPAddress: ""`): a contender must connect over ICE-TCP (WR07)
    tcp_only: bool = False
    webrtc_tcp_port: int = field(default_factory=free_port)

    #: What a contender names the camera server as.
    kind = "mediamtx"

    def __post_init__(self) -> None:
        if self.host != "127.0.0.1":
            self.webrtc_port = free_udp_port(self.host)

    @property
    def signalling_port(self) -> int:
        """The TCP port a WHEP offer is sent to (`/<path>/whep` of MediaMTX's WebRTC listener)."""
        return self.webrtc_http_port

    def config(self) -> dict:
        names = [name for i in range(1, self.cameras + 1) for name in stream_names(i)]
        return {
            "logLevel": "warn",
            "logDestinations": ["stdout"],
            "authMethod": "internal",
            "authInternalUsers": [
                {"user": "any", "pass": "", "ips": ["127.0.0.1/32", f"{self.host}/32"],
                 "permissions": [{"action": "publish"}, {"action": "read"}, {"action": "api"}]},
            ],
            "api": True,
            "apiAddress": f"127.0.0.1:{self.api_port}",
            "metrics": False,
            "pprof": False,
            "playback": False,
            "rtsp": True,
            "rtspTransports": ["tcp"],
            "rtspEncryption": "no",
            "rtspAddress": f"127.0.0.1:{self.rtsp_port}",
            "rtpAddress": f"127.0.0.1:{self.rtp_port}",
            "rtcpAddress": f"127.0.0.1:{self.rtcp_port}",
            "rtmp": False,
            "hls": False,
            "srt": False,
            "moq": False,
            "webrtc": True,
            "webrtcAddress": f"127.0.0.1:{self.webrtc_http_port}",
            "webrtcLocalUDPAddress": "" if self.tcp_only else f"{self.host}:{self.webrtc_port}",
            "webrtcLocalTCPAddress": f"{self.host}:{self.webrtc_tcp_port}" if self.tcp_only else "",
            "webrtcIPsFromInterfaces": False,
            "webrtcAdditionalHosts": [self.host],
            "webrtcICEServers2": [],
            "paths": {name: {} for name in names},
        }

    def url(self, stream: str) -> str:
        return f"rtsp://127.0.0.1:{self.rtsp_port}/{stream}"

    def start(self) -> "MediamtxCameraServer":
        exe = binary("mediamtx")
        if exe is None:
            raise FileNotFoundError("mediamtx not found (set OXRTC_MEDIAMTX)")
        self.workdir.mkdir(parents=True, exist_ok=True)
        path = self.workdir / "camera-server.yml"
        path.write_text(yaml.safe_dump(self.config(), sort_keys=False), encoding="utf-8")
        self.child = Child("camera-server", [exe, str(path)], self.workdir / "camera-server.log",
                           cwd=self.workdir).start()
        if not wait_until(lambda: _http_ok(f"http://127.0.0.1:{self.api_port}/v3/paths/list"), 15):
            raise RuntimeError(f"camera server did not come up:\n{self.child.tail()}")
        return self

    def producers_ready(self, stream: str) -> bool:
        """True once a publisher's stream is live on its path (MediaMTX's `ready`, with a track)."""
        url = f"http://127.0.0.1:{self.api_port}/v3/paths/get/{stream}"
        with urllib.request.urlopen(url, timeout=2) as resp:  # noqa: S310 - loopback
            info = json.loads(resp.read().decode("utf-8"))
        return bool(info.get("ready")) and bool(info.get("tracks"))

    def stop(self) -> None:
        if self.child is not None:
            self.child.stop()
