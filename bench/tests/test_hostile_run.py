"""X01: the scenario file, the driver's pure parts, the adapters' listeners and the rows."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import family_rows  # noqa: E402
import family_rows_x01  # noqa: E402
import scenario  # noqa: E402
import tables  # noqa: E402
from families import hostile, hostile_attacks as attacks  # noqa: E402
from servers import go2rtc, mediamtx, oxrtc  # noqa: E402
from servers.base import Camera  # noqa: E402


def adapter(cls, **kw):
    return cls(Path("x"), [Camera(1, "rtsp://c/main", "rtsp://c/sub")], **kw)


KINDS = {"baseline", "hold", "slow", "oversize", "burst_whep", "burst_rtsp"}
OVERSIZE = {"http_header", "rtsp_describe", "rtsp_setup", "whep_offer", "ws_message"}


class Scenario(unittest.TestCase):
    def setUp(self):
        self.data = scenario.load("X01")
        self.fam = self.data["family"]

    def test_x01_is_a_ready_family_scenario_with_its_own_driver(self):
        self.assertEqual(self.data["status"], "ready")
        self.assertEqual(self.fam["kind"], "hostile")
        self.assertTrue(callable(hostile.drive))
        self.assertTrue(hostile.SERVER_MAY_DIE)
        self.assertIn("X01", family_rows.FAMILY_SCENARIOS)

    def test_phases_are_named_once_and_start_with_the_baseline(self):
        names = [p["name"] for p in self.fam["phases"]]
        self.assertEqual(names[0], "baseline")
        self.assertEqual(len(names), len(set(names)))
        for p in self.fam["phases"]:
            self.assertIn(p["kind"], KINDS, p["name"])

    def test_every_attack_is_inside_the_harnesss_bounds(self):
        from clients import hostile as client

        for p in self.fam["phases"]:
            if p["kind"] in ("hold", "slow"):
                self.assertLessEqual(p["count"], client.MAX_CONNECTIONS, p["name"])
                self.assertLessEqual(p["hold_s"], client.MAX_SECONDS, p["name"])
                self.assertTrue(p.get("listener") or p.get("listeners"), p["name"])
            if p["kind"].startswith("burst"):
                self.assertLessEqual(p["rate"], client.MAX_RATE, p["name"])
                self.assertLessEqual(p["seconds"], client.MAX_SECONDS, p["name"])
            if p["kind"] == "oversize":
                self.assertIn(p["what"], OVERSIZE, p["name"])
                self.assertLessEqual(p["bytes"], 4 * 1024 * 1024, p["name"])
                self.assertLessEqual(p["repeat"], 20, p["name"])
            self.assertLessEqual(p.get("sources", 1), 64, p["name"])

    def test_a_connection_flood_lasts_until_the_viewer_has_played(self):
        # the viewer starts after its delay and plays viewer_s: the attack must still be on when it ends
        for p in self.fam["phases"]:
            if p["kind"] in ("hold", "slow"):
                delay = p.get("viewer_delay_s", self.fam["viewer_delay_s"])
                window = p.get("viewer_s", self.fam["viewer_s"])
                self.assertGreaterEqual(p["hold_s"], delay + window + 2, p["name"])

    def test_the_listeners_named_are_ones_an_adapter_can_have(self):
        for p in self.fam["phases"]:
            for name in p.get("listeners") or ([p["listener"]] if p.get("listener") else []):
                self.assertIn(name, {"http", "rtsp", "ice_tcp"}, p["name"])

    def test_the_whole_run_fits_the_nominal_length_and_oxrtc_runs_at_its_defaults(self):
        total = 0.0
        for p in self.fam["phases"]:
            held = p.get("hold_s", p.get("seconds", 12))
            total += self.fam["pause_s"] + max(held, p.get("viewer_delay_s", self.fam["viewer_delay_s"]) + p.get("viewer_s", self.fam["viewer_s"])) + p.get("settle_s", self.fam["settle_s"])
        self.assertLess(total, self.data["duration_s"])
        self.assertTrue(self.fam["options"]["default_limits"])
        webrtc = adapter(oxrtc.Oxrtc, options={"default_limits": True}).config({"copy"}).get("webrtc", {})
        self.assertNotIn("max_sessions", webrtc)
        self.assertEqual(adapter(oxrtc.Oxrtc).config({"copy"})["webrtc"]["max_sessions"], oxrtc.BENCH_MAX_SESSIONS)

    def test_x01_is_a_stress_scenario_outside_the_count(self):
        from scoreboard import STRESS

        self.assertIn("X01", STRESS)


class Adapters(unittest.TestCase):
    def test_go2rtc_and_oxrtc_have_an_ice_tcp_listener_on_the_webrtc_port_and_a_websocket(self):
        for cls in (go2rtc.Go2rtc, oxrtc.Oxrtc):
            a = adapter(cls)
            listeners = a.hostile_listeners()
            self.assertEqual(listeners, {"http": a.api_port, "rtsp": a.rtsp_port, "ice_tcp": a.webrtc_port})
            self.assertEqual(a.ws_path("camera_1"), "/api/ws?src=camera_1")

    def test_mediamtx_http_is_its_webrtc_listener_and_it_has_no_ice_tcp_and_no_websocket(self):
        a = adapter(mediamtx.Mediamtx)
        self.assertEqual(a.hostile_listeners(), {"http": a.webrtc_http_port, "rtsp": a.rtsp_port, "ice_tcp": None})
        self.assertIsNone(a.ws_path("camera_1"))
        self.assertIn("ice_tcp", a.hostile_unsupported)
        self.assertIn("ws", a.hostile_unsupported)
        self.assertIn(str(a.webrtc_http_port), a.whep_url("camera_1"))

    def test_mediamtx_lets_the_attacker_s_addresses_in_as_it_does_the_viewer_when_x01_asks(self):
        users = lambda a: a.config({"copy"})["authInternalUsers"][0]["ips"]  # noqa: E731
        self.assertEqual(users(adapter(mediamtx.Mediamtx)), ["127.0.0.1/32"])
        asked = adapter(mediamtx.Mediamtx, options=scenario.load("X01")["family"]["options"])
        self.assertEqual(users(asked), ["127.0.0.0/8"])

    def test_a_phase_on_a_listener_the_server_lacks_says_why(self):
        ports, why = attacks.listener_ports(adapter(mediamtx.Mediamtx), ["ice_tcp"])
        self.assertEqual(ports, {})
        self.assertIn("webrtcLocalTCPAddress", why)
        ports, why = attacks.listener_ports(adapter(go2rtc.Go2rtc), ["http", "rtsp"])
        self.assertIsNone(why)
        self.assertEqual(set(ports), {"http", "rtsp"})

    def test_an_oversized_offer_goes_to_the_listener_a_viewer_s_offer_goes_to(self):
        m = adapter(mediamtx.Mediamtx)
        ports, _ = attacks.listener_ports(m, ["http", "rtsp"])
        kind, (port, raw) = attacks.oversized_request("whep_offer", 5000, m, ports, True)
        self.assertEqual((kind, port), ("send", m.webrtc_http_port))
        self.assertTrue(raw.startswith(b"POST /camera_1/whep HTTP/1.1\r\n"))
        o = adapter(oxrtc.Oxrtc)
        ports, _ = attacks.listener_ports(o, ["http", "rtsp"])
        _, (port, raw) = attacks.oversized_request("whep_offer", 5000, o, ports, True)
        self.assertIn(b"Authorization: Basic ", raw)
        _, (port, raw) = attacks.oversized_request("whep_offer", 5000, o, ports, False)
        self.assertNotIn(b"Authorization", raw)
        kind, (port, target, headers, message) = attacks.oversized_request("ws_message", 5000, o, ports, True)
        self.assertEqual((kind, port, target), ("ws", o.api_port, "/api/ws?src=camera_1"))
        self.assertEqual(len(message), 5000)
        for what in ("rtsp_describe", "rtsp_setup"):
            _, (port, raw) = attacks.oversized_request(what, 5000, o, ports, False)
            self.assertEqual(port, o.rtsp_port)
            self.assertTrue(raw.startswith(what.split("_")[1].upper().encode()))


def probe_output(frames, first_ms=900.0, error=None):
    return {"error": error, "viewers": [{"label": "cam1", "frames": frames, "stats": [], "attempts": [{"firstFrameMs": first_ms}]}]}


class Figures(unittest.TestCase):
    def frames(self, n=100, step=40.0, stall_at=None, stall=0.0):
        out, t = [], 1000.0
        for i in range(n):
            t += step + (stall if stall_at == i else 0.0)
            out.append([t, -1, i])
        return out

    def test_a_viewer_that_plays_is_kept_and_one_that_stands_still_is_not(self):
        base = hostile.viewer_figures(probe_output(self.frames()))
        self.assertEqual(base["frames_presented"], 100)
        self.assertAlmostEqual(base["presented_fps"], 25.0, delta=0.5)
        self.assertEqual((base["first_frame_ms"], base["freezes"]), (900.0, 0))
        self.assertTrue(hostile.kept_viewer(base, base))
        frozen = hostile.viewer_figures(probe_output(self.frames(stall_at=50, stall=3000.0)))
        self.assertEqual(frozen["freezes"], 1)
        self.assertGreater(frozen["max_gap_ms"], 3000)
        self.assertFalse(hostile.kept_viewer(frozen, base))
        slow = hostile.viewer_figures(probe_output(self.frames(step=80.0)))
        self.assertFalse(hostile.kept_viewer(slow, base))
        none = hostile.viewer_figures(probe_output([], first_ms=None, error="no frame"))
        self.assertEqual((none["frames_presented"], none["first_frame_ms"], none["error"]), (0, None, "no frame"))
        self.assertFalse(hostile.kept_viewer(none, base))
        self.assertFalse(hostile.kept_viewer(base, none))

    def test_a_reader_is_kept_when_it_plays_at_the_baselines_pace(self):
        base = hostile.reader_figures([{"played": True, "packets": 1500, "lost": 0, "first_packet_ms": 120.0, "error": None}], 15.0)
        self.assertEqual(base["packets_per_s"], 100.0)
        ok = hostile.reader_figures([{"played": True, "packets": 1400, "lost": 0, "first_packet_ms": 150.0}], 15.0)
        starved = hostile.reader_figures([{"played": True, "packets": 300, "lost": 0, "first_packet_ms": 150.0}], 15.0)
        refused = hostile.reader_figures([{"played": False, "packets": 0, "error": "DESCRIBE 503"}], 15.0)
        self.assertTrue(hostile.kept_reader(ok, base))
        self.assertFalse(hostile.kept_reader(starved, base))
        self.assertFalse(hostile.kept_reader(refused, base))
        self.assertFalse(hostile.kept_reader(hostile.reader_figures([], 15.0), base))

    def test_oversized_answers_are_sorted_into_refused_taken_and_silent(self):
        rows = [{"status": 431, "ms": 10}, {"status": 431, "ms": 20}, {"status": 201, "ms": 400}, {"status": None, "ended": "eof", "ms": 5},
                {"status": None, "ended": "open", "ms": 10000}]
        out = attacks.summarize_oversized(rows, "http_header", 1 << 20)
        self.assertEqual((out["requests"], out["refused"], out["taken"], out["no_answer"]), (5, 3, 1, 1))
        self.assertEqual(out["answers"]["431"], 2)
        ws = [{"upgrade": 101, "close_code": 1009, "ended": "eof"}, {"upgrade": 101, "replied": True, "ended": "open"},
              {"upgrade": 404, "ended": "eof"}, {"upgrade": 101, "ended": "eof"}]
        out = attacks.summarize_oversized(ws, "ws_message", 1 << 20)
        self.assertEqual((out["refused"], out["taken"], out["no_answer"]), (3, 1, 0))
        self.assertEqual(out["answers"]["ws close 1009"], 1)

    def test_the_tree_keeps_the_figures_a_row_reads(self):
        out = hostile.tree({"rss_mb_mean": 50.0, "rss_mb_max": 60.0, "cpu_pct_core_mean": 3.0, "handles_max": 200, "extra": 1})
        self.assertEqual(out["rss_mb_max"], 60.0)
        self.assertNotIn("extra", out)
        self.assertIsNone(hostile.tree({})["threads_max"])


def phase(kept=True, fps=25.0, rss=(50.0, 70.0, 52.0), attack=None, **extra):
    out = {"name": "p", "kind": "hold", "alive": True, "responds": True,
           "viewer": {"kept": kept, "first_frame_ms": 900.0 if kept else None, "presented_fps": fps if kept else 0.0,
                      "max_gap_ms": 60.0 if kept else None, "window_s": 15.0},
           "reader": {"played": True, "kept": kept},
           "before": {"rss_mb_mean": rss[0]}, "during": {"rss_mb_max": rss[1], "cpu_pct_core_mean": 4.0, "handles_max": 2300, "threads_max": 30},
           "after": {"rss_mb_mean": rss[2]}, "attack": attack}
    out.update(extra)
    return out


class Rows(unittest.TestCase):
    def record(self, phases, gone=None, status="ok"):
        data = scenario.load("X01")
        return {"status": status, "scenario": data, "family": {"kind": "hostile", "phases": phases, "server_gone_after": gone}}

    def table(self, runs):
        rows = []

        def add(sid, label, unit, lower, digits, get):
            row = tables.Row("synthetic", sid, "", label, unit, lower, digits)
            for name, _ in tables.CONTENDERS:
                row.per_run[name] = [get(r) for r in runs.get(name, [])]
            rows.append(row)

        family_rows_x01.rows({"X01": runs}, add)
        return {r.label: r for r in rows}

    def test_every_phase_has_its_rows_and_the_main_one_is_the_viewer_kept(self):
        held = {"http": {"open_at_end": 128, "closed_by_server": 1872, "close_s_median_capped": 0.1}}
        phases = {"baseline": phase(kept=True, kind="baseline"),
                  "idle_http": phase(kept=True, kind="hold", attack=held)}
        rows = self.table({"oxrtc": [self.record(phases)], "go2rtc": [self.record(phases)]})
        main = rows["idle_http: the normal viewer kept being served (1 = yes)"]
        self.assertTrue(main.lower is False)
        self.assertEqual(main.per_run["oxrtc"], [(1.0, None)])
        self.assertEqual(rows["idle_http: server tree RSS, growth (largest during minus before)"].per_run["go2rtc"], [(20.0, None)])
        self.assertEqual(rows["idle_http: server tree RSS, left behind (after minus before)"].per_run["go2rtc"], [(2.0, None)])
        kept = [l for l in rows if l.startswith("idle_http: connections the server kept")]
        self.assertEqual(len(kept), 1)
        self.assertEqual(rows[kept[0]].per_run["oxrtc"], [(128.0, None)])
        self.assertNotIn("baseline: server tree CPU during", rows)

    def test_a_viewer_that_was_not_served_scores_zero_and_the_window_stands_for_its_first_picture(self):
        phases = {"baseline": phase(kind="baseline"), "idle_http": phase(kept=False, attack={"http": {"open_at_end": 256, "closed_by_server": 0, "close_s_median_capped": 30.0}})}
        rows = self.table({"oxrtc": [self.record(phases)]})
        self.assertEqual(rows["idle_http: the normal viewer kept being served (1 = yes)"].per_run["oxrtc"], [(0.0, None)])
        self.assertEqual(rows["idle_http: normal viewer's first picture (none: the window)"].per_run["oxrtc"], [(15000.0, None)])
        self.assertEqual(rows["idle_http: normal viewer's pictures a second"].per_run["oxrtc"], [(0.0, None)])

    def test_a_phase_a_server_cannot_have_is_unsupported_not_a_figure(self):
        phases = {"baseline": phase(kind="baseline"), "idle_ice_tcp": {"name": "idle_ice_tcp", "kind": "hold", "unsupported": "no ICE-TCP"}}
        rows = self.table({"mediamtx": [self.record(phases)]})
        value, why = rows["idle_ice_tcp: the normal viewer kept being served (1 = yes)"].per_run["mediamtx"][0]
        self.assertIsNone(value)
        self.assertEqual(why, "unsupported: no ICE-TCP")

    def test_a_server_that_died_is_a_row_it_loses_and_a_failed_run_is_an_error(self):
        phases = {"baseline": phase(kind="baseline"), "idle_http": phase(kept=False, alive=False, responds=False,
                                                                           attack={"http": {"open_at_end": 0, "closed_by_server": 0, "close_s_median_capped": 30.0}}),
                  "idle_http_spread": {"name": "idle_http_spread", "kind": "hold", "skipped": "the server was gone after idle_http"}}
        rows = self.table({"go2rtc": [self.record(phases, gone="idle_http"), self.record(phases, status="error")]})
        survived = rows["the server was still there after every phase (1 = yes)"].per_run["go2rtc"]
        self.assertEqual(survived[0], (0.0, None))
        self.assertIsNone(survived[1][0])
        self.assertEqual(rows["idle_http: the server answers afterwards (1 = yes)"].per_run["go2rtc"][0], (0.0, None))
        self.assertEqual(rows["idle_http_spread: the normal viewer kept being served (1 = yes)"].per_run["go2rtc"][0],
                         (None, "the server was gone after idle_http"))

    def test_bursts_and_oversized_requests_have_their_information_rows(self):
        phases = {"baseline": phase(kind="baseline"),
                  "burst_whep": phase(kind="burst_whep", attack={"accepted": 32, "refused": 568, "failed": 0}),
                  "big_http_header": phase(kind="oversize", attack={"refused": 10, "taken": 0, "no_answer": 0})}
        rows = self.table({"oxrtc": [self.record(phases)]})
        self.assertEqual(rows["burst_whep: offers accepted"].per_run["oxrtc"], [(32.0, None)])
        self.assertEqual(rows["burst_whep: offers refused"].per_run["oxrtc"], [(568.0, None)])
        self.assertEqual(rows["big_http_header: requests refused (of 10)"].per_run["oxrtc"], [(10.0, None)])
        self.assertIs(rows["burst_whep: offers accepted"].lower, tables.INFO)
        for label, row in rows.items():
            if "kept being served" in label:
                self.assertIs(row.lower, tables.HIGH)


if __name__ == "__main__":
    unittest.main()
