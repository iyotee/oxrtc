"""rec_rows.py: the rows of the recording scenarios read from runs shaped as run.py writes them (F19B2)."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import rec_rows  # noqa: E402
import run as runner  # noqa: E402
import tables  # noqa: E402


def run(sid: str, server: str, **extra) -> dict:
    base = {"status": "ok", "scenario": {"id": sid, "cameras": {"count": 2}, "record": {"segment_s": 3, "delete_after_s": 12}},
            "server": {"name": server}, "run_id": f"{sid}_{server}_r1_x", "duration_s": 100.0,
            "profile": {"fps": "25"}, "background": {"machine_cpu_pct": 5}}
    base.update(extra)
    return base


def rows_of(syn):
    return {(r.scenario, r.label): r for r in rec_rows.rows(syn, tables)}


class Cost(unittest.TestCase):
    def test_go2rtcs_column_is_the_ffmpeg_contenders_runs(self):
        ff = run("REC1", "go2rtc_ffmpeg", summary={"cpu_pct_core_mean": 1.5})
        mtx = run("REC1", "mediamtx", summary={"cpu_pct_core_mean": 2.5})
        rows = rows_of({"REC1": {"go2rtc_ffmpeg": [ff], "mediamtx": [mtx]}})
        row = rows[("REC1", "tree CPU")]
        self.assertEqual(row.per_run["go2rtc"], [(1.5, None)])
        self.assertEqual(row.per_run["mediamtx"], [(2.5, None)])
        self.assertEqual(row.per_run["oxrtc"], [])

    def test_a_failed_run_gives_its_reason_to_every_row(self):
        bad = run("REC1", "mediamtx", status="error", error="server exited")
        row = rows_of({"REC1": {"mediamtx": [bad], "oxrtc": [run("REC1", "oxrtc", summary={"cpu_pct_core_mean": 1})]}})[
            ("REC1", "tree CPU")]
        self.assertEqual(row.per_run["mediamtx"], [(None, "server exited")])

    def test_pictures_recorded_are_read_from_the_audit_both_ways(self):
        audit = {"ratio": 0.99, "frames": 4950, "missing": 50, "emitted": 5000}
        # 2 cameras x 25 fps x 100 s = 5000 pictures made in the run
        got = run("REC1", "mediamtx", record={"audit": audit})
        self.assertAlmostEqual(rec_rows.ratio_pct(got), 99.0)
        self.assertAlmostEqual(rec_rows.of_run_pct(got), 99.0)
        late = run("REC1", "oxrtc", record={"audit": {"ratio": 1.0, "frames": 2500, "emitted": 2500}})
        self.assertEqual(rec_rows.ratio_pct(late), 100.0)
        self.assertAlmostEqual(rec_rows.of_run_pct(late), 50.0, msg="it started late and is charged for it")

    def test_a_rational_frame_rate_is_read(self):
        self.assertAlmostEqual(rec_rows.eval_fps("100/7"), 14.2857, places=3)
        self.assertEqual(rec_rows.eval_fps("25"), 25.0)

    def test_a_figure_no_contender_has_is_no_row(self):
        rows = rows_of({"REC1": {"mediamtx": [run("REC1", "mediamtx", summary={"cpu_pct_core_mean": 2.5})]}})
        self.assertIn(("REC1", "tree CPU"), rows)
        self.assertNotIn(("REC1", "durability lag (mean)"), rows)


class Retention(unittest.TestCase):
    def test_a_deleted_file_is_read_against_the_age_asked(self):
        got = run("REC4", "mediamtx",
                  record_durability=[{"files": 3, "bytes": 3 * 2**20}, {"files": 6, "bytes": 6 * 2**20},
                                     {"files": 5, "bytes": 5 * 2**20}],
                  record_deleted=[{"mtime": 100.0, "deleted_at": 112.5}, {"mtime": 103.0, "deleted_at": 115.0}])
        out = rec_rows.retention(got)
        self.assertEqual((out["files_max"], out["files_end"], out["deleted"]), (6, 5, 2))
        self.assertAlmostEqual(out["over_mean_s"], 0.25)
        self.assertAlmostEqual(out["over_max_s"], 0.5)

    def test_a_contender_that_deletes_nothing_has_zero_deleted_not_a_missing_figure(self):
        got = run("REC4", "go2rtc_ffmpeg", record_durability=[{"files": 9, "bytes": 1}], record_deleted=[])
        out = rec_rows.retention(got)
        self.assertEqual(out["deleted"], 0)
        self.assertIsNone(out["over_mean_s"])


class Playback(unittest.TestCase):
    def test_the_load_figures_are_read_from_the_driver_record(self):
        play = {"cold_list": {"seconds": 0.8}, "warm_list_s": [0.01, 0.03, 0.02], "ttfb_start_s": [0.1, 0.3],
                "ttfb_middle_s": [0.2], "batches": [{"ok": True, "bytes_per_s": 2 * 2**20}, {"ok": False, "bytes_per_s": 4 * 2**20}],
                "windows": [[10.0, 20.0]]}
        samples = [{"t": 5.0, "cpu_pct_core": 1, "rss_mb": 50}, {"t": 12.0, "cpu_pct_core": 40, "rss_mb": 90},
                   {"t": 15.0, "cpu_pct_core": 60, "rss_mb": 80}, {"t": 30.0, "cpu_pct_core": 2, "rss_mb": 55}]
        rows = rows_of({"REC2": {"mediamtx": [run("REC2", "mediamtx", rec={"playback": play}, samples=samples)]}})
        value = lambda label: rows[("REC2", label)].per_run["mediamtx"][0][0]  # noqa: E731
        self.assertAlmostEqual(value("list, cold (first after start)"), 0.8)
        self.assertAlmostEqual(value("list, warm (median of twenty)"), 20.0)
        self.assertAlmostEqual(value("get, first byte of 10 minutes from the start"), 200.0)
        self.assertAlmostEqual(value("eight gets at once: bytes a second"), 3.0)
        self.assertEqual(value("eight gets at once: gets that failed"), 1)
        self.assertAlmostEqual(value("tree CPU while eight gets run"), 50.0)
        self.assertEqual(value("tree RSS while eight gets run (max)"), 90)

    def test_go2rtc_has_no_playback_and_its_cells_say_so(self):
        syn = {"REC2": {"mediamtx": [run("REC2", "mediamtx", scenario={"id": "REC2", "playback": True,
                                                                         "record_tree": {"segments": 10}})]}}
        cells = rec_rows.unsupported_cells(syn, runner.adapter)
        self.assertIn("go2rtc has no recorder", cells["REC2"]["go2rtc"])


class CrashAndDisk(unittest.TestCase):
    def test_the_crash_summary_becomes_rows(self):
        summary = {"files_valid": 9, "files_clean": 7, "lost_s_mean": 0.4, "lost_s_max": 0.9, "resume_s_mean": 2.0,
                   "resume_s_max": 3.5, "list_s_mean": None, "list_s_max": None}
        rows = rows_of({"REC3": {"oxrtc": [run("REC3", "oxrtc", rec={"crash": {"summary": summary}})]}})
        self.assertEqual(rows[("REC3", "files FFmpeg opens after a kill (of the kills)")].per_run["oxrtc"], [(9, None)])
        self.assertEqual(rows[("REC3", "data lost at a kill (worst)")].per_run["oxrtc"], [(0.9, None)])
        self.assertNotIn(("REC3", "time to list the 1000-segment store after a restart (mean)"), rows)

    def test_disk_full_reads_what_the_server_did(self):
        disk = {"alive_at_end": True, "full_at_s": 20.0, "min_free_mib": 0.5, "log_lines_per_s_after_full": 3.0,
                "cpu_pct_core_after_full": 4.0}
        rows = rows_of({"REC5": {"mediamtx": [run("REC5", "mediamtx", rec={"disk": disk})]}})
        self.assertEqual(rows[("REC5", "server still running at the end")].per_run["mediamtx"], [(1, None)])
        self.assertEqual(rows[("REC5", "space left free (min)")].per_run["mediamtx"], [(0.5, None)])


class Soak(unittest.TestCase):
    def test_a_probe_that_failed_counts_against_the_answered_share(self):
        probes = [{"list_ok": True, "get_ok": True, "list_s": 0.01, "ttfb_s": 0.05},
                  {"list_ok": True, "get_ok": False, "list_s": 0.2, "ttfb_s": None},
                  {"list_ok": True, "get_ok": True, "list_s": 0.02, "ttfb_s": 0.06},
                  {"list_ok": False, "get_ok": None, "list_s": None, "ttfb_s": None}]
        rows = rows_of({"S02": {"oxrtc": [run("S02", "oxrtc", rec={"probes": probes})]}})
        self.assertAlmostEqual(rows[("S02", "list and get answered")].per_run["oxrtc"][0][0], 50.0)
        self.assertAlmostEqual(rows[("S02", "list latency (worst)")].per_run["oxrtc"][0][0], 200.0)


if __name__ == "__main__":
    unittest.main()
