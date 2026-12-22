"""The servers of the HLS matrix and the read-back of what they make of an origin.

One server at a time, one origin, one stream `x`; every listener on a free 127.0.0.1 port, every protocol
nobody reads switched off. Both references start their source on demand (go2rtc always does; MediaMTX with
`sourceOnDemand`) so that the clock of a cell starts when its reader connects, and the origin's request log
is what the server did from then on.

    go2rtc          `streams: x: <url>`                       go2rtc 1.9.15's own HLS reader
    go2rtc_ffmpeg   `streams: x: ffmpeg:<url>#video=copy#audio=copy`   what go2rtc's README advises for what its reader cannot
    mediamtx        `paths: x: source: <url>`                 MediaMTX 1.21.3's HLS source (gohlslib)
    oxrtc           added by HSPR3 (a `Server` subclass with `source_for`)
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import threading
import time
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

import psutil
import yaml

from common import Child, binary, free_port, free_udp_port, wait_until

EXE = ".exe" if os.name == "nt" else ""
STREAM = "x"


def _reference(env: str, relative: str) -> Path:
    if os.environ.get(env):
        return Path(os.environ[env])
    for parent in Path(__file__).resolve().parents:
        if (parent / "bench-bin" / relative).is_file():
            return parent / "bench-bin" / relative
    return Path(relative)


MEDIAMTX = _reference("OXRTC_MEDIAMTX", f"mediamtx-v1.21.3/mediamtx{EXE}")
GO2RTC = _reference("OXRTC_GO2RTC", f"go2rtc-1.9.15/go2rtc{EXE}")
VERSIONS = {"ffmpeg": "FFmpeg 8.0.1 direct (control)", "go2rtc": "go2rtc 1.9.15", "go2rtc_ffmpeg": "go2rtc 1.9.15 + FFmpeg 8.0.1", "mediamtx": "MediaMTX 1.21.3"}


@dataclass
class Server:
    """A media server reading `source` (an HLS URL) on demand and serving it back as RTSP on `rtsp_port`."""

    name: str
    work: Path
    rtsp_port: int = 0
    api_port: int = 0
    children: list[Child] = field(default_factory=list)
    source: str = ""

    def __post_init__(self) -> None:
        shutil.rmtree(self.work, ignore_errors=True)
        self.work.mkdir(parents=True, exist_ok=True)
        self.rtsp_port, self.api_port = free_port(), free_port()

    @property
    def label(self) -> str:
        return VERSIONS.get(self.name, self.name)

    # --- configuration -----------------------------------------------------------------------------------

    def start(self, source: str) -> None:
        """Starts the server; a port another process took between the probe and the bind is a new draw, up to three times."""
        for attempt in range(3):
            try:
                return self._start(source)
            except RuntimeError:
                self.stop()
                if attempt == 2:
                    raise
                self.rtsp_port, self.api_port = free_port(), free_port()

    def _start(self, source: str) -> None:
        if self.name == "ffmpeg":  # the control: FFmpeg reads the origin itself, there is no server
            self.source = source
            return
        if self.name.startswith("go2rtc"):
            ffmpeg = f"ffmpeg:{source}#video=copy#audio=copy" if self.name == "go2rtc_ffmpeg" else source
            config = {"api": {"listen": f"127.0.0.1:{self.api_port}"}, "rtsp": {"listen": f"127.0.0.1:{self.rtsp_port}"},
                      "webrtc": {"listen": f":{free_udp_port()}", "ice_servers": []}, "srtp": {"listen": ""},
                      "log": {"level": "trace"}, "streams": {STREAM: [ffmpeg]}}
            if binary("ffmpeg"):
                config["ffmpeg"] = {"bin": binary("ffmpeg")}
            argv = [str(GO2RTC), "-config", str(self.work / "go2rtc.yaml")]
            (self.work / "go2rtc.yaml").write_text(yaml.safe_dump(config, sort_keys=False), encoding="utf-8")
            url = f"http://127.0.0.1:{self.api_port}/api/streams"
        else:
            config = {"logLevel": "debug", "logDestinations": ["stdout"], "authMethod": "internal",
                      "authInternalUsers": [{"user": "any", "pass": "", "ips": ["127.0.0.1/32"],
                                             "permissions": [{"action": "publish"}, {"action": "read"}, {"action": "api"}]}],
                      "api": True, "apiAddress": f"127.0.0.1:{self.api_port}", "metrics": False, "pprof": False, "playback": False,
                      "rtsp": True, "rtspTransports": ["tcp"], "rtspEncryption": "no", "rtspAddress": f"127.0.0.1:{self.rtsp_port}",
                      "rtpAddress": f"127.0.0.1:{free_udp_port()}", "rtcpAddress": f"127.0.0.1:{free_udp_port()}",
                      "rtmp": False, "srt": False, "hls": False, "webrtc": False, "moq": False,
                      "paths": {STREAM: {"source": source, "sourceOnDemand": True, "sourceOnDemandStartTimeout": "30s",
                                         "sourceOnDemandCloseAfter": "10s"}}}
            argv = [str(MEDIAMTX), str(self.work / "mediamtx.yml")]
            (self.work / "mediamtx.yml").write_text(yaml.safe_dump(config, sort_keys=False), encoding="utf-8")
            url = f"http://127.0.0.1:{self.api_port}/v3/paths/list"
        self.children.append(Child(self.name, argv, self.work / "server.log").start())
        if not wait_until(lambda: _get(url) is not None, 30):
            raise RuntimeError(f"{self.name} did not answer: " + self.children[-1].tail(6))

    def stop(self) -> None:
        for child in reversed(self.children):
            child.stop()
        self.children.clear()

    @property
    def pid(self) -> int:
        return self.children[0].pid if self.children else os.getpid()

    # --- what the server says about itself --------------------------------------------------------------

    def state(self) -> dict:
        """The server's own account of the stream: producers and their errors (go2rtc), the path's readiness (MediaMTX)."""
        if self.name.startswith("go2rtc"):
            body = _get(f"http://127.0.0.1:{self.api_port}/api/streams")
            return (json.loads(body) if body else {}).get(STREAM, {}) or {}
        body = _get(f"http://127.0.0.1:{self.api_port}/v3/paths/get/{STREAM}")
        data = json.loads(body) if body else {}
        return {"ready": data.get("ready"), "tracks": data.get("tracks"), "source": (data.get("source") or {}).get("type")}

    def log_notes(self, limit: int = 12) -> list[str]:
        """The lines of the server's log that say why something was refused, skipped or dropped."""
        keys = (" ERR ", " WAR ", " WRN ", "error", "unsupported", "not supported", "failed", "invalid", "closed:", "skipped", "ignor")
        log = self.work / "server.log"
        seen: list[str] = []
        if log.is_file():
            for line in log.read_text(encoding="utf-8", errors="replace").splitlines():
                text = line.strip()
                body = text[text.find(" ", 20) + 1:] if len(text) > 20 else text
                if any(k in text for k in keys) and body not in seen and "wsarecv" not in text and "going away" not in text \
                        and "unsupported scheme: ffmpeg:" not in text and "run rtsp" not in text[:70]:  # go2rtc's answer to a DESCRIBE before its FFmpeg published
                    seen.append(body)
        return [t[:240] for t in seen[:limit]]


