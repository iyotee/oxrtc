"""RTMP and HTTP-FLV readers (`rtmp:` and `flv:`, ingest_keys.py): what a consumer actually receives.

`RtmpReader` is the RTSP reader (rtsp_reader.py: ffprobe, packets of the first video stream stamped as
they arrive, the rate read in wall-clock time) with an input that is not RTSP. `CopyReader` is the other
common consumer, `ffmpeg -c copy -f null` (a recorder, a restreamer), counted by its own `-progress`
reports ten times a second.

Both say `first_packet_ms`: from the reader's start to the first packet it reports. It holds FFmpeg's own
start and its probe of the stream, the same for every server: compare it between contenders, do not read it
as the server's time alone.
"""

from __future__ import annotations

import re
import sys
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from clients.arrivals import MARGIN_S, SKIP_S, ArrivalCounter  # noqa: E402
from clients.rtsp_reader import TAIL_EVERY_S, RtspReader  # noqa: E402
from common import Child, binary  # noqa: E402

#: The longest a read or a write may stall before FFmpeg gives up, in microseconds.
RW_TIMEOUT_US = "10000000"
PROGRESS_FRAME = re.compile(r"^frame=\s*(\d+)\s*$")


def input_options(headers: dict[str, str]) -> list[str]:
    """FFmpeg's input options for an RTMP or HTTP URL; `headers` are an HTTP server's credentials."""
    options = ["-rw_timeout", RW_TIMEOUT_US]
    if headers:
        options += ["-headers", "".join(f"{k}: {v}\r\n" for k, v in headers.items())]
    return options


def first_packet_ms(arrivals: list[float], began: float) -> float | None:
    return (arrivals[0] - began) * 1000 if arrivals and began else None


@dataclass
class RtmpReader(RtspReader):
    headers: dict[str, str] = field(default_factory=dict, repr=False)

    def input_args(self) -> list[str]:
        return input_options(self.headers)

    def result(self) -> dict:
        out = super().result()
        out["first_packet_ms"] = first_packet_ms(self.arrivals.arrivals, self._began)
        return out


@dataclass
class CopyReader:
    """`ffmpeg -i url -c copy -f null -` (`frames`: the picture decoded) for `seconds`."""

    label: str
    url: str
    seconds: float
    workdir: Path
    frames: bool = False
    headers: dict[str, str] = field(default_factory=dict, repr=False)
    child: Child | None = field(default=None, repr=False)
    arrivals: ArrivalCounter = field(default_factory=ArrivalCounter, repr=False)
    count: int = 0
    _began: float = field(default=0.0, repr=False)
    _thread: threading.Thread | None = field(default=None, repr=False)

    @property
    def out_path(self) -> Path:
        return self.workdir / f"reader-{self.label}.log"

    def argv(self, ffmpeg: str) -> list[str]:
        output = ["-map", "0:v:0"] if self.frames else ["-map", "0:v:0", "-map", "0:a?", "-c", "copy"]
        return [
            ffmpeg, "-hide_banner", "-nostdin", "-loglevel", "error", "-nostats",
            "-progress", "pipe:1", "-stats_period", f"{TAIL_EVERY_S:g}",
            *input_options(self.headers), "-i", self.url,
            "-t", f"{self.seconds + SKIP_S + MARGIN_S:g}", *output, "-f", "null", "-",
        ]

    def start(self) -> "CopyReader":
        ffmpeg = binary("ffmpeg")
        if ffmpeg is None:
            raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG)")
        self._began = time.monotonic()
        self.child = Child(f"reader-{self.label}", self.argv(ffmpeg), self.out_path).start()
        self._thread = threading.Thread(target=self._tail, daemon=True, name=f"tail-{self.label}")
        self._thread.start()
        return self

    def feed(self, line: str, now: float) -> None:
        """One line of `-progress`: `frame=` is the pictures written so far; each new one arrived at `now`."""
        match = PROGRESS_FRAME.match(line)
        if match and (total := int(match.group(1))) > self.count:
            self.arrivals.arrivals.extend([now] * (total - self.count))
            self.count = total

    def _tail(self) -> None:
        offset, carry = 0, ""
        while True:
            popen = self.child.popen if self.child else None
            ended = popen is None or popen.poll() is not None
            now = time.monotonic()
            try:
                with self.out_path.open("rb") as fh:
                    fh.seek(offset)
                    data = fh.read()
            except OSError:
                data = b""
            offset += len(data)
            *lines, carry = (carry + data.decode("utf-8", errors="replace")).split("\n")
            for line in lines:
                self.feed(line.strip(), now)
            if ended:
                return
            time.sleep(TAIL_EVERY_S)

    def result(self) -> dict:
        if self.child is None:
            return {"label": self.label, "error": "not started"}
        deadline = self._began + self.seconds + 15
        while time.monotonic() < deadline and self.child.alive():
            time.sleep(0.2)
        self.child.stop()
        if self._thread is not None:
            self._thread.join(timeout=5)
        if not self.count:
            return {"label": self.label, "error": self.child.tail(5)[-300:] or "no picture"}
        in_window, read_s = self.arrivals.window(self.seconds)
        return {
            "label": self.label,
            "counted": "frames",
            "count": self.count,
            "count_window": in_window,
            "window_s": read_s,
            "window_cut_short": read_s < self.seconds - 2.0,
            "per_s": self.arrivals.rate(self.seconds),
            "first_packet_ms": first_packet_ms(self.arrivals.arrivals, self._began),
        }
