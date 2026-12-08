"""The family scenarios (H, M, J, O): their files, drivers, adapters' outputs and rows."""

import importlib
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import family_rows  # noqa: E402
import run as runner  # noqa: E402
import scenario  # noqa: E402
import tables  # noqa: E402
from cams import media  # noqa: E402
from servers import go2rtc, mediamtx, oxrtc  # noqa: E402
from servers.base import Camera  # noqa: E402

IDS = family_rows.FAMILY_SCENARIOS


def adapter(cls, **kw):
    return cls(Path("x"), [Camera(1, "rtsp://c/main", "rtsp://c/sub")], **kw)


class Scenarios(unittest.TestCase):
    def test_every_family_scenario_loads_and_has_a_driver_with_drive(self):
        for sid in IDS:
            data = scenario.load(sid)
            self.assertEqual(data["status"], "ready", sid)
            kind = scenario.family(data)["kind"]
            self.assertTrue(callable(importlib.import_module(f"families.{kind}").drive), sid)
            self.assertEqual(len(scenario.profiles(data)), data["cameras"]["count"], sid)

    def test_m01_has_a_profile_a_camera_and_a_case_a_camera(self):
        data = scenario.load("M01")
        profiles = scenario.profiles(data)
        self.assertEqual([p.audio for p in profiles], ["pcma16", "opus", "none", "aac"])
        self.assertEqual(profiles[2].codec, "h265")
        self.assertEqual([c["camera"] for c in data["family"]["cases"]], [1, 2, 3, 4])

    def test_a_family_scenario_drives_its_own_readers(self):
        data = scenario.load("H01")
        data["webrtc"] = [{"cameras": "all"}]
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(data)
        data = scenario.load("H01")
        data["family"] = {"kind": "nothing"}
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(data)

    def test_a_list_of_profiles_has_one_a_camera(self):
        data = scenario.load("M01")
        data["cameras"]["profiles"] = data["cameras"]["profiles"][:2]
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(data)

    def test_the_bounds_of_every_scenario_are_inside_the_runner_s(self):
        for sid in IDS:
            data = scenario.load(sid)
            self.assertLessEqual(data["cameras"]["count"], scenario.MAX_CAMERAS)


class Media(unittest.TestCase):
    def test_the_new_sound_codecs_are_encoded_as_named(self):
        for audio, codec in (("aac", "aac"), ("opus", "libopus"), ("pcma16", "pcm_alaw")):
            argv = media.build_argv(media.Profile(audio=audio), "ffmpeg", Path("out.mkv"))
            self.assertIn(codec, argv, audio)
        self.assertNotIn("-c:a", media.build_argv(media.Profile(audio="none"), "ffmpeg", Path("out.mkv")))

    def test_opus_is_48_khz_in_20_ms_packets(self):
        argv = media.build_argv(media.Profile(audio="opus"), "ffmpeg", Path("out.mkv"))
        self.assertIn("48000", argv)
        self.assertTrue(any("asetnsamples=n=960" in a for a in argv))


