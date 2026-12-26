"""The ONVIF scenarios OV01, OV02, OV03 (OVD3, PLAN-F18-ONVIF.md): their keys, what each contender is given and why one has no
run, what the drivers measure on a fixture, and the rows of the tables. Everything runs on loopback or the Hyper-V
interface; nothing is probed on a LAN and no server under test is started (the smoke runs do that, never reported)."""

import copy
import os
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import onvif_keys  # noqa: E402
import onvif_rows  # noqa: E402
import onvif_run  # noqa: E402
import scenario  # noqa: E402
from cams import onvif_wsd as wsd  # noqa: E402
from cams.onvif_camera import Fixture, Quirks  # noqa: E402
from families import onvif_device, onvif_discovery  # noqa: E402
from servers import go2rtc, mediamtx, oxrtc, oxrtc_probe  # noqa: E402

IDS = ("OV01", "OV02", "OV03")
KINDS = {"OV01": "onvif_source", "OV02": "onvif_device", "OV03": "onvif_discovery"}


def data(kind="onvif_source", **onvif) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 10,
           "cameras": {"count": 1, "profile": {}}, "family": {"kind": kind, "calibrate": []}}
    if onvif:
        out["onvif"] = onvif
    return out


class Keys(unittest.TestCase):
    def refused(self, kind="onvif_source", **onvif) -> str:
        with self.assertRaises(scenario.ScenarioError, msg=str(onvif)) as caught:
            scenario.validate(data(kind, **onvif))
        return str(caught.exception)

    def test_the_three_scenarios_are_published_and_valid(self):
        for sid in IDS:
            loaded = scenario.load(sid)
            self.assertIn(sid, scenario.published_ids())
            self.assertEqual(onvif_keys.kind(loaded), KINDS[sid])
            self.assertEqual(onvif_keys.features(loaded), [onvif_keys.FEATURES[KINDS[sid]]])

    def test_the_defaults_are_the_plans_sizes(self):
        self.assertEqual(onvif_keys.settings(data())["sizes"], [1, 16, 64])
        self.assertEqual(onvif_keys.settings(data("onvif_device"))["concurrency"], [1, 16, 128])
        self.assertEqual(onvif_keys.settings(data("onvif_device"))["streams"], [1, 64, 256])
        self.assertEqual(onvif_keys.settings(data("onvif_discovery"))["devices"], [1, 10, 50])
        self.assertEqual(onvif_keys.settings({"family": {"kind": "hls"}}), {})

    def test_what_is_refused(self):
        self.assertIn("belongs to the family kinds", self._plain(onvif={}))
        self.assertIn("keys", self.refused(sizes=[1], streams=[1]))
        self.assertIn("1..64", self.refused(sizes=[65]))
        self.assertIn("1..64", self.refused(sizes=[0]))
        self.assertIn("non-empty list", self.refused(sizes=[]))
        self.assertIn("non-empty list", self.refused(sizes=[True]))
        self.assertIn("onvif.auth", self.refused(auth="ntlm"))
        self.assertIn("recovery", self.refused(recovery="yes"))
        self.assertIn("1..256", self.refused("onvif_device", concurrency=[257]))
        self.assertIn("seconds", self.refused("onvif_device", seconds=0))
        self.assertIn("1..50", self.refused("onvif_discovery", devices=[51]))
        self.assertIn("flood", self.refused("onvif_discovery", flood={"seconds": 1}))
        self.assertIn("one camera", self._two_cameras())

    def _plain(self, **keys) -> str:
        plain = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 10,
                 "cameras": {"count": 1, "profile": {}}, "family": {"kind": "start"}, **keys}
        with self.assertRaises(scenario.ScenarioError) as caught:
            scenario.validate(plain)
        return str(caught.exception)

    def _two_cameras(self) -> str:
        two = data()
        two["cameras"]["count"] = 2
        with self.assertRaises(scenario.ScenarioError) as caught:
            scenario.validate(two)
        return str(caught.exception)

    def test_a_valid_scenario_with_every_key_passes(self):
        scenario.validate(data(sizes=[1, 2], readers=4, settle_s=0, measure_s=1, auth="digest", recovery=False))
        scenario.validate(data("onvif_device", streams=[1], concurrency=[1, 2], seconds=1, auth="none"))
        scenario.validate(data("onvif_discovery", devices=[1], flood={"seconds": 1, "rate": 5}))


