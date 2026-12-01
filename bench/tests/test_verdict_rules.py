"""bench/tables.py and bench/scoreboard.py: how a row is judged (D61, P1 BENCHFIX)."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import scoreboard  # noqa: E402
import tables  # noqa: E402
from stats import Interval  # noqa: E402

DEFAULT = "webrtc:\n  listen: :1\n"
LIVE = "webrtc:\n  listen: :1\n  lip_sync: false\n"


def l01_run(name: str, rep: int, config: str = DEFAULT, **sync: float) -> dict:
    viewer = {"first_frame_ms": [300.0], "presented_fps": 25.0, "latency_ms_mean": 80.0, "lip_sync": sync}
    run = {"run_id": f"L01_{name}_r{rep}_x", "status": "ok", "scenario": {"id": "L01"},
           "server": {"name": name, "version": "0.3.0"}, "summary": {"cpu_pct_core_mean": 1.0},
           "browser": {"viewers": [viewer]}}
    if name == "oxrtc":
        run["server_config"] = config
    return run


def l01_rows(offsets: dict[str, list[float]], config: str = DEFAULT, **others: dict[str, list[float]]):
    """L01's rows for runs whose beep-minus-flash offsets are `offsets` (a list of runs per contender)."""
    runs = []
    for name, values in offsets.items():
        for rep, offset in enumerate(values):
            extra = {key: per[name][rep] for key, per in others.items()}
            runs.append(l01_run(name, rep + 1, config, av_offset_ms=offset, **extra))
    syn = tables.by_scenario(runs)
    rows = tables.rows_synthetic(syn)
    tables.set_modes(rows, syn)
    return rows


def row_named(rows: list[tables.Row], start: str) -> tables.Row:
    return next(r for r in rows if r.label.startswith(start))


# bench round 2's L01 beep-minus-flash figures, run by run, in the shape the tables read them
OFFSETS = {"go2rtc": [-300.0, -200.0, -250.0, -280.0, -230.0, -270.0],
           "oxrtc": [90.0, 120.0, 100.0, 130.0, 80.0, 108.0],
           "mediamtx": [70.0, 90.0, 80.0, 60.0, 85.0, 83.0]}


class LipSyncDirection(unittest.TestCase):
    def test_in_the_default_mode_the_smaller_offset_is_better(self):
        row = row_named(l01_rows(OFFSETS), "sound behind the picture (beep heard")
        self.assertEqual(row.mode, "lip sync on (default)")
        self.assertTrue(row.lower)
        text, winner = tables.verdict(row)
        # go2rtc's sound is 250 ms AHEAD of its picture: the size of the offset is what is judged,
        # and a signed mean of -250 is not "lower" than oxrtc's 105.
        self.assertEqual(text, "no difference (MediaMTX, oxrtc)")
        self.assertIsNone(winner)
        head, records = tables.csv_records([row], {})
        as_text = {k: "" if v is None else str(v) for k, v in zip(head, records[0])}
        self.assertEqual(scoreboard.classify(as_text), "tied")

    def test_the_cell_shows_the_signed_offset(self):
        row = row_named(l01_rows(OFFSETS), "sound behind the picture (beep heard")
        self.assertTrue(tables.cell_text(row, "go2rtc", {}).startswith("-255.0"))

    def test_a_size_that_is_clearly_smaller_wins(self):
        offsets = {**OFFSETS, "mediamtx": [150.0, 160.0, 155.0, 158.0, 152.0, 157.0]}
        row = row_named(l01_rows(offsets), "sound behind the picture (beep heard")
        self.assertEqual(tables.verdict(row), ("oxrtc better", "oxrtc"))

    def test_the_live_mode_has_no_direction(self):
        # In live mode oxrtc does not synchronise the picture with the sound, by design (D30): the
        # row says what that costs and judges nobody.
        rows = l01_rows(OFFSETS, LIVE, picture_asked_ms={n: [1.0] * 6 for n in OFFSETS})
        for start in ("sound behind the picture (beep heard", "picture held for the sound"):
            row = row_named(rows, start)
            self.assertEqual(row.mode, "live (webrtc.lip_sync: false)")
            self.assertIsNone(row.lower)
            self.assertEqual(tables.verdict(row), ("", None))

    def test_the_picture_held_for_the_sound_is_judged_in_the_default_mode_too(self):
        asked = {"go2rtc": [600.0] * 6, "oxrtc": [30.0, 35.0, 33.0, 31.0, 34.0, 32.0],
                 "mediamtx": [75.0, 74.0, 76.0, 75.0, 77.0, 73.0]}
        rows = l01_rows(OFFSETS, picture_asked_ms=asked)
        row = row_named(rows, "picture held for the sound")
        self.assertTrue(row.lower)
        self.assertEqual(tables.verdict(row), ("oxrtc better", "oxrtc"))

    def test_runs_of_two_modes_in_one_session_are_not_judged(self):
        runs = [l01_run("oxrtc", 1, DEFAULT, av_offset_ms=10.0), l01_run("oxrtc", 2, LIVE, av_offset_ms=190.0),
                l01_run("mediamtx", 1, av_offset_ms=80.0), l01_run("mediamtx", 2, av_offset_ms=81.0)]
        syn = tables.by_scenario(runs)
        rows = tables.rows_synthetic(syn)
        tables.set_modes(rows, syn)
        self.assertIsNone(row_named(rows, "sound behind the picture (beep heard").lower)


