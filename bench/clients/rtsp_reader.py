"""RTSP readers: ffprobe processes that count what a consumer actually receives.

Each reader is one ffprobe over TCP interleaved (as every openIVR reader is),
reading for the run's duration and counting the video stream's packets
(no decoding: the reader should cost the machine as little as possible, so it
does not compete with the server under test). `frames=True` decodes and counts
frames instead, for a scenario that needs it.

The rate of a packet reader is read in wall-clock time (arrivals.py): ffprobe's
own window is a span of STREAM time, which a server that steps its timestamps
back stretches (M4 fix round 2, G2). Its packet count is kept as `count`, the
window's as `count_window`, and `per_s` is the window's.
"""

from __future__ import annotations

import json
import sys
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from clients.arrivals import MARGIN_S, SKIP_S, ArrivalCounter  # noqa: E402
from common import Child, binary  # noqa: E402

#: How often a reader's output is looked at for new packets.
TAIL_EVERY_S = 0.1


def reader_label(cam: int, sub: bool, suffix: str, k: int) -> str:
    """An RTSP reader's label, which names its output file: unique per stream
    read. `cam{n}-{k}` alone gave B07's recorder (camera_N_rec) and AI reader
    (camera_N_sub) one file, and two ffprobe writing it garbled both."""
    return f"cam{cam}{'-sub' if sub else ''}{suffix.replace('_', '-')}-{k + 1}"


