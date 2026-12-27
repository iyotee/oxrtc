"""The bench's WHIP publishers (PW1-PW4, WHIPQ1), the run side: the files a run and its browser share, the adapters'
addresses, the run's flow, the rows and the scripts. No server and no browser is started here: a smoke run does that."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import framecode  # noqa: E402
import ingest_rows  # noqa: E402
import ingest_run  # noqa: E402
import report  # noqa: E402
import scenario  # noqa: E402
import whip_run  # noqa: E402
from cams import media  # noqa: E402
from cams.ingest import IngestPublisher  # noqa: E402
from cams.publisher import CameraServer  # noqa: E402
from clients import whip_browser  # noqa: E402
from clients.whip_browser import BrowserCamera, PublisherSpec, WhipBrowser  # noqa: E402
from common import binary  # noqa: E402
from servers import go2rtc, mediamtx, oxrtc, oxrtc_probe  # noqa: E402
from whip_fixtures import CLIENTS, PROFILE, adapter, data  # noqa: E402


class Files(unittest.TestCase):
    """The three files a run and its browser talk through."""

    def browser(self, folder, specs=None):
        specs = specs or [PublisherSpec(1, "whip", "http://127.0.0.1:1/x", headers={"Authorization": "Basic x"})]
        return WhipBrowser(Path(folder), specs, origin="http://127.0.0.1:1", codec="h264", bitrate_kbps=2500,
                           reference_width=1280, capture_args=["--x"], credentials=("bench", "secret"))

    def test_the_job_says_what_the_page_needs(self):
        with tempfile.TemporaryDirectory() as folder:
            job = self.browser(folder).job
            self.assertEqual((job["codec"], job["bitrateKbps"], job["referenceWidth"]), ("h264", 2500, 1280))
            self.assertEqual(job["publishers"][0]["label"], "cam1")
            self.assertEqual(job["publishers"][0]["headers"], {"Authorization": "Basic x"})
            self.assertEqual((job["username"], job["password"]), ("bench", "secret"))
            self.assertTrue(job["stopPath"].endswith("stop"))

    def test_a_fault_goes_with_its_publisher(self):
        fault = {"at_s": 20, "down_s": 10, "delete": True}
        spec = PublisherSpec(3, "whip", "http://x", fault=fault)
        self.assertEqual(spec.job()["fault"], fault)
        self.assertNotIn("fault", PublisherSpec(3, "whip", "http://x").job())
        self.assertEqual(spec.label, "cam3")

    def test_the_wait_for_the_publishers_reads_the_status_the_browser_writes(self):
        with tempfile.TemporaryDirectory() as folder:
            browser = self.browser(folder, [PublisherSpec(1, "whip", "u"), PublisherSpec(2, "whip", "u")])
            self.assertEqual(browser.status(), {})
            (Path(folder) / "status.json").write_text('{"connected": 1, "failed": 0, "total": 2', encoding="utf-8")
            self.assertEqual(browser.status(), {}, "a half-written file is not a status")
            with self.assertRaises(RuntimeError):
                browser.wait_connected(timeout=0.3)
            (Path(folder) / "status.json").write_text(json.dumps({"connected": 1, "failed": 1, "total": 2}), encoding="utf-8")
            self.assertEqual(browser.wait_connected(timeout=2)["failed"], 1)

    def test_go_writes_the_clock_of_the_faults_and_finish_reads_the_output_once(self):
        with tempfile.TemporaryDirectory() as folder:
            browser = self.browser(folder)
            browser.go(1234.5)
            self.assertEqual(json.loads((Path(folder) / "go.json").read_text(encoding="utf-8")), {"t0_wall_ms": 1234.5})
            (Path(folder) / "out.json").write_text('{"pages": [], "events": [], "marker": 7}', encoding="utf-8")
            self.assertEqual(browser.finish(timeout=1)["marker"], 7)
            self.assertTrue((Path(folder) / "stop").is_file())
            (Path(folder) / "out.json").write_text('{"marker": 8}', encoding="utf-8")
            self.assertEqual(browser.finish(timeout=1)["marker"], 7)

    def test_a_browser_that_wrote_nothing_is_an_error_not_an_exception(self):
        with tempfile.TemporaryDirectory() as folder:
            out = self.browser(folder).finish(timeout=0.2)
            self.assertIn("wrote no output", out["error"])
            self.assertEqual((out["pages"], out["events"]), ([], []))

    def test_the_cameras_publisher_has_the_interface_of_an_ffmpeg_one(self):
        with tempfile.TemporaryDirectory() as folder:
            browser = self.browser(folder)
            cam = BrowserCamera(1, browser)
            self.assertEqual(cam.restarts, 0)
            self.assertIsNone(cam.child)
            cam.wait_ready()
            cam.stop()  # nothing started: nothing to stop

    def test_the_origin_is_where_the_page_is_served_from(self):
        self.assertEqual(whip_browser.origin_of("http://127.0.0.1:8123/api/webrtc?dst=camera_1"), "http://127.0.0.1:8123")


class Adapters(unittest.TestCase):
    def test_the_contenders_whip_addresses(self):
        g = adapter(go2rtc.ADAPTER, api_port=4001)
        self.assertEqual(g.publish_url("camera_1"), "http://127.0.0.1:4001/api/webrtc?dst=camera_1")
        self.assertEqual(g.ingest_url("whip", "camera_1"), g.publish_url("camera_1"))
        m = adapter(mediamtx.ADAPTER, webrtc_http_port=4002)
        self.assertEqual(m.publish_url("camera_1"), "http://127.0.0.1:4002/camera_1/whip")
        self.assertEqual(m.ingest_url("whip", "camera_1"), m.publish_url("camera_1"))
        self.assertEqual(adapter(oxrtc.ADAPTER, api_port=4003).publish_url("camera_1"),
                         "http://127.0.0.1:4003/api/webrtc?dst=camera_1")

    def test_the_contenders_own_pages(self):
        page = adapter(go2rtc.ADAPTER, api_port=4001).publish_page("camera_1")
        self.assertEqual(page["driver"], "go2rtc")
        self.assertEqual(page["url"], "http://127.0.0.1:4001/webrtc.html?dst=camera_1&media=camera+microphone")
        page = adapter(mediamtx.ADAPTER, webrtc_http_port=4002).publish_page("camera_1")
        self.assertEqual((page["driver"], page["url"]), ("mediamtx", "http://127.0.0.1:4002/camera_1/publish"))
        self.assertEqual(adapter(oxrtc.ADAPTER, api_port=4003).publish_page("camera_1")["driver"], "go2rtc")

    def test_a_server_with_no_whip_has_no_address(self):
        from servers.base import Server

        self.assertIsNone(adapter(Server).publish_url("camera_1"))
        self.assertIsNone(adapter(Server).ingest_url("whip", "camera_1"))
        self.assertIn("no WHIP", Server.lacks("whip-ingest"))
        self.assertIn("no publish page", Server.lacks("whip-page"))
        self.assertIsNone(go2rtc.ADAPTER.lacks("whip-ingest"))
        self.assertIsNone(mediamtx.ADAPTER.lacks("whip-page"))

    def test_the_references_take_the_publisher_on_an_empty_stream(self):
        names = {"camera_1": "whip"}
        self.assertIsNone(adapter(go2rtc.ADAPTER, ingest=names).config({"copy"})["streams"]["camera_1"])
        paths = adapter(mediamtx.ADAPTER, ingest=names).config({"copy"})["paths"]
        self.assertEqual(paths, {"all_others": {}})

    def test_go2rtc_is_not_ready_before_its_webrtc_listener(self):
        import socket

        server = adapter(go2rtc.ADAPTER)
        server.healthy = lambda: True
        with socket.socket() as taken:
            taken.bind(("127.0.0.1", 0))
            server.webrtc_port = taken.getsockname()[1]  # bound, not listening: connect is refused
        self.assertFalse(server.publish_ready())
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            server.webrtc_port = listener.getsockname()[1]
            self.assertTrue(server.publish_ready())
        server.healthy = lambda: False
        self.assertFalse(server.publish_ready())


class Probe(unittest.TestCase):
    def test_an_openapi_description_with_dst_is_a_whip_endpoint(self):
        without = b"paths:\n  /api/webrtc:\n    post:\n      parameters:\n        - { $ref: \"#/components/parameters/src\" }\n  /api/x:\n    get: {}\n"
        self.assertFalse(oxrtc_probe.describes_whip(without))
        within = without.replace(b"parameters/src", b"parameters/dst")
        self.assertTrue(oxrtc_probe.describes_whip(within))
        elsewhere = b"paths:\n  /api/webrtc:\n    post: {}\n  /api/streams:\n    put:\n      parameters:\n        - name: dst\n"
        self.assertFalse(oxrtc_probe.describes_whip(elsewhere), "a dst of another route is not WHIP")
        self.assertFalse(oxrtc_probe.describes_whip(b""))

    def test_a_publish_page_reads_dst(self):
        self.assertTrue(oxrtc_probe.is_publish_page(200, b"... new URLSearchParams(location.search).get('dst') ..."))
        self.assertFalse(oxrtc_probe.is_publish_page(404, b"dst"))
        self.assertFalse(oxrtc_probe.is_publish_page(200, b"<html>a viewer</html>"))


class Run(unittest.TestCase):
    """The parts of a run: its feeds, its publishers' specs and what `finish` gives back."""

    def feed(self, **kw):
        profile = media.Profile(**PROFILE)
        base = dict(camera=1, protocol="whip", profile=profile, streams=["camera_1"], client="edge")
        return ingest_run.Feed(**{**base, **kw})

    def test_the_feeds_of_a_whip_scenario(self):
        server = adapter(go2rtc.ADAPTER)
        feeds = ingest_run.feeds(scenario.load("PW2"), server, media.Profile(**PROFILE))
        self.assertEqual(sorted(feeds), list(range(1, 11)))
        self.assertTrue(all(f.browser and f.client == "edge" and f.codec == "h264" for f in feeds.values()))
        self.assertEqual(feeds[1].streams, ["camera_1"])
        self.assertEqual({f.group for f in feeds.values()}, {0})
        self.assertEqual(ingest_run.targets(feeds)["camera_10"], "whip")
        pw3 = ingest_run.feeds(scenario.load("PW3"), server, media.Profile(**PROFILE))
        self.assertEqual(pw3[1].fault["down_s"], 10)

    def test_an_rtmp_feed_is_still_ffmpegs(self):
        rtmp = ingest_run.feeds(data(ingest=[{"protocol": "rtmp", "audio": "aac"}], cameras={"count": 1}),
                                adapter(go2rtc.ADAPTER), media.Profile())
        self.assertEqual((rtmp[1].client, rtmp[1].browser), ("ffmpeg", False))

    def test_an_ffmpeg_whip_feed_is_an_ingest_publisher_with_the_whip_muxer(self):
        pub = IngestPublisher(1, Path("m.mkv"), media.Profile(**PROFILE), CameraServer(Path("x"), 1), Path("x"),
                              protocol="whip", urls=["http://s/whip"])
        argv = pub.argv("ffmpeg")
        self.assertEqual(argv[-3:], ["-f", "whip", "http://s/whip"])
        self.assertIn("libopus", argv)  # the muxer takes Opus, 48 kHz, two channels
        self.assertEqual(argv[argv.index("-ac") + 1], "2")
        self.assertEqual(argv[argv.index("-c:v") + 1], "copy")

    def test_a_spec_is_the_whip_address_or_the_page(self):
        server = adapter(go2rtc.ADAPTER, api_port=4001)
        spec = whip_run.spec_of(self.feed(), server)
        self.assertEqual((spec.mode, spec.url), ("whip", "http://127.0.0.1:4001/api/webrtc?dst=camera_1"))
        page = whip_run.spec_of(self.feed(client="page"), server)
        self.assertEqual((page.mode, page.driver), ("page", "go2rtc"))
        faulty = whip_run.spec_of(self.feed(fault={"at_s": 1, "down_s": 2}), server)
        self.assertEqual(faulty.fault, {"at_s": 1, "down_s": 2})
        oxrtc_server = adapter(oxrtc.ADAPTER, api_port=4003)
        self.assertEqual(whip_run.spec_of(self.feed(), oxrtc_server).headers["Authorization"][:6], "Basic ")

    def test_finish_gives_the_run_its_clock_its_faults_and_its_figures(self):
        class Browser:
            specs = [PublisherSpec(1, "whip", "http://x")]

            def finish(self):
                local = [[1_000_000.0 + i * 40.0, i % framecode.MODULO] for i in range(200)]
                return {"publishers": [{"label": "cam1", "page": 0}], "events": [
                    {"label": "cam1", "down_wall_ms": 100.0, "up_wall_ms": 10100.0, "down_s": 10, "back": True, "deleted": True}],
                    "pages": [{"local": local, "pcs": [], "publishers": [{"label": "cam1", "attempts": [
                        {"offerAt": 1.0, "connectMs": 480.0, "answerMs": 470.0, "status": 201}]}]}], "ua": "x"}

        class FakeRun:
            browsers = [Browser()]
            profile = media.Profile(**PROFILE)
            _e0: dict = {}
            events: list = []

        record: dict = {}
        whip_run.finish(FakeRun, record)
        self.assertAlmostEqual(FakeRun._e0["1"], 1_000_000.0, delta=1.0)
        self.assertEqual(record["calibration"]["1"]["frames_read"], 200)
        self.assertEqual(FakeRun.events[0]["cameras"], [1])
        self.assertEqual(FakeRun.events[0]["up_wall_ms"], 10100.0)
        self.assertEqual(record["whip"]["publishers"]["cam1"]["connect_ms"], 480.0)
        figures = report.run_metrics({"status": "ok", "whip": record["whip"]})
        self.assertEqual((figures["whip_connect_ms"], figures["whip_answer_ms"]), (480.0, 470.0))

    def test_no_browser_no_record(self):
        class Nothing:
            browsers: list = []

        record: dict = {}
        whip_run.finish(Nothing, record)
        self.assertEqual(record, {})


