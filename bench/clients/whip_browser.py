"""Python side of the publishing browser (whip_publisher.mjs): the job in, the connections and the camera's
clock out (PW1-PW4; whip_keys.py says what a group asks for).

One headless Edge holds every browser publisher of an `ingest:` group. It is a `Child` like any client: started
from an argument vector, stopped through its own handle. The run talks to it through three small files in its
working folder, so that no signal has to cross a Windows process boundary:

    status.json   written by the browser as publishers connect: how many are up, failed, and what each did
    go.json       written by the run when its measured window starts (the faults' clock)
    stop          written by the run at the end: the browser ends its sessions and writes out.json

What a run keeps of it (`figures`): when each publisher connected, what it sent, and the emitter's clock - the
wall time at which each picture of the camera was on the publisher's own screen - so that a viewer's latency is
read against it exactly as L01 reads it against the camera server (the same frame code, the same method).
"""

from __future__ import annotations

import json
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import framecode  # noqa: E402
from common import Child, binary  # noqa: E402

SCRIPT = Path(__file__).resolve().parent / "whip_publisher.mjs"
#: The longest the browser is given to connect every publisher (a busy machine takes 20 s for one).
CONNECT_TIMEOUT_S = 120.0
#: The longest it is given to end its sessions and close (23 s measured on a machine under full load).
FINISH_TIMEOUT_S = 120.0


@dataclass
class PublisherSpec:
    """One camera's publisher: where it publishes and how."""

    camera: int
    mode: str  # whip: the bench's own page POSTs the offer | page: the server's own publish page
    url: str  # the WHIP address (mode whip) or the page's (mode page)
    headers: dict = field(default_factory=dict)
    driver: str | None = None  # the page's kind (mode page): go2rtc | mediamtx
    fault: dict | None = None

    @property
    def label(self) -> str:
        return f"cam{self.camera}"

    def job(self) -> dict:
        return {"label": self.label, "mode": self.mode, "url": self.url, "headers": self.headers,
                "driver": self.driver, **({"fault": self.fault} if self.fault else {})}


