"""The scenario set of the pulled cameras (WQ2, PLAN-F29-WEBRTCSRC.md): WR01-WR08, the faults that cut the upstream,
the TCP-only camera servers, the first frame decomposed and the rows. No server and no FFmpeg is started here: the
smoke runs of the scenarios do that."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import fault_keys  # noqa: E402
import pull_keys  # noqa: E402
import pull_rows  # noqa: E402
import report  # noqa: E402
import scenario  # noqa: E402
import tables  # noqa: E402
from cams.mtx_server import MediamtxCameraServer  # noqa: E402
from cams.publisher import CameraServer  # noqa: E402
from clients.browser import analyze_viewer  # noqa: E402

IDS = ("WR01", "WR01M", "WR02S", "WR02", "WR02L", "WR03", "WR04", "WR04H", "WR05", "WR06", "WR07", "WR07M", "WR08")


def data(**keys) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 100,
           "cameras": {"count": 1, "profile": {}}, "webrtc": [{"cameras": "all"}], "camera_source": "whep"}
    out.update(keys)
    return out


class Files(unittest.TestCase):
    def test_every_scenario_loads_and_is_published(self):
        for sid in IDS:
            self.assertEqual(scenario.load(sid)["id"], sid)
            self.assertIn(sid, scenario.published_ids())

    def test_every_ready_scenario_is_pulled_and_says_what_it_pulls_from(self):
        for sid in IDS:
            loaded = scenario.load(sid)
            if loaded["status"] != "ready":
                continue
            self.assertTrue(pull_keys.pulled(loaded), sid)
            self.assertIn("upstream", loaded, sid)

    def test_every_scenario_is_ready(self):
        self.assertEqual([s for s in IDS if scenario.load(s)["status"] != "ready"], [])

    def test_the_loss_scenarios_cross_the_relay_at_one_and_five_percent(self):
        for sid, loss in (("WR04", 0.01), ("WR04H", 0.05)):
            loaded = scenario.load(sid)
            self.assertEqual(pull_keys.impair(loaded)["loss"], loss)
            self.assertEqual(pull_keys.source(loaded), "whep")  # the WebSocket signalling is not proxied
            self.assertEqual(pull_rows.kind(sid), "04")

    def test_the_cold_camera_is_not_the_camera_that_stays(self):
        # A viewer that stays on the camera it measures cold would keep that camera's pull warm.
        for sid in ("WR01", "WR01M"):
            cold, steady = scenario.load(sid)["webrtc"]
            self.assertEqual((cold["cameras"], steady["cameras"]), ([1], [2]))
            self.assertGreater(cold["cycles"], 1)
            self.assertNotIn("cycles", steady)

    def test_the_gap_outlasts_mediamtx_on_demand_close(self):
        # MediaMTX closes an idle on-demand source after 10 s (sourceOnDemandCloseAfter): a shorter gap is a warm start.
        for sid in ("WR01", "WR01M"):
            self.assertGreater(scenario.load(sid)["webrtc"][0]["gap_ms"], 10_000)

    def test_the_sizes_of_the_cost_scenarios(self):
        counts = {sid: scenario.load(sid)["cameras"]["count"] for sid in ("WR02S", "WR02", "WR02L")}
        self.assertEqual(counts, {"WR02S": 1, "WR02": 4, "WR02L": 16})
        for sid in counts:
            self.assertEqual(scenario.load(sid)["webrtc"][0]["per_camera"], 1)

    def test_one_pull_twenty_viewers(self):
        loaded = scenario.load("WR03")
        self.assertEqual((loaded["cameras"]["count"], loaded["webrtc"][0]["per_camera"]), (1, 20))

    def test_the_dialects(self):
        self.assertEqual(pull_keys.source(scenario.load("WR06")), "ws")
        self.assertTrue(pull_keys.tcp_only(scenario.load("WR07")))
        self.assertEqual(pull_keys.upstream(scenario.load("WR07M")), "mediamtx")
        self.assertFalse(pull_keys.tcp_only(scenario.load("WR05")))

    def test_the_soak_restarts_the_upstream_every_ten_minutes_inside_the_day(self):
        loaded = scenario.load("WR08")
        faults = loaded["faults"]
        self.assertEqual(len(faults), 143)
        self.assertEqual({f["target"] for f in faults}, {"upstream"})
        self.assertEqual([b["at_s"] - a["at_s"] for a, b in zip(faults, faults[1:])], [600] * 142)
        self.assertLess(faults[-1]["at_s"] + faults[-1]["down_s"], loaded["duration_s"])
        self.assertEqual(loaded["cameras"]["count"], 8)

    def test_the_outage_scenario_cuts_the_upstream_twice(self):
        faults = scenario.load("WR05")["faults"]
        self.assertEqual([(f["down_s"], fault_keys.target(f)) for f in faults], [(10, "upstream"), (60, "upstream")])


class Faults(unittest.TestCase):
    def refused(self, **keys) -> str:
        with self.assertRaises(scenario.ScenarioError, msg=str(keys)) as caught:
            scenario.validate(data(**keys))
        return str(caught.exception)

    def test_a_repeated_fault_is_expanded_flat(self):
        out = fault_keys.expand([{"at_s": 10, "cameras": "all", "down_s": 2, "every_s": 5, "times": 3}])
        self.assertEqual([f["at_s"] for f in out], [10, 15, 20])
        self.assertTrue(all(set(f) == {"at_s", "cameras", "down_s"} for f in out))

    def test_a_plain_fault_is_left_alone(self):
        one = [{"at_s": 1, "cameras": "all", "down_s": 2}]
        self.assertEqual(fault_keys.expand(one), one)
        self.assertIsNone(fault_keys.expand(None))

    def test_a_bad_repeat_is_refused(self):
        base = {"at_s": 10, "cameras": "all", "down_s": 2}
        for bad in ({"every_s": 5}, {"times": 3}, {"every_s": 0, "times": 3}, {"every_s": 5, "times": 0},
                    {"every_s": 5, "times": fault_keys.MAX_FAULTS + 1}, {"every_s": 5, "times": True},
                    {"every_s": 2, "times": 3}):  # back at 12 s, the next one starts at 12 s
            with self.assertRaises(scenario.ScenarioError, msg=str(bad)):
                scenario.validate(data(faults=[{**base, **bad}], duration_s=500))

    def test_the_target_is_one_of_two_and_the_upstream_is_a_pulled_camera_server(self):
        base = {"at_s": 10, "cameras": "all", "down_s": 2}
        scenario.validate(data(faults=[{**base, "target": "upstream"}]))
        scenario.validate(data(faults=[{**base, "target": "camera"}]))
        self.assertIn("target", self.refused(faults=[{**base, "target": "server"}]))
        self.assertIn("pulled", self.refused(faults=[{**base, "target": "upstream"}], camera_source="rtsp"))
        self.assertIn("mapping", self.refused(faults=[{**base, "surprise": 1}]))

    def test_the_upstream_fault_stops_the_server_with_the_cameras_and_starts_it_again_first(self):
        import tempfile
        import time

        from run import Run
        from servers.go2rtc import Go2rtc

        calls: list[str] = []

        class Part:
            def __init__(self, name):
                self.name = name

            def stop(self):
                calls.append(f"stop {self.name}")

            def start(self):
                calls.append(f"start {self.name}")
                return self

        loaded = data(duration_s=30, faults=[{"at_s": 0, "cameras": "all", "down_s": 0.1, "target": "upstream"}])
        run = Run(loaded, Go2rtc, 0, Path(tempfile.mkdtemp()), None)
        run.publishers = {1: Part("camera 1")}
        run._publisher = lambda cam, cam_server, media: Part("camera 1 again")
        run._faults(time.time(), Part("upstream"), None)
        self.assertEqual(calls, ["stop camera 1", "stop upstream", "start upstream", "start camera 1 again"])
        self.assertEqual(run.events[0]["target"], "upstream")

    def test_a_camera_fault_leaves_the_server_up(self):
        import tempfile
        import time

        from run import Run
        from servers.go2rtc import Go2rtc

        calls: list[str] = []

        class Part:
            def __init__(self, name):
                self.name = name

            def stop(self):
                calls.append(f"stop {self.name}")

            def start(self):
                calls.append(f"start {self.name}")
                return self

        loaded = data(duration_s=30, faults=[{"at_s": 0, "cameras": "all", "down_s": 0.1}])
        run = Run(loaded, Go2rtc, 0, Path(tempfile.mkdtemp()), None)
        run.publishers = {1: Part("camera 1")}
        run._publisher = lambda cam, cam_server, media: Part("camera 1 again")
        run._faults(time.time(), Part("upstream"), None)
        self.assertEqual(calls, ["stop camera 1", "start camera 1 again"])
        self.assertEqual(run.events[0]["target"], "camera")


class Calibration(unittest.TestCase):
    def seconds(self, name: str) -> float:
        import tempfile

        from run import Run
        from servers.go2rtc import Go2rtc

        return Run(scenario.load(name), Go2rtc, 0, Path(tempfile.mkdtemp()), None)._calibration_s()

    def test_a_one_second_gop_keeps_the_eight_seconds_every_scenario_had(self):
        self.assertEqual(self.seconds("B01"), 8.0)  # 25 pictures at 25 a second
        self.assertEqual(self.seconds("WR02"), 8.0)

    def test_a_long_gop_is_read_for_twice_what_it_lasts_beyond_a_second_and_a_half(self):
        # 69 pictures at 100/7 a second = 4.83 s: a reader joins at the next keyframe and read nothing in 8 s.
        self.assertAlmostEqual(self.seconds("WR01"), 8.0 + 2 * (69 * 70.0 / 1000 - 1.5), places=3)
        self.assertGreater(self.seconds("WR01"), 14.0)


class TcpOnly(unittest.TestCase):
    def test_go2rtc_listens_on_one_tcp_port_and_no_udp_one(self):
        server = CameraServer(Path("w"), 1, host="127.0.0.1", tcp_only=True)
        listen = server.config()["webrtc"]["listen"]
        self.assertEqual(listen, f"127.0.0.1:{server.webrtc_tcp_port}/tcp")
        plain = CameraServer(Path("w"), 1)
        self.assertEqual(plain.config()["webrtc"]["listen"], f"127.0.0.1:{plain.webrtc_port}")

    def test_mediamtx_closes_its_udp_listener_and_opens_a_tcp_one(self):
        server = MediamtxCameraServer(Path("w"), 1, tcp_only=True)
        config = server.config()
        self.assertEqual(config["webrtcLocalUDPAddress"], "")
        self.assertEqual(config["webrtcLocalTCPAddress"], f"127.0.0.1:{server.webrtc_tcp_port}")
        plain = MediamtxCameraServer(Path("w"), 1).config()
        self.assertEqual(plain["webrtcLocalTCPAddress"], "")
        self.assertTrue(plain["webrtcLocalUDPAddress"])

    def test_the_key_is_a_bool_for_a_pulled_scenario_only(self):
        scenario.validate(data(upstream_tcp=True))
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(data(upstream_tcp="yes"))
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(data(camera_source="rtsp", upstream_tcp=True))
        self.assertTrue(pull_keys.facts(data(upstream_tcp=True), None, "go2rtc")["upstream_tcp"])


def attempt(first=900.0, answer=300.0, ice=500.0, track=520.0, **extra) -> dict:
    return {"firstFrameMs": first, "answerMs": answer, "iceConnectedMs": ice, "trackMs": track, **extra}


class FirstFrame(unittest.TestCase):
    def test_a_viewer_reports_each_step_of_its_attempts(self):
        viewer = {"label": "cam1-copy-1", "attempts": [attempt(), attempt(first=1100.0, answer=200.0)], "frames": []}
        out = analyze_viewer(viewer, None, 40.0)
        self.assertEqual(out["first_frame_ms"], [900.0, 1100.0])
        self.assertEqual(out["answer_ms"], [300.0, 200.0])
        self.assertEqual(out["ice_connected_ms"], [500.0, 500.0])
        self.assertEqual(out["track_ms"], [520.0, 520.0])

    def test_an_attempt_that_showed_nothing_has_no_steps_and_a_reconnect_is_not_one(self):
        viewer = {"label": "cam1-copy-1", "frames": [], "attempts": [
            attempt(), attempt(first=None, answer=50.0), attempt(first=700.0, reconnect=True, answer=10.0)]}
        out = analyze_viewer(viewer, None, 40.0)
        self.assertEqual(out["answer_ms"], [300.0])
        self.assertEqual(out["failed_attempts"], 1)

    def test_a_step_the_browser_did_not_report_is_left_out(self):
        viewer = {"label": "cam1-copy-1", "frames": [], "attempts": [{"firstFrameMs": 900.0, "answerMs": 300.0}]}
        out = analyze_viewer(viewer, None, 40.0)
        self.assertEqual((out["answer_ms"], out["ice_connected_ms"], out["track_ms"]), ([300.0], [], []))

    def test_the_run_figures_and_what_is_left_after_the_first_track(self):
        viewers = [{"first_frame_ms": [900.0, 1100.0], "answer_ms": [300.0, 200.0], "ice_connected_ms": [500.0],
                    "track_ms": [520.0, 480.0]}]
        figures = report.run_metrics({"browser": {"viewers": viewers}, "summary": {}})
        self.assertEqual(figures["first_frame_ms"], 1000.0)
        self.assertEqual(figures["answer_ms"], 250.0)
        self.assertEqual(figures["track_ms"], 500.0)
        self.assertEqual(figures["after_track_ms"], 500.0)
        self.assertIsNone(report.run_metrics({"browser": {"viewers": []}, "summary": {}})["after_track_ms"])


def run(name: str, sid: str, **extra) -> dict:
    out = {"status": "ok", "run_id": f"{sid}_{name}_r1", "server": {"name": name}, "duration_s": 60,
           "scenario": data(id=sid), "summary": {"cpu_pct_core_mean": 6.0, "rss_mb_mean": 90.0},
           "browser": {"viewers": [{"first_frame_ms": [900.0], "answer_ms": [300.0], "track_ms": [520.0],
                                    "presented_fps": 25.0, "latency_ms_mean": 120.0,
                                    "video_stats_last": {"framesDecoded": 1500}}]}}
    out.update(extra)
    return out


def rows_of(sid: str, **extra) -> dict:
    syn = {sid: {name: [run(name, sid, **extra)] for name in ("go2rtc", "oxrtc", "mediamtx")}}
    return {row.label: row for row in tables.rows_synthetic(syn) if row.scenario == sid}


class Rows(unittest.TestCase):
    def test_the_first_frame_is_a_row_with_its_parts_beside_it(self):
        rows = rows_of("WR01")
        self.assertIn("first frame of a pulled camera (POST -> picture)", rows)
        self.assertIn("  POST -> answer", rows)
        self.assertIsNone(rows["  POST -> answer"].lower)  # information: a late answer is not a lost row
        self.assertTrue(rows["first frame of a pulled camera (POST -> picture)"].lower)
        self.assertIn("glass-to-glass latency of a pulled camera (mean)", rows)

    def test_the_cost_rows_follow_every_pulled_scenario(self):
        for sid in ("WR01M", "WR02S", "WR02", "WR02L", "WR03", "WR06", "WR07", "WR07M"):
            rows = rows_of(sid)
            self.assertIn("server tree CPU", rows, sid)
            self.assertIn("server tree CPU per delivered frame", rows, sid)
            self.assertIn("frames presented", rows, sid)

    def test_a_cost_scenario_has_no_first_frame_decomposition(self):
        self.assertNotIn("  POST -> answer", rows_of("WR02"))

    def test_the_outage_rows_are_the_scenarios_own_faults(self):
        faults = [{"at_s": 20, "down_s": 10, "target": "upstream"}, {"at_s": 70, "down_s": 60, "target": "upstream"}]
        rows = {}
        syn = {"WR05": {name: [run(name, "WR05", scenario={**data(id="WR05"), "faults": faults},
                                    browser={"viewers": [{"recovery_ms": [1500.0, 2500.0]}]})]
                        for name in ("go2rtc", "oxrtc", "mediamtx")}}
        rows = {row.label: row for row in tables.rows_synthetic(syn) if row.scenario == "WR05"}
        self.assertIn("recovery after the upstream's 10 s outage (upstream back -> picture)", rows)
        self.assertIn("recovery after the upstream's 60 s outage (upstream back -> picture)", rows)

    def test_the_soak_has_one_recovery_row_for_every_restart(self):
        value, err = pull_rows.every_recovery(
            run("oxrtc", "WR08", browser={"viewers": [{"recovery_ms": [1000.0, None, 3000.0]}, {"recovery_ms": []}]}))
        self.assertEqual((value, err), (2000.0, None))
        value, err = pull_rows.every_recovery(run("oxrtc", "WR08", browser={"viewers": [{"recovery_ms": [None]}]}))
        self.assertIsNone(value)
        self.assertIn("upstream returned", err)

    def test_a_failed_run_gives_its_error_not_a_figure(self):
        value, err = pull_rows.every_recovery(run("go2rtc", "WR08", status="error", error="did not start"))
        self.assertEqual((value, err), (None, "did not start"))

    def test_the_kind_of_a_scenario_is_its_number(self):
        self.assertEqual([pull_rows.kind(s) for s in ("WR01M", "WR02L", "WR07M", "WR08")], ["01", "02", "07", "08"])


if __name__ == "__main__":
    unittest.main()


class ImpairKey(unittest.TestCase):
    def check(self, **impair):
        scenario_data = data(impair=impair)
        pull_keys.validate(scenario_data, "plain", ValueError)

    def test_a_good_key_validates_and_a_bad_one_names_what_is_wrong(self):
        self.check(loss=0.05, burst=3, directions="down", seed=4)
        for bad, word in ((dict(loss=1.5), "loss"), (dict(lost=0.1), "impair is a mapping"),
                          (dict(loss=0.1, directions="sideways"), "directions"), ({}, "impair is a mapping")):
            with self.assertRaises(ValueError, msg=str(bad)) as ctx:
                self.check(**bad)
            self.assertIn(word, str(ctx.exception))

    def test_it_is_for_whep_over_udp_only(self):
        for extra, word in (({"camera_source": "ws"}, "whep"), ({"upstream_tcp": True}, "UDP")):
            with self.assertRaises(ValueError) as ctx:
                pull_keys.validate(data(impair={"loss": 0.01}, **extra), "plain", ValueError)
            self.assertIn(word, str(ctx.exception))
        with self.assertRaises(ValueError):
            pull_keys.validate({"camera_source": "rtsp", "impair": {"loss": 0.01}}, "plain", ValueError)

    def test_the_loss_rows_are_read_for_the_loss_scenarios_only(self):
        rows = []
        pull_rows.add_rows(lambda sid, key, *a: rows.append((sid, key)), lambda *a: None, lambda key: None, lambda i: None,
                           {"WR04": {}, "WR03": {}})
        self.assertIn(("WR04", "longest_gap_ms"), rows)
        self.assertNotIn(("WR03", "longest_gap_ms"), rows)

    def test_a_run_reports_the_relay_loss_and_the_viewer_waits(self):
        run = {"impair": {"down": {"seen": 2000, "dropped_total": 40}}, "browser": {"viewers": [
            {"longest_gap_ms": 900, "freezes_1s": 0}, {"longest_gap_ms": 2100, "freezes_1s": 2}]}}
        got = report.run_metrics(run)
        self.assertEqual((got["relay_lost_pct"], got["longest_gap_ms"], got["freezes_1s"]), (2.0, 2100, 1.0))
        self.assertIsNone(report.run_metrics({})["relay_lost_pct"])

    def test_a_viewer_that_waited_over_a_second_is_counted(self):
        viewer = {"frames": [[0, -1], [40, -1], [80, -1], [1500, -1], [1540, -1]]}
        got = analyze_viewer(viewer, None, 40.0)
        self.assertEqual((got["longest_gap_ms"], got["freezes_1s"]), (1420, 1))
