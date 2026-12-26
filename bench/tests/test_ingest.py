"""Publication and RTMP in the harness (F10): the scenario keys, the publisher, the adapters, the readers and
the rows. No server and no FFmpeg is started here: a smoke run does that."""

import socket
import sys
import tempfile
import threading
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import ingest_keys  # noqa: E402
import ingest_rows  # noqa: E402
import ingest_run  # noqa: E402
import report  # noqa: E402
import scenario  # noqa: E402
import tables  # noqa: E402
import work  # noqa: E402
from cams import media  # noqa: E402
from cams.ingest import IngestPublisher, stream_names_of  # noqa: E402
from cams.publisher import CameraServer  # noqa: E402
from clients.first_keyframe import first_keyframe, rtp_payload, starts_keyframe  # noqa: E402
from clients.rtmp_reader import CopyReader, RtmpReader, input_options  # noqa: E402
from clients.rtsp_reader import RtspReader  # noqa: E402
from servers import go2rtc, mediamtx, oxrtc, oxrtc_probe  # noqa: E402
from servers.base import Camera, Server  # noqa: E402


def data(**keys) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 10,
           "cameras": {"count": 2, "profile": {"audio": "aac"}}}
    out.update(keys)
    return out


PUSH_ONE = [{"protocol": "rtmp", "cameras": [1]}]


def adapter(cls, **kw):
    cameras = [Camera(1, "rtsp://c/main", "rtsp://c/sub"), Camera(2, "rtsp://c/main2", "rtsp://c/sub2")]
    return cls(Path("x"), cameras, **kw)


class Keys(unittest.TestCase):
    def assert_refused(self, **keys):
        with self.assertRaises(scenario.ScenarioError, msg=str(keys)):
            scenario.validate(data(**keys))

    def test_the_keys_load(self):
        scenario.validate(data(
            ingest=[{"protocol": "rtmp", "cameras": "all", "per_camera": 2, "audio": "pcma", "suffix": ""}],
            rtmp=[{"cameras": "all", "per_camera": 3, "tool": "ffmpeg", "duration_s": 5, "frames": True}],
            flv=[{"cameras": [1]}],
            push=[{"protocol": "rtmp", "cameras": [1]}]))

    def test_what_is_refused(self):
        self.assert_refused(ingest=[{"protocol": "srt"}])
        self.assert_refused(ingest=[{"cameras": "all"}])
        self.assert_refused(ingest=[{"protocol": "rtmp", "cameras": [3]}])
        self.assert_refused(ingest=[{"protocol": "rtmp", "per_camera": ingest_keys.MAX_COPIES + 1}])
        self.assert_refused(ingest=[{"protocol": "rtmp", "audio": "pcma16"}])
        self.assert_refused(ingest=[{"protocol": "rtmp", "suffix": "_x"}])
        self.assert_refused(ingest=[{"protocol": "rtmp", "surprise": 1}])
        self.assert_refused(ingest=[{"protocol": "rtmp", "partial": "yes"}])
        self.assert_refused(ingest=[{"protocol": "rtmp", "cameras": [1]}, {"protocol": "rtmp", "cameras": [1]}])
        self.assert_refused(ingest=[])
        self.assert_refused(rtmp=[{"tool": "vlc"}])
        self.assert_refused(rtmp=[{"duration_s": 0}])
        self.assert_refused(flv=[{"frames": 1}])
        self.assert_refused(flv=[{"per_camera": 0}])
        self.assert_refused(push=[{"cameras": [1]}])

    def test_a_profile_flv_cannot_carry_needs_a_sound_of_its_own(self):
        wide = data(ingest=[{"protocol": "rtmp"}], cameras={"count": 1, "profile": {"audio": "pcma16"}})
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(wide)
        wide["ingest"][0]["audio"] = "none"
        scenario.validate(wide)

    def test_the_readers_count_against_the_consumers_bound(self):
        self.assert_refused(rtmp=[{"per_camera": 200}])

    def test_they_belong_to_the_plain_layout(self):
        self.assert_refused(ingest=PUSH_ONE, layout="openivr")

    def test_what_a_contender_must_do(self):
        self.assertEqual(ingest_keys.features(data()), [])
        wanted = data(ingest=PUSH_ONE, rtmp=[{}], flv=[{}])
        self.assertEqual(ingest_keys.features(wanted), ["rtmp-ingest", "rtmp-play", "flv"])
        self.assertTrue(ingest_keys.needs_rtmp(wanted))
        self.assertFalse(ingest_keys.needs_rtmp(data(flv=[{}])))

    def test_who_runs_what(self):
        self.assertIsNone(ingest_keys.unsupported(data(ingest=PUSH_ONE, flv=[{}]), go2rtc.ADAPTER))
        self.assertIsNone(ingest_keys.unsupported(data(ingest=PUSH_ONE), mediamtx.ADAPTER))
        self.assertEqual(ingest_keys.unsupported(data(flv=[{}]), mediamtx.ADAPTER), "MediaMTX has no HTTP-FLV")
        self.assertIsNone(ingest_keys.unsupported(data(), Server))
        self.assertIn("no RTMP", ingest_keys.unsupported(data(rtmp=[{}]), Server))
        self.assertIn("push", ingest_keys.unsupported(data(push=[{"protocol": "rtmp"}]), go2rtc.ADAPTER))

    def test_an_oxrtc_binary_is_asked_what_it_serves(self):
        class Lacking(oxrtc.Oxrtc):
            @classmethod
            def available(cls):
                return True

        asked = []
        real = oxrtc_probe.missing
        oxrtc_probe.missing = lambda cls: asked.append(cls) or {"rtmp-ingest": "no listener"}
        try:
            self.assertEqual(ingest_keys.unsupported(data(ingest=PUSH_ONE), Lacking), "no listener")
            self.assertIsNone(ingest_keys.unsupported(data(flv=[{}]), Lacking))
            asked.clear()
            self.assertIsNone(ingest_keys.unsupported(data(), Lacking))
            self.assertEqual(asked, [], "a scenario without publication starts no probe")
        finally:
            oxrtc_probe.missing = real