class WhipBrowser:
    """The browser and its three files."""

    def __init__(self, workdir: Path, specs: list[PublisherSpec], *, origin: str, codec: str, bitrate_kbps: int,
                 reference_width: int, capture_args: list[str], channel: str = "msedge",
                 credentials: tuple[str, str] | None = None):
        self.workdir = workdir
        self.specs = specs
        self.status_path = workdir / "status.json"
        self.go_path = workdir / "go.json"
        self.stop_path = workdir / "stop"
        self.out_path = workdir / "out.json"
        self.job = {
            "channel": channel, "origin": origin, "codec": codec, "bitrateKbps": bitrate_kbps,
            "referenceWidth": reference_width, "captureArgs": capture_args,
            "statusPath": str(self.status_path), "goPath": str(self.go_path), "stopPath": str(self.stop_path),
            "publishers": [s.job() for s in specs],
            **({"username": credentials[0], "password": credentials[1]} if credentials else {}),
        }
        self.child: Child | None = None
        self.started_wall_ms: float | None = None
        self.result: dict | None = None

    def start(self) -> "WhipBrowser":
        node = binary("node")
        if node is None:
            raise FileNotFoundError("node not found (set OXRTC_NODE)")
        self.workdir.mkdir(parents=True, exist_ok=True)
        for path in (self.status_path, self.go_path, self.stop_path, self.out_path):
            path.unlink(missing_ok=True)
        job_path = self.workdir / "publisher-job.json"
        job_path.write_text(json.dumps(self.job), encoding="utf-8")
        self.child = Child("publisher-browser", [node, str(SCRIPT), str(job_path), str(self.out_path)],
                           self.workdir / "publisher-browser.log").start()
        self.started_wall_ms = time.time() * 1000
        return self

    def status(self) -> dict:
        """What the browser has written of its progress (an empty dict before its first write)."""
        try:
            return json.loads(self.status_path.read_text(encoding="utf-8"))
        except (OSError, ValueError):  # not there yet, or caught half written
            return {}

    def wait_connected(self, timeout: float = CONNECT_TIMEOUT_S) -> dict:
        """The status once every publisher has connected or failed; the browser's own death is an error."""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            status = self.status()
            if status and status.get("connected", 0) + status.get("failed", 0) >= status.get("total", len(self.specs)):
                return status
            if self.child is not None and not self.child.alive():
                raise RuntimeError(f"the publishing browser ended before it connected:\n{self.child.tail()}")
            time.sleep(0.25)
        raise RuntimeError(f"the publishers did not all connect within {timeout:.0f} s: {self.status()}")

    def go(self, t0_wall_ms: float) -> None:
        """The measured window starts now: a fault's `at_s` counts from `t0_wall_ms`."""
        self.go_path.write_text(json.dumps({"t0_wall_ms": t0_wall_ms}), encoding="utf-8")

    def finish(self, timeout: float = FINISH_TIMEOUT_S) -> dict:
        """End the sessions and read what the browser saw (once; then the same dict again)."""
        if self.result is not None:
            return self.result
        self.stop_path.write_text("1", encoding="utf-8")
        deadline = time.monotonic() + timeout
        # the output is renamed into place before the browser closes (which can take half a minute under load)
        while self.child is not None and self.child.alive() and not self.out_path.is_file() and time.monotonic() < deadline:
            time.sleep(0.25)
        try:
            self.result = json.loads(self.out_path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            tail = self.child.tail() if self.child else ""
            self.result = {"error": f"the publishing browser wrote no output: {tail[-400:]}", "pages": [], "events": []}
        self.stop()
        return self.result

    def stop(self) -> None:
        if self.child is not None:
            self.child.stop()


class BrowserCamera:
    """What `run.publishers[camera]` holds for a camera a browser publishes: the interface of `IngestPublisher`
    (the run starts, waits for and stops its publishers alike), the browser being the group's one."""

    restarts = 0

    def __init__(self, camera: int, browser: WhipBrowser):
        self.camera = camera
        self.browser = browser
        #: When this publisher POSTed its offer (or created it, for a page): the publisher's start, as FFmpeg's is.
        self.started_wall_ms: float | None = None

    @property
    def child(self) -> Child | None:
        return self.browser.child

    def wait_ready(self, timeout: float = 0) -> None:
        """Nothing to wait for: `WhipBrowser.wait_connected` did."""

    def stop(self) -> None:
        self.browser.stop()


# -- what the browser measured ---------------------------------------------------------------------


def emitter_clock(local: list, frame_ms: float) -> float | None:
    """E0 such that picture `n` of the camera was on the publisher's screen at E0 + n x frame_ms (mod the code's
    wrap): the same estimate `cams.publisher.calibrate` makes off the camera server - the smallest bound of
    `wall - n x frame_ms` over the pictures whose code reads consistently - from the browser's own readings.

    The browser's screen is a little behind its camera (a frame or two of the compositor's): every contender's
    viewers are read against the same offset, so the figure is a latency short by it, never a difference between
    servers.
    """
    codes = [c for _, c in local]
    good = [s for s, ok in zip(local, framecode.consistent(codes)) if ok and s[1] >= 0]
    return framecode.calibrate([(w, c) for w, c in good], frame_ms) if good else None


def _mean(values: list[float]) -> float | None:
    return sum(values) / len(values) if values else None


def video_send(stats: list[dict]) -> dict:
    """What a publisher sent over the second half of its readings: the codec, the rate, the pictures a second and
    why the browser held it back. Sent bytes are read as differences, so a publisher that restarted keeps its
    last session's."""
    video = [s for s in stats if s.get("type") == "outbound-rtp" and s.get("kind") == "video" and "bytesSent" in s]
    if len(video) < 3:
        return {}
    half = video[len(video) // 2:]
    first, last = half[0], half[-1]
    span = (last["wall"] - first["wall"]) / 1000
    out: dict = {"codec": last.get("codec"), "width": last.get("frameWidth"), "height": last.get("frameHeight"),
                 "encoder": last.get("encoderImplementation"), "pli_count": last.get("pliCount"),
                 "nack_count": last.get("nackCount"), "key_frames": last.get("keyFramesEncoded")}
    if span > 0 and last["bytesSent"] >= first["bytesSent"]:
        out["send_kbps"] = 8 * (last["bytesSent"] - first["bytesSent"]) / span / 1000
        out["send_fps"] = (last.get("framesEncoded", 0) - first.get("framesEncoded", 0)) / span
    held: dict[str, int] = {}
    for s in half:
        reason = s.get("qualityLimitationReason")
        if reason:
            held[reason] = held.get(reason, 0) + 1
    out["limited_by"] = held
    return out


def page_of(out: dict, label: str) -> dict:
    """The page's snapshot (its connections, its camera's readings) the publisher `label` lives in."""
    pages = out.get("pages") or []
    index = next((p.get("page") for p in out.get("publishers") or [] if p.get("label") == label), None)
    return pages[index] if index is not None and 0 <= index < len(pages) else {}


def figures(out: dict, spec: PublisherSpec) -> dict:
    """One publisher's figures out of the browser's output."""
    page = page_of(out, spec.label)
    mine = next((p for p in page.get("publishers") or [] if p.get("label") == spec.label), None)
    attempts = list((mine or {}).get("attempts") or [])
    pcs = page.get("pcs") or []
    fig: dict = {"label": spec.label, "mode": spec.mode, "camera": spec.camera}
    if spec.mode == "whip":
        good = [a for a in attempts if a.get("connectMs") is not None]
        first = good[0] if good else {}
        fig.update(attempts=len(attempts), failed_attempts=len(attempts) - len(good),
                   connect_ms=first.get("connectMs"), answer_ms=first.get("answerMs"),
                   media_ms=first.get("mediaMs"), status=first.get("status"), headers=first.get("headers"),
                   error=next((a["error"] for a in attempts if a.get("error")), None))
        # the connection of the last session that connected: a publisher that came back sends on a new one
        pc = next((p for p in pcs if good and p.get("offerAt") == good[-1].get("offerAt")), {})
    else:
        # a page may open a connection it never offers (MediaMTX's makes one before the user acts): only the ones
        # that sent an offer are attempts, and the figures are those of the last that connected
        offered_pcs = [p for p in pcs if p.get("offerAt")]
        linked = [p for p in offered_pcs if p.get("connectedAt")]
        pc = (linked or offered_pcs or pcs or [{}])[-1]
        connected, offered = pc.get("connectedAt"), pc.get("offerAt")
        fig.update(attempts=len(offered_pcs), failed_attempts=len(offered_pcs) - len(linked),
                   connect_ms=(connected - offered) if connected and offered else None)
    stats = (pc or {}).get("stats") or []
    fig["video"] = video_send(stats)
    audio = [s for s in stats if s.get("type") == "outbound-rtp" and s.get("kind") == "audio"]
    fig["audio_codec"] = audio[-1].get("codec") if audio else None
    rtt = [s["roundTripTime"] * 1000 for s in stats if s.get("type") == "remote-inbound-rtp" and s.get("roundTripTime")]
    fig["rtt_ms"] = _mean(rtt)
    fig["capture"] = page.get("capture")
    fig["hooks_errors"] = page.get("errors")
    return fig


def origin_of(url: str) -> str:
    parts = urlsplit(url)
    return f"{parts.scheme}://{parts.netloc}"
