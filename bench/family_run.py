"""Family scenarios (H, M, J, O): the HTTP outputs and the process itself, against go2rtc and MediaMTX.

A WebRTC scenario (run.Run) drives a browser's viewers; a family scenario (`family:` in its file, kind in
scenario.FAMILY_KINDS) drives whatever its kind needs - hls.js and dash.js, go2rtc's own MSE player, a
<video src>, raw HLS and RTSP readers - from bench/families/<kind>.py. The camera side is the same
(a camera server, one FFmpeg publisher a camera, the emitter's clock read off it), so a frame code read in
a player is a latency against the same clock as the WebRTC rows.

A driver is a module with `drive(run, server, record)`; one that brings its own cameras (`OWN_CAMERAS = True`: the talk
scenarios' speaker camera fixture) gets no camera server and no publisher and has no emitter clock; one that starts and stops servers itself (O01 and
O02: the start is the figure) sets `MANAGES_SERVER = True` and gets `server = None`. What it records goes in
`record["family"]`, which bench/family_rows.py turns into the tables' rows.
"""

from __future__ import annotations

import importlib
import json
import time
from datetime import UTC, datetime
from pathlib import Path

import bitrate
import scenario as scenarios
from cams import media
from cams.publisher import CameraServer, Publisher, calibrate, stream_names
from common import binary, binary_version, machine_facts
from run import Run, redact_config
from sample import TreeSampler, background_load, summarize
from servers.base import Camera


def driver(kind: str):
    return importlib.import_module(f"families.{kind}")


