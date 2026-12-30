"""The two-way audio scenarios TW01-TW04 (F12D3): their keys, the figures read off a recorded talk, the rows, the adapters' calls.

The drivers (families/talk_*.py) start real servers and a browser: their smoke runs are in the lane's report. What is held
here is everything under them that needs no server: the scenario files and their schema, the fixture's recording read by the
analysis the drivers use (a real fixture, a real RTSP client), the table cells (a contender that put no sound at the camera
says why), and the HTTP calls each adapter makes.
"""

from __future__ import annotations

import sys
import socket
import time
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import audio  # noqa: E402
import family_rows  # noqa: E402
import run as runner  # noqa: E402
import scenario  # noqa: E402
import talk_keys  # noqa: E402
import talk_rows  # noqa: E402
from cams.speaker import SpeakerCamera  # noqa: E402
from cams.speaker_config import SpeakerConfig  # noqa: E402
from cams.speaker_formats import sdp_media  # noqa: E402
from cams.speaker_wav import chosen_format  # noqa: E402
from clients.rtsp_talk import RtspTalker  # noqa: E402
from families import talk_common as tc  # noqa: E402
from families import talk_hostile, talk_mic, talk_viewers  # noqa: E402
from servers.go2rtc import Go2rtc  # noqa: E402
from servers.mediamtx import Mediamtx  # noqa: E402
from servers.oxrtc import Oxrtc  # noqa: E402
from speaker_support import sendonly, talk  # noqa: E402

IDS = ("TW01", "TW02", "TW03", "TW04")


def load(sid: str) -> dict:
    return scenario.load(sid)


class ScenarioFiles(unittest.TestCase):
    def test_the_four_files_are_valid_talk_scenarios_of_one_camera(self):
        kinds = {sid: talk_keys.kind(load(sid)) for sid in IDS}
        self.assertEqual(kinds, {"TW01": "talk_play", "TW02": "talk_mic", "TW03": "talk_viewers", "TW04": "talk_hostile"})
        for sid in IDS:
            self.assertEqual(load(sid)["cameras"]["count"], 1, sid)
            self.assertIn(sid, family_rows.FAMILY_SCENARIOS)

    def test_tw01_plays_a_file_an_mp3_and_a_live_stream_by_both_calls(self):
        cfg = talk_keys.settings(load("TW01"))
        self.assertEqual([(i["name"], i["kind"]) for i in cfg["inputs"]],
                         [("file8k", "file"), ("mp3_48k", "file"), ("live", "live")])
        self.assertEqual(cfg["spellings"], ["streams", "ffmpeg"])
        mp3 = cfg["inputs"][1]
        self.assertEqual((mp3["rate"], mp3["channels"], mp3["format"]), (48000, 2, "mp3"))

    def test_tw02_tries_three_speaker_formats_and_tw03_the_plans_times(self):
        self.assertEqual(talk_keys.mic(load("TW02"))["modes"], ["pcma", "l16", "aac"])
        cfg = talk_keys.settings(load("TW03"))
        self.assertEqual((cfg["viewers"], cfg["start_s"], cfg["stop_s"]), (3, 20, 50))

    def test_tw04_asks_for_eight_talkers_and_a_thousand_requests_in_thirty_seconds(self):
        cfg = talk_keys.settings(load("TW04"))
        self.assertEqual((cfg["talkers"], cfg["requests"], cfg["window_s"]), (8, 1000, 30))

    def test_the_schema_refuses_what_a_talk_scenario_cannot_mean(self):
        for sid, change, why in (
            ("TW01", {"talk": {"speaker": "opus"}}, "speaker"),
            ("TW01", {"talk": {"inputs": []}}, "inputs"),
            ("TW01", {"talk": {"inputs": [{"name": "a", "kind": "tape"}]}}, "kind"),
            ("TW01", {"talk": {"spellings": ["post"]}}, "spellings"),
            ("TW01", {"talk": {"nothing": 1}}, "keys"),
            ("TW01", {"mic": {"modes": ["pcma"]}}, "mic belongs to talk_mic"),
            ("TW02", {"mic": {"modes": ["flac"]}}, "mic.modes"),
            ("TW02", {"mic": {"seconds": 1}}, "mic.seconds"),
            ("TW03", {"talk": {"start_s": 60}}, "start_s < stop_s"),
            ("TW03", {"talk": {"viewers": 99}}, "viewers"),
            ("TW04", {"talk": {"flood": {"seconds": 5}}}, "flood"),
            ("TW04", {"talk": {"talkers": 1}}, "talkers"),
        ):
            data = {**load(sid), **change}
            with self.assertRaises(scenario.ScenarioError, msg=f"{sid} {why}"):
                scenario.validate(data)

    def test_talk_keys_on_a_scenario_that_is_not_one_are_refused(self):
        data = {**load("B01"), "talk": {"speaker": "pcma"}}
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(data)

    def test_a_talk_scenario_has_one_camera(self):
        data = load("TW03")
        data["cameras"] = {**data["cameras"], "count": 2}
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(data)


