"""Cameras that publish INTO the server under test (`ingest:`, ingest_keys.py).

One FFmpeg a camera, as for the pulled ones (publisher.py), with the same real-time loop over the same
media: it pushes main and substream to the camera server - the emitter's clock is read there, as for every
other scenario, so a latency counts the server under test's whole path - and, from the same demuxer, one
copy of the main stream for each of the camera's publications into the server under test (`-c copy`: what
is measured is the server's cost, not an encoder's). It is started once that server is healthy, started
again when it ends (counted in `restarts`), and stopped through its own handle.
"""

from __future__ import annotations

import sys
import threading
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from cams.publisher import Publisher  # noqa: E402
from common import Child, binary  # noqa: E402

#: protocol -> the output arguments that push to a URL. Each protocol of ingest_keys.PROTOCOLS has one.
#: WHIP: the picture copied, the sound made Opus at 48 kHz in two channels (what FFmpeg's whip muxer takes).
OUTPUTS = {"rtmp": ["-c", "copy", "-f", "flv"],
           "rtsp": ["-c", "copy", "-f", "rtsp", "-rtsp_transport", "tcp"],
           "whip": ["-c:v", "copy", "-c:a", "libopus", "-ar", "48000", "-ac", "2", "-b:a", "32k", "-f", "whip"]}
#: A publisher the server keeps refusing is not restarted for ever.
MAX_RESTARTS = 50
#: The pause before a publisher that ended is started again.
RESTART_PAUSE_S = 0.5


def stream_names_of(base: str, suffix: str, copies: int) -> list[str]:
    """The names one camera's publications have on the server under test."""
    return [f"{base}{suffix}" if k == 0 else f"{base}{suffix}-{k + 1}" for k in range(copies)]


@dataclass
class IngestPublisher(Publisher):
    """`Publisher`, plus a push of the main stream to each of `urls` in the server under test."""

    protocol: str = "rtmp"
    urls: list[str] = field(default_factory=list)
    restarts: int = 0
    _halt: threading.Event = field(default_factory=threading.Event, repr=False)
    _lock: threading.Lock = field(default_factory=threading.Lock, repr=False)
    _thread: threading.Thread | None = field(default=None, repr=False)

    def argv(self, ffmpeg: str) -> list[str]:
        argv = super().argv(ffmpeg)
        audio = ["-map", "0:a:0?"] if self.profile.audio != "none" else []
        for url in self.urls:
            argv += ["-map", "0:v:0", *audio, *OUTPUTS[self.protocol], url]
        return argv

    def _spawn(self, ffmpeg: str) -> Child:
        # One log per start: a Child truncates its log, and the first failure is the one worth reading.
        suffix = f"-{self.restarts}" if self.restarts else ""
        return Child(f"cam{self.index}-ingest", self.argv(ffmpeg),
                     self.workdir / f"cam{self.index}-ingest{suffix}.log").start()

    def start(self) -> "IngestPublisher":
        import time

        ffmpeg = binary("ffmpeg_whip" if self.protocol == "whip" else "ffmpeg")
        if ffmpeg is None:
            raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG; OXRTC_FFMPEG_WHIP for WHIP)")
        self.child = self._spawn(ffmpeg)
        self.started_wall_ms = time.time() * 1000
        self._thread = threading.Thread(target=self._supervise, args=(ffmpeg,), daemon=True,
                                        name=f"ingest-cam{self.index}")
        self._thread.start()
        return self

    def _supervise(self, ffmpeg: str) -> None:
        while not self._halt.is_set():
            if self.child is not None and self.child.alive():
                self._halt.wait(0.1)
                continue
            if self.restarts >= MAX_RESTARTS or self._halt.wait(RESTART_PAUSE_S):
                return
            with self._lock:
                if self._halt.is_set():
                    return
                if self.child is not None:
                    self.child.stop()
                self.restarts += 1
                self.child = self._spawn(ffmpeg)

    def stop(self) -> None:
        self._halt.set()
        with self._lock:
            super().stop()
        if self._thread is not None:
            self._thread.join(timeout=5)