class Resolution(unittest.TestCase):
    def test_only_a_row_in_percent_has_one(self):
        self.assertEqual(scoreboard.resolution("% of the samples"), 0.01)
        self.assertEqual(scoreboard.resolution("% of one core"), 0.01)
        self.assertEqual(scoreboard.resolution("ms"), 0.0)
        self.assertEqual(scoreboard.resolution("fps"), 0.0)

    def test_an_interval_of_no_width_beside_two_of_zero_is_a_tie(self):
        # Live L01, bench round 2: oxrtc 0.0042 +/- 0.0042 against 0 +/- 0 and 0 +/- 0 was "tied behind",
        # for the sake of an interval's width: its low end is a rounding error above 0.
        row = tables.Row("synthetic", "L01", "", "sound concealed (browser)", "% of the samples", True, 2)
        row.per_run = {"go2rtc": [(0.0, None)] * 6, "mediamtx": [(0.0, None)] * 6,
                       "oxrtc": [(0.0252, None)] + [(0.0, None)] * 5}
        text, winner = tables.verdict(row)
        self.assertEqual(text, "no difference (go2rtc, MediaMTX, oxrtc)")
        self.assertIsNone(winner)
        self.assertEqual(scoreboard.classify({"verdict": text, "oxrtc mean": "0.0042"}), "tied")

    def test_without_the_floor_the_same_row_is_tied_behind(self):
        a, b = Interval(6, 0.0, 0.0), Interval(6, 0.0042, 0.0042 - 1e-12)
        self.assertFalse(a.overlaps(b))
        self.assertTrue(a.overlaps(b, scoreboard.resolution("%")))

    def test_the_floor_turns_a_narrow_win_into_a_tie_too(self):
        # 0.50 against 0.505 with intervals of 0.001: apart by 0.003 points, finer than a percent row resolves.
        row = tables.Row("synthetic", "B01", "", "server tree CPU", "% of one core", True, 3)
        row.per_run = {"oxrtc": [(0.499, None), (0.501, None), (0.500, None)],
                       "go2rtc": [(0.504, None), (0.506, None), (0.505, None)]}
        self.assertEqual(tables.verdict(row)[0], "no difference (oxrtc, go2rtc)")
        row.unit = "ms"
        self.assertEqual(tables.verdict(row), ("oxrtc better", "oxrtc"))

    def test_a_gap_beyond_the_floor_still_separates(self):
        row = tables.Row("synthetic", "B01", "", "server tree CPU", "% of one core", True, 3)
        row.per_run = {"oxrtc": [(0.499, None), (0.501, None), (0.500, None)],
                       "go2rtc": [(0.524, None), (0.526, None), (0.525, None)]}
        self.assertEqual(tables.verdict(row), ("oxrtc better", "oxrtc"))


class BrowserTrade(unittest.TestCase):
    def runs(self, sid: str):
        out = []
        for name, (lat, jitter, pli) in {"go2rtc": (556.0, 120.0, 81.7), "oxrtc": (413.0, 9.0, 107.5),
                                         "mediamtx": (409.0, 12.4, 103.5)}.items():
            for rep in (1, 2):
                viewer = {"first_frame_ms": [300.0], "presented_fps": 25.0, "latency_ms_mean": lat + rep,
                          "jitter_buffer_ms_mean": jitter, "video_stats_last": {"pliCount": pli,
                                                                                "framesDropped": 5}}
                out.append({"run_id": f"{sid}_{name}_r{rep}_x", "status": "ok", "scenario": {"id": sid},
                            "server": {"name": name}, "summary": {"cpu_pct_core_mean": 3.0},
                            "browser": {"viewers": [viewer]}})
        return out

    def test_b04_to_b06_publish_the_trade_beside_the_rows_without_a_verdict(self):
        for sid in ("B04", "B05", "B06"):
            rows = tables.rows_synthetic(tables.by_scenario(self.runs(sid)))
            for label, expected in (("viewer latency (glass-to-glass, mean)", 557.0),
                                    ("viewer's jitter buffer (mean)", 120.0),
                                    ("keyframe requests (PLI) per viewer", 81.7)):
                row = next(r for r in rows if r.scenario == sid and r.label == label)
                self.assertIsNone(row.lower, "information rows: the D29 count does not change (D35)")
                self.assertAlmostEqual(tables.interval(row, "go2rtc").mean, expected, delta=1.0)
                self.assertEqual(tables.verdict(row), ("", None))


if __name__ == "__main__":
    unittest.main()
