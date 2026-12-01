"""When a reader's packets arrived: the rate a consumer is given, in wall-clock time.

`ffprobe -count_packets -read_intervals %+180` reads until 180 s of STREAM time
have passed, by the packets' own timestamps. A server that steps its
timestamps back (MediaMTX's republished `camera_N_rec` does, by about 0.79 s,
41-302 times in a run: "non monotonically increasing dts") makes that window
longer than 180 s of wall clock, so the count over 180 holds too many packets
and the rate reads high: RC5's recorders read 14.5 a second from a camera that
makes 14.3 (bench round 2, M4-fix-2.md G2).

ffprobe writes each packet as it reads it, so a reader that follows the output
file stamps every packet with the monotonic time at which it arrived. The rate
is then the packets that arrived in a window of wall clock, whatever their
timestamps say.

Two facts shape the window. ffprobe has read ahead during its probe (the first
seconds of the stream sit in a buffer) and writes all of those at once when
the packets begin: they did not arrive at the pace of the stream, so the first
`SKIP_S` seconds after the first packet are left out of the window, and the
window is `seconds` long from there. And the read itself must run past the end
of the window (the caller asks ffprobe for `seconds + MARGIN_S`), so that the
last packets of the window are not cut by the timestamps.
"""

from __future__ import annotations

import re
from dataclasses import dataclass, field

#: The seconds after the first packet that are not counted: the probe's buffered packets.
SKIP_S = 1.0
#: ffprobe is asked to read this much longer than the window, in stream time.
MARGIN_S = 4.0
#: A packet of the JSON ffprobe writes: `packet=codec_type,stream_index` gives these two keys in this order.
PACKET = re.compile(r'"codec_type":\s*"video",\s*"stream_index":\s*(\d+)')
#: Sections that follow the packets: from the first of them on, nothing is a packet.
AFTER_PACKETS = re.compile(r'"(?:programs|stream_groups|streams)":')
#: A match can straddle two reads: this much of the unmatched end is kept.
CARRY = 200


@dataclass
class ArrivalCounter:
    """The arrival times of one read's first video stream's packets."""

    arrivals: list[float] = field(default_factory=list)
    _buf: str = field(default="", repr=False)
    _index: str | None = field(default=None, repr=False)
    _done: bool = field(default=False, repr=False)

    def feed(self, text: str, now: float) -> None:
        """Account for `text`, newly written to the output, as arrived at `now` (monotonic seconds)."""
        if self._done or not text:
            return
        buf = self._buf + text
        end = AFTER_PACKETS.search(buf)
        limit = end.start() if end else len(buf)
        used = 0
        for match in PACKET.finditer(buf, 0, limit):
            used = match.end()
            if self._index is None:
                self._index = match.group(1)
            if match.group(1) == self._index:
                self.arrivals.append(now)
        if end:
            self._done, self._buf = True, ""
        else:
            rest = buf[used:]
            self._buf = rest[-CARRY:]

    def window(self, seconds: float, skip_s: float = SKIP_S) -> tuple[int, float]:
        """(packets that arrived in the `seconds` of wall clock that begin `skip_s` after the first, how long
        that window was read: `seconds`, or less when the output stopped before its end)."""
        if not self.arrivals:
            return 0, 0.0
        begin = self.arrivals[0] + skip_s
        end = begin + seconds
        count = sum(1 for t in self.arrivals if begin <= t < end)
        return count, max(0.0, min(end, self.arrivals[-1]) - begin)

    def rate(self, seconds: float, skip_s: float = SKIP_S) -> float | None:
        """Packets a second over the window (see `window`); None when no packet arrived."""
        if not self.arrivals or seconds <= 0:
            return None
        return self.window(seconds, skip_s)[0] / seconds