class Outputs(unittest.TestCase):
    def test_go2rtc_and_oxrtc_answer_the_same_urls_and_only_oxrtc_dash(self):
        g, o = adapter(go2rtc.Go2rtc), adapter(oxrtc.Oxrtc)
        self.assertEqual(g.output_path("hls", "camera_1", "fmp4"), "/api/stream.m3u8?src=camera_1&mp4")
        self.assertEqual(g.output_path("hls", "camera_1", "ts"), "/api/stream.m3u8?src=camera_1")
        self.assertEqual(o.output_path("hls", "camera_1", "fmp4"), g.output_path("hls", "camera_1", "fmp4"))
        self.assertIsNone(g.output_path("hls", "camera_1", "dash"))
        self.assertEqual(o.output_path("hls", "camera_1", "dash"), "/api/stream.mpd?src=camera_1")
        for kind in ("mse", "mp4", "mjpeg", "jpeg"):
            self.assertIsNotNone(g.output_path(kind, "camera_1"), kind)

    def test_go2rtc_reads_motion_jpeg_through_a_stream_that_transcodes_and_oxrtc_from_the_camera_itself(self):
        g, o = adapter(go2rtc.Go2rtc, outputs=True), adapter(oxrtc.Oxrtc, outputs=True)
        self.assertEqual(g.output_path("mjpeg", "camera_1"), "/api/stream.mjpeg?src=camera_1_mjpeg")
        self.assertEqual(g.config({"copy"})["streams"]["camera_1_mjpeg"], ["ffmpeg:camera_1#video=mjpeg"])
        self.assertEqual(o.output_path("mjpeg", "camera_1"), "/api/stream.mjpeg?src=camera_1")
        self.assertNotIn("camera_1_mjpeg", o.config({"copy"})["streams"])
        # only a scenario that asks for outputs gets the extra stream
        self.assertNotIn("camera_1_mjpeg", adapter(go2rtc.Go2rtc).config({"copy"})["streams"])

    def test_mediamtx_serves_low_latency_hls_on_its_own_listener_and_nothing_else(self):
        m = adapter(mediamtx.Mediamtx, outputs=True)
        self.assertEqual(m.output_path("hls", "camera_1"), "/camera_1/index.m3u8")
        self.assertEqual(m.output_origin("hls"), f"http://127.0.0.1:{m.hls_port}")
        self.assertNotEqual(m.output_origin("hls"), m.output_origin("mp4"))
        for kind in ("mse", "mp4", "mjpeg", "jpeg"):
            self.assertIsNone(m.output_path(kind, "camera_1"), kind)
            self.assertIn(kind, mediamtx.Mediamtx.unsupported)
        self.assertIsNone(m.output_path("hls", "camera_1", "ts"))

    def test_mediamtx_hls_is_on_only_when_the_scenario_asks_for_outputs(self):
        off = adapter(mediamtx.Mediamtx).config({"copy"})
        on = adapter(mediamtx.Mediamtx, outputs=True).config({"copy"})
        self.assertFalse(off["hls"])
        self.assertNotIn("hlsAddress", off)
        self.assertTrue(on["hls"])
        self.assertEqual(on["hlsVariant"], "lowLatency")
        self.assertTrue(on["hlsAddress"].startswith("127.0.0.1:"))

    def test_a_camera_with_no_substream_has_no_substream_stream_on_any_server(self):
        cams = [Camera(1, "rtsp://c/main", None)]
        for cls in (go2rtc.Go2rtc, oxrtc.Oxrtc, mediamtx.Mediamtx):
            server = cls(Path("x"), cams)
            text = server.config_text({"copy"})
            self.assertIn("camera_1", text)
            self.assertNotIn("camera_1_sub", text, cls.name)

    def test_oxrtc_raises_its_session_and_connection_limits_when_a_scenario_asks(self):
        plain = adapter(oxrtc.Oxrtc).config({"copy"})
        self.assertNotIn("hls", plain)
        raised = adapter(oxrtc.Oxrtc, options={"hls_sessions": 128, "rtsp_connections": 1100,
                                                  "max_consumers": 1100}).config({"copy"})
        self.assertEqual(raised["hls"]["max_sessions"], 128)
        self.assertEqual(raised["hls"]["max_sessions_per_ip"], 128)
        self.assertEqual(raised["rtsp"]["max_connections_per_ip"], 1100)
        self.assertEqual(raised["rtsp"]["max_connections"], 1100)  # the total, D83: 256 by default
        self.assertEqual(raised["api"]["max_consumers_per_stream"], 1100)
        self.assertNotIn("max_consumers_per_stream", plain["api"])

    def test_a_server_that_has_no_output_is_skipped_for_the_scenario_that_needs_it(self):
        mtx = runner.adapter("mediamtx")
        for sid, skipped in (("M01", True), ("M02", True), ("J01", True), ("J02", True), ("H01", False),
                             ("H02", False), ("H03", False), ("O01", False), ("O03", False)):
            why = runner.family_unsupported(scenario.load(sid), mtx)
            self.assertEqual(why is not None, skipped, sid)
        self.assertIsNone(runner.family_unsupported(scenario.load("M01"), runner.adapter("go2rtc")))
        self.assertIsNone(runner.family_unsupported(scenario.load("B01"), mtx))


def play(first=900, mean=300, p95=350, dropped=0, **cpu):
    return {"first_picture_ms": first, "latency_ms": {"mean": mean, "p95": p95}, "dropped": dropped,
            "cpu": {"cpu_pct_core_mean": 5.0, "rss_mb_mean": 80.0, **cpu}}


def record(sid, name, family, status="ok", **kw):
    return {"run_id": f"{sid}_{name}_r1", "scenario": {"id": sid}, "status": status, "server": {"name": name},
            "family": family, **kw}


