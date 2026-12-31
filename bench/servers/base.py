"""What every contender adapter provides: config, start, stop, health, endpoints.

A scenario speaks of *cameras* (camera N: main and substream on the camera
server) and of what a viewer wants (`copy`, or a transcode to `h264`). Each
adapter maps those onto its own server's naming: the stream names it
configures, the WHEP URL a browser posts its offer to, the RTSP URL a reader
opens, and how a stream is held open without a viewer (a preload).
"""

from __future__ import annotations

import base64
import json
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from typing import ClassVar
from pathlib import Path

from common import Child, binary, binary_version, free_port, free_udp_port, wait_until


@dataclass
class Camera:
    """Camera N as the server under test sees it: the camera server's URLs."""

    index: int
    main_url: str
    #: The substream's URL, or None: the camera has no substream (O02's idle streams).
    sub_url: str | None


@dataclass
class Server:
    """Base adapter. Subclasses set `name`, `binary_name`, `tested` and the hooks."""

    workdir: Path
    cameras: list[Camera]
    api_port: int = field(default_factory=free_port)
    rtsp_port: int = field(default_factory=free_port)
    webrtc_port: int = field(default_factory=free_udp_port)
    child: Child | None = None
    #: The scenario's stream layout (scenario.py): one of `layouts`.
    layout: str = "plain"
    #: The real layout's encoder arguments for `video=h264` (openIVR's own
    #: `ffmpeg: h264:` template, read from its config by real.py), or None.
    h264_template: str | None = None
    #: The same for `video=h264/live`, the live transcode (openIVR's `ffmpeg: h264/live:`).
    live_template: str | None = None
    #: The bitrate (kbit/s) every contender's H.264 transcode of camera N is held
    #: to, by camera number (bitrate.py: the transcode rows at equal bitrate), or
    #: None: each server at its own defaults.
    transcode_kbps: dict[int, int] | None = None
    #: The family scenarios' HTTP outputs (HLS, MSE, MP4, MJPEG, snapshots) are asked for: an adapter
    #: that has to switch them on (MediaMTX's HLS listener is off by default) does.
    outputs: bool = False
    #: The scenario's own settings for the server under test (family scenarios): `hls_sessions`, `rtsp_max`.
    options: dict = field(default_factory=dict)
    #: The streams that are published INTO the server (name -> protocol; ingest_keys.py), set before it is
    #: started: the adapter configures them to take a publisher instead of pulling a camera.
    ingest: dict[str, str] = field(default_factory=dict)
    #: The scenario publishes or reads over RTMP: the adapter opens its RTMP listener.
    rtmp: bool = False
    rtmp_port: int = field(default_factory=free_port)
    #: The scenario's `record:` settings (scenario.record(), record_keys.py), normalized, or None: nothing
    #: is recorded this run.
    record: dict | None = None
    #: The scenario's `playback:` (scenario.playback()): the playback listener is on, read from `record_dir()`.
    playback: bool = False
    playback_port: int = field(default_factory=free_port)
    #: The scenario's `always:` for this run (always_run.prepare): the streams that stay available while their
    #: camera is away and what the contender is told about them, or None. Set before it is started.
    always: dict | None = None
    #: The address viewers reach the server's API and WebRTC listeners at. Loopback, except in the netem lab
    #: (R03, netem_lab.py), where it is the lab's server address: the listeners then listen on every address
    #: and offer it as a WebRTC candidate, so that a viewer in the lab's namespace reaches them.
    viewer_host: str = "127.0.0.1"

    name = "base"
    binary_name = "base"
    #: False until the adapter has run against the real binary once.
    tested = False
    #: How the adapter was written, for the report (documentation it follows).
    provenance = ""
    #: The stream layouts the adapter can configure.
    layouts = frozenset({"plain"})
    #: Credentials of the API, when the server requires them (never real ones).
    username: str | None = None
    password: str | None = None

    def __post_init__(self) -> None:
        """Hook for subclasses (credentials); the dataclass __init__ calls it."""

    #: What this contender does with a scenario's `always:` (always_keys.py), said in the run's record: the default
    #: is go2rtc's, which has no such feature - its viewers keep the last picture, frozen, and that is its row.
    always_mode: ClassVar[str] = "none: no always-available streams; the viewers keep the last picture, frozen"

    #: Why X01 has no attack on a listener this server does not have (hostile_listeners says None).
    hostile_unsupported: ClassVar[dict[str, str]] = {}

    def hostile_listeners(self) -> dict[str, int | None]:
        """The TCP listeners X01 aims at: `http` (the one a WHEP offer is POSTed to), `rtsp`, `ice_tcp` (None: none)."""
        return {"http": self.api_port, "rtsp": self.rtsp_port, "ice_tcp": None}

    def ws_path(self, stream: str) -> str | None:
        """The WebSocket route a page plays `stream` through, or None when the server has no WebSocket."""
        return None

    # -- facts -------------------------------------------------------------
    @classmethod
    def binary_path(cls) -> str | None:
        return binary(cls.binary_name)

    @classmethod
    def available(cls) -> bool:
        return cls.binary_path() is not None

    def version(self) -> str | None:
        return binary_version(self.binary_path(), ["-version"])

    def kbps(self, camera: int) -> int | None:
        """The bitrate camera N's transcode is held to, or None (bitrate.py)."""
        return (self.transcode_kbps or {}).get(camera)

    # -- naming ------------------------------------------------------------
    def stream(self, camera: int, want: str = "copy", sub: bool = False) -> str:
        """The stream name a viewer of camera N asks for."""
        base = f"camera_{camera}" + ("_sub" if sub else "")
        return base if want == "copy" else f"{base}_{want}"

    @property
    def in_lab(self) -> bool:
        """True when viewers come from the netem lab's namespace (`viewer_host` is not loopback)."""
        return self.viewer_host != "127.0.0.1"

    def whep_url(self, stream: str) -> str:
        raise NotImplementedError

    def rtsp_url(self, stream: str) -> str:
        return f"rtsp://127.0.0.1:{self.rtsp_port}/{stream}"

    def auth_header(self) -> dict[str, str]:
        if self.username is None:
            return {}
        token = base64.b64encode(f"{self.username}:{self.password}".encode()).decode()
        return {"Authorization": f"Basic {token}"}

    # -- outputs (family scenarios) -----------------------------------------
    #: Why a server has no such output: kind -> reason. A kind in it is "unsupported: <reason>" in the tables.
    unsupported: ClassVar[dict[str, str]] = {}

    def output_origin(self, kind: str) -> str:
        """The base URL the media of `kind` is served from (the API's, unless the server has another listener)."""
        return f"http://127.0.0.1:{self.api_port}"

    def output_path(self, kind: str, stream: str, variant: str = "") -> str | None:
        """The path (with its query) a browser or a reader asks for, or None when this server has no such output.

        kinds: `hls` (variants `fmp4`: the format the server's low-latency player reads, `ts`, `dash`),
        `mse` (the player page of go2rtc's own, over /api/ws), `mp4`, `mjpeg`, `jpeg`."""
        return None

    # -- publication and RTMP (ingest_keys.py) --------------------------------
    #: Why a server cannot do a feature at all (`rtmp-ingest`, `rtmp-play`, `flv`): feature -> reason.
    without: ClassVar[dict[str, str]] = {
        "rtmp-ingest": "the adapter has no RTMP",
        "rtmp-play": "the adapter has no RTMP",
        "flv": "the adapter has no HTTP-FLV",
        "whip-ingest": "the adapter has no WHIP",
        "whip-page": "the adapter has no publish page",
    }

    @classmethod
    def lacks(cls, feature: str) -> str | None:
        """Why this server has no run of a scenario that needs `feature`, or None."""
        return cls.without.get(feature)

    def rtmp_url(self, stream: str) -> str | None:
        """Where `stream` is published to and read from over RTMP, or None."""
        return None

    def flv_url(self, stream: str) -> str | None:
        """The HTTP-FLV address of `stream`, or None (its credentials: auth_header)."""
        return None

    # -- cameras pulled over WebRTC (pull_keys.py) ---------------------------------
    @classmethod
    def pull_unsupported(cls, dialect: str, upstream: str) -> str | None:
        """Why this contender cannot read a camera server's WebRTC in this `dialect` (`whep`, `ws`) from this
        `upstream` (`go2rtc`, `mediamtx`), or None. 'Unsupported by the reference' is said with its cause."""
        return f"the {cls.name} adapter has no WebRTC source"

    @classmethod
    def pull_source(cls, dialect: str, upstream: str, port: int, stream: str, host: str = "127.0.0.1") -> str:
        """The source line that makes this contender pull camera-server stream `stream` over WebRTC: the
        signalling is at `host:port` (the camera server's API for a go2rtc upstream, its WebRTC HTTP listener for
        a MediaMTX one). Only asked when `pull_unsupported` is None."""
        raise NotImplementedError(f"{cls.name} has no WebRTC source")

    # -- a Home Assistant camera as the source (hass_keys.py) -------------------
    @classmethod
    def hass_unsupported(cls, protocol: str, mode: str) -> str | None:
        """Why this contender cannot read a Home Assistant camera that speaks `protocol` (`current`, `legacy`) in `mode`
        (`webrtc`, `mjpeg`, `hls`, `snapshot`), or None. 'Unsupported by the reference' is said with its cause."""
        return f"the {cls.name} adapter has no Home Assistant source"

    # -- a camera asked for through the RTSPtoWeb shim (shim_keys.py) ------------------
    @classmethod
    def shim_unsupported(cls, protocol: str) -> str | None:
        """Why this contender has no RTSPtoWeb API (`rtsptoweb`) or older RTSPtoWebRTC `POST /stream` (`rtsptowebrtc`),
        or None. 'Unsupported by the reference' is said with its cause."""
        return f"the {cls.name} adapter has no RTSPtoWeb shim"

    @classmethod
    def hass_source(cls, url: str, mode: str) -> str:
        """The source line of the stand-in's camera `url` (`hass://host:port?entity_id=...&token=...`) for this contender."""
        return url

    # -- cameras read as HLS (hls_keys.py) --------------------------------------
    #: True for a contender that exists only as a second row of an HLS-origin scenario (another way to read it).
    hls_only: ClassVar[bool] = False

    @classmethod
    def hls_unsupported(cls, spec: dict) -> str | None:
        """Why this contender cannot read this HLS origin (hls_keys.spec), or None. 'Unsupported by the reference' is
        said with its cause."""
        return f"the {cls.name} adapter has no HLS source"

    def ingest_url(self, protocol: str, stream: str) -> str | None:
        if protocol == "whip":
            return self.publish_url(stream)
        if protocol == "rtsp":
            return self.rtsp_url(stream)
        return self.rtmp_url(stream) if protocol == "rtmp" else None

    # -- WHIP and the browser as a camera (whip_keys.py) -------------------------
    def publish_url(self, stream: str) -> str | None:
        """Where a WHIP publisher POSTs its offer for `stream` (the stream must exist: no source, a publisher's), or None."""
        return None

    def publish_page(self, stream: str) -> dict | None:
        """The server's OWN publish page for `stream`, as {driver, url} (clients/whip_publisher.mjs drives it), or None."""
        return None

    def publish_ready(self) -> bool:
        """True once a WHIP POST would reach its handler. A server can answer its API before its WebRTC part is
        up (go2rtc's route exists only after its WebRTC listener opened, 3-5 s later on a busy machine)."""
        return self.healthy()

    # -- lifecycle -----------------------------------------------------------
    def config_text(self, wants: set[str]) -> str:
        raise NotImplementedError

    def config_name(self) -> str:
        return f"{self.name}.yaml"

    def argv(self, config: Path) -> list[str]:
        return [self.binary_path() or self.binary_name, "-config", str(config)]

    def health_url(self) -> str:
        return f"http://127.0.0.1:{self.api_port}/api"

    def spawn(self, wants: set[str]) -> "Server":
        """Write the configuration and start the process, without waiting for it (O01 times the wait)."""
        if not self.available():
            raise FileNotFoundError(f"{self.name}: binary {self.binary_name} not found")
        self.workdir.mkdir(parents=True, exist_ok=True)
        path = self.workdir / self.config_name()
        path.write_text(self.config_text(wants), encoding="utf-8")
        self.child = Child(self.name, self.argv(path), self.workdir / f"{self.name}.log",
                           cwd=self.workdir).start()
        return self

    def start(self, wants: set[str]) -> "Server":
        self.spawn(wants)
        if not wait_until(self.healthy, 15):
            tail = self.child.tail()
            self.stop()
            raise RuntimeError(f"{self.name} not healthy within 15 s:\n{tail}")
        return self

    def healthy(self) -> bool:
        return self.request("GET", self.health_url())[0] == 200

    def stop(self) -> None:
        if self.child is not None:
            self.child.stop()

    @property
    def pid(self) -> int:
        if self.child is None:
            raise RuntimeError(f"{self.name} not started")
        return self.child.pid

    # -- preload -------------------------------------------------------------
    def supports_preload_api(self) -> bool:
        return False

    def preload(self, stream: str, query: str = "") -> int:
        """Hold `stream` open with no viewer, with the go2rtc media `query`
        (`audio=opus`); HTTP status (only when supported)."""
        raise NotImplementedError

    # -- recording (F19B1, PLAN-F19-REC.md) -----------------------------------
    def record_dir(self) -> Path:
        """Where this run's recordings go: one path segment (`record.dir`, default `rec`)
        under the run's own working directory - never a scenario's own choice of parent."""
        name = (self.record or {}).get("dir") or "rec"
        return self.workdir / name

    def record_pids(self) -> list[int]:
        """Process ids of a contender's OWN recording helpers, beside its main process tree
        (sample.py's TreeSampler folds them in too): empty unless an adapter records with a
        process of its own (servers/ffmpeg_seg.py: one ffmpeg -f segment per camera)."""
        return []

    # -- helpers -------------------------------------------------------------
    def request(self, method: str, url: str, body: bytes | None = None,
                headers: dict[str, str] | None = None, timeout: float = 5) -> tuple[int, bytes]:
        req = urllib.request.Request(url, data=body, method=method,
                                     headers={**self.auth_header(), **(headers or {})})
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:  # noqa: S310 - loopback
                return resp.status, resp.read()
        except urllib.error.HTTPError as err:
            return err.code, err.read()
        except (urllib.error.URLError, OSError):
            return 0, b""

    def describe(self) -> dict:
        """What goes into the run's JSON about this contender."""
        return {
            "name": self.name,
            "binary": self.binary_path(),
            "version": self.version(),
            "tested_adapter": self.tested,
            "provenance": self.provenance,
            "ports": {"api": self.api_port, "rtsp": self.rtsp_port, "webrtc": self.webrtc_port,
                      **({"rtmp": self.rtmp_port} if self.rtmp else {}),
                      **({"playback": self.playback_port} if self.record or self.playback else {})},
            "transcode_kbps": {str(k): v for k, v in sorted((self.transcode_kbps or {}).items())} or None,
            "record": self.record,
            **({"always": {"mode": self.always_mode, "streams": self.always["streams"]}} if self.always else {}),
        }

    def streams_info(self) -> object:
        status, body = self.request("GET", f"http://127.0.0.1:{self.api_port}/api/streams")
        if status != 200:
            return None
        try:
            return json.loads(body.decode("utf-8"))
        except ValueError:
            return None