class Contenders(unittest.TestCase):
    def test_mediamtx_has_no_run_and_says_why_the_others_have_one(self):
        for sid in IDS:
            data = load(sid)
            why = runner.family_unsupported(data, Mediamtx)
            self.assertIn("unsupported by the reference", why, sid)
            self.assertIn("two-way audio", why)
            self.assertIsNone(runner.family_unsupported(data, Go2rtc), sid)
            self.assertIsNone(runner.family_unsupported(data, Oxrtc), sid)

    def test_the_drivers_bring_their_own_cameras_and_start_their_servers(self):
        for module in (talk_mic, talk_viewers, talk_hostile, __import__("families.talk_play", fromlist=["x"])):
            self.assertTrue(module.OWN_CAMERAS and module.MANAGES_SERVER, module.__name__)

    def test_the_family_run_has_a_driver_for_every_kind(self):
        import family_run

        for kind in talk_keys.KINDS:
            self.assertTrue(callable(family_run.driver(kind).drive), kind)


class Calls(unittest.TestCase):
    """The HTTP calls the two spellings make: go2rtc's own (oxrtc answers the same URLs, F12C2)."""

    def server(self, cls):
        server = cls(Path("."), [], api_port=12345)
        server.request = mock.Mock(return_value=(200, b""))
        return server

    def test_the_streams_spelling_is_go2rtcs_documented_call(self):
        server = self.server(Go2rtc)
        server.talk_start("cam1", "streams", "file", "C:/media/tone.wav", "pcma")
        method, url = server.request.call_args.args[:2]
        self.assertEqual(method, "POST")
        self.assertEqual(url, "http://127.0.0.1:12345/api/streams?dst=cam1&src=ffmpeg%3AC%3A%2Fmedia%2Ftone.wav%23audio%3Dpcma%23input%3Dfile")

    def test_a_live_input_is_asked_as_live_and_the_ffmpeg_spelling_names_it(self):
        server = self.server(Oxrtc)
        server.talk_start("cam1", "streams", "live", "rtsp://127.0.0.1:9/x", "pcma")
        self.assertNotIn("input", server.request.call_args.args[1].split("src=")[1])  # a live URL has no `#input=`
        server.talk_start("cam1", "ffmpeg", "live", "rtsp://127.0.0.1:9/x")
        self.assertTrue(server.request.call_args.args[1].startswith("http://127.0.0.1:12345/api/ffmpeg?dst=cam1&live=rtsp"))
        server.talk_start("cam1", "ffmpeg", "file", "a b.wav")
        self.assertTrue(server.request.call_args.args[1].endswith("&file=a%20b.wav"))

    def test_the_stop_is_an_empty_src_for_both(self):
        for cls in (Go2rtc, Oxrtc):
            server = self.server(cls)
            server.talk_stop("cam1")
            self.assertEqual(server.request.call_args.args[:2], ("POST", "http://127.0.0.1:12345/api/streams?dst=cam1&src="))

    def test_go2rtc_dials_the_camera_for_its_probe_link_first_and_oxrtc_does_not(self):
        go = self.server(Go2rtc)
        go.talk_prepare("cam1")
        self.assertIn("/api/streams?src=cam1&video=all&audio=all&microphone", go.request.call_args.args[1])
        ox = self.server(Oxrtc)
        ox.talk_prepare("cam1")
        ox.request.assert_not_called()

    def test_a_talk_scenario_gives_the_camera_address_as_it_is(self):
        from servers.base import Camera

        cam = Camera(1, "rtsp://127.0.0.1:9/cam", None)
        plain = Go2rtc(Path("."), [cam], options={"plain_source": True}).config({"copy"})["streams"]
        other = Go2rtc(Path("."), [cam]).config({"copy"})["streams"]
        self.assertEqual(plain["camera_1"], ["rtsp://127.0.0.1:9/cam"])
        self.assertEqual(other["camera_1"], ["rtsp://127.0.0.1:9/cam#timeout=15"])

    def test_oxrtc_is_given_the_scenarios_talk_section_and_go2rtc_has_none(self):
        server = Oxrtc(Path("."), [], options={"talk": {"media_dirs": ["C:/media"], "max_lines": 16}})
        config = server.config({"copy"})
        self.assertEqual(config["talk"], {"media_dirs": ["C:/media"], "max_lines": 16})
        self.assertNotIn("talk", Go2rtc(Path("."), [], options={"talk": {"media_dirs": ["x"]}}).config({"copy"}))


