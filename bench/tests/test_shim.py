"""The RTSPtoWeb shim scenarios (HASRIG3, PLAN-N-HASS.md): the `shim:` keys, what each contender is asked and why one has no
run, what the probe is given, the library client's figures, the rows. Nothing starts a server or a browser here: the smoke
runs HA02 to HA02K do the rest."""

import json
import subprocess
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import scenario  # noqa: E402
import shim_keys  # noqa: E402
import shim_rows  # noqa: E402
from clients import browser  # noqa: E402
from families import shim_leak, shim_library  # noqa: E402
from servers import go2rtc, mediamtx, oxrtc, oxrtc_probe, rust2rtc_gpl  # noqa: E402

IDS = ("HA02", "HA02W", "HA02L", "HA02K")
CLIENTS = Path(__file__).resolve().parents[1] / "clients"


def data(**keys) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 10, "cameras": {"count": 1, "profile": {}},
           "webrtc": [{"cameras": "all"}], "shim": {}}
    out.update(keys)
    return out


class Keys(unittest.TestCase):
    def refused(self, **keys) -> str:
        with self.assertRaises(scenario.ScenarioError, msg=str(keys)) as caught:
            scenario.validate(data(**keys))
        return str(caught.exception)

    def test_the_default_is_rtsptoweb(self):
        scenario.validate(data())
        self.assertEqual(shim_keys.protocol(data()), "rtsptoweb")
        self.assertEqual(shim_keys.features(data()), ["rtsptoweb-shim"])
        self.assertEqual(shim_keys.features(data(shim={"protocol": "rtsptowebrtc"})), ["rtsptowebrtc-shim"])
        no_key = data()
        del no_key["shim"]
        self.assertEqual(shim_keys.features(no_key), [])
        self.assertIsNone(shim_keys.unsupported(no_key, mediamtx.Mediamtx))

    def test_what_is_refused(self):
        self.assertIn("protocol", self.refused(shim={"protocol": "v2"}))
        self.assertIn("{protocol", self.refused(shim={"url": "x"}))
        self.assertIn("one camera", self.refused(cameras={"count": 2, "profile": {}}))
        self.assertIn("layout plain", self.refused(layout="real"))
        for key, value in (("stall", {"keyframe_ms": 500}), ("record", {}), ("hass", {}), ("rtsp", [{"cameras": "all"}])):
            self.assertIn(key, self.refused(**{key: value}))
        self.assertIn("want copy", self.refused(webrtc=[{"cameras": "all", "want": "h264"}]))

    def test_a_shim_family_needs_the_key(self):
        bad = data(family={"kind": "shim_library"}, webrtc=None)
        del bad["shim"], bad["webrtc"]
        with self.assertRaises(scenario.ScenarioError) as caught:
            scenario.validate(bad)
        self.assertIn("needs a shim", str(caught.exception))

    def test_the_four_files_load_and_say_what_they_are(self):
        for sid in IDS:
            self.assertEqual(scenario.load(sid)["id"], sid)
        self.assertEqual(shim_keys.protocol(scenario.load("HA02")), "rtsptoweb")
        self.assertEqual(shim_keys.protocol(scenario.load("HA02W")), "rtsptowebrtc")
        self.assertEqual(scenario.load("HA02L")["family"]["kind"], "shim_library")
        self.assertEqual(scenario.load("HA02K")["family"]["kind"], "shim_leak")
        self.assertEqual(scenario.load("HA02")["webrtc"][0]["cycles"], 20)
        self.assertEqual(scenario.load("HA02L")["family"]["offers"], 50)


