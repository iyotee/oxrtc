"""A Home Assistant camera as the source (HASRIG2, PLAN-N-HASS.md): the scenario keys `layout: hass` and `hass:`, what
each contender is given and why one has no run, the stand-in's command line and its launcher, what a run records.
Only the stand-in's launcher starts a process here, a stub of three lines: the smoke runs HA01 to HA03S do the rest."""

import sys
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import hass_keys  # noqa: E402
import hass_run  # noqa: E402
import pull_run  # noqa: E402
import scenario  # noqa: E402
from servers import go2rtc, mediamtx, oxrtc, oxrtc_probe, rust2rtc_gpl  # noqa: E402

IDS = ("HA01", "HA01C", "HA03", "HA03M", "HA03H", "HA03S")


def data(**keys) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 10, "layout": "hass",
           "cameras": {"count": 1, "profile": {}}, "webrtc": [{"cameras": "all"}]}
    out.update(keys)
    return out


class Keys(unittest.TestCase):
    def refused(self, **keys) -> str:
        with self.assertRaises(scenario.ScenarioError, msg=str(keys)) as caught:
            scenario.validate(data(**keys))
        return str(caught.exception)

    def test_defaults_are_the_current_protocol_in_webrtc_mode(self):
        scenario.validate(data())
        scenario.validate(data(hass={}))
        self.assertEqual(hass_keys.hass(data()), None)
        self.assertEqual((hass_keys.protocol(data()), hass_keys.mode(data())), ("current", "webrtc"))
        self.assertEqual(hass_keys.hass(data(hass={})), {"protocol": "current", "mode": "webrtc"})
        self.assertEqual(hass_keys.features(data()), ["hass-source"])

    def test_every_protocol_and_mode_that_exists(self):
        for mode in hass_keys.MODES:
            scenario.validate(data(hass={"protocol": "current", "mode": mode}))
        scenario.validate(data(hass={"protocol": "legacy", "mode": "webrtc"}))

    def test_what_is_refused(self):
        self.assertIn("protocol", self.refused(hass={"protocol": "v2"}))
        self.assertIn("mode", self.refused(hass={"mode": "rtsp"}))
        self.assertIn("{protocol", self.refused(hass={"token": "x"}))
        self.assertIn("legacy protocol has WebRTC only", self.refused(hass={"protocol": "legacy", "mode": "hls"}))
        self.assertIn("one camera", self.refused(cameras={"count": 2, "profile": {}}))
        for key, value in (("stall", {"keyframe_ms": 500}), ("record", {}), ("playback", True),
                           ("rtmp", [{"cameras": "all"}]), ("family", {"kind": "hls"})):
            self.assertIn(key, self.refused(**{key: value}))
        self.refused(camera_source="whep")  # the pulled WebRTC cameras have their own layout

    def test_the_key_belongs_to_its_layout(self):
        plain = data(hass={"protocol": "current"})
        plain["layout"] = "plain"
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(plain)
        no_key = data()
        no_key["layout"] = "plain"
        scenario.validate(no_key)
        self.assertEqual(hass_keys.features(no_key), [])
        self.assertIsNone(hass_keys.unsupported(no_key, mediamtx.Mediamtx))

    def test_the_scenario_files(self):
        shape = {"HA01": ("legacy", "webrtc"), "HA01C": ("current", "webrtc"), "HA03": ("current", "webrtc"),
                 "HA03M": ("current", "mjpeg"), "HA03H": ("current", "hls"), "HA03S": ("current", "snapshot")}
        for sid in IDS:
            loaded = scenario.load(sid)
            self.assertEqual((hass_keys.protocol(loaded), hass_keys.mode(loaded)), shape[sid], sid)
            self.assertIn(sid, scenario.published_ids())
        # a picture that is JPEG reaches a WebRTC viewer as H.264: the transcode is asked of the server
        for sid, want in (("HA03", "copy"), ("HA03H", "copy"), ("HA03M", "h264"), ("HA03S", "h264")):
            self.assertEqual(scenario.load(sid)["webrtc"][0]["want"], want, sid)


