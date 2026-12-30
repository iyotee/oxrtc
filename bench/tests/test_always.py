"""Always-available streams on the bench (F24B1, PLAN-F24-ALWAYS.md): the scenario key `always:`, what each contender is
told, the slate clip, the figures a run records and the rows that print them. No server is started here."""

from __future__ import annotations

import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

BENCH = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCH))

import always_keys  # noqa: E402
import always_metrics  # noqa: E402
import always_rows  # noqa: E402
import always_run  # noqa: E402
import report  # noqa: E402
import scenario  # noqa: E402
from cams import slate_media  # noqa: E402
from cams.media import Profile  # noqa: E402
from common import binary  # noqa: E402
from servers import go2rtc, mediamtx, oxrtc  # noqa: E402
from servers.base import Camera  # noqa: E402

CAMERAS = [Camera(1, "rtsp://127.0.0.1:1/cam1_main", "rtsp://127.0.0.1:1/cam1_sub"),
           Camera(2, "rtsp://127.0.0.1:1/cam2_main", "rtsp://127.0.0.1:1/cam2_sub")]


def data(**keys) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 60,
           "cameras": {"count": 2, "profile": {"audio": "pcma"}}, "webrtc": [{"cameras": "all", "decode_first": 1}],
           "faults": [{"at_s": 10, "cameras": "all", "down_s": 5}], "always": {}}
    out.update(keys)
    return out