class Talker(unittest.TestCase):
    def test_describe_keeps_the_urls_query_and_the_tracks_do_not(self):
        """go2rtc lists its back channel only when `?backchannel=1` is on DESCRIBE's request line (TW04's flood)."""
        asked = []
        with socket.create_server(("127.0.0.1", 0)) as listener:
            port = listener.getsockname()[1]
            with RtspTalker(f"rtsp://127.0.0.1:{port}/cam?backchannel=1") as client:
                client.request = lambda method, url=None, **_: asked.append((method, url))
                client.describe()
                control = client.track_url("trackID=1")
        self.assertEqual(asked, [("DESCRIBE", f"rtsp://127.0.0.1:{port}/cam?backchannel=1")])
        self.assertEqual(control, f"rtsp://127.0.0.1:{port}/cam/trackID=1")


class FloodLine(unittest.TestCase):
    def test_the_flood_sends_the_payload_type_the_contender_named(self):
        # go2rtc 1.9.15's answer to DESCRIBE ?backchannel=1 for an A-law camera (measured)
        sdp = ("v=0\r\nm=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\na=recvonly\r\na=control:trackID=0\r\n"
               "m=audio 0 RTP/AVP 0\r\na=rtpmap:0 PCMA/8000\r\na=sendonly\r\na=control:trackID=1\r\n")
        media, pt = talk_hostile.sending_line(sdp_media(sdp), "PCMA", 8)
        self.assertEqual((media["control"], pt), ("trackID=1", 0))
        other, pt = talk_hostile.sending_line(sdp_media(sdp), "L16", 96)
        self.assertEqual((other["control"], pt), ("trackID=1", 96))
        self.assertEqual(talk_hostile.sending_line(sdp_media("v=0\r\n"), "PCMA", 8), (None, 8))

    def test_the_flood_sends_on_the_channel_the_setup_answer_gave(self):
        # go2rtc 1.9.15 answers interleaved=2-3 to a SETUP of its sending line that asked for 0-1
        self.assertEqual(talk_hostile.rtp_channel("RTP/AVP/TCP;unicast;interleaved=2-3"), 2)
        self.assertEqual(talk_hostile.rtp_channel("RTP/AVP/TCP;unicast;interleaved=0-1;mode=record"), 0)
        self.assertEqual(talk_hostile.rtp_channel(""), 0)


