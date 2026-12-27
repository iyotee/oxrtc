"""A VOD playlist shown as a live one: the window of N segments slides forward in real time.

The fixtures are encoded once (fixtures.py) and the origin replays them, so a live origin costs no encoder while a
cell is measured and its behaviour is repeatable to the segment: the same segments at the same instants for every
server that reads it. A real origin's moves are switches here:

  window         segments in the playlist at once (the first playlist already holds them: a live origin has run)
  base_seq       the first media sequence number (a real origin is long past 0)
  restarts       ages (seconds of the origin's life) at which the origin restarts: sequence 0 again and the
                 fixture's first segment again, whose timestamps go back to where they started
  freeze         (from, to): the playlist stops changing for that long while the origin lives
  on_end         what happens after the last segment: "stall" (the playlist stops), "endlist" (EXT-X-ENDLIST) or
                 "loop" (the origin restarts at sequence 0)
  lead           seconds the origin is already into its current segment when the cell's clock starts (default 55 % of a
                 segment): a new segment is published at 0.55 d, 1.55 d... and not at d, 2d..., so that a reader whose
                 reload timer is one segment long never polls on the instant the next segment appears (measured: MediaMTX
                 1.21.3 reloads 1.98 s after its first request and, at 2 s segments, stopped on "next segment not found"
                 whenever the origin published at exactly 2.00 s; a real origin has no phase in common with its readers)
  limit          only the first N segments exist (an origin that stops, to see what a reader does at the end)
  wallclock_pdt  EXT-X-PROGRAM-DATE-TIME tags become the real time of each segment, as a live origin writes them
"""

from __future__ import annotations

import re
import time
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone
from pathlib import Path

GLOBAL = ("#EXTM3U", "#EXT-X-VERSION", "#EXT-X-TARGETDURATION", "#EXT-X-MEDIA-SEQUENCE", "#EXT-X-PLAYLIST-TYPE",
          "#EXT-X-ENDLIST", "#EXT-X-DISCONTINUITY-SEQUENCE", "#EXT-X-INDEPENDENT-SEGMENTS", "#EXT-X-ALLOW-CACHE")
STICKY = ("#EXT-X-MAP", "#EXT-X-KEY")
EXTINF = re.compile(r"#EXTINF:([\d.]+)")


@dataclass
class Vod:
    """A parsed VOD media playlist: the global tags and the entries (the tags before a URI, then the URI)."""

    header: list[str]
    entries: list[list[str]]
    durations: list[float]

    @classmethod
    def parse(cls, text: str) -> "Vod":
        header: list[str] = []
        entries: list[list[str]] = []
        pending: list[str] = []
        for line in (ln.strip() for ln in text.splitlines()):
            if not line:
                continue
            if line.startswith("#"):
                (header if line.startswith(GLOBAL) else pending).append(line)
            else:
                entries.append([*pending, line])
                pending = []
        durations = [float(m.group(1)) for e in entries for m in [next((EXTINF.match(x) for x in e if EXTINF.match(x)), None)] if m]
        return cls([h for h in header if not h.startswith(("#EXT-X-MEDIA-SEQUENCE", "#EXT-X-ENDLIST", "#EXT-X-PLAYLIST-TYPE", "#EXT-X-DISCONTINUITY-SEQUENCE", "#EXTM3U"))],
                   entries, durations)


@dataclass
class Replay:
    """The live view of one or more VOD media playlists of `root` (names listed in `playlists`)."""

    root: Path
    playlists: list[str]
    window: int = 6
    base_seq: int = 0
    restarts: list[float] = field(default_factory=list)
    freeze: tuple[float, float] | None = None
    on_end: str = "stall"
    wallclock_pdt: bool = False
    limit: int | None = None  # only the first N segments exist: the origin runs dry after them
    lead: float | None = None  # seconds into the current segment at age 0; None: 55 % of the first segment's duration

    def __post_init__(self) -> None:
        self.vods = {n: Vod.parse((self.root / n).read_text(encoding="utf-8")) for n in self.playlists}
        if self.limit:
            for vod in self.vods.values():
                vod.entries, vod.durations = vod.entries[:self.limit], vod.durations[:self.limit]
        self.wall0 = time.time()

    @classmethod
    def from_file(cls, path: Path, **kwargs) -> "Replay":  # noqa: ANN003
        return cls(path.parent, [path.name], **kwargs)

    def owns(self, name: str) -> bool:
        return name in self.vods

    # --- the window at an instant ------------------------------------------------------------------------

    def _epoch(self, age: float, vod: Vod) -> tuple[float, int]:
        """(seconds since the last (re)start, index of the restart) at `age`, restarts included."""
        epoch, number = 0.0, 0
        for moment in sorted(self.restarts):
            if age >= moment:
                epoch, number = moment, number + 1
        if self.on_end == "loop":
            span = sum(vod.durations) + 1e-6
            since = age - epoch
            return since % span, number + int(since // span)
        return age - epoch, number

    def position(self, name: str, age: float) -> tuple[int, int, bool]:
        """(first entry shown, one past the last, ended) at `age`."""
        vod = self.vods[name]
        if self.freeze and self.freeze[0] <= age < self.freeze[1]:
            age = self.freeze[0]
        since, _ = self._epoch(age, vod)
        since += self.lead if self.lead is not None else 0.55 * (vod.durations[0] if vod.durations else 0.0)
        published, total = 0.0, 0
        for d in vod.durations:
            if published + d > since:
                break
            published += d
            total += 1
        end = min(total + self.window, len(vod.entries))
        return max(end - self.window, 0), end, end >= len(vod.entries) and total + self.window >= len(vod.entries)

    def playlist(self, name: str, age: float) -> str:
        vod = self.vods[name]
        first, end, finished = self.position(name, age)
        target = max(int(-(-max(vod.durations, default=1) // 1)), 1)
        header = [h for h in vod.header if not h.startswith("#EXT-X-TARGETDURATION")]
        discontinuities = sum(1 for e in vod.entries[:first] if "#EXT-X-DISCONTINUITY" in e)
        lines = ["#EXTM3U", *header[:1], f"#EXT-X-TARGETDURATION:{target}", f"#EXT-X-MEDIA-SEQUENCE:{self.base_seq + first}"]
        lines += header[1:]
        if discontinuities:
            lines.append(f"#EXT-X-DISCONTINUITY-SEQUENCE:{discontinuities}")
        shown = vod.entries[first:end]
        for tag in STICKY:  # a tag stated once at the top of the VOD still holds for a window that starts later
            if first and not any(x.startswith(tag) for e in shown[:1] for x in e):
                last = next((x for e in reversed(vod.entries[:first]) for x in reversed(e) if x.startswith(tag)), None)
                if last:
                    shown = [[last, *shown[0]], *shown[1:]] if shown else shown
        for index, entry in enumerate(shown):
            lines += [self._pdt(x, first + index, vod, age) if x.startswith("#EXT-X-PROGRAM-DATE-TIME") else x for x in entry]
        if finished and self.on_end == "endlist":
            lines.append("#EXT-X-ENDLIST")
        return "\n".join(lines) + "\n"

    def _pdt(self, tag: str, index: int, vod: Vod, age: float) -> str:
        if not self.wallclock_pdt:
            return tag
        start = datetime.fromtimestamp(self.wall0, timezone.utc) + timedelta(seconds=sum(vod.durations[:index]))
        return "#EXT-X-PROGRAM-DATE-TIME:" + start.strftime("%Y-%m-%dT%H:%M:%S.") + f"{start.microsecond // 1000:03d}Z"