class Adapters(unittest.TestCase):
    NAMES = {"camera_1": "rtmp"}

    def test_go2rtc_takes_a_publisher_on_an_empty_stream(self):
        config = adapter(go2rtc.ADAPTER, ingest=self.NAMES, rtmp=True, rtmp_port=4000).config({"copy", "h264"})
        self.assertEqual(config["rtmp"], {"listen": "127.0.0.1:4000"})
        self.assertIsNone(config["streams"]["camera_1"])
        self.assertNotIn("camera_1_sub", config["streams"])
        self.assertEqual(config["streams"]["camera_2"], ["rtsp://c/main2#timeout=15"])
        self.assertEqual(config["streams"]["camera_1_h264"], ["ffmpeg:camera_1#video=h264"])

    def test_without_rtmp_nothing_listens(self):
        self.assertNotIn("rtmp", adapter(go2rtc.ADAPTER).config({"copy"}))
        self.assertNotIn("rtmp", adapter(oxrtc.ADAPTER).config({"copy"}))
        config = adapter(mediamtx.ADAPTER).config({"copy"})
        self.assertFalse(config["rtmp"])
        self.assertNotIn("all_others", config["paths"])

    def test_mediamtx_takes_it_on_its_catch_all_path(self):
        config = adapter(mediamtx.ADAPTER, ingest=self.NAMES, rtmp=True, rtmp_port=4000).config({"copy"})
        self.assertTrue(config["rtmp"])
        self.assertEqual(config["rtmpAddress"], "127.0.0.1:4000")
        self.assertEqual(config["paths"]["all_others"], {})
        self.assertNotIn("camera_1", config["paths"])
        self.assertNotIn("camera_1_sub", config["paths"])
        self.assertEqual(config["paths"]["camera_2"]["source"], "rtsp://c/main2")

    def test_oxrtc_takes_go2rtc_s_shape_with_its_limits_above_the_scenario(self):
        config = adapter(oxrtc.ADAPTER, ingest=self.NAMES, rtmp=True, rtmp_port=4000).config({"copy"})
        self.assertIsNone(config["streams"]["camera_1"])
        self.assertEqual(config["rtmp"]["listen"], "127.0.0.1:4000")
        self.assertEqual(config["rtmp"]["max_connections_per_ip"], oxrtc.BENCH_MAX_RTMP)

    def test_the_urls(self):
        g = adapter(go2rtc.ADAPTER, rtmp_port=4000, api_port=5000)
        self.assertEqual(g.ingest_url("rtmp", "camera_1"), "rtmp://127.0.0.1:4000/camera_1")
        self.assertEqual(g.flv_url("camera_1"), "http://127.0.0.1:5000/api/stream.flv?src=camera_1")
        m = adapter(mediamtx.ADAPTER, rtmp_port=4001)
        self.assertEqual(m.rtmp_url("camera_1"), "rtmp://127.0.0.1:4001/camera_1")
        self.assertIsNone(m.flv_url("camera_1"))