class Needs(unittest.TestCase):
    """Which step of the stand-in a scenario waits for, read in its source."""

    def tree(self, **files) -> Path:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(root, ignore_errors=True))
        for rel, text in files.items():
            path = root / rel.replace("|", "/")
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        return root

    def test_each_scenario_names_the_step_it_needs(self):
        self.assertEqual(hass_keys.needs(data()), ["provider"])
        self.assertEqual(hass_keys.needs(data(hass={"protocol": "legacy"})), ["provider", "legacy"])
        self.assertEqual(hass_keys.needs(data(hass={"mode": "mjpeg"})), ["provider", "mjpeg"])
        self.assertEqual(hass_keys.needs(data(hass={"mode": "hls"})), ["provider", "hls"])

    def test_a_stand_in_without_the_provider_says_which_step_is_missing(self):
        root = self.tree(**{"crates|hass|examples|fake_ha.rs": '"--token" => ...'})
        why = hass_keys.stand_in_lacks(data(), root)
        self.assertIn("HASAPI3", why)
        self.assertIn("provider", why)

    def test_a_stand_in_that_has_it_runs_the_scenario(self):
        root = self.tree(**{"crates|hass|examples|fake_ha.rs": '"--provider" => 1, "--legacy" => 2'})
        self.assertIsNone(hass_keys.stand_in_lacks(data(), root))
        self.assertIsNone(hass_keys.stand_in_lacks(data(hass={"protocol": "legacy"}), root))
        why = hass_keys.stand_in_lacks(data(hass={"mode": "hls"}), root)
        self.assertIn("HASAPI5", why)
        root = self.tree(**{"crates|hass|examples|fake_ha.rs": '"--provider"',
                            "crates|hass|src|fake|views.rs": "fn master_playlist() {} fn camera_proxy_stream() {}"})
        self.assertIsNone(hass_keys.stand_in_lacks(data(hass={"mode": "hls"}), root))
        self.assertIsNone(hass_keys.stand_in_lacks(data(hass={"mode": "mjpeg"}), root))

    def test_a_missing_stand_in_tree_lacks_everything(self):
        self.assertIn("HASAPI3", hass_keys.stand_in_lacks(data(), self.tree()))


class Contenders(unittest.TestCase):
    ready = mock.patch.object(hass_keys, "stand_in_lacks", return_value=None)

    def setUp(self):
        self.ready.start()
        self.addCleanup(self.ready.stop)
        self.probe = mock.patch.object(oxrtc_probe, "missing", return_value={})
        self.probe.start()
        self.addCleanup(self.probe.stop)

    def test_oxrtc_reads_both_protocols_and_every_mode(self):
        for proto, mode in (("current", "webrtc"), ("legacy", "webrtc"), ("current", "mjpeg"), ("current", "hls")):
            self.assertIsNone(hass_keys.unsupported(data(hass={"protocol": proto, "mode": mode}), oxrtc.Oxrtc), (proto, mode))

    def test_go2rtc_reads_the_legacy_protocol_only(self):
        self.assertIsNone(hass_keys.unsupported(data(hass={"protocol": "legacy"}), go2rtc.Go2rtc))
        why = hass_keys.unsupported(data(hass={"protocol": "current"}), go2rtc.Go2rtc)
        self.assertIn("unsupported by the reference", why)
        self.assertIn("camera/web_rtc_offer", why)
        self.assertIn("D126", why)

    def test_go2rtc_has_no_other_mode(self):
        why = go2rtc.Go2rtc.hass_unsupported("legacy", "mjpeg")
        self.assertIn("no such mode in go2rtc 1.9.15", why)
        self.assertIn("no such mode", go2rtc.Go2rtc.hass_unsupported("current", "hls"))  # said before the protocol

    def test_mediamtx_has_no_home_assistant_source(self):
        for proto in hass_keys.PROTOCOLS:
            why = hass_keys.unsupported(data(hass={"protocol": proto}), mediamtx.Mediamtx)
            self.assertIn("unsupported by the reference", why)
            self.assertIn("MediaMTX 1.21.3 has no Home Assistant source", why)

    def test_an_adapter_with_no_source_says_so(self):
        self.assertIn("no Home Assistant source", hass_keys.unsupported(data(), rust2rtc_gpl.Rust2rtcGpl))

    def test_a_binary_without_the_scheme_has_no_run(self):
        self.probe.stop()
        with (mock.patch.object(oxrtc_probe, "missing", return_value={"hass-source": "no hass: scheme yet"}),
              mock.patch.object(oxrtc.Oxrtc, "available", return_value=True)):
            self.assertEqual(hass_keys.unsupported(data(), oxrtc.Oxrtc), "no hass: scheme yet")
        self.probe.start()

    def test_the_stand_in_comes_first_when_nothing_else_is_missing(self):
        self.ready.stop()
        try:
            with mock.patch.object(hass_keys, "stand_in_lacks", return_value="no provider yet"):
                self.assertEqual(hass_keys.unsupported(data(), oxrtc.Oxrtc), "no provider yet")
        finally:
            self.ready.start()

    def test_the_scheme_is_asked_of_the_schemes_list(self):
        self.assertTrue(oxrtc_probe.lists_scheme(b'["rtsp", "hass"]', "hass"))
        self.assertFalse(oxrtc_probe.lists_scheme(b'["rtsp"]', "hass"))
        self.assertFalse(oxrtc_probe.lists_scheme(b"not json", "hass"))
        self.assertTrue(oxrtc_probe.lists_webrtc_source(b'["webrtc"]'))

    def test_the_layout_is_known_to_the_two_adapters_that_have_a_source(self):
        self.assertIn("hass", go2rtc.Go2rtc.layouts)
        self.assertIn("hass", oxrtc.Oxrtc.layouts)


