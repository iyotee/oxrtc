"""The camera server of the rig: a MediaMTX holding a few publications, and what it was asked.

FFmpeg copies `scripts/smoke_camera.h264` (no encoding) to each camera path, so a gateway's `source: rtsp://...` has
something real to pull. The camera server logs at debug level; every request a gateway sends it is a line of that
log, and `requests_since` turns the lines after an offset into the URLs asked (`$G1` and `$MTX_QUERY` are visible
there: plan section 2, M7). Only the DESCRIBE and SETUP URLs are kept, with the host and port masked.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

from gateway import Gateway, log_messages, probe_port  # noqa: F401  (log_messages re-exported for callers)

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "bench"))

from common import Child, binary, wait_until  # noqa: E402

SAMPLE = REPO / "scripts" / "smoke_camera.h264"
#: The names the camera publishes. A case's sources point at these (`{camera}` is `127.0.0.1:<port>`).
CAMERA_PATHS = ("camera/1", "camera/2", "camera/12", "cam1", "a/b", "x")
ASKED = re.compile(r"\[c->s\] (DESCRIBE|SETUP|PLAY|OPTIONS|ANNOUNCE) rtsp://127\.0\.0\.1:\d+(\S*)")


class CameraServer:
    def __init__(self, exe: str, workdir: Path, paths: tuple[str, ...] = CAMERA_PATHS):
        self.gw = Gateway(exe, workdir, "camera", {"paths": {"all_others": None}})
        self.paths, self.publishers = paths, []

    @property
    def authority(self) -> str:
        return f"127.0.0.1:{self.gw.rtsp_port}"

    def start(self) -> "CameraServer":
        self.gw.start()
        ffmpeg = binary("ffmpeg")
        if ffmpeg is None:
            raise RuntimeError("ffmpeg not found (OXRTC_FFMPEG)")
        # A raw H.264 file cannot be looped by FFmpeg (it ends the loop with "Operation not permitted"): remux once.
        loop = self.gw.workdir / "camera.mp4"
        subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-framerate", "25", "-f", "h264",
                        "-i", str(SAMPLE), "-c", "copy", str(loop)], check=True, timeout=60)
        for i, path in enumerate(self.paths):
            argv = [ffmpeg, "-hide_banner", "-loglevel", "error", "-re", "-stream_loop", "-1", "-i", str(loop),
                    "-c", "copy", "-f", "rtsp", "-rtsp_transport", "tcp", f"rtsp://{self.authority}/{path}"]
            self.publishers.append(Child(f"cam{i}", argv, self.gw.workdir / f"camera-pub{i}.log").start())
        ready = lambda: all(self._ready(p) for p in self.paths)  # noqa: E731
        if not wait_until(ready, 30.0):
            self.stop()
            raise RuntimeError("the camera server's publications did not come up")
        return self

    def _ready(self, path: str) -> bool:
        status, body = self.gw.api("GET", f"/v3/paths/get/{path}")
        return status == 200 and bool(body and body.get("ready"))

    def stop(self) -> None:
        for p in self.publishers:
            p.stop()
        self.publishers = []
        self.gw.stop()

    def offset(self) -> int:
        return len(self.gw.log_lines())

    def requests_since(self, offset: int) -> list[str]:
        """`METHOD /path?query` of each DESCRIBE and SETUP asked of the camera since `offset` (the host masked)."""
        out: list[str] = []
        for line in self.gw.log_lines()[offset:]:
            m = ASKED.search(line)
            if m and m.group(1) in ("DESCRIBE", "SETUP"):
                request = f"{m.group(1)} {m.group(2) or '/'}"
                if request not in out:  # the UDP attempt and its TCP retry ask the same URL twice
                    out.append(request)
        return out
