"""The MPG1 stack: one FFmpeg camera, MediaMTX 1.21.3 as the camera server and a reader, go2rtc 1.9.15 relaying it.

    FFmpeg (-re, looped, -c copy) --RTSP ANNOUNCE or MPEG-TS over UDP--> MediaMTX path `cam`
                                                                           |  rtsp://127.0.0.1:<mtx>/cam
                                                                           +--> go2rtc stream `cam`

AC-3, E-AC-3 and the KLV track have no RTP payloader in FFmpeg 8.0.1, so their camera is an MPEG-TS push
(`source: udp+mpegts://`) into MediaMTX; every other codec is published by RTSP. go2rtc reads MediaMTX's RTSP
answer: what it relays is what MediaMTX serves, which is how the plan prescribes the camera server for the
codecs go2rtc cannot be fed directly. Every listener is on a free 127.0.0.1 port (the WebRTC UDP ports on every
interface, as the bench's adapters do), never one of the owner's, and every protocol not read is off.
"""

from __future__ import annotations

import json
import os
import shutil
import sys
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

import yaml

from common import Child, binary, free_port, free_udp_port, wait_until

EXE = ".exe" if os.name == "nt" else ""


def _reference(env: str, relative: str) -> Path:
    """The reference binary: the environment variable, else `bench-bin/<relative>` in the nearest folder above."""
    if os.environ.get(env):
        return Path(os.environ[env])
    here = Path(__file__).resolve()
    for parent in here.parents:
        if (parent / "bench-bin" / relative).is_file():
            return parent / "bench-bin" / relative
    return Path(relative)


MEDIAMTX = _reference("OXRTC_MEDIAMTX", f"mediamtx-v1.21.3/mediamtx{EXE}")
GO2RTC = _reference("OXRTC_GO2RTC", f"go2rtc-1.9.15/go2rtc{EXE}")
PATH = "cam"


@dataclass(frozen=True)
class Feed:
    """One camera: the file it plays, how it is sent and the options of that muxer."""

    name: str
    source: Path
    transport: str = "rtsp"  # rtsp | ts (FFmpeg copies it) | tsraw (the file's own bytes, udp_ts.py)
    rtpflags: str = ""  # e.g. latm: MP4A-LATM instead of mpeg4-generic