class Keys(unittest.TestCase):
    def refused(self, **keys) -> str:
        with self.assertRaises(scenario.ScenarioError, msg=str(keys)) as caught:
            scenario.validate(data(**keys))
        return str(caught.exception)

    def test_a_scenario_without_the_key_has_no_always_available_streams(self):
        plain = data()
        del plain["always"]
        scenario.validate(plain)
        self.assertIsNone(scenario.always(plain))
        self.assertFalse(always_keys.wanted(plain))

    def test_the_defaults(self):
        scenario.validate(data())
        got = scenario.always(data())
        self.assertEqual((got["cameras"], got["sub"], got["tracks"], got["file"], got["hold"]),
                         ("all", False, "profile", False, False))
        self.assertTrue(always_keys.wanted(data()))
        scenario.validate(data(always=None))  # a bare `always:`

    def test_every_key_that_exists(self):
        scenario.validate(data(always={"cameras": [1], "sub": True, "after_ms": 0, "connect_ms": 600000, "hold": True}))
        scenario.validate(data(always={"tracks": [{"codec": "H264"}, {"codec": "G711", "sampleRate": 8000,
                                                                       "channelCount": 1, "muLaw": True}]}))
        scenario.validate(data(always={"file": "grey"}, cameras={"count": 2, "profile": {"audio": "aac"}}))

    def test_what_is_refused(self):
        self.assertIn("unknown always keys", self.refused(always={"text": "x"}))
        self.assertIn("mapping", self.refused(always=[1]))
        self.assertIn("always.sub", self.refused(always={"sub": "yes"}))
        self.assertIn("always.hold", self.refused(always={"hold": 1}))
        self.assertIn("always.after_ms", self.refused(always={"after_ms": -1}))
        self.assertIn("always.connect_ms", self.refused(always={"connect_ms": 600001}))
        self.assertIn("always.after_ms", self.refused(always={"after_ms": True}))
        self.assertIn("always.file", self.refused(always={"file": "red"}))
        self.assertIn("always.tracks", self.refused(always={"tracks": []}))
        self.assertIn("always.tracks", self.refused(always={"tracks": "all"}))
        self.assertIn("always track", self.refused(always={"tracks": [{"codec": "H264", "bitrate": 1}]}))
        self.assertIn("always track", self.refused(always={"tracks": [{"sampleRate": 8000}]}))
        self.assertIn("cameras must be", self.refused(always={"cameras": [9]}))

    def test_a_camera_that_never_starts(self):
        never = data(always={"camera": "never"})
        del never["faults"]
        scenario.validate(never)
        self.assertTrue(always_keys.never_started(never))
        self.assertFalse(always_keys.never_started(data()))
        self.assertEqual(scenario.always(never)["camera"], "never")
        self.assertEqual(always_keys.facts(scenario.always(never), Profile())["camera"], "never")
        self.assertIn("no faults", self.refused(always={"camera": "never"}))  # data() has a fault
        self.assertIn("always.camera", self.refused(always={"camera": "late"}))

    def test_only_a_camera_that_publishes_over_rtsp_is_also_always_available(self):
        one = {"count": 1, "profile": {"audio": "pcma"}}
        scenario.validate(data(cameras=one, ingest=[{"protocol": "rtsp", "cameras": "all"}]))
        self.assertIn("RTSP", self.refused(cameras=one, ingest=[{"protocol": "rtmp", "cameras": "all"}]))

    def test_a_file_excludes_tracks_as_mediamtx_does(self):
        message = self.refused(always={"file": "grey", "tracks": [{"codec": "H264"}]},
                               cameras={"count": 1, "profile": {"audio": "aac"}})
        self.assertIn("excludes", message)

    def test_a_file_needs_a_sound_mediamtx_accepts_in_one(self):
        self.assertIn("G.711", self.refused(always={"file": "grey"}))  # pcma
        for audio in ("aac", "opus", "none"):
            scenario.validate(data(always={"file": "grey"}, cameras={"count": 1, "profile": {"audio": audio}}))

    def test_a_scenario_that_reads_real_cameras_or_records_has_no_always(self):
        self.assertIn("plain layout", self.refused(layout="openivr"))
        for key, value in (("record", {}), ("playback", True), ("stall", {"keyframe_ms": 500}), ("family", {"kind": "hls"})):
            self.assertIn(key, self.refused(**{key: value}))

    def test_the_ids_of_the_plan_exist_and_the_ones_written_by_F24B2_are_ready(self):
        for sid in ("AA01", "AA02", "AA03", "AA03H"):
            ready = scenario.load(sid)
            self.assertEqual(ready["status"], "ready", sid)
            self.assertIn("always", ready, sid)
        flap, life = scenario.load("AA04"), scenario.load("AA05")
        for sid, loaded, cycles in (("AA04", flap, 9), ("AA05", life, 6)):
            self.assertEqual(loaded["status"], "ready", sid)
            self.assertEqual([(f["at_s"], f["down_s"]) for f in loaded["faults"]],
                             [(10 + 20 * i, 10) for i in range(cycles)], sid)  # up 10 s, down 10 s
            self.assertFalse(loaded["webrtc"][0]["reconnect"], sid)
        self.assertEqual([g["protocol"] for g in life["ingest"]], ["rtsp"])
        first = scenario.load("AA01")
        self.assertEqual(first["faults"], [{"at_s": 15, "cameras": "all", "down_s": 10},
                                           {"at_s": 50, "cameras": "all", "down_s": 60}])
        self.assertFalse(first["webrtc"][0]["reconnect"])

    def test_aa02_to_aa03h_never_start_their_cameras_and_say_what_they_read(self):
        for sid in ("AA02", "AA03", "AA03H"):
            self.assertTrue(always_keys.never_started(scenario.load(sid)), sid)
        aa02 = scenario.load("AA02")["webrtc"][0]
        self.assertEqual((aa02["per_camera"], aa02["cycles"], aa02["stagger_ms"]), (20, 1, 8000))
        self.assertEqual(scenario.load("AA02")["duration_s"], 200)  # 19 arrivals x 8 s, and the last one's 30 s
        aa03 = scenario.load("AA03")
        self.assertEqual((aa03["cameras"]["count"], aa03["duration_s"]), (25, 180))
        self.assertEqual((aa03["webrtc"][0]["per_camera"], aa03["rtsp"][0]["per_camera"]), (1, 1))
        held = scenario.load("AA03H")
        self.assertTrue(held["always"]["hold"])
        self.assertFalse(held.get("webrtc") or held.get("rtsp"))  # nobody reads

    def test_viewers_arrive_one_after_the_other(self):
        from run import Run

        d = data(always={"camera": "never"}, webrtc=[{"cameras": [1], "per_camera": 3, "decode_first": 3, "cycles": 1,
                                                       "stagger_ms": 8000}])
        del d["faults"]
        with tempfile.TemporaryDirectory() as tmp:
            asked = Run(d, go2rtc.Go2rtc, 0, Path(tmp), None)._viewers(go2rtc.Go2rtc(Path("unused"), CAMERAS))
        self.assertEqual([v.start_ms for v in asked], [0, 8000, 16000])
        self.assertEqual([v.job()["startDelayMs"] for v in asked], [0, 8000, 16000])
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(data(webrtc=[{"cameras": "all", "stagger_ms": -1}]))