class Contenders(unittest.TestCase):
    def setUp(self):
        probe = mock.patch.object(oxrtc_probe, "missing", return_value={})
        probe.start()
        self.addCleanup(probe.stop)

    def test_go2rtc_serves_rtsptoweb_and_not_the_older_server(self):
        self.assertIsNone(shim_keys.unsupported(data(), go2rtc.Go2rtc))
        why = shim_keys.unsupported(data(shim={"protocol": "rtsptowebrtc"}), go2rtc.Go2rtc)
        self.assertIn("unsupported by the reference", why)
        self.assertIn("POST /stream", why)

    def test_mediamtx_has_no_shim(self):
        for proto in shim_keys.PROTOCOLS:
            why = shim_keys.unsupported(data(shim={"protocol": proto}), mediamtx.Mediamtx)
            self.assertIn("unsupported by the reference", why)
            self.assertIn("no RTSPtoWeb shim in MediaMTX 1.21.3", why)

    def test_the_registry_check_is_oxrtc_only(self):
        leak = data(family={"kind": "shim_leak"})
        self.assertIsNone(shim_keys.unsupported(leak, oxrtc.Oxrtc))
        self.assertIn("no registry or cap", shim_keys.unsupported(leak, go2rtc.Go2rtc))
        self.assertIn("no RTSPtoWeb shim", shim_keys.unsupported(leak, mediamtx.Mediamtx))
        self.assertIsNone(shim_keys.unsupported(data(family={"kind": "shim_library"}), go2rtc.Go2rtc))

    def test_oxrtc_runs_both_protocols(self):
        for proto in shim_keys.PROTOCOLS:
            self.assertIsNone(shim_keys.unsupported(data(shim={"protocol": proto}), oxrtc.Oxrtc), proto)

    def test_an_adapter_with_no_shim_says_so(self):
        self.assertIn("no RTSPtoWeb shim", shim_keys.unsupported(data(), rust2rtc_gpl.Rust2rtcGpl))

    def test_a_binary_without_the_routes_has_no_run(self):
        with (mock.patch.object(oxrtc_probe, "missing", return_value={"rtsptoweb-shim": "no /stream/{id}/add yet"}),
              mock.patch.object(oxrtc.Oxrtc, "available", return_value=True)):
            self.assertEqual(shim_keys.unsupported(data(), oxrtc.Oxrtc), "no /stream/{id}/add yet")
            self.assertIsNone(shim_keys.reason(data(), oxrtc.Oxrtc))  # the tables never start a binary to ask

    def test_the_binary_is_asked_of_its_openapi_description(self):
        text = b"paths:\n  /streams:\n    get:\n  /stream/{id}/add:\n    post:\n"
        self.assertTrue(oxrtc_probe.describes_route(text, "/stream/{id}/add"))
        self.assertFalse(oxrtc_probe.describes_route(text, "/stream:"))
        self.assertTrue(oxrtc_probe.describes_route(text + b"  /stream:\n", "/stream:"))

    def test_the_registry_options_reach_oxrtcs_configuration(self):
        server = oxrtc.Oxrtc(Path("."), [], options={"rtsp_to_web_max": 200, "rtsp_to_web_idle_s": 3})
        api = server.config({"copy"})["api"]
        self.assertEqual((api["rtsp_to_web_max"], api["rtsp_to_web_idle_s"]), (200, 3))
        self.assertNotIn("rtsp_to_web_max", oxrtc.Oxrtc(Path("."), []).config({"copy"})["api"])
        self.assertEqual(oxrtc.Oxrtc(Path("."), []).config({"copy"})["streams"], {})


class Ready(unittest.TestCase):
    """go2rtc 1.9.15 opens its API several seconds before it registers `/streams` (404 until then, measured): the run waits
    for the shim's own route, not the API's."""

    def test_it_waits_for_the_shims_route_and_not_the_apis(self):
        server = mock.Mock(api_port=1)
        server.request.side_effect = [(404, b""), (404, b""), (200, b"{}")]
        self.assertTrue(shim_keys.wait_ready(server, timeout=10))
        self.assertEqual(server.request.call_count, 3)
        self.assertEqual(server.request.call_args[0], ("GET", "http://127.0.0.1:1/streams"))

    def test_a_server_that_never_registers_it_is_reported(self):
        server = mock.Mock(api_port=1)
        server.request.return_value = (404, b"")
        self.assertFalse(shim_keys.wait_ready(server, timeout=1.2))


