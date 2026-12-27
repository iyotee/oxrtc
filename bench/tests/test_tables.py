"""bench/tables.py: a cell stays one Markdown cell whatever its reason says."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import tables  # noqa: E402


def row() -> tables.Row:
    return tables.Row(table="real", scenario="RC1", camera="camera_4", label="frames decoded per s",
                      unit="fps", lower=False, digits=1)


class CellText(unittest.TestCase):
    def test_a_reason_with_ffmpegs_stderr_stays_on_one_line(self):
        # go2rtc's error for a recorder whose input FFmpeg refused (RC1, 2026-11-19).
        reason = ("streams: wrong response on DESCRIBE, exec/rtsp\n[rtsp @ 0001] method DESCRIBE failed: "
                  "404Not Found\r\n[in#0 @ 0002] Error opening input | Server returned 404")
        r = row()
        r.per_run["go2rtc"] = [(1.0, None), (1.0, None), (None, reason)]
        text = tables.cell_text(r, "go2rtc", {})
        self.assertNotIn("\n", text)
        self.assertNotIn("\r", text)
        self.assertNotIn("|", text)
        self.assertIn("method DESCRIBE failed: 404Not Found [in#0 @ 0002]", text)
        self.assertIn("1 of 3 runs gave none", text)

    def test_a_failed_cell_stays_on_one_line(self):
        r = row()
        r.per_run["oxrtc"] = [(None, "first line\nsecond line")]
        self.assertEqual(tables.cell_text(r, "oxrtc", {}), "failed: first line second line (1 of 1 runs)")


def real_run(scenario: str, cameras: dict[str, dict]) -> dict:
    ids = [int(name.rsplit("_", 1)[1]) for name in cameras]
    return {"status": "ok", "scenario": {"id": scenario, "cameras": {"ids": ids, "labels": {}}},
            "cameras": {name: {"reachable": entry.get("reachable", True)} for name, entry in cameras.items()},
            "per_camera": cameras}


class SourceRate(unittest.TestCase):
    def share_row(self, rows: list[tables.Row], scenario: str, camera: str) -> tables.Row:
        return next(r for r in rows if r.scenario == scenario and r.label == f"{camera}: share of the source rate")

    def test_a_camera_rc1_lacks_is_read_against_rc5_s_recorder(self):
        # Bench round 2: the ESP32 (camera_12) was off the network in RC1 and on in RC5 and RC4, so RC4's
        # share of the source rate failed as "no source rate" for all three contenders.
        off = {"camera_12": {"reachable": False}}
        on = {"camera_12": {"reachable": True, "decoded_fps": 9.0, "recorder_fps": 9.4}}
        real = {
            "RC1": {"oxrtc": [real_run("RC1", off)], "go2rtc": [real_run("RC1", off)]},
            "RC4": {"oxrtc": [real_run("RC4", on)], "go2rtc": [real_run("RC4", on)]},
            "RC5": {"oxrtc": [real_run("RC5", on)], "go2rtc": [real_run("RC5", on)]},
        }
        self.assertEqual(tables.source_rates_for(real, "RC4"), {"camera_12": 9.4})
        rows = tables.rows_real(real)
        row = self.share_row(rows, "RC4", "camera_12")
        value, reason = row.per_run["oxrtc"][0]
        self.assertIsNone(reason)
        self.assertAlmostEqual(value, 100.0 * 9.0 / 9.4)

    def test_rc1_s_own_rate_wins_where_it_has_one(self):
        both = lambda rc1, rc5: {  # noqa: E731 - a two-line fixture
            "RC1": {"oxrtc": [real_run("RC1", {"camera_1": {"recorder_fps": rc1}})]},
            "RC5": {"oxrtc": [real_run("RC5", {"camera_1": {"recorder_fps": rc5}})]},
        }
        self.assertEqual(tables.source_rates_for(both(14.3, 14.6), "RC1"), {"camera_1": 14.3})
        self.assertEqual(tables.source_rates_for(both(14.3, 14.6), "RC4"), {"camera_1": 14.3})
        self.assertEqual(tables.source_rates_for(both(14.3, 14.6), "RC5"), {"camera_1": 14.6})

    def test_a_camera_no_recorder_read_still_has_no_source_rate(self):
        on = {"camera_12": {"reachable": True, "decoded_fps": 9.0}}
        real = {"RC4": {"oxrtc": [real_run("RC4", on)]}}
        row = self.share_row(tables.rows_real(real), "RC4", "camera_12")
        self.assertEqual(row.per_run["oxrtc"][0], (None, "no source rate"))


class SaturatedStart(unittest.TestCase):
    """A run that began on a machine another job had saturated measured the other job (P1 BENCHFIX review)."""

    def test_a_run_that_began_on_a_saturated_machine_gives_no_figure(self):
        # P1 BENCHFIX's sessions: the quiet-machine hook's acquire timed out after 30 minutes behind other
        # lanes' compilers and the run went on; RC5 default's MediaMTX r6 began at 100 % CPU and its three
        # recorders read 0.0, 1.1 and 0.07 a second, which went into the mean (camera_2: 11.9 +/- 5.6) while
        # oxrtc's r6, begun at 100 % too, was an error and left out. The same rule now holds for both.
        run = real_run("RC5", {"camera_1": {"reachable": True, "recorder_fps": 0.0}})
        run["background"] = {"machine_cpu_pct": 100.0}
        value, reason = tables.camera_value("camera_1", "recorder_fps")(run)
        self.assertIsNone(value)
        self.assertIn("saturated", reason)
        self.assertIn("100", reason)

    def test_a_busy_but_not_saturated_machine_keeps_its_figure(self):
        # Round 2 had no run beginning above 60 %: the line is 90, between the two.
        run = real_run("RC5", {"camera_1": {"reachable": True, "recorder_fps": 14.3}})
        run["background"] = {"machine_cpu_pct": 65.0}
        self.assertEqual(tables.camera_value("camera_1", "recorder_fps")(run), (14.3, None))
        run["background"] = {"machine_cpu_pct": 89.9}
        self.assertEqual(tables.camera_value("camera_1", "recorder_fps")(run), (14.3, None))
        run["background"] = {"machine_cpu_pct": 90.0}
        self.assertIsNone(tables.camera_value("camera_1", "recorder_fps")(run)[0])

    def test_a_run_without_a_background_reading_is_kept(self):
        run = real_run("RC5", {"camera_1": {"reachable": True, "recorder_fps": 14.3}})
        self.assertEqual(tables.camera_value("camera_1", "recorder_fps")(run), (14.3, None))

    def test_the_source_rate_is_not_read_from_a_saturated_run(self):
        good = real_run("RC1", {"camera_1": {"recorder_fps": 14.3}})
        bad = real_run("RC1", {"camera_1": {"recorder_fps": 30.0}})
        bad["background"] = {"machine_cpu_pct": 99.0}
        self.assertEqual(tables.source_rates({"oxrtc": [good], "go2rtc": [bad]}), {"camera_1": 14.3})


class Scoreboard(unittest.TestCase):
    def test_the_tables_open_with_the_scoreboard_and_each_row_names_the_mode(self):
        won = tables.Row(table="synthetic", scenario="L01", camera="", label="latency", unit="ms", lower=True,
                         digits=1, mode="live (webrtc.lip_sync: false)")
        won.per_run = {"go2rtc": [(400.0, None), (410.0, None)], "oxrtc": [(10.0, None), (11.0, None)],
                       "mediamtx": [(100.0, None), (105.0, None)]}
        stress = tables.Row(table="synthetic", scenario="B05", camera="", label="freezes", unit="count",
                            lower=True, digits=1, mode="lip sync on (default)")
        stress.per_run = {"go2rtc": [(1.0, None), (1.1, None)], "oxrtc": [(9.0, None), (9.1, None)],
                          "mediamtx": [(3.0, None), (3.1, None)]}
        lines = tables.score_lines([won, stress], {})
        self.assertEqual(lines[0], "### Scoreboard (D29: oxrtc against go2rtc and MediaMTX)")
        self.assertIn("Counted rows (D29), 1: 1 won", lines[2])
        self.assertIn("2: 1 won, 0 tied, 0 tied behind, 1 lost", "".join(lines[4]))
        rendered = tables.render_table([won, stress], {})
        self.assertIn("#### L01", rendered)
        self.assertIn("#### B05 (stress rows: run and reported, outside the D29 count, D35)", rendered)
        head, records = tables.csv_records([won], {})
        self.assertEqual(head[-1], "oxrtc mode")
        self.assertEqual(records[0][-2:], ["oxrtc better", "live (webrtc.lip_sync: false)"])


def synthetic_run(sid: str, name: str, cpu: float, latency: float | None) -> dict:
    viewer = {"first_frame_ms": [300.0], "presented_fps": 25.0}
    if latency is not None:
        viewer["latency_ms_mean"] = latency
    return {"run_id": f"{sid}_{name}_r1_x", "status": "ok", "scenario": {"id": sid}, "server": {"name": name},
            "summary": {"cpu_pct_core_mean": cpu, "rss_mb_mean": 20.0}, "browser": {"viewers": [viewer]}}


class OtherSynthetic(unittest.TestCase):
    def test_every_synthetic_scenario_a_session_runs_has_rows(self):
        # B01 to B03, B07, L02 and L03 were run and published with no row (bench round 1).
        syn = tables.by_scenario([synthetic_run(sid, name, cpu, lat)
                                  for sid, lat in (("B01", 60.0), ("L02", None))
                                  for name, cpu in (("go2rtc", 3.0), ("oxrtc", 1.0))])
        rows = tables.rows_synthetic(syn)
        labels = {(r.scenario, r.label) for r in rows}
        self.assertIn(("B01", "glass-to-glass latency (mean)"), labels)
        self.assertIn(("B01", "server tree CPU"), labels)
        self.assertIn(("L02", "first frame"), labels)
        # A figure no run has is no row: L02 carries no frame code, so no latency.
        self.assertNotIn(("L02", "glass-to-glass latency (mean)"), labels)
        self.assertNotIn(("B01", "RTSP reader packets"), labels)
        cpu = next(r for r in rows if r.scenario == "B01" and r.label == "server tree CPU")
        self.assertEqual(cpu.per_run["oxrtc"], [(1.0, None)])


if __name__ == "__main__":
    unittest.main()