class Tracks(unittest.TestCase):
    def test_the_tracks_follow_the_order_of_the_camera_as_mediamtx_compares_them_by_position(self):
        told = always_keys.tracks_of(Profile(audio="pcma"))  # video, then sound
        sound_first = always_keys.in_order(told, ["audio", "video"])
        self.assertEqual([t["codec"] for t in sound_first], ["G711", "H264"])
        self.assertEqual(always_keys.in_order(told, ["video", "audio"]), told)
        self.assertEqual(always_keys.in_order(told, None), told)
        self.assertEqual(always_keys.in_order(told, ["video"]), told)  # a different count: as given
        self.assertEqual(always_keys.in_order(told[:1], ["audio"]), told[:1])
        picked = always_keys.tracks(scenario.always(data()), Profile(audio="pcma"), ["audio", "video"])
        self.assertEqual([t["codec"] for t in picked], ["G711", "H264"])

    def test_the_setup_says_the_order_it_followed(self):
        facts = always_keys.facts(scenario.always(data()), Profile(), [{"codec": "G711"}], ["audio"])
        self.assertEqual((facts["mediamtx_tracks"], facts["camera_order"]), ([{"codec": "G711"}], ["audio"]))

    def test_the_camera_order_is_read_with_ffprobe_and_none_when_it_cannot_be(self):
        import subprocess
        from unittest import mock

        done = subprocess.CompletedProcess([], 0, stdout="audio\nvideo\n", stderr="")
        with mock.patch("subprocess.run", return_value=done):
            self.assertEqual(always_run.camera_order("rtsp://x/y"), ["audio", "video"])
        with mock.patch("subprocess.run", side_effect=subprocess.TimeoutExpired("ffprobe", 1)):
            self.assertIsNone(always_run.camera_order("rtsp://x/y"))
        with mock.patch("subprocess.run", return_value=subprocess.CompletedProcess([], 1, stdout="", stderr="x")):
            self.assertIsNone(always_run.camera_order("rtsp://x/y"))

    def test_the_tracks_of_a_camera_profile(self):
        self.assertEqual(always_keys.tracks_of(Profile(audio="pcma")),
                         [{"codec": "H264"}, {"codec": "G711", "sampleRate": 8000, "channelCount": 1, "muLaw": False}])
        self.assertEqual(always_keys.tracks_of(Profile(audio="pcma16"))[1]["sampleRate"], 16000)
        self.assertEqual(always_keys.tracks_of(Profile(codec="h265", audio="opus")), [{"codec": "H265"}, {"codec": "Opus"}])
        self.assertEqual(always_keys.tracks_of(Profile(audio="aac"))[1],
                         {"codec": "MPEG4Audio", "sampleRate": 16000, "channelCount": 1})
        self.assertEqual(always_keys.tracks_of(Profile(audio="none")), [{"codec": "H264"}])

    def test_every_audio_the_bench_cameras_have_has_a_track(self):
        from cams.media import AUDIO_ENCODERS

        for audio in ("none", *AUDIO_ENCODERS):
            self.assertIn(audio, always_keys.AUDIO)

    def test_mediamtx_refuses_what_these_tracks_would_say_wrongly(self):
        # conf/always_available_track.go: sampleRate and channelCount are refused for H264, H265 and Opus and
        # mandatory for MPEG4Audio (22050 Hz at least) and G711 (8000 Hz at least)
        for track in always_keys.tracks_of(Profile(audio="pcma")) + always_keys.tracks_of(Profile(audio="aac")):
            if track["codec"] in ("H264", "H265", "Opus"):
                self.assertNotIn("sampleRate", track)
        self.assertGreaterEqual(always_keys.AUDIO["pcma"]["sampleRate"], 8000)

    def test_explicit_tracks_are_the_scenarios_own(self):
        always = scenario.always(data(always={"tracks": [{"codec": "H265"}]}))
        self.assertEqual(always_keys.tracks(always, Profile()), [{"codec": "H265"}])

    def test_the_stream_names_follow_the_contenders_naming(self):
        always = scenario.always(data(always={"cameras": [2], "sub": True}))
        server = go2rtc.Go2rtc(Path("unused"), CAMERAS)
        self.assertEqual(always_keys.stream_names(always, server, 2, scenario.camera_list), ["camera_2", "camera_2_sub"])