class Contenders(unittest.TestCase):
    def test_mediamtx_has_no_onvif_and_says_so_as_the_reference(self):
        for sid in IDS:
            why = onvif_keys.unsupported(scenario.load(sid), mediamtx.Mediamtx)
            self.assertIn("unsupported by the reference", why)
            self.assertIn("no ONVIF", why)

    def test_go2rtc_has_every_row(self):
        for sid in IDS:
            self.assertIsNone(onvif_keys.unsupported(scenario.load(sid), go2rtc.Go2rtc))

    def test_oxrtc_is_asked_of_the_binary_and_the_discovery_needs_the_pin(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertIn("pin", onvif_keys.pinning_lacks(root))
            (root / "crates/api/src").mkdir(parents=True)
            (root / "crates/api/src/config.rs").write_text("pub struct Config { pub api: Api }", encoding="utf-8")
            self.assertIn("pin", onvif_keys.pinning_lacks(root))
            (root / "crates/api/src/config_wsd.rs").write_text("pub struct Config { pub wsd: Wsd } // wsd.interfaces", encoding="utf-8")
            self.assertIsNone(onvif_keys.pinning_lacks(root))

    def test_a_missing_feature_is_that_contenders_reason(self):
        class Lacking(go2rtc.Go2rtc):
            name = "oxrtc"

            @classmethod
            def lacks(cls, feature):
                return f"no {feature} yet" if feature == "onvif-source" else None

        self.assertEqual(onvif_keys.unsupported(scenario.load("OV01"), Lacking), "no onvif-source yet")
        self.assertIsNone(onvif_keys.unsupported(scenario.load("OV02"), Lacking))
        self.assertIsNone(onvif_keys.unsupported({"family": {"kind": "start"}}, Lacking))

    def test_the_probe_reads_the_openapi_description_of_the_binary(self):
        text = b"paths:\n  /api/streams:\n    get:\n  /onvif/{rest}:\n    post:\n  /api/onvif:\n"
        self.assertTrue(oxrtc_probe.describes_route(text, "/onvif/"))
        self.assertTrue(oxrtc_probe.describes_route(text, "/api/onvif"))
        self.assertFalse(oxrtc_probe.describes_route(b"paths:\n  /api/streams:\n", "/api/onvif"))
        self.assertFalse(oxrtc_probe.describes_route(b"  /api/onvif/x:\n    get:\n", "/api/onvifx"))

    def test_go2rtc_writes_an_onvif_source_as_it_is(self):
        line = "onvif://user:pass@127.0.0.1:80"
        self.assertEqual(go2rtc.Go2rtc.source_line(line), line)
        self.assertTrue(go2rtc.Go2rtc.source_line("rtsp://h/x").endswith("#timeout=15"))

    def test_oxrtc_pins_discovery_and_its_responder_to_the_interface_asked(self):
        with tempfile.TemporaryDirectory() as tmp:
            server = oxrtc.Oxrtc(Path(tmp), [], options={"onvif_iface": "172.0.0.1", "onvif_responder": 4321})
            config = server.config({"copy"})
            self.assertEqual(config["wsd"], {"interfaces": ["172.0.0.1"]})
            self.assertEqual(config["onvif"]["listen"], "172.0.0.1:4321")
            self.assertEqual(config["onvif"]["discovery"], {"enabled": True, "interfaces": ["172.0.0.1"], "hello": False})
            plain = oxrtc.Oxrtc(Path(tmp), [], options={}).config({"copy"})
            self.assertNotIn("wsd", plain)
            self.assertNotIn("onvif", plain)

    def test_the_device_and_discovery_addresses_are_on_the_api_port(self):
        with tempfile.TemporaryDirectory() as tmp:
            server = go2rtc.Go2rtc(Path(tmp), [])
            self.assertEqual(server.onvif_device_url(), f"http://127.0.0.1:{server.api_port}/onvif/device_service")
            self.assertEqual(server.onvif_discovery_url(), f"http://127.0.0.1:{server.api_port}/api/onvif")


class Shared(unittest.TestCase):
    def test_the_run_is_scaled_to_its_duration_and_never_under_the_floor(self):
        run = SimpleNamespace(duration=20, data={"duration_s": 360})
        self.assertAlmostEqual(onvif_run.scale(run), 20 / 360)
        self.assertEqual(onvif_run.seconds(run, 30, 3.0), 3.0)
        self.assertEqual(onvif_run.seconds(SimpleNamespace(duration=720, data={"duration_s": 360}), 30), 30)

    def test_a_discovery_answer_is_read_in_go2rtcs_shape_and_in_any_other(self):
        body = (b'{"sources":[{"name":"h:80","url":"onvif://u:p@172.1.1.1:80","info":"x"},{"url":"onvif://172.1.1.2:81"},{}]}')
        got = onvif_run.discovered(body)
        self.assertEqual([(g["host"], g["port"]) for g in got], [("172.1.1.1", 80), ("172.1.1.2", 81), (None, None)])
        self.assertEqual(got[0]["url"], "<redacted>", "a credential in an address is never kept")
        self.assertEqual(len(onvif_run.discovered(b'{"devices":[{"xaddr":"http://1.2.3.4:5/onvif/device_service"}]}')), 1)
        self.assertEqual(onvif_run.discovered(b"not json"), [])
        self.assertEqual(onvif_run.discovered(b"[]"), [])

    def test_discovery_is_judged_by_the_address_a_client_can_reach(self):
        found = [{"host": "172.1.1.1", "port": 10}, {"host": "172.1.1.1", "port": 10},
                 {"host": "0.0.0.0", "port": 11}, {"host": "10.9.9.9", "port": 99}]
        got = onvif_run.judge(found, "172.1.1.1", [10, 11, 12])
        self.assertEqual(got, {"listed": 4, "found": 1, "wrong": 1, "foreign": 1, "missing": 2, "duplicates": 1})

    def test_the_spread_counts_what_never_came(self):
        got = onvif_run.spread([10.0, None, 30.0, 20.0])
        self.assertEqual((got["n"], got["missing"], got["median"], got["max"]), (4, 1, 20.0, 30.0))
        self.assertEqual(onvif_run.spread([None])["median"], None)

    def test_the_fixture_source_carries_its_credential_and_its_port(self):
        fx = Fixture(1, 1, quirks=Quirks(auth="wsse")).start()
        self.addCleanup(fx.stop)
        url = onvif_run.source_url(fx)
        self.assertEqual(url, f"onvif://bench:{fx.password}@127.0.0.1:{fx.devices[0].port}")


class Drivers(unittest.TestCase):
    def test_the_device_load_is_measured_against_a_fixture_standing_in_for_the_server(self):
        fx = Fixture(1, 3, quirks=Quirks(auth="wsse")).start()
        self.addCleanup(fx.stop)
        dev = fx.devices[0]
        server = SimpleNamespace(api_port=dev.port, pid=os.getpid(), username="bench", password=fx.password,
                                 stream_uri_ends_in_token=False)
        with tempfile.TemporaryDirectory() as tmp:
            run = SimpleNamespace(duration=10, data={"duration_s": 10}, dir=Path(tmp))
            cell = onvif_device.load_cell(run, server, 3, 2, {"seconds": 1.0})
        self.assertGreater(cell["requests"], 5)
        self.assertEqual(cell["errors"], {})
        self.assertEqual(cell["correctness_failures"], 0)
        self.assertIn("cpu_pct_core", cell)
        self.assertNotIn("histogram", cell)

    def test_a_probe_flood_is_counted_by_the_answers_that_relate_to_it(self):
        try:
            iface = wsd.interface_address()
        except wsd.NoInterface:
            self.skipTest("no Hyper-V interface here")
        fx = Fixture(2, 1, quirks=Quirks(auth="wsse"), host="127.0.0.1").start()
        self.addCleanup(fx.stop)
        try:
            responder = wsd.Responder(fx.devices, iface, jitter_ms=10).start()
        except OSError as err:
            self.skipTest(f"cannot join the group on {iface}: {err}")
        self.addCleanup(responder.stop)
        got = onvif_discovery.flood(iface, 1.0, 10.0, 1.0)
        self.assertGreaterEqual(got["probes_sent"], 8)
        self.assertGreaterEqual(got["answers"], 8, "every Probe is answered by both devices")
        self.assertGreaterEqual(responder.answers, got["answers"])


class Rows(unittest.TestCase):
    def collect(self, syn):
        rows = []
        onvif_rows.rows(syn, lambda sid, label, unit, lower, digits, get: rows.append((sid, label, get)))
        return rows

    def run_of(self, sid, family, **extra):
        scen = scenario.load(sid)
        return {"scenario": scen, "status": "ok", "family": family, **extra}

    def test_source_rows_read_each_size_and_a_failed_size_says_why(self):
        cell = {"sources": 1, "cold": {"first_frame_ms": {"median": 900.0, "p95": 950.0, "max": 960.0, "missing": 0},
                                       "calls_per_source": 3.0, "connections_per_source": 1.0},
                "idle": {"cpu_pct_core": 0.5, "rss_mb": 30.0}, "reading": {"cpu_pct_core": 2.0, "rss_mb": 33.0},
                "recovery": {"recovery_ms": 1500.0, "soap_calls": 3}}
        family = {"sizes": {"1": cell, "16": {"sources": 16, "problem": "no source produced a picture"}}}
        syn = {"OV01": {"oxrtc": [self.run_of("OV01", family)]}}
        rows = {label: get(syn["OV01"]["oxrtc"][0]) for _, label, get in self.collect(syn)}
        self.assertEqual(rows["1 source: first keyframe, median (all requested at once)"], (900.0, None))
        self.assertEqual(rows["1 source: SOAP calls the camera counted, a source"], (3.0, None))
        self.assertEqual(rows["1 source: recovery after the camera restarts (a new reader's first keyframe)"], (1500.0, None))
        value, why = rows["16 sources: first keyframe, median (all requested at once)"]
        self.assertIsNone(value)
        self.assertIn("no source produced a picture", why)
        self.assertEqual(rows["64 sources: idle server tree RSS"][1], "this size was not run")

    def test_device_rows_total_the_errors_and_carry_the_gate(self):
        load = {"rps": 900.0, "p50_ms": 1.0, "p99_ms": 4.0, "errors": {"reset": 2, "timeout": 1}, "correctness_failures": 5,
                "cpu_pct_core": 40.0, "rss_mb": 50.0}
        family = {"sizes": {"1": {"streams": 1, "idle": {"rss_mb": 20.0}, "rss_growth_mb": 3.0, "loads": {"1": load}}}}
        syn = {"OV02": {"go2rtc": [self.run_of("OV02", family)]}}
        got = {label: get(syn["OV02"]["go2rtc"][0]) for _, label, get in self.collect(syn)}
        self.assertEqual(got["1 stream, 1 in flight: errors"], (3.0, None))
        self.assertEqual(got["1 stream, 1 in flight: wrong answers (correctness gate)"], (5.0, None))
        self.assertEqual(got["1 stream, 1 in flight: requests a second"], (900.0, None))
        self.assertEqual(got["1 stream: memory the load left behind (after minus idle)"], (3.0, None))

    def test_discovery_rows_say_when_the_contender_has_no_responder(self):
        family = {"sizes": {"1": {"devices": 1, "answer_ms": 5001.0, "found": 0, "wrong": 1, "missing": 1, "duplicates": 0,
                                  "foreign": 2}},
                  "responder": {"unsupported": "go2rtc has no WS-Discovery responder (measured: no socket on port 3702)"}}
        syn = {"OV03": {"go2rtc": [self.run_of("OV03", family)]}}
        got = {label: get(syn["OV03"]["go2rtc"][0]) for _, label, get in self.collect(syn)}
        self.assertEqual(got["1 device: time to the answer"], (5001.0, None))
        self.assertEqual(got["1 device: entries with a wrong address"], (1.0, None))
        value, why = got["responder: Probes answered a second, under a flood"]
        self.assertIsNone(value)
        self.assertTrue(why.startswith("unsupported: go2rtc has no WS-Discovery responder"))

    def test_an_errored_run_has_no_figures_and_says_why(self):
        syn = {"OV02": {"oxrtc": [{"scenario": scenario.load("OV02"), "status": "error", "error": "boom", "family": {}}]}}
        for _, _, get in self.collect(syn):
            value, why = get(syn["OV02"]["oxrtc"][0])
            self.assertIsNone(value)
            self.assertTrue(why)

    def test_the_rows_are_registered_with_the_family_tables(self):
        import family_rows

        self.assertTrue(set(IDS) <= set(family_rows.FAMILY_SCENARIOS))
        syn = {"OV03": {"go2rtc": [self.run_of("OV03", {"sizes": {}})]}}
        labels = [r.label for r in family_rows.rows_families(copy.deepcopy(syn)) if r.scenario == "OV03"]
        self.assertIn("1 device: time to the answer", labels)


if __name__ == "__main__":
    unittest.main()