class Spec(unittest.TestCase):
    URL = "rtsp://127.0.0.1:41000/cam1_main"

    def test_rtsptoweb_is_the_librarys_own_requests(self):
        spec = shim_keys.spec("rtsptoweb", self.URL)
        self.assertEqual(spec["streams"], "/streams")
        self.assertEqual(spec["add"], f"/stream/{shim_keys.STREAM_ID}/add")
        self.assertEqual(spec["webrtc"], f"/stream/{shim_keys.STREAM_ID}/channel/0/webrtc")
        self.assertEqual(spec["body"], {"name": shim_keys.STREAM_ID, "channels": {"0": {"name": "ch1", "url": self.URL}}})

    def test_the_older_server_is_one_post(self):
        spec = shim_keys.spec("rtsptowebrtc", self.URL)
        self.assertEqual(spec["stream"], "/stream")
        self.assertNotIn("add", spec)

    def test_the_viewer_carries_it_to_the_probe(self):
        spec = shim_keys.spec("rtsptoweb", self.URL)
        job = browser.Viewer("cam1", "u", {}, 1920, shim=spec).job()
        self.assertEqual(job["shim"], spec)
        self.assertIsNone(browser.Viewer("cam1", "u", {}, 1920).job()["shim"])

    def test_the_parts_of_the_first_frame_are_figures(self):
        figures = browser.analyze_viewer({"label": "cam1-copy-1", "attempts": [
            {"firstFrameMs": 900.0, "answerMs": 300.0, "shimSetupMs": 120.0, "offerMs": 170.0}]}, None, 40.0)
        self.assertEqual((figures["shim_setup_ms"], figures["offer_ms"]), ([120.0], [170.0]))


class Probe(unittest.TestCase):
    """The page's exchange is JavaScript: its syntax and its requests are read here, its behaviour by the smoke run."""

    def test_the_probe_and_the_offer_maker_parse(self):
        node = __import__("shutil").which("node")
        if node is None:
            self.skipTest("node is not installed")
        for name in ("whep_probe.mjs", "make_offer.mjs"):
            done = subprocess.run([node, "--check", str(CLIENTS / name)], capture_output=True, text=True, check=False)  # noqa: S603
            self.assertEqual(done.returncode, 0, done.stderr)

    def test_the_probe_asks_what_the_library_asks(self):
        text = (CLIENTS / "whep_probe.mjs").read_text(encoding="utf-8")
        for needle in ("shim.streams", "shim.add", "shim.edit", "shim.webrtc", "{ data: b64(sdp) }", "sdp64: b64(sdp)",
                       "known.channels['0'].url === shim.url"):
            self.assertIn(needle, text)


class Library(unittest.TestCase):
    def test_the_client_script_is_the_librarys_own_calls(self):
        text = (CLIENTS / "shim_library.py").read_text(encoding="utf-8")
        for needle in ("get_adaptive_client", "offer_stream_id", "list_streams", "update_stream", "delete_stream"):
            self.assertIn(needle, text)
        self.assertEqual(shim_library.library_python(), None if not __import__("os").environ.get("OXRTC_SHIM_PYTHON") else shim_library.library_python())

    def test_the_credential_goes_in_the_url_only_when_there_is_one(self):
        class S:
            username, password, api_port = "bench", "pw", 1984

        self.assertEqual(shim_library.server_url(S), "http://bench:pw@127.0.0.1:1984")
        S.username = None
        self.assertEqual(shim_library.server_url(S), "http://127.0.0.1:1984")

    def test_a_missing_library_is_a_problem_not_a_crash(self):
        record = {"family": {}}
        run = mock.Mock(fam={})
        with mock.patch.dict("os.environ", {}, clear=False):
            with mock.patch.object(shim_library, "library_python", return_value=None):
                shim_library.drive(run, None, record)
        self.assertIn("not installed", record["family"]["problem"])