def prepared(scn: dict, cls):
    server = cls(Path("unused"), CAMERAS)
    server.always = always_run.prepare(scn, server, 2, scenario.profile(scn))
    return server


class Publishers(unittest.TestCase):
    """AA05: the camera publishes into the server under test, which keeps the stream while it is away."""

    def configured(self, cls):
        server = prepared(data(ingest=[{"protocol": "rtsp", "cameras": "all"}]), cls)
        server.ingest = {server.stream(1): "rtsp", server.stream(2): "rtsp"}
        return server, server.config({"copy"})

    def test_mediamtx_has_a_path_with_no_source_and_always_available(self):
        _server, config = self.configured(mediamtx.Mediamtx)
        for name in ("camera_1", "camera_2"):
            path = config["paths"][name]
            self.assertTrue(path["alwaysAvailable"], name)
            self.assertNotIn("source", path)
            self.assertEqual(path["alwaysAvailableTracks"][0], {"codec": "H264"})
        self.assertNotIn("camera_1_sub", config["paths"])

    def test_oxrtc_takes_the_publisher_into_an_empty_stream_and_keeps_it_available(self):
        server, config = self.configured(oxrtc.Oxrtc)
        self.assertIsNone(config["streams"]["camera_1"])
        self.assertEqual(config["rtsp"]["publish"], "streams")
        self.assertIn("camera_1", config["always_available"]["streams"])
        self.assertEqual(server.ingest_url("rtsp", "camera_1"), server.rtsp_url("camera_1"))

    def test_the_publisher_pushes_over_rtsp_on_tcp(self):
        from cams import ingest

        self.assertEqual(ingest.OUTPUTS["rtsp"][-2:], ["-rtsp_transport", "tcp"])


