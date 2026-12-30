"""What a viewer or a reader saw across a camera's outage (always_metrics.py), read from recorded-shape fixtures.

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

import always_metrics as am  # noqa: E402

DOWN, UP = 100_000.0, 110_000.0  # the camera is cut for 10 s


def camera(start_ms: float, stop_ms: float, first_code: int, every_ms: float = 40.0, kind: str = "c"):
    """Camera pictures `[wall, code, presented, kind]` from `start_ms` to `stop_ms`, the code counting up."""
    out, t, code = [], start_ms, first_code
    while t < stop_ms:
        out.append([t, code, len(out), kind])
        t, code = t + every_ms, code + 1
    return out


def slate(start_ms: float, stop_ms: float, every_ms: float = 100.0):
    out, t = [], start_ms
    while t < stop_ms:
        out.append([t, 0, 0, "s"])
        t += every_ms
    return out


def with_slate():
    """A viewer that kept its session: the camera, a slate from 300 ms after the stop, the camera again 1.2 s after the return."""
    return camera(DOWN - 5000, DOWN + 100, 100) + slate(DOWN + 300, UP + 1000) + camera(UP + 1200, UP + 6000, 900)


def frozen():
    """go2rtc: the last picture stays, and the stale keyframe is presented again when the camera is back."""
    return (camera(DOWN - 5000, DOWN + 100, 100) + [[UP + 400, 200, 0, "c"]]
            + camera(UP + 900, UP + 6000, 900))


class Cutover(unittest.TestCase):
    """AA04's figures: pictures shown twice, lip sync after the return, bytes."""

    def test_the_stale_keyframe_presented_again_is_a_picture_shown_twice(self):
        record = {"label": "cam1-1"}
        frames = [[DOWN - 5000 + 40 * i, 100 + i, i, "c"] for i in range(128)]
        shown = frames + [[UP + 400, frames[-1][1], 0, "c"]] + camera(UP + 900, UP + 6000, 900)
        record["frames"] = shown
        event = {"down_wall_ms": DOWN, "up_wall_ms": UP}
        self.assertEqual(am.viewer(record, [event])["outages"][0]["repeated_pictures"], 1)
        record["frames"] = with_slate()
        self.assertEqual(am.viewer(record, [event])["outages"][0]["repeated_pictures"], 0)

    def test_the_skew_after_the_return_is_the_worst_pair_of_the_five_seconds_after_it(self):
        # A flash at every code that is a multiple of 25 (25 fps); beeps 30 ms and 90 ms after two of them,
        # one heard during the outage and one long after the window are not the cutover's.
        frames = camera(DOWN - 5000, DOWN, 100) + camera(UP + 100, UP + 9000, 1000)
        flashes = [f[0] for f in frames if f[1] % 25 == 0 and f[0] > UP]
        beeps = [DOWN + 500, flashes[0] + 30, flashes[1] + 90, flashes[-1] + 200]
        record = {"label": "cam1-1", "frames": frames, "beeps": beeps}
        out = am.viewer(record, [{"down_wall_ms": DOWN, "up_wall_ms": UP}], frame_ms=40.0)
        self.assertAlmostEqual(out["outages"][0]["av_after_ms"], 90.0, places=3)
        record["beeps"] = []
        silent = am.viewer(record, [{"down_wall_ms": DOWN, "up_wall_ms": UP}], frame_ms=40.0)
        self.assertIsNone(silent["outages"][0]["av_after_ms"])

    def test_received_is_the_last_count_of_each_kind(self):
        stats = [{"kind": "video", "bytesReceived": 1 << 20}, {"kind": "audio", "bytesReceived": 1 << 19},
                 {"kind": "video", "bytesReceived": 3 << 20}]
        self.assertAlmostEqual(am.received_mb(stats), 3.5)
        self.assertIsNone(am.received_mb([]))