class FamilyRun(Run):
    """One family scenario x contender x repetition."""

    def __init__(self, data, server_cls, rep, session_dir, duration):
        super().__init__(data, server_cls, rep, session_dir, duration)
        self.fam = scenarios.family(data) or {}
        self.profiles = scenarios.profiles(data)
        self.driver = driver(self.fam["kind"])
        self.cam_server: CameraServer | None = None
        self.sampler: TreeSampler | None = None
        self.sampler_wall0_ms = 0.0
        self.calibration: dict = {}
        self.cameras: list[Camera] = []

    # -- helpers for the drivers ----------------------------------------------------
    def make_server(self, cameras: list[Camera] | None = None, name: str | None = None, **options):
        """A server adapter of the contender for `cameras` (the scenario's, by default)."""
        cams = self.cameras if cameras is None else cameras
        opts = {**self.fam.get("options", {}), **options}
        return self.server_cls(self.dir / (name or "server"), cams, layout="plain", outputs=True, options=opts,
                               transcode_kbps=bitrate.synthetic(self.count, self.profiles[0].width,
                                                                self.profiles[0].height, self.profiles[0].fps))

    def start_sampling(self, server) -> TreeSampler:
        self.sampler = TreeSampler(server.pid).start()
        while self.sampler.t0 is None:
            time.sleep(0.01)
        self.sampler_wall0_ms = time.time() * 1000 - (time.monotonic() - self.sampler.t0) * 1000
        return self.sampler

    def window(self, start_wall_ms: float, end_wall_ms: float, skip_s: float = 0.0) -> dict:
        """The server tree's CPU and memory between two wall-clock instants (ms), from the samples so far."""
        assert self.sampler is not None
        a = (start_wall_ms - self.sampler_wall0_ms) / 1000 + skip_s
        b = (end_wall_ms - self.sampler_wall0_ms) / 1000
        return window_summary(self.sampler.samples, a, b)

    def stream(self, server, camera: int, sub: bool = False) -> str:
        return server.stream(camera, sub=sub)

    def clock(self, camera: int = 1) -> dict:
        """The camera's emitter clock as a probe wants it: E0, frame interval, the width its code was burnt at."""
        cal = self.calibration.get(str(camera)) or {}
        profile = self.profiles[camera - 1]
        return {"e0": cal.get("E0_ms"), "frame_ms": profile.frame_ms, "width": profile.width}

    def probe_channel(self) -> str:
        import os

        return os.environ.get("OXRTC_BROWSER_CHANNEL", "msedge")

    # -- the run ----------------------------------------------------------------------
    def execute(self) -> dict:
        record: dict = {
            "schema": 1, "run_id": self.run_id, "scenario": self.data, "repetition": self.rep + 1,
            "duration_s": self.duration, "started_at": datetime.now(UTC).isoformat(),
            "machine": machine_facts(),
            "tools": {"ffmpeg": binary_version(binary("ffmpeg"), ["-hide_banner", "-version"]),
                      "camera_server": binary_version(binary("go2rtc"), ["-version"]),
                      "node": binary_version(binary("node"), ["--version"])},
            "profile": self.profiles[0].__dict__, "family": {"kind": self.fam["kind"]},
        }
        record["background"] = background_load()
        server = None
        try:
            if not getattr(self.driver, "OWN_CAMERAS", False):
                self.cam_server = CameraServer(self.dir / "cams", self.count)
                self.cam_server.start()
                for i, profile in enumerate(self.profiles, start=1):
                    self.publishers[i] = Publisher(i, media.build(profile), profile, self.cam_server, self.dir / "cams").start()
                for pub in self.publishers.values():
                    pub.wait_ready()
                self.calibration = self._family_calibrate()
                record["calibration"] = self.calibration
                self.cameras = [Camera(i, *(self.cam_server.url(n) for n in stream_names(i)))
                                for i in range(1, self.count + 1)]
            if not getattr(self.driver, "MANAGES_SERVER", False):
                server = self.make_server()
                server.start({"copy"})
                record["server"] = server.describe()
                record["server_config"] = redact_config(server.config_text({"copy"}), server)
                self.start_sampling(server)
            else:
                probe = self.make_server(name="server-describe")
                record["server"] = probe.describe()
            self.driver.drive(self, server, record)
            if self.sampler is not None:
                record["samples"] = self.sampler.stop()
                self.sampler = None
                record["summary"] = summarize(record["samples"])
            if server is not None:
                record["server_alive_at_end"] = server.child.alive() if server.child else False
                if not record["server_alive_at_end"] and not getattr(self.driver, "SERVER_MAY_DIE", False):
                    raise RuntimeError("server under test exited during the run")
            record["status"] = "ok"
            problem = record["family"].get("problem")
            if problem:
                record["status"], record["error"] = "error", str(problem)[:2000]
        except Exception as err:  # noqa: BLE001 - a failed run is recorded, then the next one runs
            record["status"] = "error"
            record["error"] = f"{type(err).__name__}: {err}"[:2000]
        finally:
            self._halt.set()
            if self.sampler is not None:
                record.setdefault("samples", self.sampler.stop())
            if server is not None:
                server.stop()
            for pub in self.publishers.values():
                pub.stop()
            if self.cam_server is not None:
                self.cam_server.stop()
            record["ended_at"] = datetime.now(UTC).isoformat()
        self.json_path.parent.mkdir(parents=True, exist_ok=True)
        self.json_path.write_text(json.dumps(record), encoding="utf-8")
        return record

    def _family_calibrate(self) -> dict:
        import threading

        out: dict = {}
        wanted = self.fam.get("calibrate", [1])
        threads = []
        for cam in wanted[:8]:
            sub = stream_names(cam)[1]

            def job(cam=cam, sub=sub):
                out[str(cam)] = calibrate(self.cam_server.url(sub), self.profiles[cam - 1], self.dir / "cams", 8.0)

            t = threading.Thread(target=job, daemon=True)
            t.start()
            threads.append(t)
        for t in threads:
            t.join(timeout=30)
        return out


def window_summary(samples: list[dict], a: float, b: float) -> dict:
    """`sample.summarize` over the samples whose time lies in [a, b] seconds of the sampler's clock."""
    chosen = [s for s in samples if a <= s.get("t", 0) <= b]
    if len(chosen) < 2:
        return {}
    out = summarize(chosen, skip_s=0.0)
    out["window_s"] = round(chosen[-1]["t"] - chosen[0]["t"], 2)
    return out
