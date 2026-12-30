"""R03's rows (netem_rows.py): the slow viewer's figures never enter the others', and both make table rows.

Before this, tables.py had no row at all for R03 and report.py averaged the shaped viewer with the other three.

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import netem_rows  # noqa: E402
import report  # noqa: E402
import tables  # noqa: E402


def viewer(shaped: bool, latency: float, first: float, fps: float, freezes: int, lost: int = 0) -> dict:
    return {"shaped": shaped, "latency_ms_mean": latency, "latency_ms_p95": latency + 100, "first_frame_ms": [first],
            "presented_fps": fps, "longest_gap_ms": 2 * latency,
            "video_stats_last": {"freezeCount": freezes, "framesDropped": 0, "packetsLost": lost, "nackCount": lost * 3}}


def run(netem: bool = True) -> dict:
    record = {"status": "ok", "run_id": "R03_oxrtc_r1", "scenario": {"id": "R03", "title": "slow viewer"},
              "server": {"name": "oxrtc", "tested_adapter": True},
              "summary": {"cpu_pct_core_mean": 10.0, "rss_mb_mean": 30.0},
              "browser": {"viewers": [viewer(netem, 900.0, 4000.0, 9.0, 40, lost=400),
                                      viewer(False, 100.0, 300.0, 24.0, 0),
                                      viewer(False, 200.0, 500.0, 25.0, 2)]}}
    if netem:
        record["netem"] = {"viewer": 1, "delay_ms": 300, "loss_pct": 2}
    return record


class Figures(unittest.TestCase):
    def test_the_ordinary_figures_are_the_unshaped_viewers_alone(self):
        metrics = report.run_metrics(run())
        self.assertEqual(metrics["latency_ms_mean"], 150.0)
        self.assertEqual(metrics["latency_ms_p95"], 250.0)
        self.assertEqual(metrics["first_frame_ms"], 400.0)
        self.assertEqual(metrics["presented_fps"], 24.5)
        self.assertEqual(metrics["freezes"], 1.0)

    def test_the_slow_viewer_has_its_own_figures(self):
        metrics = report.run_metrics(run())
        self.assertEqual(metrics["shaped_latency_ms_mean"], 900.0)
        self.assertEqual(metrics["shaped_first_frame_ms"], 4000.0)
        self.assertEqual(metrics["shaped_presented_fps"], 9.0)
        self.assertEqual(metrics["shaped_freezes"], 40.0)
        self.assertEqual(metrics["shaped_packets_lost"], 400.0)
        self.assertEqual(metrics["shaped_nack"], 1200.0)

    def test_a_run_that_shaped_nothing_reads_every_viewer_and_has_no_slow_one(self):
        metrics = report.run_metrics(run(netem=False))
        self.assertEqual(metrics["latency_ms_mean"], 400.0)
        self.assertEqual(netem_rows.values(run(netem=False)), {})
        self.assertNotIn("shaped_latency_ms_mean", metrics)


class Rows(unittest.TestCase):
    def test_r03_makes_a_row_for_both_sides_and_judges_it(self):
        rows = tables.rows_synthetic({"R03": {"oxrtc": [run(), run()]}})
        by_label = {row.label: row for row in rows if row.scenario == "R03"}
        for label in ("other viewers: glass-to-glass latency (P95)", "other viewers: freezes (browser)",
                      "slow viewer: first frame", "slow viewer: frames presented", "server tree CPU"):
            self.assertIn(label, by_label)
        self.assertEqual([v for v, _ in by_label["slow viewer: freezes (browser)"].per_run["oxrtc"]], [40.0, 40.0])
        self.assertEqual([v for v, _ in by_label["other viewers: freezes (browser)"].per_run["oxrtc"]], [1.0, 1.0])
        self.assertIsNone(by_label["slow viewer: RTP packets counted lost"].lower)

    def test_the_session_report_shows_the_slow_viewer_apart(self):
        text = report.render([run()], Path("."))
        self.assertIn("| slow viewer: glass-to-glass latency (mean) | ms | 900.0", text)
        self.assertIn("| Glass-to-glass latency (mean) | ms | 150.0", text)


if __name__ == "__main__":
    unittest.main()
