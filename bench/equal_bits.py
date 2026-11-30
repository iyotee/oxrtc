"""The transcode rows at equal bitrate: who is left out of their verdict.

The owner, 2026-11-24 (D29 as amended): a FFmpeg transcode row is no longer
lost to a server that simply sends fewer bits, and the bench imposes the same
rate on every contender's transcode (bitrate.py). Imposed is not met: in RC4
of round 2 go2rtc's transcode of the owner's 30-a-second webcam sent its
viewers 24 kbit/s of the 1800 imposed in all six runs (x264 told 90000
pictures a second by FFmpeg's own guess, and so about 100 bytes a picture),
and its FFmpeg's CPU row was read as a win over a transcode coding 75 times
its bits.

So a contender whose viewers of a camera received less than SHARE of the
bits of the contender that sent the most (never more than the rate imposed on
that camera's transcode: a contender that overshoots it sets no bar) is left
out of the verdict of that camera's transcode rows (its FFmpeg children's CPU, and per picture), and the
verdict says so: `oxrtc better [not at equal bitrate, left out: go2rtc 24 of
1800 kbit/s]`. Its figures stay in the table; nothing is left out when no
rate was imposed (`OXRTC_BENCH_BITRATE=defaults`), and the rule is the same
for oxrtc. A camera whose pictures cannot fill the rate (the owner's ESP32:
about 900 kbit/s of 2400 under all three) leaves nobody out. The scenario totals are not judged this way: they add cameras
whose transcodes may each be at their rate or not.
"""

from __future__ import annotations

import json
import re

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
    run gave its server (go2rtc's and oxrtc's `#bitrate=`; MediaMTX's runs say
    the same rate as `-b:v`, read where the others' are absent)."""
    line = re.compile(r"ffmpeg:" + re.escape(camera) + r"_src#[^\s\"']*?#bitrate=(\d+)k")
    for runs in runs_by_contender.values():
        for run in runs:
            config = run.get("server_config")
            text = config if isinstance(config, str) else json.dumps(config or "")
            found = line.search(text)
            if found:
                return int(found.group(1))
    return None


def received_kbps(runs: list[dict], camera: str) -> float | None:
    """The mean, over `runs`, of the picture bitrate `camera`'s viewers received."""
    values = [((run.get("per_camera") or {}).get(camera) or {}).get("video_kbps") for run in runs]
    values = [v for v in values if isinstance(v, (int, float))]
    return sum(values) / len(values) if values else None


def unequal(runs_by_contender: dict[str, list[dict]], camera: str) -> dict[str, tuple[float, int]]:
    """Each contender whose viewers of `camera` received less than SHARE of
    the most any contender's received, that most taken no higher than the
    rate imposed on the transcode: (what they received, the rate imposed)."""
    imposed = imposed_kbps(runs_by_contender, camera)
    if not imposed:
        return {}
    got = {name: received_kbps(runs, camera) for name, runs in runs_by_contender.items()}
    got = {name: kbps for name, kbps in got.items() if kbps is not None}
    if not got:
        return {}
    bar = SHARE * min(float(imposed), max(got.values()))
    return {name: (kbps, imposed) for name, kbps in got.items() if kbps < bar}


def note(left_out: dict[str, tuple[float, int]], titles: dict[str, str]) -> str:
    """The verdict's note naming who was left out, empty when nobody was."""
    if not left_out:
        return ""
    each = ", ".join(f"{titles.get(n, n)} {got:.0f} of {imposed} kbit/s" for n, (got, imposed) in left_out.items())
    return f"[not at equal bitrate, left out: {each}]"


def verdict_head(verdict: str) -> str:
    """A verdict without its note."""
    return verdict.split(MARK, 1)[0].strip()