class Outage(unittest.TestCase):
    def test_a_slate_is_the_first_picture_after_the_stop_and_the_camera_comes_back(self):
        got = am.outage(with_slate(), DOWN, UP)
        self.assertAlmostEqual(got["slate_first_ms"], 300.0)
        self.assertAlmostEqual(got["back_ms"], 1200.0)
        # one slate picture every 100 ms from 300 ms after the stop to 1 s after the return
        self.assertEqual(got["slate_pictures"], len(slate(DOWN + 300, UP + 1000)))
        self.assertEqual(got["other_pictures"], 0)
        # the longest wait between two new pictures: the camera's last picture to the first slate one
        self.assertLessEqual(got["freeze_max_ms"], 400.0)
        self.assertGreaterEqual(got["freeze_max_ms"], 150.0)

    def test_a_frozen_picture_is_a_freeze_as_long_as_the_outage(self):
        got = am.outage(frozen(), DOWN, UP)
        self.assertIsNone(got["slate_first_ms"])
        self.assertEqual(got["slate_pictures"], 0)
        # the stale keyframe (code 200, shown a second before the stop) is not the camera back: the new pictures begin at +900
        self.assertAlmostEqual(got["back_ms"], 900.0)
        self.assertGreaterEqual(got["freeze_max_ms"], UP + 900 - (DOWN + 100) - 40)

    def test_a_camera_that_never_comes_back_is_frozen_to_the_runs_end(self):
        frames = camera(DOWN - 5000, DOWN + 100, 100)
        got = am.outage(frames, DOWN, UP, run_end_ms=UP + 20_000)
        self.assertIsNone(got["back_ms"])
        self.assertGreaterEqual(got["freeze_max_ms"], 29_000)

    def test_a_white_screen_is_counted_apart_from_a_slate(self):
        frames = camera(DOWN - 1000, DOWN + 100, 100) + [[DOWN + 500 + 100 * i, 0, 0, "o"] for i in range(20)] \
            + camera(UP + 800, UP + 3000, 700)
        got = am.outage(frames, DOWN, UP)
        self.assertEqual(got["slate_pictures"], 0)
        self.assertIsNone(got["slate_first_ms"])
        self.assertGreater(got["other_pictures"], 0)

    def test_a_dark_slate_is_a_slate_and_is_counted_as_dark(self):
        dark = [[DOWN + 500 + 33 * i, 0, 0, "d"] for i in range(40)]
        frames = camera(DOWN - 1000, DOWN + 100, 100) + dark + camera(UP + 800, UP + 3000, 700)
        got = am.outage(frames, DOWN, UP)
        self.assertEqual(got["slate_pictures"], 40)
        self.assertEqual(got["dark_pictures"], 40)
        self.assertAlmostEqual(got["slate_first_ms"], 500.0)

    def test_frames_with_no_classification_read_as_the_camera_alone(self):
        plain = [f[:3] for f in camera(DOWN - 2000, DOWN + 100, 5) + camera(UP + 700, UP + 3000, 500)]
        got = am.outage(plain, DOWN, UP)
        self.assertAlmostEqual(got["back_ms"], 700.0)
        self.assertEqual(got["slate_pictures"], 0)

    def test_a_slate_that_shows_only_after_the_return_is_not_the_outages_first_slate(self):
        frames = camera(DOWN - 1000, DOWN + 100, 100) + slate(UP + 50, UP + 400) + camera(UP + 600, UP + 3000, 900)
        got = am.outage(frames, DOWN, UP)
        # still the first slate picture after the stop, said as such: the viewer was left with nothing for 10 s
        self.assertAlmostEqual(got["slate_first_ms"], 10_050.0)
        self.assertGreaterEqual(got["freeze_max_ms"], 9_000)


class Viewer(unittest.TestCase):
    def test_a_viewer_reads_the_outages_of_its_own_camera_and_counts_errors_and_resets(self):
        record = {"label": "cam2-copy-1", "frames": with_slate(), "videoErrors": [{"at": 1}], "resets": []}
        events = [{"cameras": [1], "down_wall_ms": 1.0, "up_wall_ms": 2.0},
                  {"cameras": [2], "down_wall_ms": DOWN, "up_wall_ms": UP},
                  {"cameras": [2], "skipped": "ends after the measured window"}]
        got = am.viewer(record, events)
        self.assertEqual(len(got["outages"]), 1)
        self.assertEqual(got["decoder_errors"], 1)
        self.assertEqual(got["connection_resets"], 0)
        self.assertAlmostEqual(got["outages"][0]["back_ms"], 1200.0)

    def test_a_lost_session_is_a_reset(self):
        record = {"label": "cam1-copy-1", "frames": [], "resets": [{"at": 5, "why": "closed"}]}
        self.assertEqual(am.viewer(record, [])["connection_resets"], 1)


class Reader(unittest.TestCase):
    def packets(self, start, stop, every=0.04):
        out, t = [], start
        while t < stop:
            out.append(t)
            t += every
        return out

    def test_a_reader_across_a_slate_gets_packets_and_a_short_gap(self):
        arrivals = self.packets(0, 10.1) + self.packets(10.3, 20.5, 0.1) + self.packets(21.2, 40)
        got = am.reader_outage(arrivals, 10.0, 20.0)
        self.assertGreater(got["packets_across"], 90)
        self.assertLess(got["gap_max_ms"], 800)
        self.assertFalse(got["ended"])

    def test_a_reader_of_a_frozen_stream_gets_nothing_then_the_camera(self):
        arrivals = self.packets(0, 9.99) + self.packets(20.9, 40)
        got = am.reader_outage(arrivals, 10.0, 20.0)
        self.assertEqual(got["packets_across"], 0)
        self.assertAlmostEqual(got["gap_max_ms"], 10_940, delta=60)

    def test_a_reader_ended_by_the_server_never_hears_again(self):
        got = am.reader_outage(self.packets(0, 9.99), 10.0, 20.0)
        self.assertTrue(got["ended"])
        self.assertIsNone(got["gap_max_ms"])

    def test_resets_are_the_reconnections_and_an_end(self):
        events = [{"down_mono_s": 10.0, "up_mono_s": 20.0}, {"skipped": "x"}]
        clean = am.reader(self.packets(0, 40), events)
        self.assertEqual(clean["connection_resets"], 0)
        ended = am.reader(self.packets(0, 10.1), events)
        self.assertEqual(ended["connection_resets"], 1)
        redialled = am.reader(self.packets(0, 40), events, attempts=3)
        self.assertEqual(redialled["connection_resets"], 2)