class Contenders(unittest.TestCase):
    def test_mediamtx_gets_always_available_with_the_cameras_tracks_and_no_on_demand(self):
        server = prepared(data(), mediamtx.Mediamtx)
        paths = server.config(set(["copy"]))["paths"]
        for name in ("camera_1", "camera_2"):
            self.assertTrue(paths[name]["alwaysAvailable"], name)
            self.assertNotIn("sourceOnDemand", paths[name])  # MediaMTX refuses it beside alwaysAvailable
            self.assertEqual(paths[name]["alwaysAvailableTracks"][0], {"codec": "H264"})
            self.assertEqual(paths[name]["alwaysAvailableTracks"][1]["codec"], "G711")
            self.assertNotIn("alwaysAvailableFile", paths[name])
        # the substreams are not named: they stay on demand
        self.assertTrue(paths["camera_1_sub"]["sourceOnDemand"])
        self.assertNotIn("alwaysAvailable", paths["camera_1_sub"])

    def test_mediamtx_with_a_file_has_no_tracks(self):
        scn = data(always={"file": "grey"}, cameras={"count": 2, "profile": {"audio": "aac"}})
        with mock.patch.object(slate_media, "build", return_value=Path("C:/clips/slate.mp4")):
            server = prepared(scn, mediamtx.Mediamtx)
        path = server.config({"copy"})["paths"]["camera_1"]
        self.assertEqual(path["alwaysAvailableFile"], "C:/clips/slate.mp4")
        self.assertNotIn("alwaysAvailableTracks", path)

    def test_mediamtx_without_the_key_is_unchanged(self):
        scn = data()
        del scn["always"]
        server = prepared(scn, mediamtx.Mediamtx)
        self.assertIsNone(server.always)
        for path in server.config({"copy"})["paths"].values():
            self.assertNotIn("alwaysAvailable", path)
            self.assertNotIn("alwaysAvailableTracks", path)

    def test_mediamtx_refuses_a_stream_that_is_not_a_path(self):
        server = mediamtx.Mediamtx(Path("unused"), CAMERAS)
        server.always = {"streams": ["nowhere"], "tracks": [{"codec": "H264"}], "file": None}
        with self.assertRaises(ValueError):
            server.config({"copy"})

    def test_oxrtc_gets_the_section_with_a_grey_background_and_its_defaults(self):
        server = prepared(data(), oxrtc.Oxrtc)
        with mock.patch.dict(os.environ, {}, clear=False):
            for key in (oxrtc.ALWAYS_ENV, oxrtc.ALWAYS_AFTER_ENV, oxrtc.ALWAYS_CONNECT_ENV):
                os.environ.pop(key, None)
            section = server.config({"copy"})["always_available"]
        self.assertEqual(section, {"streams": ["camera_1", "camera_2"], "background": "#808080"})

    def test_oxrtc_takes_the_scenarios_timings_hold_and_file(self):
        scn = data(always={"after_ms": 250, "connect_ms": 1500, "hold": True, "file": "grey"},
                   cameras={"count": 2, "profile": {"audio": "opus"}})
        with mock.patch.object(slate_media, "build", return_value=Path("C:/clips/slate.mp4")):
            server = prepared(scn, oxrtc.Oxrtc)
        section = server.always_section()
        self.assertEqual((section["after_ms"], section["connect_ms"], section["hold"], section["file"]),
                         (250, 1500, True, "C:/clips/slate.mp4"))

    def test_the_sweeps_environment_overrides_the_scenario_and_zero_turns_the_section_off(self):
        server = prepared(data(always={"after_ms": 250}), oxrtc.Oxrtc)
        with mock.patch.dict(os.environ, {oxrtc.ALWAYS_AFTER_ENV: "1000", oxrtc.ALWAYS_CONNECT_ENV: "0"}):
            section = server.config({"copy"})["always_available"]
            self.assertEqual((section["after_ms"], section["connect_ms"]), (1000, 0))
        with mock.patch.dict(os.environ, {oxrtc.ALWAYS_ENV: "0"}):
            self.assertNotIn("always_available", server.config({"copy"}))

    def test_go2rtc_is_told_nothing_and_says_why(self):
        server = prepared(data(), go2rtc.Go2rtc)
        self.assertNotIn("always_available", server.config({"copy"}))
        facts = server.describe()["always"]
        self.assertIn("frozen", facts["mode"])
        self.assertEqual(facts["streams"], ["camera_1", "camera_2"])

    def test_a_contender_without_the_key_has_no_always_in_its_record(self):
        self.assertNotIn("always", go2rtc.Go2rtc(Path("unused"), CAMERAS).describe())


