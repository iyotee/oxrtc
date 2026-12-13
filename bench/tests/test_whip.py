"""The bench's WHIP publishers (PW1-PW4, WHIPQ1): the keys, the publisher's files and figures, the emitter's clock read
off a browser's own screen. No server and no browser is started here: a smoke run does that."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import framecode  # noqa: E402
import ingest_keys  # noqa: E402
import scenario  # noqa: E402
import whip_keys  # noqa: E402
from cams import media, whip_capture  # noqa: E402
from clients import whip_browser  # noqa: E402
from clients.whip_browser import PublisherSpec  # noqa: E402
from common import binary  # noqa: E402
from servers import go2rtc  # noqa: E402
from whip_fixtures import PROFILE, data, whip  # noqa: E402


class Keys(unittest.TestCase):
    def assert_refused(self, **keys):
        with self.assertRaises(scenario.ScenarioError, msg=str(keys)):
            scenario.validate(data(**keys))

    def test_every_client_and_codec_loads(self):
        for client in whip_keys.CLIENTS:
            codec = "h264" if client == "ffmpeg" else "any"
            scenario.validate(data(ingest=whip(client=client, codec=codec, bitrate_kbps=1500)))
        scenario.validate(data(ingest=whip(fault={"at_s": 20, "down_s": 10, "delete": False})))
        scenario.validate(data(ingest=whip()))  # the defaults: edge, h264, 2500

    def test_what_is_refused(self):
        self.assert_refused(ingest=whip(client="obs"))
        self.assert_refused(ingest=whip(codec="vp8"))
        self.assert_refused(ingest=whip(bitrate_kbps=50))
        self.assert_refused(ingest=whip(bitrate_kbps=True))
        self.assert_refused(ingest=whip(client="ffmpeg", codec="any"))
        self.assert_refused(ingest=whip(per_camera=2))  # a browser publishes one stream a camera
        self.assert_refused(ingest=whip(audio="aac"))
        self.assert_refused(ingest=whip(fault={"at_s": 5}))
        self.assert_refused(ingest=whip(fault={"at_s": 5, "down_s": 0}))
        self.assert_refused(ingest=whip(fault={"at_s": 5, "down_s": 5, "surprise": 1}))
        self.assert_refused(ingest=whip(fault={"at_s": 5, "down_s": 5, "delete": "yes"}))
        self.assert_refused(ingest=whip(client="page", fault={"at_s": 5, "down_s": 5}))
        self.assert_refused(ingest=whip(client="ffmpeg", fault={"at_s": 5, "down_s": 5}))

    def test_the_keys_are_for_whip(self):
        self.assert_refused(ingest=[{"protocol": "rtmp", "audio": "aac", "client": "edge"}])
        self.assert_refused(ingest=[{"protocol": "rtmp", "audio": "aac", "codec": "h264"}])

    def test_a_browser_that_publishes_has_its_own_fault(self):
        self.assert_refused(ingest=whip(), faults=[{"at_s": 5, "cameras": "all", "down_s": 5}])

    def test_the_sound_is_opus(self):
        self.assert_refused(ingest=[{"protocol": "whip"}], cameras={"count": 1, "profile": {"audio": "pcma"}})
        scenario.validate(data(ingest=[{"protocol": "whip"}]))  # the profile's opus

    def test_who_publishes(self):
        self.assertTrue(whip_keys.browser({"protocol": "whip"}))
        self.assertTrue(whip_keys.browser({"protocol": "whip", "client": "page"}))
        self.assertFalse(whip_keys.browser({"protocol": "whip", "client": "ffmpeg"}))
        self.assertFalse(whip_keys.browser({"protocol": "rtmp"}))

    def test_a_page_needs_the_servers_own(self):
        self.assertEqual(ingest_keys.features(data(ingest=whip())), ["whip-ingest"])
        self.assertEqual(ingest_keys.features(data(ingest=whip(client="page"))), ["whip-ingest", "whip-page"])

    def test_ffmpeg_needs_a_build_with_the_whip_muxer(self):
        ffmpeg = data(ingest=whip(client="ffmpeg"))
        if binary("ffmpeg_whip") is None:
            self.assertIn("OXRTC_FFMPEG_WHIP", ingest_keys.unsupported(ffmpeg, go2rtc.ADAPTER))
        self.assertIsNone(ingest_keys.unsupported(data(ingest=whip()), go2rtc.ADAPTER))


class Published(unittest.TestCase):
    """The scenario files themselves."""

    def test_they_load_with_what_the_plan_asks(self):
        pw1, pw2, pw3 = (scenario.load(i) for i in ("PW1", "PW2", "PW3"))
        self.assertEqual((pw1["cameras"]["count"], pw1["duration_s"]), (1, 120))
        self.assertEqual(pw1["cameras"]["profile"]["width"], 1280)
        self.assertEqual(pw1["cameras"]["profile"]["fps"], "25")
        self.assertEqual(pw1["cameras"]["profile"]["gop"], 25)
        self.assertEqual(pw1["cameras"]["profile"]["audio"], "opus")
        self.assertEqual(pw2["cameras"]["count"], 10)
        self.assertEqual(len(pw2["rtsp"]), 1)
        self.assertEqual(pw3["ingest"][0]["fault"], {"at_s": 20, "down_s": 10, "delete": True})
        self.assertTrue(pw3["webrtc"][0]["reconnect"])

    def test_pw4_pins_h264_and_pw4u_does_not(self):
        pinned, free = scenario.load("PW4"), scenario.load("PW4U")
        self.assertEqual((pinned["ingest"][0]["client"], pinned["ingest"][0]["codec"]), ("page", "h264"))
        self.assertEqual((free["ingest"][0]["client"], free["ingest"][0]["codec"]), ("page", "any"))

    def test_every_one_is_a_browser_that_publishes_and_all_hold_the_same_rate(self):
        for sid in ("PW1", "PW2", "PW3", "PW4", "PW4U"):
            group = scenario.load(sid)["ingest"][0]
            self.assertTrue(whip_keys.browser(group), sid)
            self.assertEqual(group["bitrate_kbps"], 2500, sid)


class Capture(unittest.TestCase):
    def test_the_files_are_named_by_the_profile_and_the_format(self):
        profile = media.Profile(**{k: v for k, v in PROFILE.items() if k != "gop"}, gop=25)
        self.assertTrue(whip_capture.video_path(profile).name.endswith(f"_capture{whip_capture.FORMAT}.y4m"))
        self.assertIn(profile.key(), whip_capture.video_path(profile).name)
        self.assertTrue(whip_capture.audio_path().name.endswith(".wav"))

    def test_the_video_is_the_cameras_main_stream_decoded_whole(self):
        argv = whip_capture.video_argv("ffmpeg", Path("in.mkv"), Path("out.y4m"))
        self.assertEqual(argv[argv.index("-map") + 1], "0:v:0")
        self.assertIn("-an", argv)
        self.assertEqual(argv[argv.index("-pix_fmt") + 1], "yuv420p")
        self.assertNotIn("-r", argv)  # the camera's rate is kept: the code runs on frame by frame
        self.assertEqual(argv[-3:], ["-f", "yuv4mpegpipe", "out.y4m"])

    def test_the_sound_is_one_second_with_the_beep_in_its_first_tenth(self):
        argv = whip_capture.audio_argv("ffmpeg", Path("out.wav"))
        self.assertEqual(argv[argv.index("-t") + 1], "1")
        self.assertIn("lt(mod(t", " ".join(argv))
        self.assertIn("0.1", " ".join(argv))

    def test_the_browser_is_given_both_files(self):
        args = whip_capture.browser_args(Path("v.y4m"), Path("a.wav"))
        self.assertIn("--use-file-for-fake-video-capture=v.y4m", args)
        self.assertIn("--use-file-for-fake-audio-capture=a.wav", args)
        self.assertIn("--use-fake-ui-for-media-stream", args)


class Clock(unittest.TestCase):
    """The emitter's clock, read where the camera is shown."""

    def screen(self, e0, frames, jitter=lambda i: 0.0, first=0):
        return [[e0 + (first + i) * 40.0 + jitter(i), (first + i) % framecode.MODULO] for i in range(frames)]

    def test_it_finds_the_clock_whatever_the_screens_delay_jitter(self):
        local = self.screen(1_000_000.0, 300, jitter=lambda i: (i * 7) % 29)  # each picture 0-28 ms late
        self.assertAlmostEqual(whip_browser.emitter_clock(local, 40.0), 1_000_000.0, delta=1.0)

    def test_it_runs_across_the_codes_wrap(self):
        local = self.screen(5_000_000.0, 200, jitter=lambda i: (i * 11) % 17, first=framecode.MODULO - 100)
        e0 = whip_browser.emitter_clock(local, 40.0)
        self.assertIsNotNone(e0)
        wall, code = local[150]  # past the wrap: its code is small again
        self.assertLess(code, 100)
        late = (150 * 11) % 17  # the jitter this picture was given
        self.assertAlmostEqual(framecode.latency_ms(wall + 90.0, code, e0, 40.0), 90.0 + late, delta=1.0)

    def test_unreadable_pictures_do_not_count(self):
        local = self.screen(2_000_000.0, 100)
        local[10][1] = -1
        local[20][1] = 4000  # garbage: not the picture after its predecessor
        self.assertAlmostEqual(whip_browser.emitter_clock(local, 40.0), 2_000_000.0, delta=1.0)

    def test_no_picture_no_clock(self):
        self.assertIsNone(whip_browser.emitter_clock([], 40.0))
        self.assertIsNone(whip_browser.emitter_clock([[1.0, -1], [2.0, -1]], 40.0))

    def test_a_viewer_is_read_against_it_as_against_a_camera_server(self):
        local = self.screen(3_000_000.0, 100)
        e0 = whip_browser.emitter_clock(local, 40.0)
        shown_at = 3_000_000.0 + 50 * 40.0 + 120.0  # picture 50, 120 ms later in a viewer
        self.assertAlmostEqual(framecode.latency_ms(shown_at, 50, e0, 40.0), 120.0, delta=1.0)