class Rows(unittest.TestCase):
    def run_record(self, name, **keys):
        scen = scenario.load("PW3")
        return {"status": "ok", "run_id": f"PW3_{name}_r1_x", "scenario": scen, "server": {"name": name},
                "summary": {"cpu_pct_core_mean": 4.0, "rss_mb_mean": 100.0}, "browser": {"viewers": [
                    {"label": "cam1-copy-1", "recovery_ms": [900.0], "first_frame_ms": [300.0]}]},
                "ingest": {"camera_1": {"live_ms": 1.0, "first_frame_ms": 2.0}},
                "whip": {"publishers": {"cam1": {"connect_ms": 550.0, "answer_ms": 520.0,
                                                 "video": {"send_kbps": 2400.0}}}}, **keys}

    def test_the_rows_of_a_publishing_scenario(self):
        syn = {"PW3": {"go2rtc": [self.run_record("go2rtc")], "mediamtx": [self.run_record("mediamtx")]}}
        rows = {r.label: r for r in ingest_rows.rows(syn)}
        self.assertIn("WHIP publisher: connected (POST or offer to connected)", rows)
        self.assertIn("server tree CPU per publisher", rows)
        self.assertIn("server tree RSS per publisher", rows)
        self.assertEqual(rows["WHIP publisher: video sent"].lower, None)
        recovery = [r for r in rows.values() if r.label.startswith("recovery after the publisher's 10 s absence")]
        self.assertEqual(len(recovery), 1)
        self.assertEqual(recovery[0].per_run["go2rtc"], [(900.0, None)])
        self.assertEqual(rows["server tree CPU per publisher"].per_run["go2rtc"], [(4.0, None)])

    def test_a_server_whose_publishers_were_held_to_a_trickle_is_left_out_of_the_cpu_rows(self):
        # measured in the smoke: Edge sent 30 kbit/s to go2rtc and 1990 to MediaMTX - not the same work
        slow = self.run_record("go2rtc")
        slow["whip"]["publishers"]["cam1"]["video"]["send_kbps"] = 30.0
        syn = {"PW3": {"go2rtc": [slow], "mediamtx": [self.run_record("mediamtx")]}}
        left_out = ingest_rows.unequal_publishers(syn["PW3"])
        self.assertEqual(sorted(left_out), ["go2rtc"])
        rows = {r.label: r for r in ingest_rows.rows(syn)}
        self.assertEqual(rows["server tree CPU per publisher"].unequal, left_out)
        self.assertEqual(rows["server tree RSS per publisher"].unequal, left_out)
        self.assertEqual(rows["WHIP publisher: video sent"].unequal, {}, "the rate row stays whole")

    def test_a_scenario_without_whip_has_none_of_them(self):
        scen = data(ingest=[{"protocol": "rtmp", "audio": "aac"}])
        record = {"status": "ok", "run_id": "RM_go2rtc_r1_x", "scenario": scen, "server": {"name": "go2rtc"},
                  "summary": {"cpu_pct_core_mean": 4.0}, "ingest": {"camera_1": {"live_ms": 1.0, "first_frame_ms": 2.0}}}
        labels = [r.label for r in ingest_rows.rows({"RM": {"go2rtc": [record]}})]
        self.assertNotIn("server tree CPU per publisher", labels)
        self.assertFalse([lbl for lbl in labels if lbl.startswith("recovery")])