class SlateClip(unittest.TestCase):
    def test_the_command_makes_the_cameras_shape_in_grey(self):
        argv = slate_media.argv(Profile(width=1280, height=720, fps="30", audio="aac"), "ffmpeg", Path("out.mp4"))
        text = " ".join(argv)
        self.assertIn("color=c=0x808080:size=1280x720:rate=30", text)
        self.assertIn("anullsrc=r=16000", text)
        self.assertIn("-g 30", text)  # a keyframe every second
        self.assertIn("libx264", text)
        self.assertIn("+faststart", text)  # progressive: MediaMTX refuses a fragmented file
        self.assertIn("aac", text)

    def test_h265_opus_and_no_sound(self):
        text = " ".join(slate_media.argv(Profile(codec="h265", audio="opus"), "ffmpeg", Path("o.mp4")))
        self.assertIn("libx265", text)
        self.assertIn("libopus", text)
        silent = " ".join(slate_media.argv(Profile(audio="none"), "ffmpeg", Path("o.mp4")))
        self.assertNotIn("anullsrc", silent)

    def test_g711_is_refused(self):
        with self.assertRaises(ValueError):
            slate_media.argv(Profile(audio="pcma"), "ffmpeg", Path("o.mp4"))

    def test_the_cache_names_the_shape(self):
        a = slate_media.path(Profile(audio="aac"))
        self.assertNotEqual(a, slate_media.path(Profile(audio="opus")))
        self.assertNotEqual(a, slate_media.path(Profile(width=1280, height=720, audio="aac")))
        self.assertEqual(a.parent, slate_media.MEDIA)

    def test_ffmpeg_makes_a_clip_ffprobe_reads_as_the_cameras_shape(self):
        ffmpeg, ffprobe = binary("ffmpeg"), binary("ffprobe")
        if not ffmpeg or not ffprobe:
            self.skipTest("ffmpeg or ffprobe not found")
        import json
        import subprocess

        profile = Profile(width=320, height=180, fps="25", gop=25, audio="aac")
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "slate.mp4"
            subprocess.run(slate_media.argv(profile, ffmpeg, out), check=True, timeout=120)
            probe = subprocess.run([ffprobe, "-v", "error", "-show_entries", "stream=codec_name,width,height,r_frame_rate",
                                    "-of", "json", str(out)], capture_output=True, text=True, check=True, timeout=60)
        streams = {s["codec_name"]: s for s in json.loads(probe.stdout)["streams"]}
        self.assertEqual((streams["h264"]["width"], streams["h264"]["height"]), (320, 180))
        self.assertEqual(streams["h264"]["r_frame_rate"], "25/1")
        self.assertIn("aac", streams)