class Figures(unittest.TestCase):
    """What the drivers read off a real fixture that a real RTSP client talked to."""

    def test_a_played_tone_has_a_start_pace_no_loss_and_a_clean_tone(self):
        with SpeakerCamera(SpeakerConfig(video=False)) as cam:
            cam.mark("request")
            asked = time.time_ns()
            got = talk(cam, seconds=2.0, freq=1000.0)
            figures = tc.play_figures(got, asked, 1000.0, 2.0)
        self.assertTrue(figures["played"])
        self.assertEqual(figures["format"], "pcma")
        self.assertEqual((figures["lost"], figures["reordered"], figures["duplicates"]), (0, 0, 0))
        self.assertGreater(figures["start_ms"], 0)
        self.assertLess(figures["start_ms"], 15000)  # a loaded machine: the figure exists and is on the right clock
        self.assertLess(abs(figures["pacing_ppm"]), 30000)  # a Python client over 2 s: the figure exists, its size is not the test
        self.assertLess(abs(figures["duration_error_pct"]), 10.0)
        self.assertGreater(figures["tone_snr_db"], 20.0)

    def test_a_talk_with_no_format_is_not_a_play(self):
        with SpeakerCamera(SpeakerConfig(video=False)) as cam:
            with RtspTalker(cam.url()) as client:
                self.assertIsNotNone(sendonly(client.describe()))
            time.sleep(0.2)
            self.assertEqual(tc.talks_since(cam, 0), [])

    def test_the_latency_of_each_burst_is_read_from_the_packet_that_holds_its_onset(self):
        rate, step, lead = 8000, 160, 1.0
        samples = audio.tone_bursts(1000.0, 0.2, 0.8, 4, rate, lead_s=lead)
        payloads = [audio.alaw_encode(samples[i:i + step]) for i in range(0, len(samples) - step + 1, step)]
        with SpeakerCamera(SpeakerConfig(video=False)) as cam, RtspTalker(cam.url()) as client:
            media = sendonly(client.describe())
            client.setup(media["control"], "tcp")
            client.play()
            began_ms = time.time() * 1000
            client.send_audio(payloads, 8, step, rate)
            client.teardown()
            self.assertTrue(cam.wait_for(lambda c: c.talks and c.talks[0].end_reason is not None, 8))
            got = cam.capture.talks[0]
            # The sender spoke the sound from `began_ms`: a few ms on loopback, more under a loaded machine's scheduling. A wrong
        # burst index would be a whole period (1000 ms) off: that is what the bounds tell apart.
            heard_by_the_page = [began_ms + 1000 + k * 1000 for k in range(4)]
            out = talk_mic.latency_figures(got, chosen_format(got), 1000.0, began_ms, 200, 800, Path("."), heard_by_the_page)
            without = talk_mic.latency_figures(got, chosen_format(got), 1000.0, began_ms, 200, 800, Path("."))
        self.assertEqual(out["heard"], 4)
        for key in ("latency_ms", "relative_ms"):
            self.assertEqual(len(out[key]), 4, out)
            self.assertTrue(all(-100 < v < 700 for v in out[key]), out)
            self.assertLess(max(out[key]) - min(out[key]), 600, out)
        self.assertTrue(out["absolute"])
        self.assertEqual(out["mean_ms"], sum(out["latency_ms"]) / 4)
        self.assertGreater(out["burst_snr_db"], 20.0)  # the tone inside its bursts, the silence between them left out
        self.assertFalse(without["absolute"])  # without the page's own hearing, the figure is the relative one
        self.assertEqual(without["latency_ms"], [])
        self.assertEqual(without["mean_ms"], sum(without["relative_ms"]) / 4)
        # The camera heard nothing of the first two bursts (the connection was not up yet): each burst it did hear is still
        # measured from the one it is, not from the first one the page played.
        from_the_first = [began_ms - 1000 + j * 1000 for j in range(6)]
        late = talk_mic.latency_figures(got, chosen_format(got), 1000.0, began_ms - 2000, 200, 800, Path("."), from_the_first)
        for key in ("latency_ms", "relative_ms"):
            self.assertEqual(len(late[key]), 4, late)
            self.assertTrue(all(-100 < v < 700 for v in late[key]), late)


