"""The harness piece of R03 (NT2): one WebRTC viewer behind netem, the others not.

Checked without Linux and without a lab: the `netem` scenario key, the netem arguments built from it, that the
shaping can only ever target loopback and the lab's own network and never a real interface (the Python side
holds no tc/ip/nft command and passes no device; lab.sh's every `tc` line names one of its two `oxn-` ends),
how the viewers are split and their answers merged, the command that runs the shaped viewer's browser inside the
namespace, and the servers' configuration in the lab. The live cycle (the lab up, a probe inside it) is
bench/tests/test_netem_lab.py's and the R03 smoke run's (NT3).

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import ast
import re
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import netem_keys  # noqa: E402
import netem_lab  # noqa: E402
import scenario  # noqa: E402
from clients.browser import BrowserProbe  # noqa: E402
from servers import go2rtc, mediamtx, oxrtc  # noqa: E402
from servers.base import Camera  # noqa: E402

BENCH = Path(__file__).resolve().parents[1]
CAMERAS = [Camera(1, "rtsp://127.0.0.1:1/a", None)]


def data(**keys) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "needs-linux", "reason": "linux", "duration_s": 10,
           "cameras": {"count": 1, "profile": {}}, "webrtc": [{"cameras": "all", "per_camera": 4}],
           "netem": {"viewer": 1, "delay_ms": 300, "loss_pct": 2}}
    out.update(keys)
    return out


class Keys(unittest.TestCase):
    def refused(self, **keys) -> str:
        with self.assertRaises(scenario.ScenarioError, msg=str(keys)) as caught:
            scenario.validate(data(**keys))
        return str(caught.exception)

    def test_r03_is_one_shaped_viewer_of_four_at_two_percent_and_300_ms(self) -> None:
        r03 = scenario.load("R03")
        self.assertEqual(r03["status"], "needs-linux")  # skipped off Linux: run.py main()
        spec = scenario.netem(r03)
        self.assertEqual((spec["viewer"], spec["delay_ms"], spec["loss_pct"]), (1, 300, 2))
        self.assertEqual(r03["webrtc"][0]["per_camera"], 4)
        self.assertEqual(netem_lab.netem_args(spec), ["delay", "300ms", "loss", "2%"])

    def test_no_netem_key_is_no_shaping(self) -> None:
        plain = data()
        del plain["netem"]
        scenario.validate(plain)
        self.assertIsNone(scenario.netem(plain))

    def test_bad_figures_are_refused(self) -> None:
        for bad in ({"delay_ms": 300}, {"loss_pct": 2}, {"delay_ms": 0, "loss_pct": 0},
                    {"delay_ms": -1, "loss_pct": 2}, {"delay_ms": 300, "loss_pct": 100},
                    {"delay_ms": 30000, "loss_pct": 2}, {"delay_ms": 300, "loss_pct": 2, "viewer": 0},
                    {"delay_ms": 300, "loss_pct": 2, "viewer": 5}, {"delay_ms": 300, "loss_pct": 2, "dev": "eth0"},
                    {"delay_ms": 300, "loss_pct": 2, "rate_kbit": 1}, {"delay_ms": True, "loss_pct": 2},
                    {"delay_ms": "300", "loss_pct": 2}):
            self.refused(netem=bad)
        self.refused(netem="loss 2%")

    def test_a_scenario_needs_a_viewer_to_shape_and_one_to_leave_alone(self) -> None:
        self.assertIn("none", self.refused(webrtc=[]))
        self.assertIn("second", self.refused(webrtc=[{"cameras": "all", "per_camera": 1}]))

    def test_the_real_layout_has_no_netem(self) -> None:
        self.assertIn("real", self.refused(layout="real", cameras={"count": 1, "ids": [1]}))


class Arguments(unittest.TestCase):
    def test_jitter_and_rate_follow_the_delay(self) -> None:
        spec = {"delay_ms": 40, "jitter_ms": 10, "loss_pct": 0.5, "rate_kbit": 2000}
        self.assertEqual(netem_lab.netem_args(spec), ["delay", "40ms", "10ms", "loss", "0.5%", "rate", "2000kbit"])

    def test_only_netem_words_and_numbers_are_ever_produced(self) -> None:
        allowed = re.compile(r"^(delay|loss|rate|\d+(\.\d+)?(ms|%|kbit))$")
        spec = {"delay_ms": 1999, "jitter_ms": 499, "loss_pct": 29.5, "rate_kbit": 64}
        for arg in netem_lab.netem_args(spec):
            self.assertRegex(arg, allowed)

    def test_nothing_to_shape_is_refused(self) -> None:
        with self.assertRaises(netem_lab.LabError):
            netem_lab.netem_args({"delay_ms": 0, "loss_pct": 0})


class Targets(unittest.TestCase):
    def test_loopback_and_the_lab_network_pass(self) -> None:
        for url in ("http://127.0.0.1:1984/api/webrtc?src=a", "http://10.77.0.1:8889/x/whep",
                    "http://10.77.0.2/x", "http://[::1]:80/"):
            self.assertEqual(netem_lab.check_target(url), url)

    def test_a_real_address_or_a_name_is_refused(self) -> None:
        for url in ("http://192.168.1.20:1984/", "http://10.77.0.4/", "http://10.0.0.1/", "http://example.org/",
                    "http://localhost:1984/", "http://172.17.0.1:80/", "http://0.0.0.0:80/", "file:///x"):
            with self.assertRaises(netem_lab.LabError, msg=url):
                netem_lab.check_target(url)

    def test_the_lab_addresses_are_lab_sh_s(self) -> None:
        text = (BENCH / "netem" / "lab.sh").read_text(encoding="utf-8")
        for var, value in (("ADDR_S", netem_lab.SERVER_ADDR), ("ADDR_V", netem_lab.VIEWER_ADDR),
                           ("PREFIX", str(netem_lab.LAB_NET.prefixlen))):
            self.assertRegex(text, re.compile(rf"^{var}={re.escape(value)}\s*$", re.M), var)

    def test_every_address_in_the_harness_is_loopback_or_the_lab(self) -> None:
        # The module's own source holds no other IPv4 address than the lab's and loopback.
        for name in ("netem_lab.py", "netem_keys.py"):
            for found in re.findall(r"\b\d{1,3}(?:\.\d{1,3}){3}\b", (BENCH / name).read_text(encoding="utf-8")):
                self.assertTrue(netem_lab.is_lab_or_loopback(found), f"{name}: {found}")


class NeverARealInterface(unittest.TestCase):
    """The shaping is lab.sh's alone, and lab.sh's is the two `oxn-` ends."""

    def test_the_harness_runs_no_network_tool_of_its_own(self) -> None:
        tree = ast.parse((BENCH / "netem_lab.py").read_text(encoding="utf-8"))
        strings = {n.value for n in ast.walk(tree) if isinstance(n, ast.Constant) and isinstance(n.value, str)}
        for tool in ("tc", "ip", "nft", "iptables", "ifconfig", "sysctl", "netns", "qdisc", "dev", "eth0", "lo"):
            self.assertNotIn(tool, strings, tool)

    def test_every_command_goes_through_lab_sh(self) -> None:
        calls = []

        def fake(argv, **_):
            calls.append(argv)
            return SimpleNamespace(returncode=0, stdout="", stderr="")

        lab = netem_lab.Lab({"delay_ms": 300, "loss_pct": 2}, run=fake)
        lab.up = True
        lab.sh("shape", *lab.args)
        lab.sh("down")
        self.assertTrue(calls)
        for argv in calls:
            self.assertEqual(argv[:2], ["bash", str(netem_lab.LAB_SH)])
        self.assertEqual(calls[0][2:], ["shape", "delay", "300ms", "loss", "2%"])

    def test_lab_sh_shapes_only_its_own_two_ends(self) -> None:
        lines = (BENCH / "netem" / "lab.sh").read_text(encoding="utf-8").splitlines()
        shaping = [ln for ln in lines if re.search(r"\btc qdisc (replace|add) dev\b", ln) and "probe" not in ln
                   and "oxn-pa" not in ln]
        self.assertEqual(len(shaping), 2)
        self.assertTrue(any('dev "$SIDE_S"' in ln for ln in shaping))
        self.assertTrue(any('dev "$SIDE_V"' in ln and 'ip netns exec "$NS"' in ln for ln in shaping))
        for ln in shaping:
            self.assertIn("netem", ln)
        self.assertEqual(re.findall(r"^SIDE_[SV]=(\S+)", "\n".join(lines), re.M), ["oxn-s", "oxn-v"])

    def test_the_lab_is_refused_off_linux_and_without_root(self) -> None:
        self.assertIn("Linux", netem_lab.unavailable(system=lambda: "Windows"))
        self.assertIn("root", netem_lab.unavailable(system=lambda: "Linux", euid=lambda: 1000))
        self.assertIsNone(netem_lab.unavailable(system=lambda: "Linux", euid=lambda: 0))

    def test_a_lab_that_is_not_up_hands_out_no_namespace_command(self) -> None:
        with self.assertRaises(netem_lab.LabError):
            netem_lab.Lab({"delay_ms": 300, "loss_pct": 2}).wrap(["node"])

    def test_the_shaped_viewers_command_runs_inside_the_namespace(self) -> None:
        lab = netem_lab.Lab({"delay_ms": 300, "loss_pct": 2}, run=lambda *a, **k: SimpleNamespace(returncode=0, stdout="", stderr=""))
        lab.up = True
        self.assertEqual(lab.wrap(["node", "p.mjs"]), ["bash", str(netem_lab.LAB_SH), "run", "node", "p.mjs"])
        with tempfile.TemporaryDirectory() as tmp:
            inside = BrowserProbe(Path(tmp), "http://10.77.0.1:1", [], 10, wrap=lab.wrap([]))
            outside = BrowserProbe(Path(tmp), "http://10.77.0.1:1", [], 10)
        self.assertTrue(inside.job["noSandbox"])  # as root, Chromium does not start without it
        self.assertNotIn("noSandbox", outside.job)
        self.assertEqual(inside.wrap, ["bash", str(netem_lab.LAB_SH), "run"])
        self.assertEqual(outside.wrap, [])

    def test_a_failed_shape_takes_the_lab_down_again(self) -> None:
        calls = []

        def fake(argv, **_):
            calls.append(argv[2])
            return SimpleNamespace(returncode=1 if argv[2] == "shape" else 0, stdout="", stderr="no netem")

        lab = netem_lab.Lab({"delay_ms": 300, "loss_pct": 2}, run=fake)
        original = netem_lab.unavailable
        netem_lab.unavailable = lambda *a, **k: None
        try:
            with self.assertRaises(netem_lab.LabError):
                lab.start()
        finally:
            netem_lab.unavailable = original
        self.assertEqual(calls, ["check", "up", "shape", "down"])
        self.assertFalse(lab.up)

    def test_an_up_that_fails_half_way_takes_down_what_it_made(self) -> None:
        calls = []

        def fake(argv, **_):
            calls.append(argv[2])
            return SimpleNamespace(returncode=1 if argv[2] == "up" else 0, stdout="", stderr="address in use")

        lab = netem_lab.Lab({"delay_ms": 300, "loss_pct": 2}, run=fake)
        original = netem_lab.unavailable
        netem_lab.unavailable = lambda *a, **k: None
        try:
            with self.assertRaises(netem_lab.LabError):
                lab.start()
        finally:
            netem_lab.unavailable = original
        self.assertEqual(calls, ["check", "up", "down"])
        self.assertFalse(lab.up)

    def test_a_second_browser_that_does_not_start_stops_the_first(self) -> None:
        stopped = []

        class Probe:
            def __init__(self, name: str, fails: bool = False) -> None:
                self.name, self.fails = name, fails

            def start(self):
                if self.fails:
                    raise OSError("node is gone")
                return self

            def stop(self) -> None:
                stopped.append(self.name)

        with self.assertRaises(OSError):
            netem_lab.ProbePair([Probe("inside"), Probe("outside", fails=True)], []).start()
        self.assertEqual(stopped, ["inside"])


class Viewers(unittest.TestCase):
    def test_exactly_the_chosen_viewer_is_shaped(self) -> None:
        viewers = [SimpleNamespace(label=f"cam1-copy-{k}") for k in range(1, 5)]
        shaped, others = netem_lab.split(viewers, {"viewer": 3})
        self.assertEqual([v.label for v in shaped], ["cam1-copy-3"])
        self.assertEqual([v.label for v in others], ["cam1-copy-1", "cam1-copy-2", "cam1-copy-4"])
        with self.assertRaises(netem_lab.LabError):
            netem_lab.split(viewers, {"viewer": 5})

    def test_the_two_probes_answers_merge_in_build_order_and_keep_every_error(self) -> None:
        order = ["a", "b", "c"]
        inside = {"viewers": [{"label": "a"}], "error": None, "consoleErrors": ["x"], "channel": "msedge"}
        outside = {"viewers": [{"label": "b"}, {"label": "c"}], "error": "boom", "consoleErrors": ["y"]}
        merged = netem_lab.merge(order, inside, outside)
        self.assertEqual([v["label"] for v in merged["viewers"]], order)
        self.assertEqual(merged["error"], "boom")
        self.assertEqual(merged["consoleErrors"], ["x", "y"])
        self.assertEqual(merged["channel"], "msedge")
        self.assertIsNone(netem_lab.merge(order, inside)["error"])

    def test_a_probe_that_answered_nothing_leaves_its_viewers_missing(self) -> None:
        merged = netem_lab.merge(["a", "b"], {"error": "probe wrote no output"}, {"viewers": [{"label": "b"}]})
        self.assertEqual([v["label"] for v in merged["viewers"]], ["b"])  # run.py then reports "viewers missing"
        self.assertEqual(merged["error"], "probe wrote no output")


class Servers(unittest.TestCase):
    def test_outside_the_lab_nothing_changes(self) -> None:
        g = go2rtc.Go2rtc(Path("unused"), CAMERAS)
        self.assertFalse(g.in_lab)
        cfg = g.config({"copy"})
        self.assertTrue(cfg["api"]["listen"].startswith("127.0.0.1:"))
        self.assertEqual(cfg["webrtc"]["candidates"], [f"127.0.0.1:{g.webrtc_port}"])
        self.assertIn("//127.0.0.1:", g.whep_url("s"))
        m = mediamtx.Mediamtx(Path("unused"), CAMERAS)
        cfg = m.config({"copy"})
        self.assertTrue(cfg["webrtcAddress"].startswith("127.0.0.1:"))
        self.assertEqual(cfg["webrtcAdditionalHosts"], ["127.0.0.1"])
        self.assertEqual(cfg["authInternalUsers"][0]["ips"], ["127.0.0.1/32"])

    def test_in_the_lab_the_viewer_facing_listeners_answer_on_its_address(self) -> None:
        for cls in (go2rtc.Go2rtc, oxrtc.Oxrtc):
            s = cls(Path("unused"), CAMERAS)
            s.viewer_host = netem_lab.SERVER_ADDR
            cfg = s.config({"copy"})
            self.assertTrue(cfg["api"]["listen"].startswith("0.0.0.0:"), cls.__name__)
            self.assertIn(f"10.77.0.1:{s.webrtc_port}", cfg["webrtc"]["candidates"])
            self.assertIn(f"127.0.0.1:{s.webrtc_port}", cfg["webrtc"]["candidates"])
            self.assertTrue(s.whep_url("s").startswith("http://10.77.0.1:"))
            netem_lab.check_target(s.whep_url("s"))
        m = mediamtx.Mediamtx(Path("unused"), CAMERAS)
        m.viewer_host = netem_lab.SERVER_ADDR
        cfg = m.config({"copy"})
        self.assertTrue(cfg["webrtcAddress"].startswith("0.0.0.0:"))
        self.assertIn("10.77.0.1", cfg["webrtcAdditionalHosts"])
        self.assertIn("10.77.0.0/30", cfg["authInternalUsers"][0]["ips"])
        netem_lab.check_target(m.whep_url("s"))

    def test_the_servers_other_listeners_stay_on_loopback_in_the_lab(self) -> None:
        g = go2rtc.Go2rtc(Path("unused"), CAMERAS)
        g.viewer_host = netem_lab.SERVER_ADDR
        self.assertTrue(g.config({"copy"})["rtsp"]["listen"].startswith("127.0.0.1:"))
        m = mediamtx.Mediamtx(Path("unused"), CAMERAS)
        m.viewer_host = netem_lab.SERVER_ADDR
        cfg = m.config({"copy"})
        for key in ("apiAddress", "rtspAddress", "rtpAddress", "rtcpAddress"):
            self.assertTrue(cfg[key].startswith("127.0.0.1:"), key)


class LabRunnerTests(unittest.TestCase):
    """NT3: what run_r03.sh and the probe do so that the run reaches the lab address on the real path."""

    def test_the_probe_switches_the_local_network_checks_off_only_for_a_non_loopback_origin(self) -> None:
        # Found by the first browser run in the lab: the page is fulfilled by Playwright's router, so Chromium
        # counts it a public insecure context and refuses the same-origin fetch to 10.77.0.1 ("Failed to fetch").
        text = (BENCH / "clients" / "whep_probe.mjs").read_text(encoding="utf-8")
        self.assertIn("loopbackOrigin ? [] : [", text)
        for feature in ("LocalNetworkAccessChecks", "BlockInsecurePrivateNetworkRequests"):
            self.assertIn(feature, text)
        # the loopback arguments are the ones every other scenario was measured with
        self.assertIn("const disabledFeatures = ['WebRtcHideLocalIpsWithMdns',", text)
        for host in ("localhost", "127.0.0.1", "[::1]"):
            self.assertIn(f"'{host}'", text)

    def test_the_runner_script_is_a_unix_script_that_names_only_its_own_home(self) -> None:
        raw = (BENCH / "netem" / "run_r03.sh").read_bytes()
        self.assertNotIn(b"\r", raw)
        self.assertNotIn(b"\0", raw)
        text = raw.decode("utf-8")
        code = "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#"))
        for word in ("kill", "wsl", "--shutdown", "--terminate", "--unregister", "iptables", "nft ", "eth0"):
            self.assertNotIn(word, code, word)
        self.assertIn('OXN=${OXN_HOME:-/root/oxn}', text)
        self.assertIn("lab.sh\" check", text)
        self.assertIn('--scenarios "${R03_SCENARIO:-R03}"', text)
        for binary in ("OXRTC_BIN", "OXRTC_GO2RTC", "OXRTC_MEDIAMTX", "OXRTC_FFMPEG", "OXRTC_BROWSER_CHANNEL"):
            self.assertIn(binary, text)


if __name__ == "__main__":
    unittest.main()
