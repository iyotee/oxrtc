"""Cameras pulled over WebRTC (WQ1, PLAN-F29-WEBRTCSRC.md): the scenario keys `camera_source` and `upstream`, the
source line each contender is given, the camera servers' configuration, the LAN address helper and what a run
records of it. No server and no FFmpeg is started here: the smoke scenarios ZPULL_SMOKE* do that."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import common  # noqa: E402
import pull_keys  # noqa: E402
import pull_run  # noqa: E402
import scenario  # noqa: E402
from cams.mtx_server import MediamtxCameraServer  # noqa: E402
from cams.publisher import CameraServer, stream_names  # noqa: E402
from servers import go2rtc, mediamtx, oxrtc, oxrtc_probe, rust2rtc_gpl  # noqa: E402
from servers.base import Camera, Server  # noqa: E402


def data(**keys) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 10,
           "cameras": {"count": 2, "profile": {}}, "webrtc": [{"cameras": "all"}]}
    out.update(keys)
    return out


class Keys(unittest.TestCase):
    def refused(self, **keys) -> str:
        with self.assertRaises(scenario.ScenarioError, msg=str(keys)) as caught:
            scenario.validate(data(**keys))
        return str(caught.exception)

    def test_the_cameras_are_read_over_rtsp_by_default(self):
        scenario.validate(data())
        self.assertEqual(pull_keys.source(data()), "rtsp")
        self.assertFalse(pull_keys.pulled(data()))
        self.assertEqual(pull_keys.features(data()), [])
        self.assertIsNone(pull_keys.unsupported(data(), mediamtx.Mediamtx))

    def test_every_dialect_and_upstream_that_exists(self):
        for source, upstream in (("whep", "go2rtc"), ("whep", "mediamtx"), ("ws", "go2rtc")):
            scenario.validate(data(camera_source=source, upstream=upstream))
        scenario.validate(data(camera_source="whep"))  # the upstream defaults to go2rtc
        self.assertEqual(pull_keys.upstream(data(camera_source="ws")), "go2rtc")
        self.assertEqual(pull_keys.features(data(camera_source="whep")), ["webrtc-pull"])

    def test_what_is_refused(self):
        self.assertIn("camera_source", self.refused(camera_source="rtmp"))
        self.assertIn("upstream", self.refused(camera_source="whep", upstream="ffmpeg"))
        self.assertIn("go2rtc upstream", self.refused(camera_source="ws", upstream="mediamtx"))
        self.assertIn("belongs to camera_source", self.refused(upstream="mediamtx"))
        self.assertIn("belongs to camera_source", self.refused(camera_source="rtsp", upstream="go2rtc"))
        self.assertIn("plain layout", self.refused(camera_source="whep", layout="openivr"))
        for key, value in (("stall", {"keyframe_ms": 500}), ("record", {}), ("playback", True),
                           ("rtmp", [{"cameras": "all"}]), ("family", {"kind": "hls"})):
            self.assertIn(key, self.refused(camera_source="whep", **{key: value}))
        self.assertIn("ingest", self.refused(camera_source="whep", ingest=[{"protocol": "rtmp"}]))

    def test_a_pulled_scenario_keeps_the_bounds_of_every_other(self):
        count = scenario.MAX_CAMERAS + 1
        self.assertIn("cameras.count", self.refused(camera_source="whep", cameras={"count": count, "profile": {}}))
        self.assertIn("consumers", self.refused(camera_source="whep",
                                                webrtc=[{"cameras": "all", "per_camera": scenario.MAX_VIEWERS}]))

    def test_the_session_files_are_valid_and_smoke_only(self):
        for sid in ("ZPULL_SMOKE", "ZPULL_SMOKE_MTX", "ZPULL_SMOKE_WS"):
            loaded = scenario.load(sid)
            self.assertTrue(loaded["smoke_only"], sid)
            self.assertTrue(pull_keys.pulled(loaded), sid)
            self.assertNotIn(sid, scenario.published_ids())
        self.assertEqual(pull_keys.upstream(scenario.load("ZPULL_SMOKE_MTX")), "mediamtx")
        self.assertEqual(pull_keys.source(scenario.load("ZPULL_SMOKE_WS")), "ws")


class Sources(unittest.TestCase):
    """The line each contender is given to pull camera server stream `cam1_main` with."""

    def line(self, cls, dialect, upstream, port=4321):
        return cls.pull_source(dialect, upstream, port, "cam1_main")

    def test_go2rtc_and_oxrtc_write_a_webrtc_source(self):
        for cls in (go2rtc.Go2rtc, oxrtc.Oxrtc, rust2rtc_gpl.Rust2rtcGpl):
            self.assertEqual(self.line(cls, "whep", "go2rtc"), "webrtc:http://127.0.0.1:4321/api/webrtc?src=cam1_main")
            self.assertEqual(self.line(cls, "ws", "go2rtc"), "webrtc:ws://127.0.0.1:4321/api/ws?src=cam1_main")
            self.assertEqual(self.line(cls, "whep", "mediamtx"), "webrtc:http://127.0.0.1:4321/cam1_main/whep")
            self.assertIsNone(cls.pull_unsupported("ws", "go2rtc"))
            self.assertIsNone(cls.pull_unsupported("whep", "mediamtx"))

    def test_mediamtx_writes_a_whep_source_and_has_no_websocket_dialect(self):
        self.assertEqual(self.line(mediamtx.Mediamtx, "whep", "go2rtc"), "whep://127.0.0.1:4321/api/webrtc?src=cam1_main")
        self.assertEqual(self.line(mediamtx.Mediamtx, "whep", "mediamtx"), "whep://127.0.0.1:4321/cam1_main/whep")
        self.assertIsNone(mediamtx.Mediamtx.pull_unsupported("whep", "go2rtc"))
        why = mediamtx.Mediamtx.pull_unsupported("ws", "go2rtc")
        self.assertTrue(why.startswith("unsupported by the reference"), why)
        self.assertIn("WebSocket", why)

    def test_a_contender_with_no_webrtc_source_says_so_by_name(self):
        self.assertIn("no WebRTC source", Server.pull_unsupported("whep", "go2rtc"))

    def test_the_signalling_host_is_a_parameter(self):
        self.assertEqual(go2rtc.Go2rtc.pull_source("whep", "go2rtc", 9, "x", host="10.0.0.1"),
                         "webrtc:http://10.0.0.1:9/api/webrtc?src=x")

    def test_no_run_where_the_dialect_or_the_feature_is_missing(self):
        ws = data(camera_source="ws")
        self.assertIsNone(pull_keys.unsupported(ws, go2rtc.Go2rtc))
        self.assertIn("no WebSocket dialect", pull_keys.unsupported(ws, mediamtx.Mediamtx))
        self.assertIsNone(pull_keys.unsupported(data(camera_source="whep"), mediamtx.Mediamtx))

    def test_oxrtc_has_a_run_once_its_binary_lists_the_webrtc_scheme(self):
        self.assertTrue(oxrtc_probe.lists_webrtc_source(b'["ffmpeg","http","webrtc"]'))
        self.assertFalse(oxrtc_probe.lists_webrtc_source(b'["ffmpeg","http","https","rtsp","rtsps","rtspx","stream"]'))
        self.assertFalse(oxrtc_probe.lists_webrtc_source(b"not json"))
        self.assertFalse(oxrtc_probe.lists_webrtc_source(b'{"webrtc": 1}'))


class Adapters(unittest.TestCase):
    """What each adapter writes for a pulled camera."""

    def cameras(self, cls, dialect="whep", upstream="go2rtc"):
        return [Camera(1, *(cls.pull_source(dialect, upstream, 5555, name) for name in stream_names(1)))]

    def test_go2rtc_streams_are_the_pulled_sources_without_an_rtsp_fragment(self):
        server = go2rtc.Go2rtc(Path("x"), self.cameras(go2rtc.Go2rtc))
        streams = server.config({"copy"})["streams"]
        self.assertEqual(streams["camera_1"], ["webrtc:http://127.0.0.1:5555/api/webrtc?src=cam1_main"])
        self.assertEqual(streams["camera_1_sub"], ["webrtc:http://127.0.0.1:5555/api/webrtc?src=cam1_sub"])

    def test_an_rtsp_camera_keeps_its_timeout_fragment(self):
        server = go2rtc.Go2rtc(Path("x"), [Camera(1, "rtsp://127.0.0.1:1/a", "rtsp://127.0.0.1:1/b")])
        self.assertEqual(server.config({"copy"})["streams"]["camera_1"], ["rtsp://127.0.0.1:1/a#timeout=15"])

    def test_oxrtc_writes_the_same_streams_as_go2rtc(self):
        cameras = self.cameras(oxrtc.Oxrtc, "ws")
        self.assertEqual(oxrtc.Oxrtc(Path("x"), cameras).config({"copy"})["streams"],
                         go2rtc.Go2rtc(Path("x"), cameras).config({"copy"})["streams"])

    def test_mediamtx_paths_are_whep_sources_on_demand_with_no_rtsp_transport(self):
        server = mediamtx.Mediamtx(Path("x"), self.cameras(mediamtx.Mediamtx))
        paths = server.config({"copy"})["paths"]
        self.assertEqual(paths["camera_1"], {"source": "whep://127.0.0.1:5555/api/webrtc?src=cam1_main",
                                             "sourceOnDemand": True})
        self.assertEqual(paths["camera_1_sub"]["source"], "whep://127.0.0.1:5555/api/webrtc?src=cam1_sub")

    def test_mediamtx_keeps_the_rtsp_transport_of_an_rtsp_camera(self):
        server = mediamtx.Mediamtx(Path("x"), [Camera(1, "rtsp://127.0.0.1:1/a", "rtsp://127.0.0.1:1/b")])
        self.assertEqual(server.config({"copy"})["paths"]["camera_1"]["rtspTransport"], "tcp")


class CameraServers(unittest.TestCase):
    def test_a_go2rtc_camera_server_listens_for_webrtc_on_the_given_address_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            server = CameraServer(Path(tmp), 2, host="127.0.0.1")
            config = server.config()
            self.assertEqual(config["webrtc"]["listen"], f"127.0.0.1:{server.webrtc_port}")
            self.assertNotIn("ice_servers", config["webrtc"], "the loopback camera server is the one every run had")
            self.assertEqual(server.signalling_port, server.api_port)
            self.assertEqual(server.kind, "go2rtc")

    def test_a_pulled_scenarios_camera_server_is_on_the_lan_address_with_no_stun_and_a_loopback_api(self):
        with tempfile.TemporaryDirectory() as tmp:
            server = CameraServer(Path(tmp), 1, host="127.0.0.2")
            self.assertTrue(server.config()["webrtc"]["listen"].startswith("127.0.0.2:"))
            self.assertEqual(server.config()["webrtc"]["ice_servers"], [])
            # the control API (it can start any program) and the RTSP port are never opened to the network
            self.assertTrue(server.config()["api"]["listen"].startswith("127.0.0.1:"))
            self.assertTrue(server.config()["rtsp"]["listen"].startswith("127.0.0.1:"))
            self.assertEqual(sorted(server.config()["streams"]), ["cam1_main", "cam1_sub"])

    def test_a_mediamtx_camera_server_is_the_same_role(self):
        with tempfile.TemporaryDirectory() as tmp:
            server = MediamtxCameraServer(Path(tmp), 2, host="127.0.0.2")
            config = server.config()
            self.assertEqual(sorted(config["paths"]), ["cam1_main", "cam1_sub", "cam2_main", "cam2_sub"])
            self.assertEqual(server.url("cam1_main"), f"rtsp://127.0.0.1:{server.rtsp_port}/cam1_main")
            self.assertEqual(server.signalling_port, server.webrtc_http_port)
            self.assertEqual(server.kind, "mediamtx")
            self.assertEqual(config["webrtcLocalUDPAddress"], f"127.0.0.2:{server.webrtc_port}")
            self.assertEqual(config["webrtcAdditionalHosts"], ["127.0.0.2"])
            self.assertFalse(config["webrtcIPsFromInterfaces"], "one candidate, not every interface's")
            self.assertEqual(config["webrtcICEServers2"], [])
            for key in ("apiAddress", "webrtcAddress", "rtspAddress"):
                self.assertTrue(config[key].startswith("127.0.0.1:"), key)
            for off in ("hls", "rtmp", "srt", "moq", "pprof", "metrics"):
                self.assertFalse(config[off], off)

    def test_every_listener_has_a_port_of_its_own(self):
        with tempfile.TemporaryDirectory() as tmp:
            server = MediamtxCameraServer(Path(tmp), 1)
            ports = [server.api_port, server.rtsp_port, server.webrtc_http_port, server.webrtc_port,
                     server.rtp_port, server.rtcp_port]
            self.assertEqual(len(set(ports)), len(ports))
            for port in ports:
                self.assertNotIn(port, common.FORBIDDEN_PORTS)


class Run(unittest.TestCase):
    def test_the_camera_server_of_an_rtsp_scenario_is_the_loopback_one(self):
        with tempfile.TemporaryDirectory() as tmp:
            server = pull_run.camera_server(data(), Path(tmp), 1)
            self.assertEqual((type(server), server.host), (CameraServer, "127.0.0.1"))

    def test_the_camera_server_of_a_pulled_scenario_follows_its_upstream(self):
        with tempfile.TemporaryDirectory() as tmp:
            mtx = pull_run.camera_server(data(camera_source="whep", upstream="mediamtx"), Path(tmp), 1, lan="127.0.0.2")
            self.assertEqual((type(mtx), mtx.host), (MediamtxCameraServer, "127.0.0.2"))
            g2 = pull_run.camera_server(data(camera_source="ws"), Path(tmp), 1, lan="127.0.0.2")
            self.assertEqual((type(g2), g2.host), (CameraServer, "127.0.0.2"))

    def test_no_lan_address_is_an_error_that_says_what_to_set(self):
        saved = common.os.environ.pop(common.LAN_ADDRESS_ENV, None)
        original = pull_run.lan_address
        pull_run.lan_address = lambda: None
        try:
            with self.assertRaises(pull_run.NoLanAddress) as caught:
                pull_run.camera_server(data(camera_source="whep"), Path("x"), 1)
            self.assertIn(common.LAN_ADDRESS_ENV, str(caught.exception))
        finally:
            pull_run.lan_address = original
            if saved is not None:
                common.os.environ[common.LAN_ADDRESS_ENV] = saved

    def test_each_contender_pulls_from_the_camera_servers_signalling_port(self):
        with tempfile.TemporaryDirectory() as tmp:
            mtx = pull_run.camera_server(data(camera_source="whep", upstream="mediamtx"), Path(tmp), 1, lan="127.0.0.2")
            cams = pull_run.cameras(data(camera_source="whep", upstream="mediamtx"), go2rtc.Go2rtc, mtx, 2)
            self.assertEqual([c.index for c in cams], [1, 2])
            self.assertEqual(cams[1].main_url, f"webrtc:http://127.0.0.1:{mtx.webrtc_http_port}/cam2_main/whep")
            g2 = pull_run.camera_server(data(camera_source="ws"), Path(tmp), 1, lan="127.0.0.2")
            cams = pull_run.cameras(data(camera_source="ws"), oxrtc.Oxrtc, g2, 1)
            self.assertEqual(cams[0].sub_url, f"webrtc:ws://127.0.0.1:{g2.api_port}/api/ws?src=cam1_sub")

    def test_the_record_names_the_network_and_never_the_machine(self):
        facts = pull_keys.facts(data(camera_source="whep"), "192.168.1.213", "go2rtc")
        self.assertEqual(facts["lan"], "192.168.1.x")
        self.assertNotIn("192.168.1.213", repr(facts))
        self.assertEqual(facts["signalling"], "127.0.0.1")
        self.assertIn("127.0.0.1", facts["why_lan"])
        self.assertEqual((facts["camera_source"], facts["upstream"], facts["camera_server"]),
                         ("whep", "go2rtc", "go2rtc"))


class LanAddress(unittest.TestCase):
    """common.lan_address with a fake route and fake interfaces."""

    def ask(self, route=None, interfaces=(), env=None):
        return common.lan_address(route=lambda: route, interfaces=lambda: list(interfaces), environ=env or {})

    def test_the_default_routes_interface_comes_first(self):
        self.assertEqual(self.ask("192.168.1.213", ["10.0.0.5"]), "192.168.1.213")

    def test_no_route_takes_the_first_private_interface(self):
        self.assertEqual(self.ask(None, ["127.0.0.1", "169.254.7.7", "0.0.0.0", "8.8.8.8", "10.0.0.5", "192.168.1.2"]),
                         "10.0.0.5")

    def test_a_route_to_the_loopback_or_a_link_local_address_is_not_a_lan(self):
        self.assertEqual(self.ask("127.0.0.1", ["172.21.0.1"]), "172.21.0.1")
        self.assertEqual(self.ask("169.254.1.1", ["192.168.1.2"]), "192.168.1.2")

    def test_nothing_usable_is_none(self):
        self.assertIsNone(self.ask(None, []))
        self.assertIsNone(self.ask("127.0.0.1", ["127.0.0.1", "169.254.0.2", "not an address", "::1"]))

    def test_the_environment_chooses_and_a_bad_choice_is_not_replaced(self):
        env = {common.LAN_ADDRESS_ENV: "10.9.8.7"}
        self.assertEqual(self.ask("192.168.1.213", ["10.0.0.5"], env), "10.9.8.7")
        self.assertIsNone(self.ask("192.168.1.213", ["10.0.0.5"], {common.LAN_ADDRESS_ENV: "127.0.0.1"}))
        self.assertIsNone(self.ask("192.168.1.213", ["10.0.0.5"], {common.LAN_ADDRESS_ENV: "nope"}))

    def test_the_last_octet_is_stripped_from_what_a_record_says(self):
        self.assertEqual(common.lan_label("192.168.1.213"), "192.168.1.x")
        self.assertEqual(common.lan_label("10.0.0.5"), "10.0.0.x")

    def test_this_machines_own_answer_is_usable_or_none(self):
        found = common.lan_address()
        self.assertTrue(found is None or common._usable_lan(found))

    def test_a_udp_port_free_on_a_given_address(self):
        port = common.free_udp_port("127.0.0.1")
        self.assertTrue(20000 <= port <= 60999)


if __name__ == "__main__":
    unittest.main()