class Publication(unittest.TestCase):
    def test_the_names_of_a_camera_s_copies(self):
        self.assertEqual(stream_names_of("camera_1", "", 1), ["camera_1"])
        self.assertEqual(stream_names_of("camera_1", "_src", 3), ["camera_1_src", "camera_1_src-2", "camera_1_src-3"])

    def test_one_ffmpeg_feeds_the_camera_server_and_the_server_under_test(self):
        server = CameraServer(Path("x"), 1, api_port=1, rtsp_port=2, webrtc_port=3)
        pub = IngestPublisher(1, Path("m.mkv"), media.Profile(audio="aac"), server, Path("x"),
                              urls=["rtmp://127.0.0.1:9/camera_1", "rtmp://127.0.0.1:9/camera_1-2"])
        argv = pub.argv("ffmpeg")
        self.assertIn("rtsp://127.0.0.1:2/cam1_main", argv)
        self.assertIn("rtsp://127.0.0.1:2/cam1_sub", argv)
        end = argv.index("rtmp://127.0.0.1:9/camera_1")
        self.assertEqual(argv[end - 8:end], ["-map", "0:v:0", "-map", "0:a:0?", "-c", "copy", "-f", "flv"])
        self.assertEqual(argv[-1], "rtmp://127.0.0.1:9/camera_1-2")
        self.assertEqual(argv.count("-i"), 1, "one demuxer: the copies cannot drift apart")
        silent = IngestPublisher(1, Path("m.mkv"), media.Profile(audio="none"), server, Path("x"),
                                 urls=["rtmp://127.0.0.1:9/camera_1"])
        self.assertNotIn("0:a:0?", silent.argv("ffmpeg"))

    def test_the_feeds_of_a_scenario(self):
        wanted = data(ingest=[{"protocol": "rtmp", "cameras": [2], "per_camera": 2, "audio": "none"}])
        server = adapter(go2rtc.ADAPTER)
        feeds = ingest_run.feeds(wanted, server, media.Profile(audio="aac"))
        self.assertEqual(list(feeds), [2])
        self.assertEqual(feeds[2].profile.audio, "none")
        self.assertEqual(ingest_run.targets(feeds), {"camera_2": "rtmp", "camera_2-2": "rtmp"})
        self.assertEqual(ingest_run.fed_cameras(wanted), {2})
        self.assertEqual(ingest_run.fed_cameras(data()), set())

    def test_a_partial_group_tolerates_refusals_and_a_plain_one_does_not(self):
        profile = media.Profile(audio="none")
        shown = {"live_ms": 1.0, "first_frame_ms": 2.0}
        refused = {"live_ms": None, "first_frame_ms": None}
        server = adapter(go2rtc.ADAPTER)
        for partial, wanted in ((False, ["camera_2"]), (True, [])):
            group = {"protocol": "rtmp", "cameras": "all", "audio": "none", "partial": partial}
            feeds = ingest_run.feeds(data(cameras={"count": 2}, ingest=[group]), server, profile)
            self.assertEqual(ingest_run.missing(feeds, {"camera_1": shown, "camera_2": refused}), wanted)
        # a partial group where nothing showed is still an error: there is nothing to measure
        self.assertEqual(ingest_run.missing(feeds, {"camera_1": refused, "camera_2": refused}), ["camera_1", "camera_2"])
        # a skipped publication (a codec the output is not asked for) is not missing
        self.assertEqual(ingest_run.missing(feeds, {"camera_1": shown, "camera_2": {"skipped": "codec vp8"}}), [])

    def test_the_wait_for_the_output(self):
        server = adapter(go2rtc.ADAPTER)
        asked = []

        def probe(port, stream, codec, timeout):
            asked.append((port, stream, codec))
            return 1100.0, 1300.0

        got = ingest_run.wait_output(server, "camera_1", "h264", 1000.0, 5.0, probe=probe)
        self.assertEqual(got, {"live_ms": 100.0, "first_frame_ms": 300.0})
        self.assertEqual(asked, [(server.rtsp_port, "camera_1", "h264")])
        never = ingest_run.wait_output(server, "camera_1", "h264", 1000.0, 0.1, probe=lambda *a: (None, None))
        self.assertEqual(never, {"live_ms": None, "first_frame_ms": None})