class Sources(unittest.TestCase):
    URL = "hass://127.0.0.1:40123?entity_id=camera.cam1&token=t0k"

    def test_oxrtc_names_its_mode_and_go2rtc_does_not(self):
        self.assertEqual(oxrtc.Oxrtc.hass_source(self.URL, "mjpeg"), self.URL + "#mode=mjpeg")
        self.assertEqual(go2rtc.Go2rtc.hass_source(self.URL, "webrtc"), self.URL)

    def test_go2rtc_writes_a_hass_source_as_it_is(self):
        self.assertEqual(go2rtc.Go2rtc.source_line(self.URL), self.URL)
        self.assertTrue(go2rtc.Go2rtc.source_line("rtsp://127.0.0.1:1/x").endswith("#timeout=15"))

    def test_the_stream_is_the_adapters_source(self):
        stand_in = hass_run.StandIn(Path("."), "current", "http://127.0.0.1:1", "cam1_main", exe="x")
        stand_in.address, stand_in.token = "127.0.0.1:40123", "t0k"
        cams = hass_run.cameras(data(hass={"mode": "hls"}), oxrtc.Oxrtc, stand_in)
        self.assertEqual([(c.index, c.main_url, c.sub_url) for c in cams], [(1, self.URL + "#mode=hls", None)])
        cams = hass_run.cameras(data(hass={"protocol": "legacy"}), go2rtc.Go2rtc, stand_in)
        self.assertEqual(cams[0].main_url, self.URL)

    def test_the_stands_in_camera_is_the_one_entity(self):
        self.assertEqual(hass_keys.ENTITY, "camera.cam1")