def _get(url: str, timeout: float = 3.0) -> bytes | None:
    try:
        with urllib.request.urlopen(url, timeout=timeout) as answer:  # noqa: S310 - loopback
            return answer.read()
    except OSError:
        return None


class Sampler:
    """CPU (% of one core) and RSS of the server's process tree while it reads, sampled every 0.5 s."""

    def __init__(self, pid: int) -> None:
        self.pid, self.cpu, self.rss, self._stop = pid, [], [], threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True)

    def _tree(self) -> list[psutil.Process]:
        try:
            root = psutil.Process(self.pid)
            return [root, *root.children(recursive=True)]
        except psutil.Error:
            return []

    def _run(self) -> None:
        known: dict[int, psutil.Process] = {}
        while not self._stop.wait(0.5):
            total, rss = 0.0, 0
            for proc in self._tree():
                known.setdefault(proc.pid, proc)
                try:
                    total += known[proc.pid].cpu_percent(None)
                    rss += proc.memory_info().rss
                except psutil.Error:
                    continue
            self.cpu.append(total)
            self.rss.append(rss)

    def __enter__(self) -> "Sampler":
        self._tree()
        self._thread.start()
        return self

    def __exit__(self, *exc: object) -> None:
        self._stop.set()
        self._thread.join(2)

    def summary(self) -> dict:
        cpu = self.cpu[2:] or self.cpu  # the first sample of a process is 0
        return {"cpu_pct_mean": round(sum(cpu) / len(cpu), 1) if cpu else None, "rss_mib_max": round(max(self.rss) / 2 ** 20, 1) if self.rss else None}