class Keyframes(unittest.TestCase):
    def test_h264(self):
        self.assertTrue(starts_keyframe(bytes([0x65, 0, 0]), "h264"))
        self.assertFalse(starts_keyframe(bytes([0x41, 0, 0]), "h264"))
        self.assertFalse(starts_keyframe(bytes([0x67, 0, 0]), "h264"), "parameter sets alone are no picture")
        self.assertTrue(starts_keyframe(bytes([0x7C, 0x85, 0]), "h264"), "the first fragment of an IDR")
        self.assertFalse(starts_keyframe(bytes([0x7C, 0x05, 0]), "h264"), "a later fragment")
        stap = bytes([0x78, 0, 2, 0x67, 0, 0, 2, 0x68, 0, 0, 2, 0x65, 0])
        self.assertTrue(starts_keyframe(stap, "h264"))
        self.assertFalse(starts_keyframe(stap[:9], "h264"))

    def test_h265(self):
        self.assertTrue(starts_keyframe(bytes([19 << 1, 1, 0]), "h265"))
        self.assertFalse(starts_keyframe(bytes([1 << 1, 1, 0]), "h265"))
        self.assertTrue(starts_keyframe(bytes([49 << 1, 1, 0x80 | 20]), "h265"))
        self.assertFalse(starts_keyframe(bytes([49 << 1, 1, 20]), "h265"))
        self.assertTrue(starts_keyframe(bytes([48 << 1, 1, 0, 2, 32 << 1, 1, 0, 2, 21 << 1, 1]), "h265"))

    def test_the_payload_of_a_packet(self):
        header = bytes([0x80, 96, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1])
        self.assertEqual(rtp_payload(header + b"ab"), b"ab")
        extended = bytes([0x90]) + header[1:] + bytes([0xBE, 0xDE, 0, 1, 9, 9, 9, 9]) + b"ab"
        self.assertEqual(rtp_payload(extended), b"ab")
        padded = bytes([0xA0]) + header[1:] + b"ab" + bytes([0, 2])
        self.assertEqual(rtp_payload(padded), b"ab")
        self.assertEqual(rtp_payload(b"short"), b"")

    def test_a_whole_session_against_a_scripted_server(self):
        listener = socket.create_server(("127.0.0.1", 0))
        port = listener.getsockname()[1]
        sdp = "v=0\r\nm=video 0 RTP/AVP 96\r\na=control:trackID=0\r\n"
        idr = bytes([0x80, 96, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0x65, 0, 0])
        asked = []

        def serve():
            for answers in (["404 Not Found"], ["200 OK", "200 OK", "200 OK"]):
                conn, _ = listener.accept()
                with conn:
                    for i, status in enumerate(answers):
                        asked.append(conn.recv(2048).split(b" ")[0])
                        body = sdp if i == 0 and status.startswith("200") else ""
                        conn.sendall(f"RTSP/1.0 {status}\r\nSession: s\r\nContent-Length: {len(body)}\r\n\r\n{body}".encode())
                    if len(answers) > 1:
                        conn.sendall(b"$\x00" + len(idr).to_bytes(2, "big") + idr)
                        conn.recv(1)

        thread = threading.Thread(target=serve, daemon=True)
        thread.start()
        try:
            live, first = first_keyframe(port, "camera_1", "h264", 5.0)
        finally:
            listener.close()
        self.assertEqual(asked, [b"DESCRIBE", b"DESCRIBE", b"SETUP", b"PLAY"])
        self.assertIsNotNone(live)
        self.assertGreaterEqual(first, live)