class Launcher(unittest.TestCase):
    def test_the_command_line(self):
        out = hass_run.argv(["fake_ha"], "T", "current", "http://127.0.0.1:1", "cam1_main")
        self.assertEqual(out, ["fake_ha", "--token", "T", "--provider", "http://127.0.0.1:1", "--stream", "cam1_main"])
        self.assertEqual(hass_run.argv(["fake_ha"], "T", "legacy", "u", "s")[-1], "--legacy")
        self.assertEqual(hass_run.argv(["py", "stub.py"], "T", "current", "u", "s")[:2], ["py", "stub.py"])

    def test_the_address_lines(self):
        self.assertIsNone(hass_run.parse_address(""))
        self.assertIsNone(hass_run.parse_address("url=http://127.0.0.1:5\n"))
        self.assertEqual(hass_run.parse_address("noise\nurl=http://127.0.0.1:5\ntoken=abc=\n"),
                         ("http://127.0.0.1:5", "abc="))
        self.assertEqual(hass_run.host_port("http://127.0.0.1:5"), "127.0.0.1:5")
        self.assertEqual(hass_run.host_port("ws://127.0.0.1:5/api/websocket"), "127.0.0.1:5")

    def test_a_missing_binary_says_how_to_build_it(self):
        with mock.patch.object(hass_run, "binary", return_value=None):
            stand_in = hass_run.StandIn(Path(tempfile.mkdtemp()), "current", "u", "s")
        with self.assertRaises(hass_run.StandInMissing) as caught:
            stand_in.start()
        self.assertIn("--features fake", str(caught.exception))

    def test_a_stand_in_that_prints_nothing_is_an_error_with_its_output(self):
        work = Path(tempfile.mkdtemp())
        stub = work / "stub.py"
        stub.write_text("import sys\nprint('boom', flush=True)\n", encoding="utf-8")
        stand_in = hass_run.StandIn(work, "current", "u", "s", exe=[sys.executable, str(stub)])
        with mock.patch.object(hass_run, "START_S", 3.0), self.assertRaises(RuntimeError) as caught:
            stand_in.start()
        self.assertIn("boom", str(caught.exception))

    def test_it_starts_serves_until_its_input_closes_and_stops(self):
        work = Path(tempfile.mkdtemp())
        stub = work / "stub.py"
        stub.write_text(textwrap.dedent("""\
            import sys
            args = sys.argv[1:]
            token = args[args.index("--token") + 1]
            print("url=http://127.0.0.1:40123", flush=True)
            print("token=" + token, flush=True)
            sys.stdin.read()
            """), encoding="utf-8")
        stand_in = hass_run.StandIn(work, "legacy", "http://127.0.0.1:1", "cam1_main", exe=[sys.executable, str(stub)])
        stand_in.start()
        try:
            self.assertEqual(stand_in.address, "127.0.0.1:40123")
            self.assertTrue(stand_in.token.startswith("bench-"))
            self.assertEqual(stand_in.source(), f"hass://127.0.0.1:40123?entity_id=camera.cam1&token={stand_in.token}")
            self.assertTrue(stand_in.child.alive())
            self.assertIn("--legacy", stand_in.child.argv)
        finally:
            stand_in.stop()
        self.assertFalse(stand_in.child.alive())
        stand_in.stop()  # idempotent

    def test_each_run_has_a_token_of_its_own(self):
        a = hass_run.StandIn(Path("."), "current", "u", "s", exe="x")
        b = hass_run.StandIn(Path("."), "current", "u", "s", exe="x")
        self.assertNotEqual(a.token, b.token)


class Record(unittest.TestCase):
    def test_the_legacy_run_says_it_is_an_emulation(self):
        stand_in = hass_run.StandIn(Path("."), "legacy", "u", "s", exe="x")
        facts = hass_run.facts(data(hass={"protocol": "legacy"}), stand_in, "go2rtc")
        self.assertEqual(facts["protocol"], "legacy")
        self.assertEqual(facts["emulation"], "Home Assistant up to 2024.10 emulated: no current Home Assistant "
                                             "speaks go2rtc's protocol")
        self.assertEqual(facts["provider"], "go2rtc")

    def test_the_record_never_holds_the_token_or_an_address(self):
        stand_in = hass_run.StandIn(Path("."), "current", "http://127.0.0.1:9", "s", exe="x")
        stand_in.address, stand_in.token = "127.0.0.1:40123", "secret-token"
        text = repr(hass_run.facts(data(), stand_in, "go2rtc"))
        self.assertNotIn("secret-token", text)
        self.assertNotIn("40123", text)
        self.assertNotIn("current Home Assistant speaks go2rtc", text)


class CameraServer(unittest.TestCase):
    def test_a_hass_run_has_the_lan_camera_server_of_a_pulled_one(self):
        server = pull_run.camera_server(data(), Path(tempfile.mkdtemp()), 1, lan="127.0.0.2")
        self.assertEqual(server.host, "127.0.0.2")
        plain = data()
        plain["layout"] = "plain"
        plain.pop("hass", None)
        self.assertEqual(pull_run.camera_server(plain, Path(tempfile.mkdtemp()), 1).host, "127.0.0.1")


if __name__ == "__main__":
    unittest.main()