class Rows(unittest.TestCase):
    def rows(self, syn):
        return {(r.scenario, r.label): r for r in family_rows.rows_families(syn)}

    def values(self, row, name):
        return [v for v, _ in row.per_run[name]]

    def test_h01_reads_each_variant_and_says_which_a_server_does_not_serve(self):
        fam = {"variants": {"fmp4": play(), "ts": play(first=1500)}, "unsupported": {}}
        syn = {"H01": {"oxrtc": [record("H01", "oxrtc", fam)],
                       "mediamtx": [record("H01", "mediamtx", {"variants": {"fmp4": play(first=1700)},
                                                              "unsupported": {"ts": "one variant a server", "dash": "x"}})]}}
        rows = self.rows(syn)
        self.assertEqual(self.values(rows[("H01", "Low-Latency fMP4: first picture")], "oxrtc"), [900.0])
        self.assertEqual(self.values(rows[("H01", "Low-Latency fMP4: first picture")], "mediamtx"), [1700.0])
        ts = rows[("H01", "MPEG-TS: first picture")]
        self.assertEqual(self.values(ts, "oxrtc"), [1500.0])
        self.assertEqual(ts.per_run["mediamtx"], [(None, "unsupported: one variant a server")])
        self.assertEqual(tables.cell_text(ts, "mediamtx", {}), "unsupported: one variant a server")

    def test_h01_a_variant_that_never_played_gives_no_figure_and_says_why(self):
        # A server whose variant no player can read does no work while it fails to: its CPU, RSS and dropped frames
        # must not be judged against a server that played it.
        silent = play(first=None, mean=None, p95=None, cpu_pct_core_mean=0.0)
        silent["errors"] = ["fragParsingError"]
        fam = {"variants": {"ts": silent}, "unsupported": {}}
        rows = self.rows({"H01": {"go2rtc": [record("H01", "go2rtc", fam)]}})
        for label in ("latency (mean)", "latency (P95)", "first picture", "frames dropped (browser)", "server tree CPU",
                      "server tree RSS"):
            cell = rows[("H01", f"MPEG-TS: {label}")].per_run["go2rtc"]
            self.assertEqual(cell, [(None, "no picture: fragParsingError")], label)

    def test_a_failed_run_is_a_cell_with_its_reason(self):
        syn = {"O01": {"oxrtc": [record("O01", "oxrtc", {}, status="error", error="boom")]}}
        row = self.rows(syn)[("O01", "start-up to a 200 on the API (mean of 5 starts)")]
        self.assertEqual(row.per_run["oxrtc"], [(None, "boom")])

    def test_h02_takes_the_mean_p95_and_slowest_of_the_readers_and_counts_those_without_a_picture(self):
        readers = [{"first_picture_ms": v} for v in (100, 200, 300, None)]
        rows = self.rows({"H02": {"go2rtc": [record("H02", "go2rtc", {"readers": readers})]}})
        self.assertEqual(self.values(rows[("H02", "cold first picture (mean of the readers)")], "go2rtc"), [200.0])
        self.assertEqual(self.values(rows[("H02", "cold first picture (the slowest reader)")], "go2rtc"), [300.0])
        self.assertEqual(self.values(rows[("H02", "readers without a picture")], "go2rtc"), [1.0])

    def test_m03_splits_the_cold_starts_by_the_sound_of_their_camera(self):
        readers = [{"first_picture_ms": v, "sound": s} for v, s in ((100, "flac"), (300, "flac"), (500, "opus"), (None, "opus"))]
        rows = self.rows({"M03": {"oxrtc": [record("M03", "oxrtc", {"readers": readers})]}})
        self.assertEqual(self.values(rows[("M03", "MSE cold, H.264 with A-law made FLAC: first picture (mean)")], "oxrtc"), [200.0])
        self.assertEqual(self.values(rows[("M03", "MSE cold, H.264 with Opus: first picture (mean)")], "oxrtc"), [500.0])
        self.assertEqual(self.values(rows[("M03", "MSE cold: readers without a picture (of 20)")], "oxrtc"), [1.0])

    def test_m03_runs_go2rtcs_player_on_twenty_cameras_that_alternate_their_sound_and_mediamtx_has_none(self):
        data = scenario.load("M03")
        self.assertEqual(len(scenario.profiles(data)), 20)
        self.assertEqual([p.audio for p in scenario.profiles(data)[:3]], ["pcma16", "opus", "pcma16"])
        self.assertIsNotNone(runner.family_unsupported(data, runner.adapter("mediamtx")))
        self.assertIsNone(runner.family_unsupported(data, runner.adapter("go2rtc")))

    def test_j02_weighs_time_against_the_age_of_the_picture(self):
        shots = [{"status": 200, "bytes": 9, "time_ms": t, "age_ms": a} for t, a in ((50, 400), (70, 600))]
        shots.append({"status": 503, "bytes": 0, "time_ms": 5, "age_ms": None})
        rows = self.rows({"J02": {"oxrtc": [record("J02", "oxrtc", {"variants": {"default": shots, "next": shots}})]}})
        self.assertEqual(self.values(rows[("J02", "frame.jpeg: time to the picture (mean)")], "oxrtc"), [60.0])
        self.assertEqual(self.values(rows[("J02", "frame.jpeg: the picture's age when it arrived (mean)")], "oxrtc"), [500.0])
        self.assertEqual(self.values(rows[("J02", "frame.jpeg: requests not answered with a picture (of 20)")], "oxrtc"), [1.0])
        self.assertIsNone(rows[("J02", "frame.jpeg?start=next (oxrtc only): time to the picture (mean)")].lower)

    def test_j02_judges_oxrtcs_start_next_against_go2rtcs_default_and_go2rtc_has_no_such_variant(self):
        def shots(t, a):
            return [{"status": 200, "bytes": 9, "time_ms": t, "age_ms": a}]

        syn = {"J02": {"go2rtc": [record("J02", "go2rtc", {"variants": {"default": shots(620, 110)}})],
                       "oxrtc": [record("J02", "oxrtc", {"variants": {"default": shots(100, 600), "next": shots(660, 150)}})]}}
        rows = self.rows(syn)
        same = rows[("J02", "frame.jpeg of the next keyframe (oxrtc: start=next; go2rtc: its default): time to the picture (mean)")]
        self.assertEqual(self.values(same, "go2rtc"), [620.0])
        self.assertEqual(self.values(same, "oxrtc"), [660.0])
        age = rows[("J02", "frame.jpeg of the next keyframe (oxrtc: start=next; go2rtc: its default): the picture's age when it arrived (mean)")]
        self.assertEqual(self.values(age, "go2rtc"), [110.0])
        self.assertEqual(self.values(age, "oxrtc"), [150.0])
        info = rows[("J02", "frame.jpeg?start=next (oxrtc only): time to the picture (mean)")]
        self.assertTrue(info.per_run["go2rtc"][0][1].startswith("unsupported"))

    def test_o03_counts_the_readers_a_server_refused_as_readers_that_did_not_play(self):
        fam = {"played": 256, "packets": 5, "lost": 0, "short": 0, "first_packet_ms": [3.0],
               "window": {"cpu_pct_core_mean": 12.0, "rss_mb_mean": 50.0, "rss_mb_max": 60.0}}
        rows = self.rows({"O03": {"oxrtc": [record("O03", "oxrtc", fam)]}})
        self.assertEqual(self.values(rows[("O03", "readers that played (of 1000)")], "oxrtc"), [256.0])
        self.assertTrue(rows[("O03", "readers that played (of 1000)")].lower is False)

    def test_the_rows_exist_for_every_family_scenario_given_the_runs_of_each(self):
        fam = {"cases": {n: {"cold": play(), "join": play(), "cpu": {"cpu_pct_core_mean": 1.0}} for n in ("a",)}}
        syn = {"M02": {"go2rtc": [record("M02", "go2rtc", fam, scenario={"id": "M02", "family": {"cases": [{"name": "a"}]}})]}}
        labels = [r.label for r in family_rows.rows_families(syn)]
        self.assertIn("a: first picture, cold", labels)
        self.assertIn("a: latency (mean)", labels)

    def test_the_unsupported_cells_come_from_the_adapter_of_a_server_with_no_run(self):
        data = scenario.load("M01")
        syn = {"M01": {"go2rtc": [{"scenario": data, "server": {"name": "go2rtc"}, "status": "ok", "run_id": "x"}]}}
        cells = family_rows.unsupported_cells(syn)
        self.assertIn("MSE", cells["M01"]["mediamtx"])
        self.assertNotIn("go2rtc", cells["M01"])


if __name__ == "__main__":
    unittest.main()