class Readers(unittest.TestCase):
    def test_an_rtmp_reader_is_the_rtsp_reader_with_another_input(self):
        reader = RtmpReader("r", "rtmp://127.0.0.1:9/s", 10, Path("x"))
        argv = reader.argv("ffprobe")
        self.assertNotIn("-rtsp_transport", argv)
        self.assertIn("-rw_timeout", argv)
        rtsp = RtspReader("r", "rtsp://127.0.0.1:9/s", 10, Path("x")).argv("ffprobe")
        self.assertEqual(rtsp[3:7], ["-rtsp_transport", "tcp", "-timeout", "10000000"])
        self.assertEqual(argv[5:-1], rtsp[7:-1], "the same counting")

    def test_a_credential_goes_in_a_header_not_in_the_url(self):
        self.assertEqual(input_options({"Authorization": "Basic x"})[-1], "Authorization: Basic x\r\n")
        self.assertNotIn("-headers", input_options({}))

    def test_a_copy_reader_counts_what_ffmpeg_reports(self):
        reader = CopyReader("r", "rtmp://127.0.0.1:9/s", 10, Path("x"))
        argv = reader.argv("ffmpeg")
        self.assertIn("copy", argv)
        self.assertNotIn("copy", CopyReader("r", "u", 10, Path("x"), frames=True).argv("ffmpeg"))
        for line, at in (("frame=0", 1.0), ("fps=25", 1.1), ("frame=3", 1.2), ("frame=3", 1.3), ("frame= 5", 1.4)):
            reader.feed(line, at)
        self.assertEqual(reader.count, 5)
        self.assertEqual(reader.arrivals.arrivals, [1.2, 1.2, 1.2, 1.4, 1.4])


def run_record(server: str, **extra) -> dict:
    record = {"status": "ok", "run_id": f"RM_{server}_r1", "server": {"name": server}, "duration_s": 10,
              "scenario": data(id="RM99", ingest=PUSH_ONE, rtmp=[{}]), "summary": {"cpu_pct_core_mean": 5.0}}
    record.update(extra)
    return record


class Rows(unittest.TestCase):
    def test_the_figures_of_a_run(self):
        run = run_record("go2rtc", ingest={"camera_1": {"live_ms": 100.0, "first_frame_ms": 300.0}},
                         ingest_restarts=0, rtmp_readers=[{"per_s": 25.0, "first_packet_ms": 500.0, "count": 250}])
        figures = report.run_metrics(run)
        self.assertEqual(figures["ingest_first_frame_ms"], 300.0)
        self.assertEqual(figures["rtmp_first_packet_ms"], 500.0)
        self.assertIsNone(figures["flv_per_s"])
        self.assertEqual(work.frames_delivered(run), 250.0)

    def test_publications_shown_count_only_where_a_group_is_partial(self):
        both = {"camera_1": {"first_frame_ms": 1.0, "partial": True}, "camera_2": {"first_frame_ms": None, "partial": True}}
        self.assertEqual(report.run_metrics(run_record("go2rtc", ingest=both))["ingest_shown"], 1)
        plain = {"camera_1": {"first_frame_ms": 1.0}, "camera_2": {"first_frame_ms": None}}
        self.assertIsNone(report.run_metrics(run_record("go2rtc", ingest=plain))["ingest_shown"])
        syn = {"RM97": {"go2rtc": [run_record("go2rtc", ingest=both)]}}
        self.assertIn("publications shown at the output (of those pushed)", [r.label for r in ingest_rows.rows(syn)])

    def test_a_scenario_is_found_by_its_keys_and_empty_figures_are_no_rows(self):
        syn = {"RM99": {"go2rtc": [run_record("go2rtc", ingest={"camera_1": {"live_ms": 1.0, "first_frame_ms": 2.0}})]},
               "B01": {"go2rtc": [{"status": "ok", "scenario": {"id": "B01"}}]}}
        self.assertEqual(ingest_rows.scenario_ids(syn), ["RM99"])
        labels = [r.label for r in ingest_rows.rows(syn)]
        self.assertIn("publisher start -> first keyframe at the server's output", labels)
        self.assertIn("server tree CPU", labels)
        self.assertNotIn("HTTP-FLV reader: first packet", labels)

    def test_a_reference_without_the_feature_says_so(self):
        scen = data(id="RM98", flv=[{}])
        syn = {"RM98": {"go2rtc": [run_record("go2rtc", scenario=scen)]}}
        self.assertEqual(ingest_rows.unsupported_cells(syn), {"RM98": {"mediamtx": "MediaMTX has no HTTP-FLV"}})
        row = tables.Row("synthetic", "RM98", "", "x", "ms", True, 0)
        self.assertEqual(tables.cell_text(row, "mediamtx", ingest_rows.unsupported_cells(syn)["RM98"]),
                         "unsupported: MediaMTX has no HTTP-FLV")


class Unstarted(unittest.TestCase):
    def test_a_reader_that_never_started_says_so(self):
        with tempfile.TemporaryDirectory() as folder:
            self.assertEqual(CopyReader("r", "u", 1, Path(folder)).result()["error"], "not started")


if __name__ == "__main__":
    unittest.main()