class Phases(unittest.TestCase):
    def test_the_most_plays_heard_at_once_counts_overlaps_only(self):
        def fake(start, end):
            return mock.Mock(packets=[mock.Mock(wall_ns=start), mock.Mock(wall_ns=end)])

        cam = mock.Mock()
        cam.capture.talks = [fake(10, 50), fake(20, 60), fake(70, 90)]
        self.assertEqual(talk_hostile.concurrent_plays(cam, 0), 2)
        cam.capture.talks = [fake(10, 20), fake(30, 40)]
        self.assertEqual(talk_hostile.concurrent_plays(cam, 0), 1)

    def test_the_longest_gap_is_taken_inside_its_window(self):
        frames = [[t, -1] for t in (0, 40, 80, 400, 440, 480, 520)]
        self.assertEqual(talk_viewers.gaps(frames, 0, 1000), 320)
        self.assertEqual(talk_viewers.gaps(frames, 400, 1000), 40)
        self.assertIsNone(talk_viewers.gaps(frames, 900, 1000))

    def test_a_viewer_whose_pictures_stopped_was_dropped(self):
        page = {"viewers": [{"label": "a", "frames": [[t, -1] for t in range(0, 20000, 40)]},
                            {"label": "b", "frames": [[t, -1] for t in range(0, 8000, 40)]},
                            {"label": "c", "frames": []}]}
        got = talk_viewers._viewers(page, 5000, 9000, 1000, 20000)
        self.assertEqual([v["dropped"] for v in got], [False, True, True])
        self.assertEqual(got[0]["gap_talk_ms"], 40)


class Rows(unittest.TestCase):
    def runs(self):
        played = {"figures": {"played": True, "start_ms": 120.0, "pacing_ppm": -35.0, "lost": 0, "reordered": 0,
                              "duration_error_pct": 0.2, "tone_snr_db": 42.0},
                  "latency": {"mean_ms": 80.0, "first_ms": 78.0, "heard": 4, "burst_snr_db": 42.0},
                  "window": {"cpu_pct_core_mean": 1.5, "rss_mb_mean": 20.0}, "ffmpeg_started": 0, "answer": {"status": 200}}
        refused = {"figures": {"played": False}, "answer": {"status": 500, "body": "streams: codecs not matched: audio:pcma/8000"}}
        wrap = lambda case: {"scenario": load("TW02"), "status": "ok", "family": {"modes": {"pcma": case, "l16": case, "aac": case}}}  # noqa: E731
        return wrap(played), wrap(refused)

    def cells(self, sid, rows):
        return {r.label: r for r in rows if r.scenario == sid}

    def test_a_contender_that_played_nothing_says_what_it_answered(self):
        ok, refused = self.runs()
        refused["family"]["modes"]["aac"]["refused"] = "codecs not matched"
        syn = {"TW02": {"oxrtc": [ok], "go2rtc": [refused]}}
        rows = family_rows.rows_families(syn)
        tone = [r for r in rows if r.scenario == "TW02" and "AAC" in r.label and "signal to noise" in r.label][0]
        self.assertEqual(tone.per_run["oxrtc"][0], (42.0, None))
        value, why = tone.per_run["go2rtc"][0]
        self.assertIsNone(value)
        self.assertIn("codecs not matched", why)
        self.assertIn("no sound reached the camera", why)

    def test_a_microphone_that_reached_nothing_says_what_the_page_saw(self):
        why = talk_rows.silent({"figures": {"played": False}, "packets_sent": 331})
        self.assertIn("the page sent 331 packets", why)
        self.assertIn("nothing was played", talk_rows.silent({"figures": {"played": False}}))

    def test_the_pace_is_ranked_by_its_size_not_its_sign(self):
        self.assertEqual(talk_rows.absolute(-35.0), 35.0)
        self.assertIsInstance(talk_rows.absolute(talk_rows.Why("x")), talk_rows.Why)

    def test_every_scenario_has_rows_when_it_has_runs(self):
        rec = lambda **f: {"scenario": load("TW03"), "status": "ok", "family": f}  # noqa: E731
        viewers = rec(viewers=[{"gap_before_ms": 41, "gap_talk_ms": 900, "gap_all_ms": 900, "dropped": False}],
                      talk={"sounded": True}, camera_connections={"before": 1, "during": 2, "sessions": 2},
                      window_before={"cpu_pct_core_mean": 1.0}, window_talk={"cpu_pct_core_mean": 2.0})
        rows = family_rows.rows_families({"TW03": {"go2rtc": [viewers]}})
        gap = [r for r in rows if r.scenario == "TW03" and "during the talk (worst" in r.label][0]
        self.assertEqual(gap.per_run["go2rtc"][0], (900.0, None))


if __name__ == "__main__":
    unittest.main()