def read_back(target: str | int, seconds: float, work: Path) -> dict:
    """Record `seconds` of `target` (an RTSP port, or a URL for the FFmpeg control) with FFmpeg (-c copy) and read the file:
    the tracks, the packets, the longest gap between video packets and the timestamps that go backwards.

    A source that stalls leaves FFmpeg waiting for its `-t`: after `seconds` + 8 it is stopped and what it wrote is read
    (a Matroska file ends anywhere), so a stall is a short recording and not a lost cell."""
    out = work / "readback.mkv"
    out.unlink(missing_ok=True)
    url = str(target) if "://" in str(target) else f"rtsp://127.0.0.1:{target}/{STREAM}"
    argv = [binary("ffmpeg") or "ffmpeg", "-hide_banner", "-nostdin", "-loglevel", "error", *(["-rtsp_transport", "tcp"] if url.startswith("rtsp") else []),
            "-i", url, "-t", f"{seconds}", "-map", "0", "-c", "copy", "-f", "matroska", str(out)]
    child = subprocess.Popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)  # noqa: S603
    stalled = False
    try:
        _, err = child.communicate(timeout=seconds + 8)
    except subprocess.TimeoutExpired:
        stalled = True
        child.kill()
        _, err = child.communicate()
    result: dict = {"exit": child.returncode, "stalled": stalled, "stderr": err.decode("utf-8", "replace").strip()[-300:]}
    if not out.is_file() or out.stat().st_size == 0:
        return result | {"streams": []}
    probe = subprocess.run([binary("ffprobe") or "ffprobe", "-v", "error", "-count_packets", "-show_entries",
                            "stream=index,codec_type,codec_name,profile,width,height,sample_rate,channels,pix_fmt,nb_read_packets",
                            "-show_entries", "packet=stream_index,pts_time,flags", "-of", "json", str(out)], capture_output=True, timeout=120)  # noqa: S603
    data = json.loads(probe.stdout or b"{}")
    streams = [{k: v for k, v in s.items() if v not in (None, "N/A")} for s in data.get("streams", [])]
    kinds = {s["index"]: s.get("codec_type") for s in streams}
    video = [float(p["pts_time"]) for p in data.get("packets", []) if kinds.get(p["stream_index"]) == "video" and p.get("pts_time")]
    key = sum(1 for p in data.get("packets", []) if kinds.get(p["stream_index"]) == "video" and "K" in p.get("flags", ""))
    gaps = [b - a for a, b in zip(video, video[1:])]
    return result | {"streams": streams, "video_packets": len(video), "keyframes": key,
                     "max_gap_s": round(max(gaps), 3) if gaps else None, "backward_steps": sum(1 for g in gaps if g < -0.5),
                     "span_s": round(video[-1] - video[0], 2) if len(video) > 1 else 0}


def now_ms() -> float:
    return time.time() * 1000
