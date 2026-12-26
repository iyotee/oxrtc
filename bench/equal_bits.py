"""The transcode rows at equal bitrate: who is left out of their verdict.

The owner, 2026-11-24 (D29 as amended): a FFmpeg transcode row is no longer
lost to a server that simply sends fewer bits, and the bench imposes the same
rate on every contender's transcode (bitrate.py). Imposed is not met: in RC4
of round 2 go2rtc's transcode of the owner's 30-a-second webcam sent its
viewers 24 kbit/s of the 1800 imposed in all six runs (x264 told 90000
pictures a second by FFmpeg's own guess, and so about 100 bytes a picture),
and its FFmpeg's CPU row was read as a win over a transcode coding 75 times
its bits.

So a RUN whose viewers of a camera received less than SHARE of what that
camera's transcode can be held to - the rate imposed, or less when no
contender's runs reach it: the highest of the contenders' median runs, runs
above the ceiling not counted - or more than the rate imposed over SHARE (an
overshoot is no equal bitrate either), or whose viewers read no bitrate, is
left out of the verdict of that camera's transcode rows (its FFmpeg children's
CPU, and per picture), and the verdict says so: `oxrtc better [not at equal
bitrate, 1800 kbit/s imposed, left out: go2rtc 6 of 6 runs (24 kbit/s)]`.
Each run, not each contender's mean (review of 2026-11-30): in RC1 of round 2
go2rtc's camera_5 transcode met the rate in four runs and sent 24 kbit/s in
two, and judging the mean either left the four out with the two or, at a
higher share, kept the two (their CPU the lowest of all) with the four. And
both ways (same review): a contender above the rate sets no bar higher than
the rate, but it is not judged against those that met it, whoever it is (the
first rule judged oxrtc's 7052 kbit/s of 4000 against MediaMTX's 4001 and
counted a row won). Its figures stay in the table; nothing is left out when
no rate was imposed (`OXRTC_BENCH_BITRATE=defaults`), and the rule is the
same for oxrtc. A camera whose three transcodes all send less than the rate (the
owner's ESP32 in RC5: about 900 kbit/s of 2400 under all three, the source held and x264 told the grid's 25 a
second) leaves nobody out; the same camera asked cold, as RC4's viewers do, is told its pace by oxrtc (8.3 a
second, D36) and sent at the rate (2062 to 3212 kbit/s of 2400) where go2rtc and MediaMTX sent 788 to 1001, so
those two are left out and its rows have no verdict. The
scenario totals are not judged this way: they add cameras whose transcodes may
each be at their rate or not.
"""

from __future__ import annotations

import json
import re
import statistics
from dataclasses import dataclass

#: The share of the imposed rate a transcode's viewers must receive for its
#: rows to be judged: x264 told the camera's rate meets the rate it is given
#: within a few percent (RC1 of round 2: 1791-1801 kbit/s of 1800 under oxrtc,
#: 1795-1800 under go2rtc), and a fifth leaves room for what a viewer loses.
SHARE = 0.8

#: The words that mark the note in a verdict (bench/scoreboard.py reads the
#: verdict before them).
MARK = " ["


def imposed_kbps(runs_by_contender: dict[str, list[dict]], camera: str) -> int | None:
    """The rate imposed on `camera`'s transcode, read from the configuration a
    go2rtc or oxrtc run gave its server (`#bitrate=`). MediaMTX's runs say the
    same rate as FFmpeg's `-b:v` in a path's command, which is not read: a
    session of MediaMTX alone leaves nobody out."""
    line = re.compile(r"ffmpeg:" + re.escape(camera) + r"_src#[^\s\"']*?#bitrate=(\d+)k")
    for runs in runs_by_contender.values():
        for run in runs:
            config = run.get("server_config")
            text = config if isinstance(config, str) else json.dumps(config or "")
            found = line.search(text)
            if found:
                return int(found.group(1))
    return None


def run_kbps(run: dict, camera: str) -> float | None:
    """The picture bitrate `camera`'s viewers received in `run`, None when it says none."""
    value = ((run.get("per_camera") or {}).get(camera) or {}).get("video_kbps")
    return float(value) if isinstance(value, (int, float)) else None


@dataclass(frozen=True)
class LeftOut:
    """A contender's runs left out of a transcode row's verdict."""

    #: the indices of its runs left out, in the order of its runs
    runs: tuple[int, ...]
    #: how many runs it has
    total: int
    #: the mean bitrate its viewers received in the runs left out (None: none read)
    kbps: float | None
    #: the rate imposed on the transcode
    imposed: int

    @property
    def whole(self) -> bool:
        """Every run of the contender left out."""
        return len(self.runs) == self.total


def unequal(runs_by_contender: dict[str, list[dict]], camera: str) -> dict[str, LeftOut]:
    """Each contender with runs not at equal bitrate on `camera`: under SHARE
    of what the transcode can be held to (the rate imposed, or the highest
    contender's median run when that is lower, runs above the ceiling not
    counted), above the rate imposed over SHARE, or with no bitrate read."""
    imposed = imposed_kbps(runs_by_contender, camera)
    if not imposed:
        return {}
    return left_out_of({name: [run_kbps(run, camera) for run in runs] for name, runs in runs_by_contender.items()},
                       imposed)


def left_out_of(received: dict[str, list[float | None]], imposed: int) -> dict[str, LeftOut]:
    """The rule itself, on what each contender's runs received (a rate, or None when a run read none): `unequal`
    reads it from a camera's viewers; ingest_rows.py reads it from what a browser publisher SENT (PW1-PW4)."""
    if not any(v is not None for values in received.values() for v in values):
        return {}  # a session that read no bitrate: nothing to hold the runs to
    ceiling = imposed / SHARE
    medians = [statistics.median(within) for values in received.values()
               if (within := [v for v in values if v is not None and v <= ceiling])]
    bar = SHARE * min(float(imposed), max(medians, default=float(imposed)))
    left_out = {}
    for name, values in received.items():
        runs = tuple(i for i, v in enumerate(values) if v is None or v < bar or v > ceiling)
        if runs:
            read = [v for i in runs if (v := values[i]) is not None]
            left_out[name] = LeftOut(runs, len(values), sum(read) / len(read) if read else None, imposed)
    return left_out


def kept(values: list, left: LeftOut | None) -> list:
    """`values` (one per run) without the runs `left` leaves out."""
    skip = set(left.runs) if left else set()
    return [v for i, v in enumerate(values) if i not in skip]


def note(left_out: dict[str, LeftOut], titles: dict[str, str]) -> str:
    """The verdict's note naming whose runs were left out, empty when nobody's were."""
    if not left_out:
        return ""
    imposed = next(iter(left_out.values())).imposed
    each = ", ".join(
        f"{titles.get(n, n)} {len(lo.runs)} of {lo.total} runs ("
        + ("no bitrate read" if lo.kbps is None else f"{lo.kbps:.0f} kbit/s") + ")"
        for n, lo in left_out.items())
    return f"[not at equal bitrate, {imposed} kbit/s imposed, left out: {each}]"


def verdict_head(verdict: str) -> str:
    """A verdict without its note."""
    return verdict.split(MARK, 1)[0].strip()
