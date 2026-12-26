"""rec_soak.py: S02's verdict reads the probes, the disk bound and the retention (F19B2)."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import rec_soak  # noqa: E402
import soak  # noqa: E402

SCENARIO = {"id": "S02", "cameras": {"count": 3}, "record": {"segment_s": 60, "delete_after_s": 600},
            "probe": {"every_s": 60, "get_s": 10}}


def run(duration=7200.0, probes=None, files=30, bytes_close=100, deleted=50, **extra):
    series = [{"t": 1000.0 + i * 60, "files": files, "bytes": 100 if i * 60 < duration / 2 else bytes_close}
              for i in range(int(duration / 60))]
    samples = [{"t": float(i), "rss_mb": 50.0, "handles": 100, "threads": 10} for i in range(int(duration))]
    out = {"status": "ok", "server_alive_at_end": True, "duration_s": duration, "scenario": SCENARIO,
           "samples": samples, "record_durability": series, "record_deleted": [{}] * deleted,
           "rec": {"probes": [{"list_ok": True, "get_ok": True, "t": i * 60} for i in range(int(duration / 60))]
                   if probes is None else probes}}
    out.update(extra)
    return out


def failed(checks):
    return [c["name"] for c in checks if not c["ok"]]


class Verdict(unittest.TestCase):
    def test_the_bound_is_the_retention_in_segments_per_camera_plus_a_margin(self):
        self.assertEqual(rec_soak.files_bound(SCENARIO), 3 * (10 + 3))
        self.assertIsNone(rec_soak.files_bound({"record": {"segment_s": 60}}))

    def test_a_flat_run_passes_every_recording_check(self):
        self.assertEqual(failed(rec_soak.judge(run())), [])

    def test_a_run_with_a_missed_probe_fails(self):
        bad = [{"list_ok": True, "get_ok": True, "t": 0}] * 100 + [{"list_ok": True, "get_ok": False, "t": 6000, "error": "HTTP 500"}]
        got = failed(rec_soak.judge(run(probes=bad)))
        self.assertIn("probes answered", got)

    def test_too_few_probes_fail_the_coverage(self):
        self.assertIn("probes made", failed(rec_soak.judge(run(probes=[{"list_ok": True, "get_ok": True}] * 10))))

    def test_a_contender_with_no_route_fails_the_probe_check_with_its_reason(self):
        out = run()
        del out["rec"]["probes"]
        checks = rec_soak.probe_checks(out)
        self.assertFalse(checks[0]["ok"])
        self.assertIn("no playback route", checks[0]["detail"])

    def test_files_beyond_the_retention_fail(self):
        self.assertIn("files bounded by the retention", failed(rec_soak.judge(run(files=60))))

    def test_a_disk_that_creeps_up_fails(self):
        self.assertIn("disk does not creep up", failed(rec_soak.judge(run(bytes_close=150))))

    def test_a_retention_that_deletes_nothing_fails(self):
        self.assertIn("the retention deletes", failed(rec_soak.judge(run(deleted=0))))

    def test_a_dead_server_fails(self):
        self.assertIn("server alive at the end", failed(rec_soak.judge(run(server_alive_at_end=False))))

    def test_soak_judge_hands_s02_to_this_module_and_leaves_s01_alone(self):
        names = [c["name"] for c in soak.judge(run())]
        self.assertIn("probes answered", names)
        self.assertNotIn("viewers", names)
        s01 = soak.judge({"status": "ok", "duration_s": 100, "scenario": {"id": "S01"}, "samples": []})
        self.assertIn("viewers", [c["name"] for c in s01])


if __name__ == "__main__":
    unittest.main()