class RunFigures(unittest.TestCase):
    def test_means_over_viewers_and_outages_worst_freeze_and_sums(self):
        a = am.viewer({"label": "cam1-copy-1", "frames": with_slate(), "videoErrors": [1, 2]},
                      [{"cameras": [1], "down_wall_ms": DOWN, "up_wall_ms": UP}])
        b = am.viewer({"label": "cam1-copy-2", "frames": frozen(), "resets": [1]},
                      [{"cameras": [1], "down_wall_ms": DOWN, "up_wall_ms": UP}])
        r = am.reader(Reader().packets(0, 40), [{"down_mono_s": 10.0, "up_mono_s": 20.0}])
        got = am.run_figures([a, b], [r])
        self.assertEqual(got["decoder_errors"], 2)
        self.assertEqual(got["connection_resets"], 1)
        self.assertAlmostEqual(got["back_ms"], (1200.0 + 900.0) / 2)
        self.assertAlmostEqual(got["slate_first_ms"], 300.0)  # the frozen viewer has none, and is not averaged in
        self.assertEqual(got["freeze_max_ms"], max(a["outages"][0]["freeze_max_ms"], b["outages"][0]["freeze_max_ms"]))
        self.assertIsNotNone(got["reader_packets_across"])

    def test_a_run_with_nothing_has_no_figures(self):
        got = am.run_figures([], [])
        self.assertIsNone(got["back_ms"])
        self.assertIsNone(got["freeze_max_ms"])
        self.assertEqual(got["decoder_errors"], 0)


if __name__ == "__main__":
    unittest.main()


class Arrivals(unittest.TestCase):
    """AA02: a viewer that comes and goes, and what a camera that never starts shows it; AA03: what away streams cost."""

    ATTEMPTS = [
        {"postAt": 1000.0, "status": 201, "firstFrameMs": 1400.0},
        {"postAt": 9000.0, "status": 404, "firstFrameMs": None, "error": "gone"},
        {"postAt": 17000.0, "status": 201, "firstFrameMs": 8200.0, "reconnect": True},
    ]
    FRAMES = [[2400.5, -1, True, "s"], [17000.0, -1, True, "c"]]

    def test_each_arrival_says_its_status_its_first_picture_and_what_it_was(self):
        got = am.arrivals({"attempts": self.ATTEMPTS, "frames": self.FRAMES})
        self.assertEqual(got, [{"status": 201, "first_picture_ms": 1400.0, "kind": "slate"},
                               {"status": 404, "first_picture_ms": None, "kind": None}])

    def test_the_run_counts_the_arrivals_that_got_nothing(self):
        viewer = {"arrivals": am.arrivals({"attempts": self.ATTEMPTS, "frames": self.FRAMES})}
        run = am.run_figures([viewer], [])
        self.assertEqual((run["first_picture_ms"], run["first_picture_max_ms"], run["no_picture"]), (1400.0, 1400.0, 1))
        self.assertIsNone(am.run_figures([{"outages": []}], [])["no_picture"])

    def test_a_viewer_has_arrivals_only_when_the_camera_never_starts(self):
        one = {"label": "cam1-copy-1", "attempts": self.ATTEMPTS[:1], "frames": self.FRAMES}
        self.assertEqual(am.viewer(one, [])["arrivals"], [])
        self.assertEqual(am.viewer(one, [], arrived=True)["arrivals"][0]["first_picture_ms"], 1400.0)

    def test_the_cost_of_away_streams_is_per_stream_and_per_picture(self):
        summary = {"cpu_pct_core_mean": 50.0, "rss_mb_mean": 250.0, "handles_max": 500, "threads_max": 100}
        viewers = [{"frames": [[0, 1, True]] * 300}] * 2
        readers = [{"count": 400}, {"error": "x"}]
        got = am.cost(summary, viewers, readers, 25, 100.0)
        self.assertEqual((got["streams"], got["pictures"]), (25, 1000))
        self.assertEqual((got["cpu_pct_core_per_stream"], got["rss_mb_per_stream"]), (2.0, 10.0))
        self.assertEqual((got["handles_per_stream"], got["threads_per_stream"]), (20.0, 4.0))
        self.assertAlmostEqual(got["cpu_ms_per_picture"], 50.0)  # 50 % of a core for 100 s over 1000 pictures

    def test_a_held_stream_with_no_reader_delivers_no_picture_and_has_no_cost_per_picture(self):
        got = am.cost({"cpu_pct_core_mean": 3.0}, [], [], 25, 100.0)
        self.assertIsNone(got["cpu_ms_per_picture"])
        self.assertIsNone(got["rss_mb_per_stream"])