class Recovery(unittest.TestCase):
    def test_a_viewer_reads_the_outages_of_its_own_camera(self):
        import run as runner

        run = runner.Run(scenario.load("PW2"), go2rtc.ADAPTER, 0, Path(tempfile.mkdtemp()), 20)
        run.events = [{"cameras": [1], "down_wall_ms": 1000.0, "up_wall_ms": 2000.0},
                      {"cameras": [2], "down_wall_ms": 5000.0, "up_wall_ms": 6000.0}]
        frames = [[2500.0 + i * 40.0, i] for i in range(10)] + [[6500.0 + i * 40.0, 100 + i] for i in range(10)]
        mine = run._recovery({"label": "cam2-copy-1", "frames": frames})
        self.assertEqual(len(mine), 1, "camera 2's viewer reads one outage, not both")
        self.assertAlmostEqual(mine[0], 500.0)
        self.assertEqual(len(run._recovery({"label": "cam3-copy-1", "frames": frames})), 0)


class Sources(unittest.TestCase):
    """The two scripts that run in the browser are syntax-checked by node itself."""

    def check(self, name):
        node = binary("node")
        if node is None:
            self.skipTest("node not found")
        done = subprocess.run([node, "--check", str(CLIENTS / name)], capture_output=True, text=True, timeout=60)  # noqa: S603
        self.assertEqual(done.returncode, 0, done.stderr)

    def test_the_publisher_script(self):
        self.check("whip_publisher.mjs")

    def test_the_hooks_script(self):
        self.check("whip_hooks.js")

    def test_the_page_scripts_are_written_for_what_the_python_side_reads(self):
        source = (CLIENTS / "whip_publisher.mjs").read_text(encoding="utf-8")
        for key in ("statusPath", "goPath", "stopPath", "captureArgs", "bitrateKbps", "referenceWidth", "connectMs",
                    "down_wall_ms", "up_wall_ms", "pubs"):
            self.assertIn(key, source)

    def test_a_page_evaluate_takes_one_argument(self):
        # Playwright's page.evaluate(fn, arg) passes ONE argument: a second one threw in the first PW3 smoke run
        # ("Too many arguments") and ended the browser before it wrote anything
        source = (CLIENTS / "whip_publisher.mjs").read_text(encoding="utf-8")
        for line in source.splitlines():
            if ".evaluate(" in line:
                self.assertNotRegex(line, r"\.evaluate\(\(?\w+, ?\w+\)? =>", line)


if __name__ == "__main__":
    unittest.main()