class Record(unittest.TestCase):
    """always_run.finish on a record shaped like a run's (a viewer's probe record and a reader's arrivals)."""

    class FakeReader:
        def __init__(self, arrivals, attempts=1):
            self.arrivals = type("A", (), {"arrivals": arrivals})()
            self.attempts = attempts

    def record(self):
        down, up = 100_000.0, 110_000.0
        frames = ([[down - 1000 + 40 * i, 100 + i, i, "c"] for i in range(26)]
                  + [[down + 300 + 100 * i, 0, 0, "s"] for i in range(110)]
                  + [[up + 1200 + 40 * i, 900 + i, i, "c"] for i in range(50)])
        return {"browser": {"viewers": [{"label": "cam1-copy-1"}], "raw": {"viewers": [{"label": "cam1-copy-1", "frames": frames}]}},
                "readers": [{"label": "cam1-1"}]}, [{"cameras": [1], "down_wall_ms": down, "up_wall_ms": up,
                                                     "down_mono_s": 10.0, "up_mono_s": 20.0}]

    def test_finish_puts_the_figures_in_the_record(self):
        record, events = self.record()
        arrivals = [i * 0.04 for i in range(250)] + [10.3 + 0.1 * i for i in range(100)] + [21.2 + 0.04 * i for i in range(50)]
        always_run.finish(record, data(), Profile(), events, [self.FakeReader(arrivals)], 160_000.0)
        run = record["always"]["run"]
        self.assertAlmostEqual(run["slate_first_ms"], 300.0)
        self.assertAlmostEqual(run["back_ms"], 1200.0)
        self.assertEqual(run["decoder_errors"], 0)
        self.assertEqual(run["connection_resets"], 0)
        self.assertGreater(run["reader_packets_across"], 90)
        self.assertEqual(record["browser"]["viewers"][0]["always"]["outages"][0]["slate_pictures"], 110)
        self.assertEqual(record["readers"][0]["always"]["outages"][0]["ended"], False)
        self.assertEqual(record["always"]["setup"]["slate_source"], "default")

    def test_a_run_without_the_key_records_nothing(self):
        record, events = self.record()
        scn = data()
        del scn["always"]
        always_run.finish(record, scn, Profile(), events, [], 160_000.0)
        self.assertNotIn("always", record)

    def test_the_report_and_the_tables_read_the_run_figures(self):
        record, events = self.record()
        always_run.finish(record, data(), Profile(), events, [self.FakeReader([float(i) for i in range(40)])], 160_000.0)
        figures = report.run_metrics(record)
        for key in always_rows.KEYS:
            self.assertIn(key, figures)
        self.assertAlmostEqual(figures["back_ms"], 1200.0)
        self.assertIsNone(report.run_metrics({})["slate_first_ms"])
        labelled = {m[0] for m in report.METRICS}
        self.assertTrue(set(always_rows.KEYS) <= labelled)

    def test_the_rows_are_added_for_the_AA_scenarios_only(self):
        asked = []
        run = {"always": {"run": {key: 1.0 for key in always_rows.KEYS}}}
        syn = {"AA01": {"oxrtc": [run]}, "R01": {"oxrtc": [run]}, "AA03": {"oxrtc": [run]}, "AA05": {}}
        always_rows.add_rows(lambda sid, key, *rest: asked.append((sid, key)), syn)
        self.assertEqual({sid for sid, _ in asked}, {"AA01", "AA03"})
        outages = [r[0] for r in always_rows.ROWS if r[0] not in always_rows.ARRIVAL_KEYS]
        self.assertEqual([k for s, k in asked if s == "AA01"], outages)
        cost = [k for s, k in asked if s == "AA03"]
        self.assertEqual(cost, outages + ["cpu_pct_core", "rss_mb"]
                         + [r[0] for r in always_rows.COST_ROWS])

    def test_the_first_picture_rows_are_ranked_for_aa02_only(self):
        asked = []
        run = {"always": {"run": {"first_picture_ms": 1.0, "first_picture_max_ms": 2.0, "no_picture": 3}}}
        always_rows.add_rows(lambda sid, key, *rest: asked.append((sid, key)),
                             {"AA02": {"oxrtc": [run]}, "AA03": {"oxrtc": [run]}})
        self.assertEqual([k for s, k in asked if s == "AA02"], ["first_picture_ms", "first_picture_max_ms", "no_picture"])
        self.assertEqual([k for s, k in asked if s == "AA03"][:1], ["no_picture"])

    def test_a_figure_no_contender_made_is_no_row(self):
        asked = []
        only = {"always": {"run": {"first_picture_ms": 1400.0}}}
        always_rows.add_rows(lambda sid, key, *rest: asked.append(key), {"AA02": {"mediamtx": [only], "go2rtc": [{}]}})
        self.assertEqual(asked, ["first_picture_ms"])


class Viewers(unittest.TestCase):
    def test_the_probe_is_asked_to_classify_only_for_a_scenario_with_the_key(self):
        from run import Run

        with tempfile.TemporaryDirectory() as tmp:
            server = go2rtc.Go2rtc(Path("unused"), CAMERAS)
            asked = Run(data(), go2rtc.Go2rtc, 0, Path(tmp), None)._viewers(server)
            self.assertEqual([v.classify for v in asked], [True, False][: len(asked)])
            plain = data()
            del plain["always"]
            others = Run(plain, go2rtc.Go2rtc, 0, Path(tmp), None)._viewers(server)
            self.assertFalse(any(v.classify for v in others))
        self.assertTrue(asked[0].job()["classify"])

    def test_a_fault_records_the_readers_clock_too(self):
        from run import Run

        with tempfile.TemporaryDirectory() as tmp:
            run = Run(data(duration_s=2, faults=[{"at_s": 0, "cameras": [1], "down_s": 0.05}]), go2rtc.Go2rtc, 0, Path(tmp), 10)

            class Pub:
                def stop(self):
                    pass

                def start(self):
                    return self

            run.publishers = {1: Pub()}
            run._publisher = lambda cam, cam_server, media_path: Pub()
            run._faults(__import__("time").time(), None, None)
            event = run.events[0]
        self.assertGreater(event["up_mono_s"], event["down_mono_s"])
        self.assertAlmostEqual(1000 * (event["up_mono_s"] - event["down_mono_s"]),
                               event["up_wall_ms"] - event["down_wall_ms"], delta=50)


if __name__ == "__main__":
    unittest.main()