@dataclass
class Stack:
    work: Path
    hls_variant: str = "lowLatency"  # MediaMTX serves one HLS variant a server: lowLatency | fmp4 | mpegts
    with_go2rtc: bool = True
    ports: dict[str, int] = field(default_factory=dict)
    children: list[Child] = field(default_factory=list)

    def __post_init__(self) -> None:
        for name in ("mtx_rtsp", "mtx_api", "mtx_hls", "mtx_whep", "mtx_rtmp", "g_api", "g_rtsp"):
            self.ports[name] = free_port()
        for name in ("mtx_rtp", "mtx_rtcp", "mtx_webrtc", "g_webrtc", "ts"):
            self.ports[name] = free_udp_port()
        # a fresh folder: the recordings of an earlier run would be read back as this run's, and a stale one
        # kept MediaMTX from answering at all
        shutil.rmtree(self.work, ignore_errors=True)
        self.work.mkdir(parents=True, exist_ok=True)

    # --- configuration -------------------------------------------------------------------------------

    def mediamtx_config(self, feed: Feed) -> dict:
        p = self.ports
        path: dict = {"source": f"udp+mpegts://127.0.0.1:{p['ts']}"} if feed.transport in ("ts", "tsraw") else {"source": "publisher"}
        # the recorder writes the format that goes with the HLS variant under test: MPEG-TS beside the mpegts variant
        path |= {"record": True, "recordFormat": "mpegts" if self.hls_variant == "mpegts" else "fmp4",
                 "recordPartDuration": "1s", "recordPath": (self.work / "rec" / "%path" / "%Y-%m-%d_%H-%M-%S-%f%z").as_posix()}
        return {
            "logLevel": "debug",
            "logDestinations": ["stdout"],
            "authMethod": "internal",
            "authInternalUsers": [{"user": "any", "pass": "", "ips": ["127.0.0.1/32"],
                                   "permissions": [{"action": "publish"}, {"action": "read"}, {"action": "api"}]}],
            "api": True, "apiAddress": f"127.0.0.1:{p['mtx_api']}",
            "metrics": False, "pprof": False, "playback": False,
            "rtsp": True, "rtspTransports": ["tcp"], "rtspEncryption": "no", "rtspAddress": f"127.0.0.1:{p['mtx_rtsp']}",
            "rtpAddress": f"127.0.0.1:{p['mtx_rtp']}", "rtcpAddress": f"127.0.0.1:{p['mtx_rtcp']}",
            "rtmp": True, "rtmpAddress": f"127.0.0.1:{p['mtx_rtmp']}", "rtmpEncryption": "no", "srt": False, "moq": False,
            "hls": True, "hlsAddress": f"127.0.0.1:{p['mtx_hls']}", "hlsVariant": self.hls_variant,
            "webrtc": True, "webrtcAddress": f"127.0.0.1:{p['mtx_whep']}", "webrtcLocalUDPAddress": f":{p['mtx_webrtc']}",
            "webrtcLocalTCPAddress": "", "webrtcIPsFromInterfaces": True, "webrtcAdditionalHosts": ["127.0.0.1"],
            "webrtcICEServers2": [],
            "paths": {PATH: path},
        }

    def go2rtc_config(self) -> dict:
        p = self.ports
        config = {
            "api": {"listen": f"127.0.0.1:{p['g_api']}"},
            "rtsp": {"listen": f"127.0.0.1:{p['g_rtsp']}"},
            "webrtc": {"listen": f":{p['g_webrtc']}", "candidates": [f"127.0.0.1:{p['g_webrtc']}"], "ice_servers": []},
            "srtp": {"listen": ""},
            "log": {"level": "trace"},
            "streams": {PATH: [f"rtsp://127.0.0.1:{p['mtx_rtsp']}/{PATH}"]},
        }
        ffmpeg = binary("ffmpeg")
        if ffmpeg:
            config["ffmpeg"] = {"bin": ffmpeg}
        return config

    def feed_argv(self, feed: Feed) -> list[str]:
        ffmpeg = binary("ffmpeg") or "ffmpeg"
        argv = [ffmpeg, "-hide_banner", "-loglevel", "warning", "-re", "-stream_loop", "-1", "-i", str(feed.source), "-map", "0", "-c", "copy", "-copy_unknown"]
        if feed.transport == "tsraw":
            return [sys.executable, str(Path(__file__).with_name("udp_ts.py")), str(feed.source), str(self.ports["ts"])]
        if feed.transport == "ts":
            return [*argv, "-f", "mpegts", f"udp://127.0.0.1:{self.ports['ts']}?pkt_size=1316"]
        if feed.rtpflags:
            argv += ["-rtpflags", feed.rtpflags]
        return [*argv, "-f", "rtsp", "-rtsp_transport", "tcp", f"rtsp://127.0.0.1:{self.ports['mtx_rtsp']}/{PATH}"]

    # --- lifecycle -----------------------------------------------------------------------------------

    def _spawn(self, name: str, argv: list[str]) -> Child:
        child = Child(name, argv, self.work / f"{name}.log").start()
        self.children.append(child)
        return child

    def start(self, feed: Feed) -> None:
        (self.work / "mediamtx.yml").write_text(yaml.safe_dump(self.mediamtx_config(feed), sort_keys=False), encoding="utf-8")
        self._spawn("mediamtx", [str(MEDIAMTX), str(self.work / "mediamtx.yml")])
        if not wait_until(lambda: self._get(self.mtx_api("/v3/paths/list")) is not None, 60):
            raise RuntimeError("MediaMTX did not answer: " + self.children[-1].tail())
        self._spawn("feed", self.feed_argv(feed))
        if not wait_until(self.path_ready, 60):
            raise RuntimeError("the camera path never became ready: " + self.children[-1].tail(8))
        if self.with_go2rtc:
            (self.work / "go2rtc.yaml").write_text(yaml.safe_dump(self.go2rtc_config(), sort_keys=False), encoding="utf-8")
            self._spawn("go2rtc", [str(GO2RTC), "-config", str(self.work / "go2rtc.yaml")])
            if not wait_until(lambda: self._get(f"http://127.0.0.1:{self.ports['g_api']}/api/streams") is not None, 60):
                raise RuntimeError("go2rtc did not answer: " + self.children[-1].tail())

    def stop(self) -> None:
        for child in reversed(self.children):
            child.stop()
        self.children.clear()

    # --- addresses and the servers' own views ---------------------------------------------------------

    def mtx_api(self, path: str) -> str:
        return f"http://127.0.0.1:{self.ports['mtx_api']}{path}"

    def mtx_rtsp_url(self) -> str:
        return f"rtsp://127.0.0.1:{self.ports['mtx_rtsp']}/{PATH}"

    def go2rtc_rtsp_url(self) -> str:
        return f"rtsp://127.0.0.1:{self.ports['g_rtsp']}/{PATH}"

    def go2rtc_api(self, path: str) -> str:
        return f"http://127.0.0.1:{self.ports['g_api']}{path}"

    @staticmethod
    def _get(url: str, timeout: float = 3.0) -> bytes | None:
        try:
            with urllib.request.urlopen(url, timeout=timeout) as response:  # noqa: S310 - loopback
                return response.read()
        except OSError:
            return None

    def path_ready(self) -> bool:
        body = self._get(self.mtx_api(f"/v3/paths/get/{PATH}"))
        return bool(body) and bool(json.loads(body).get("ready"))

    def mediamtx_path(self) -> dict:
        """MediaMTX's own account of the path: its tracks (codec names) and readers."""
        body = self._get(self.mtx_api(f"/v3/paths/get/{PATH}"))
        return json.loads(body) if body else {}

    def read_recording(self, probe) -> dict:  # noqa: ANN001
        """What MediaMTX's recorder wrote of the path so far, read by `probe` (ffprobe_url): file names, sizes, streams.
        Parts are flushed every second, so the file is readable while MediaMTX still holds it."""
        import time

        time.sleep(4.0)
        files = sorted((self.work / "rec").rglob("*.*")) if (self.work / "rec").is_dir() else []
        files = [f for f in files if f.suffix in (".mp4", ".ts", ".m4s")]
        return {"files": [{"name": f.name, "bytes": f.stat().st_size, "probe": probe(str(f), count=True)} for f in files[:2]]}

    def log_notes(self) -> dict:
        """The lines of each server's log that say why something was refused or dropped."""
        notes: dict[str, list[str]] = {"mediamtx": [], "go2rtc": []}
        for server, keys in (("mediamtx", (" ERR ", " WAR ", "closed:", "is unsupported", "not supported", "unsupported")),
                             ("go2rtc", (" ERR ", " WRN ", " error", "unsupported", "not matched", "codecs"))):
            log = self.work / f"{server}.log"
            if log.is_file():
                lines = log.read_text(encoding="utf-8", errors="replace").splitlines()
                seen: list[str] = []
                for line in lines:
                    text = line[line.find(" ", 20) + 1:] if len(line) > 20 else line
                    if any(k in line for k in keys) and text not in seen and "register path" not in line \
                            and "wsarecv" not in line and "closed: read tcp" not in line and "going away" not in line:
                        seen.append(text)
                notes[server] = [t[:260] for t in seen[:14]]
        return notes

    def go2rtc_streams(self) -> dict:
        body = self._get(self.go2rtc_api("/api/streams"))
        return json.loads(body) if body else {}
