"""The F19B2 sections of a scenario (record_tree, playback_load, crash, probe, disk) and the six scenario files."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import record_keys  # noqa: E402
import scenario  # noqa: E402
from servers import ffmpeg_seg, go2rtc, mediamtx, oxrtc  # noqa: E402


def data(**keys) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 10,
           "cameras": {"count": 1, "profile": {"audio": "aac"}}}
    out.update(keys)
    return out


class Sections(unittest.TestCase):
    def ok(self, **keys):
        scenario.validate(data(**keys))

    def bad(self, message: str, **keys):
        with self.assertRaises(scenario.ScenarioError) as ctx:
            scenario.validate(data(**keys))
        self.assertIn(message, str(ctx.exception))

    def test_defaults_are_filled_in(self):
        self.assertEqual(record_keys.section(data(crash={"kills": 3}), "crash"),
                         {"kills": 3, "after_s": 13, "resume_wait_s": 60})
        self.assertIsNone(record_keys.section(data(), "crash"))

    def test_a_tree_read_through_playback_is_accepted(self):
        self.ok(record_tree={"segments": 1000}, playback=True)
        self.ok(record_tree={"segments": 10}, playback_load={"concurrent": 8}, playback=True)

    def test_a_tree_with_the_playback_listener_off_is_refused(self):
        self.bad("playback cannot be false", record_tree={"segments": 10})
        self.bad("playback cannot be false", record_tree={"segments": 10}, playback=False)

    def test_a_load_without_a_tree_is_refused(self):
        self.bad("needs record_tree", playback_load={"concurrent": 2}, playback=True)

    def test_crash_probe_and_disk_need_a_recording(self):
        for name, value in (("crash", {"kills": 2}), ("probe", {"every_s": 5}), ("disk", {"size_mib": 64})):
            self.bad("needs record", **{name: value})
            self.ok(**{name: value, "record": {"segment_s": 5}})

    def test_a_probe_cannot_ask_a_listener_that_is_off(self):
        self.bad("playback cannot be false", probe={"every_s": 5}, record={"segment_s": 5}, playback=False)

    def test_out_of_range_and_unknown_keys_are_refused(self):
        self.bad("crash.kills", crash={"kills": 0}, record={})
        self.bad("crash.kills", crash={"kills": "ten"}, record={})
        self.bad("unknown crash keys", crash={"nope": 1}, record={})
        self.bad("record_tree.segments", record_tree={"segments": 50000}, playback=True)
        self.bad("disk.size_mib", disk={"size_mib": 2}, record={})
        self.bad("is a mapping", probe=5, record={})

    def test_the_tree_stream_is_one_path_segment(self):
        for bad in ("../x", "a/b", "a\\b", "", ".."):
            self.bad("single path segment", record_tree={"stream": bad}, playback=True)

    def test_if_served_leaves_a_contender_without_a_route_in_the_run(self):
        both = data(record={"segment_s": 5}, playback="if-served")
        scenario.validate(both)
        self.assertTrue(record_keys.playback(both))
        self.assertEqual(record_keys.features(both), ["record"])
        self.assertIsNone(record_keys.unsupported(both, ffmpeg_seg.Go2rtcFfmpeg))
        self.assertTrue(record_keys.unsupported(data(record={}, playback=True), ffmpeg_seg.Go2rtcFfmpeg))

    def test_a_scenario_that_reads_a_tree_is_not_run_on_go2rtc_with_a_reason(self):
        tree = data(record_tree={"segments": 10}, playback=True)
        self.assertIn("go2rtc has no recorder", record_keys.unsupported(tree, go2rtc.Go2rtc))
        self.assertIn("list/get", record_keys.unsupported(tree, ffmpeg_seg.Go2rtcFfmpeg))


class ScenarioFiles(unittest.TestCase):
    IDS = ("REC1", "REC1T", "REC2", "REC3", "REC4", "REC4S", "REC5", "S02")

    def test_every_scenario_file_loads_and_validates(self):
        for sid in self.IDS:
            self.assertEqual(scenario.load(sid)["id"], sid)

    def test_each_is_a_recording_or_a_tree_scenario(self):
        for sid in self.IDS:
            d = scenario.load(sid)
            self.assertTrue(d.get("record") or d.get("record_tree"), sid)

    def test_rec5_waits_for_linux_and_the_others_are_ready(self):
        self.assertEqual(scenario.load("REC5")["status"], "needs-linux")
        for sid in self.IDS:
            if sid != "REC5":
                self.assertEqual(scenario.load(sid)["status"], "ready", sid)

    def test_the_cost_scenarios_are_the_plans_one_and_ten_cameras(self):
        self.assertEqual(scenario.load("REC1")["cameras"]["count"], 1)
        self.assertEqual(scenario.load("REC1T")["cameras"]["count"], 10)
        for sid in ("REC1", "REC1T"):
            d = scenario.load(sid)
            self.assertEqual(d["duration_s"], 120)
            self.assertEqual(d["cameras"]["profile"]["codec"], "h264")
            self.assertEqual(d["cameras"]["profile"]["audio"], "aac")

    def test_the_soak_is_a_day_with_retention_shorter_than_the_run(self):
        d = scenario.load("S02")
        self.assertEqual(d["duration_s"], 86400)
        self.assertGreater(d["record"]["delete_after_s"], 0)
        self.assertLess(d["record"]["delete_after_s"], 3600)
        self.assertIsNotNone(d.get("probe"))

    def test_retention_is_the_plans_three_second_segments_and_the_shortest_oxrtc_takes(self):
        plan = scenario.load("REC4S")
        self.assertEqual((plan["record"]["segment_s"], plan["record"]["delete_after_s"], plan["duration_s"]), (3, 12, 300))
        own = scenario.load("REC4")
        self.assertEqual((own["record"]["segment_s"], own["record"]["delete_after_s"], own["duration_s"]), (10, 30, 300))

    def test_the_adapters_take_the_scenarios_with_a_tree_and_no_recording(self):
        d = scenario.load("REC2")
        self.assertIsNone(scenario.record(d))
        self.assertTrue(scenario.playback(d))
        self.assertIn("mediamtx", mediamtx.ADAPTER.name)
        self.assertIn("oxrtc", oxrtc.ADAPTER.name)


if __name__ == "__main__":
    unittest.main()