@dataclass
class RtspReader:
    label: str
    url: str
    seconds: float
    workdir: Path
    frames: bool = False
    #: Dial again, for the time that is left, when a read ends without a picture
    #: (a stream that was not ready yet): what a recorder does. Real-camera runs
    #: only - the synthetic ones start from a camera that is already there.
    retry: bool = False
    child: Child | None = field(default=None, repr=False)
    attempts: int = field(default=0, repr=False)
    _read_seconds: float = field(default=0.0, repr=False)
    arrivals: ArrivalCounter = field(default_factory=ArrivalCounter, repr=False)
    _tail_thread: threading.Thread | None = field(default=None, repr=False)
    _began: float = field(default=0.0, repr=False)
    _stopping: threading.Event = field(default_factory=threading.Event, repr=False)
    _supervisor: threading.Thread | None = field(default=None, repr=False)

    def input_args(self) -> list[str]:
        """The input options of the URL (rtmp_reader.py's differ)."""
        return ["-rtsp_transport", "tcp", "-timeout", "10000000"]

    def argv(self, ffprobe: str, seconds: float | None = None) -> list[str]:
        # Packets are counted on every track (no decoding: the sound costs the
        # reader nothing), so that the result names the tracks the stream
        # carries (W6: the same tracks for every contender); frames are
        # decoded on the picture alone.
        # A packet reader also writes each packet's kind and stream, which the tail
        # of its output stamps with the time it arrived (arrivals.py): ffprobe's own
        # window is stream time, so it reads MARGIN_S longer than the window counted.
        count = "-count_frames" if self.frames else "-count_packets"
        entry = "stream=codec_type,codec_name,width,height,nb_read_frames" if self.frames else \
            "packet=codec_type,stream_index:stream=codec_type,codec_name,width,height,nb_read_packets"
        select = ["-select_streams", "v:0"] if self.frames else []
        span = (seconds or self.seconds) + (0.0 if self.frames else SKIP_S + MARGIN_S)
        return [
            ffprobe, "-v", "error", *self.input_args(),
            *select, "-read_intervals", f"%+{span:g}",
            count, "-show_entries", entry, "-of", "json", self.url,
        ]

    @property
    def out_path(self) -> Path:
        return self.workdir / f"reader-{self.label}.json"

    def _launch(self, seconds: float) -> None:
        ffprobe = binary("ffprobe")
        if ffprobe is None:
            raise FileNotFoundError("ffprobe not found (set OXRTC_FFPROBE)")
        self.attempts += 1
        self._read_seconds = seconds
        self.child = Child(f"reader-{self.label}", self.argv(ffprobe, seconds), self.out_path).start()
        self.arrivals = ArrivalCounter()
        if not self.frames:
            self._tail_thread = threading.Thread(target=self._tail, args=(self.child, self.arrivals),
                                                 name=f"tail-{self.label}", daemon=True)
            self._tail_thread.start()

    def _tail(self, child: Child, counter: ArrivalCounter) -> None:
        """Stamp what `child` writes with the time it arrived, until it exits (one last look after)."""
        offset = 0
        while True:
            popen = child.popen
            ended = popen is None or popen.poll() is not None
            now = time.monotonic()
            try:
                with self.out_path.open("rb") as fh:
                    fh.seek(offset)
                    data = fh.read()
            except OSError:
                data = b""
            if data:
                offset += len(data)
                counter.feed(data.decode("utf-8", errors="replace"), now)
            if ended:
                return
            time.sleep(TAIL_EVERY_S)

    def start(self) -> "RtspReader":
        self._began = time.monotonic()
        self._launch(self.seconds)
        if self.retry:
            self._supervisor = threading.Thread(target=self._supervise, name=f"reader-{self.label}", daemon=True)
            self._supervisor.start()
        return self

    def _streams(self) -> list[dict]:
        """The streams the last read left in its file."""
        try:
            text = self.out_path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            return []
        start = text.find("{")
        try:
            data = json.loads(text[start:]) if start >= 0 else {}
        except ValueError:
            return []
        return [s for s in data.get("streams") or [] if isinstance(s, dict)]

    def _read(self) -> tuple[dict, int | None]:
        """What the last read left in its file: (the video stream, its count or None)."""
        stream = next((s for s in self._streams() if s.get("codec_type", "video") == "video"), {})
        try:
            return stream, int(stream.get("nb_read_frames" if self.frames else "nb_read_packets"))
        except (TypeError, ValueError):
            return stream, None

    def _supervise(self) -> None:
        """Restart a read that ended with no count while time is left (see `retry`)."""
        while not self._stopping.is_set():
            popen = self.child.popen if self.child else None
            if popen is None:
                return
            try:
                popen.wait(timeout=1.0)
            except Exception:  # noqa: BLE001 - still running
                continue
            left = self.seconds - (time.monotonic() - self._began)
            if self._read()[1] is not None or left < 15 or self._stopping.is_set():
                return
            self.child.stop()
            if self._stopping.wait(2.0):
                return
            self._launch(left - 2.0)

    def result(self) -> dict:
        """Stop if still running, parse ffprobe's JSON (stdout and stderr share the file)."""
        if self.child is None:
            return {"label": self.label, "error": "not started"}
        deadline = time.monotonic() + self.seconds + 15
        while time.monotonic() < deadline:
            popen = self.child.popen
            if popen is not None and popen.poll() is not None and not (
                    self._supervisor is not None and self._supervisor.is_alive()):
                break
            time.sleep(0.5)
        self._stopping.set()
        if self._supervisor is not None:
            self._supervisor.join(timeout=5)
        self.child.stop()
        if self._tail_thread is not None:
            self._tail_thread.join(timeout=5)
        text = self.out_path.read_text(encoding="utf-8", errors="replace")
        stream, count = self._read()
        if not stream and self.arrivals.arrivals:
            # Killed before ffprobe wrote its streams: the packets' own count still stands.
            stream = {}
        elif not stream:
            return {"label": self.label, "error": text[-300:], "attempts": self.attempts}
        seconds = self._read_seconds  # a restarted read counted only the time it had left
        if not self.frames:
            return self._packets_result(stream, count, seconds)
        return {
            "label": self.label,
            "codec": stream.get("codec_name"),
            "width": stream.get("width"),
            "height": stream.get("height"),
            "counted": "frames" if self.frames else "packets",
            "count": count,
            "tracks": [f"{s.get('codec_type')}:{s.get('codec_name')}" for s in self._streams()],
            "attempts": self.attempts,
            "per_s": count / seconds if count is not None and seconds else None,
        }

    def _packets_result(self, stream: dict, count: int | None, seconds: float) -> dict:
        """A packet reader's figures: the rate is the packets that ARRIVED in `seconds` of wall clock."""
        in_window, read_s = self.arrivals.window(seconds)
        return {
            "label": self.label,
            "codec": stream.get("codec_name"),
            "width": stream.get("width"),
            "height": stream.get("height"),
            "counted": "packets",
            # ffprobe's own count (a span of STREAM time, M4 fix round 2 G2) and the wall-clock window's.
            "count": count,
            "count_window": in_window if self.arrivals.arrivals else None,
            "window_s": read_s,
            "window_cut_short": bool(self.arrivals.arrivals) and read_s < seconds - 2.0,
            "tracks": [f"{s.get('codec_type')}:{s.get('codec_name')}" for s in self._streams()],
            "attempts": self.attempts,
            "per_s": self.arrivals.rate(seconds),
            "per_s_stream_time": count / seconds if count is not None and seconds else None,
        }