def stat(wall, kind="video", **kw):
    return {"wall": wall, "type": "outbound-rtp", "kind": kind, **kw}


class Figures(unittest.TestCase):
    def series(self, kbps=2000, fps=25.0, seconds=10, **extra):
        return [stat(1000.0 * i, bytesSent=int(kbps * 1000 / 8 * i), framesEncoded=int(fps * i), codec="video/H264",
                     frameWidth=1280, frameHeight=720, encoderImplementation="OpenH264", pliCount=i // 2,
                     nackCount=0, keyFramesEncoded=i, qualityLimitationReason="none" if i % 2 else "bandwidth", **extra)
                for i in range(seconds)]

    def test_what_a_publisher_sent_is_the_second_halfs_rate_and_why_it_was_held(self):
        sent = whip_browser.video_send(self.series())
        self.assertAlmostEqual(sent["send_kbps"], 2000, delta=1)
        self.assertAlmostEqual(sent["send_fps"], 25.0, delta=0.1)
        self.assertEqual((sent["codec"], sent["width"], sent["height"]), ("video/H264", 1280, 720))
        self.assertEqual(sent["limited_by"], {"none": 3, "bandwidth": 2})

    def test_too_few_readings_say_nothing(self):
        self.assertEqual(whip_browser.video_send(self.series(seconds=2)), {})
        self.assertEqual(whip_browser.video_send([]), {})

    def output(self):
        offer, connected = 5000.0, 5600.0
        pc = {"offerAt": offer, "connectedAt": connected, "stats": self.series() + [
            stat(2000.0, kind="audio", codec="audio/opus"),
            {"wall": 3000.0, "type": "remote-inbound-rtp", "kind": "video", "roundTripTime": 0.04}]}
        attempt = {"postAt": 5100.0, "offerAt": offer, "status": 201, "answerMs": 480.0, "connectMs": 500.0,
                   "headers": {"location": "relative"}, "mediaMs": 90.0}
        return {"publishers": [{"label": "cam1", "page": 0}, {"label": "cam2", "page": 1}],
                "pages": [{"pcs": [pc], "publishers": [{"label": "cam1", "attempts": [attempt]}], "capture": {"width": 1280}},
                          {"pcs": [{"offerAt": 7.0, "connectedAt": 7.6, "stats": []}], "publishers": []}]}

    def test_a_publisher_that_posts_is_read_from_its_post(self):
        fig = whip_browser.figures(self.output(), PublisherSpec(1, "whip", "http://x/api/webrtc?dst=camera_1"))
        self.assertEqual((fig["connect_ms"], fig["answer_ms"], fig["status"]), (500.0, 480.0, 201))
        self.assertEqual(fig["headers"], {"location": "relative"})
        self.assertEqual(fig["audio_codec"], "audio/opus")
        self.assertAlmostEqual(fig["rtt_ms"], 40.0)
        self.assertAlmostEqual(fig["video"]["send_kbps"], 2000, delta=1)
        self.assertEqual(fig["failed_attempts"], 0)

    def test_a_page_is_read_from_its_own_offer(self):
        fig = whip_browser.figures(self.output(), PublisherSpec(2, "page", "http://x/webrtc.html", driver="go2rtc"))
        self.assertAlmostEqual(fig["connect_ms"], 0.6)
        self.assertEqual(fig["failed_attempts"], 0)

    def test_a_page_whose_first_connection_never_offers_is_read_from_the_one_that_does(self):
        # measured on MediaMTX 1.21.3's page: it opens a connection before the user acts and offers on a second
        silent = {"createdAt": 1.0, "offerAt": None, "connectedAt": None, "stats": []}
        real = {"createdAt": 5.0, "offerAt": 5.1, "connectedAt": 5.9, "stats": self.series(kbps=1500)}
        out = {"publishers": [{"label": "cam1", "page": 0}], "pages": [{"pcs": [silent, real], "publishers": []}]}
        fig = whip_browser.figures(out, PublisherSpec(1, "page", "http://x/camera_1/publish", driver="mediamtx"))
        self.assertAlmostEqual(fig["connect_ms"], 0.8)
        self.assertEqual((fig["attempts"], fig["failed_attempts"]), (1, 0))
        self.assertAlmostEqual(fig["video"]["send_kbps"], 1500, delta=1)

    def test_a_publisher_that_never_connected_has_no_connect_time(self):
        out = {"publishers": [{"label": "cam1", "page": 0}], "pages": [{"pcs": [{"offerAt": 1.0, "stats": []}],
               "publishers": [{"label": "cam1", "attempts": [{"postAt": 2.0, "status": 500, "error": "500 streams"}]}]}]}
        fig = whip_browser.figures(out, PublisherSpec(1, "whip", "http://x"))
        self.assertIsNone(fig["connect_ms"])
        self.assertEqual((fig["failed_attempts"], fig["error"]), (1, "500 streams"))
        self.assertEqual(fig["video"], {})

    def test_the_connection_of_a_publisher_that_came_back_is_the_last_that_connected(self):
        first = {"offerAt": 1.0, "connectedAt": 2.0, "stats": []}
        second = {"offerAt": 10.0, "connectedAt": 11.0, "stats": self.series(kbps=900)}
        out = {"publishers": [{"label": "cam1", "page": 0}], "pages": [{"pcs": [first, second], "publishers": [{
               "label": "cam1", "attempts": [{"offerAt": 1.0, "connectMs": 100.0}, {"offerAt": 10.0, "connectMs": 300.0}]}]}]}
        fig = whip_browser.figures(out, PublisherSpec(1, "whip", "http://x"))
        self.assertEqual(fig["connect_ms"], 100.0)  # the first session's: what a publisher's start costs
        self.assertAlmostEqual(fig["video"]["send_kbps"], 900, delta=1)