class Leak(unittest.TestCase):
    def test_the_tree_cost_reads_this_process(self):
        import os

        cost = shim_leak.tree_cost(os.getpid())
        self.assertGreater(cost["rss_mb"], 1)
        self.assertGreater(cost["handles"], 0)

    def test_the_margins_are_written_in_the_record(self):
        self.assertGreater(shim_leak.LEAK_RSS_MB, 0)
        self.assertGreater(shim_leak.WARMUP, 0)


class Rows(unittest.TestCase):
    def run_of(self, family: dict | None = None, error: str | None = None) -> dict:
        run = {"status": "error" if error else "ok", "family": family or {}}
        if error:
            run["error"] = error
        return run

    def test_a_library_run_gives_its_rows(self):
        family = {"library": {"failed": 0, "time_ms_mean": 31.5, "time_ms_p95": 50.0, "time_ms_max": 61.0,
                              "management": {"list": {"ha_cam1": {}}, "update": {}, "list_after_delete": {}}},
                  "cpu_pct_core": 3.2, "rss_mb": 44.0}
        run = self.run_of(family)
        got = {label: fn for label, _u, _l, _d, fn in shim_rows.LIBRARY_ROWS}
        values = {label: shim_rows.family_value(fn)(run)[0] for label, fn in got.items()}
        self.assertEqual(values["offers the library failed (of 50)"], 0.0)
        self.assertEqual(values["list_streams shows the stream the library made (1 yes, 0 no)"], 1.0)
        self.assertEqual(values["update_stream answered (1 yes, 0 refused)"], 1.0)
        self.assertEqual(values["delete_stream left no stream listed (1 yes, 0 no)"], 1.0)

    def test_go2rtc_lists_nothing_and_refuses_update(self):
        family = {"library": {"failed": 0, "time_ms_mean": 20.0, "time_ms_p95": 30.0, "time_ms_max": 40.0,
                              "management": {"list": {}, "update": "ERR 500", "list_after_delete": {}}},
                  "cpu_pct_core": 1.0, "rss_mb": 30.0}
        values = {label: shim_rows.family_value(fn)(self.run_of(family))[0] for label, _u, _l, _d, fn in shim_rows.LIBRARY_ROWS}
        self.assertEqual(values["list_streams shows the stream the library made (1 yes, 0 no)"], 0.0)
        self.assertEqual(values["update_stream answered (1 yes, 0 refused)"], 0.0)

    def test_a_failed_run_says_why_and_a_missing_figure_says_so(self):
        value, why = shim_rows.family_value(lambda f: f["x"])(self.run_of(error="boom"))
        self.assertIsNone(value)
        self.assertIn("boom", why)
        value, why = shim_rows.family_value(lambda f: f["x"])(self.run_of({}))
        self.assertEqual((value, why), (None, "no figure"))

    def test_the_cells_of_a_contender_without_a_run_say_why(self):
        sample = {"scenario": scenario.load("HA02W")}
        by_sid = {"HA02W": {"oxrtc": [sample]}}
        cells = shim_rows.unsupported_cells(by_sid, lambda name: {"go2rtc": go2rtc.Go2rtc, "mediamtx": mediamtx.Mediamtx,
                                                                   "oxrtc": oxrtc.Oxrtc}[name],
                                            [("go2rtc", ""), ("mediamtx", ""), ("oxrtc", "")])
        self.assertEqual(set(cells["HA02W"]), {"go2rtc", "mediamtx"})
        self.assertIn("POST /stream", cells["HA02W"]["go2rtc"])

    def test_every_row_key_is_a_figure_of_the_report(self):
        import report

        keys = {m[0] for m in report.METRICS}
        for key, *_ in shim_rows.FIRST_FRAME:
            self.assertIn(key, keys | {"after_track_ms"}, key)


if __name__ == "__main__":
    unittest.main()
