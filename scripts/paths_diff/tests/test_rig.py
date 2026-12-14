"""The rig's own tests: no MediaMTX, no FFmpeg, no network beyond one loopback socket.

    python -I -m unittest discover -s scripts/paths_diff/tests

They need PyYAML and psutil (the bench's own requirements), so CI's stdlib-only `scripts/tests` job does not run them;
the goldens they check are what `apps/oxrtc/tests/paths_golden.rs` replays in CI.
"""

import socket
import sys
import threading
import unittest
from pathlib import Path

RIG = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(RIG))

import compare  # noqa: E402
import gateway  # noqa: E402
import model  # noqa: E402
import rtsp  # noqa: E402
import runner  # noqa: E402

FACTS_EVERY_RUN_MUST_PIN = {"M1", "M2", "M3", "M4", "M5", "M6", "M7", "M8", "M9", "M10", "M13"}


def serve_once(script):
    """A loopback server that runs `script(conn)` on its first connection; returns its port."""
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen(1)

    def run():
        conn, _ = listener.accept()
        try:
            script(conn)
        finally:
            conn.close()
            listener.close()

    threading.Thread(target=run, daemon=True).start()
    return listener.getsockname()[1]


class Cases(unittest.TestCase):
    def test_every_case_loads_with_a_unique_id(self):
        cases = model.load_cases()
        self.assertGreaterEqual(len(cases), 60)
        self.assertEqual(len({c.id for c in cases}), len(cases))

    def test_every_m_fact_of_the_plan_has_a_case(self):
        pinned = {f for c in model.load_cases() for f in c.facts}
        self.assertEqual(FACTS_EVERY_RUN_MUST_PIN - pinned, set())

    def test_the_nine_refusals_of_the_plan_are_cases(self):
        ids = {c.id for c in model.load_cases()}
        for wanted in ("val-regex-static-source-needs-on-demand", "val-regex-always-available", "val-regex-run-on-init",
                       "val-bad-regex", "sel-two-aliases-refused", "val-bool-maybe-refused", "val-re2-lookahead-refused",
                       "val-re2-end-of-text-refused", "val-duration-bare-number-refused"):
            self.assertIn(wanted, ids)

    def test_a_case_with_a_typo_is_refused(self):
        with self.assertRaises(ValueError):
            model.parse_case({"id": "x", "facts": ["M1"], "nmaes": []})
        with self.assertRaises(ValueError):
            model.parse_case({"id": "Bad Id", "facts": ["M1"]})
        with self.assertRaises(ValueError):
            model.parse_case({"id": "x", "facts": []})
        with self.assertRaises(ValueError):
            model.parse_case({"id": "x", "facts": ["M1"], "differs": [{"where": "a"}]})
        with self.assertRaises(ValueError):
            model.parse_case({"id": "x", "facts": ["M1"], "paths": {}, "config_raw": "paths: {}"})

    def test_a_case_with_names_or_actions_is_live(self):
        self.assertFalse(model.parse_case({"id": "a", "facts": ["M2"]}).live)
        self.assertTrue(model.parse_case({"id": "a", "facts": ["M2"], "names": ["x"]}).live)

    def test_substitution_leaves_groups_alone(self):
        value = {"a": ["rtsp://{camera}/$G1", "{camera_port}"], "b": 3}
        self.assertEqual(model.substitute(value, "127.0.0.1:55"), {"a": ["rtsp://127.0.0.1:55/$G1", "55"], "b": 3})

    def test_a_name_can_be_a_repeat(self):
        self.assertEqual(model.expand_name({"repeat": "a", "count": 5}), "aaaaa")


class Goldens(unittest.TestCase):
    def test_there_is_one_golden_per_case_and_no_other(self):
        ids = {c.id for c in model.load_cases()}
        on_disk = {p.stem for p in model.GOLDEN_DIR.glob("*.json")}
        self.assertEqual(ids - on_disk, set(), "run scripts/paths_diff/record.py")
        self.assertEqual(on_disk - ids, set(), "a golden with no case")

    def test_every_golden_is_the_shape_the_replay_reads(self):
        for case in model.load_cases():
            golden = model.load_golden(case.id)
            if golden is None:
                continue
            self.assertEqual(golden["schema"], model.SCHEMA, case.id)
            self.assertEqual(golden["id"], case.id)
            self.assertTrue(golden["server"].startswith("v1.21.3"), case.id)
            self.assertIn("accepted", golden["validate"], case.id)
            if not golden["validate"]["accepted"]:
                self.assertTrue(golden["validate"]["message"], case.id)
                self.assertNotIn("names", golden, case.id)
            self.assertEqual(model.dump_golden(golden), model.golden_path(case.id).read_text(encoding="utf-8").replace("\r\n", "\n"))

    def test_no_golden_holds_a_port_or_a_time(self):
        import re

        port = re.compile(r"127\.0\.0\.1:(?!\*)\d+")
        for path in model.GOLDEN_DIR.glob("*.json"):
            text = path.read_text(encoding="utf-8")
            self.assertIsNone(port.search(text), path.name)
            self.assertIsNone(re.search(r"20\d\d-\d\d-\d\dT", text), path.name)


class Compare(unittest.TestCase):
    def test_equal_results_have_no_difference(self):
        a = {"validate": {"accepted": True}, "names": {"x": {"conf_name": "x"}}, "id": "ignored"}
        self.assertEqual(compare.diff(a, {**a, "id": "other"}), [])

    def test_a_difference_is_named_by_its_path(self):
        golden = {"names": {"x": {"conf_name": "a", "captures": ["1", "2"]}}}
        actual = {"names": {"x": {"conf_name": "b", "captures": ["1"]}}}
        got = {d[0] for d in compare.diff(golden, actual)}
        self.assertEqual(got, {"names.x.conf_name", "names.x.captures.1"})

    def test_a_missing_key_is_a_difference(self):
        self.assertEqual(compare.diff({"a": 1}, {}), [("a", 1, "<absent>")])
        self.assertEqual(compare.diff({}, {"a": 1}), [("a", "<absent>", 1)])

    def test_an_excuse_covers_its_path_and_below_only(self):
        self.assertTrue(compare.covers("names.x", "names.x.conf_name"))
        self.assertTrue(compare.covers("names.x", "names.x"))
        self.assertFalse(compare.covers("names.x", "names.xy.conf_name"))

    def test_unexplained_and_stale_excuses_are_both_reported(self):
        diffs = [("validate.accepted", True, False), ("names.x.conf_name", "a", "b")]
        differs = [{"where": "validate", "decision": "D1", "why": "w"}, {"where": "actions.0", "decision": "D2", "why": "w"}]
        explained, unexplained, unused = compare.classify(diffs, differs)
        self.assertEqual([d[0] for d, _ in explained], ["validate.accepted"])
        self.assertEqual([d[0] for d in unexplained], ["names.x.conf_name"])
        self.assertEqual([e["decision"] for e in unused], ["D2"])


class Log(unittest.TestCase):
    def test_refusals_are_kept_and_masked_and_eof_is_not(self):
        lines = [
            "2026/12/14 20:59:50 INF [RTSP] [conn 127.0.0.1:56674] closed: path 'nothere/x' is not configured",
            "2026/12/14 20:59:50 INF [RTSP] [conn 127.0.0.1:56630] closed: EOF",
            "2026/12/14 20:59:50 DEB [RTSP] [conn 127.0.0.1:56674] [c->s] DESCRIBE rtsp://127.0.0.1:1/x RTSP/1.0",
            "2026/12/14 20:59:35 WAR [path cam1] [RTSP source] switching to TCP because server requested it",
            "2026/12/14 20:59:35 ERR [path cam1] id 4d062d72-fa4f-4044-97e2-e48e8bcbccc4 failed",
        ]
        self.assertEqual(
            gateway.log_messages(lines),
            ["[RTSP] [conn 127.0.0.1:*] closed: path 'nothere/x' is not configured", "[path cam1] id <id> failed"],
        )

    def test_a_config_is_written_whole_or_not_at_all(self):
        import tempfile

        with tempfile.TemporaryDirectory() as d:
            target = Path(d) / "gw.yml"
            gateway.write_atomic(target, "a: 1\n")
            gateway.write_atomic(target, "a: 2\n")
            self.assertEqual(target.read_text(), "a: 2\n")
            self.assertEqual([p.name for p in Path(d).iterdir()], ["gw.yml"])

    def test_the_gateway_binds_loopback_only_and_nothing_reserved(self):
        config = gateway.base_config(1234, 5678)
        self.assertTrue(config["rtspAddress"].startswith("127.0.0.1:"))
        self.assertTrue(config["apiAddress"].startswith("127.0.0.1:"))
        for key in ("rtmp", "hls", "webrtc", "srt", "moq", "metrics", "pprof", "playback"):
            self.assertIs(config[key], False, key)
        self.assertNotIn(gateway.probe_port(), gateway.FORBIDDEN_PORTS)


class Rtsp(unittest.TestCase):
    def test_a_response_after_interleaved_frames_is_still_read(self):
        def script(conn):
            conn.recv(4096)
            frame = b"$\x00\x00\x03abc"
            conn.sendall(frame + frame + b"RTSP/1.0 301 Moved\r\nCSeq: 1\r\nLocation: rtsp://h/p\r\n\r\n")

        port = serve_once(script)
        reader = rtsp.Reader("127.0.0.1", port, "old")
        outcome = reader.open(play=True)
        reader.close()
        self.assertEqual(outcome.cls, "redirect")
        self.assertEqual(outcome.describe.location, "rtsp://h/p")
        self.assertEqual(outcome.to_json(), {"class": "redirect", "describe": {"status": 301, "location": "rtsp://h/p"}})

    def test_a_refusal_is_a_class(self):
        def script(conn):
            conn.recv(4096)
            conn.sendall(b"RTSP/1.0 400 Bad Request\r\nCSeq: 1\r\n\r\n")

        port = serve_once(script)
        reader = rtsp.Reader("127.0.0.1", port, "zzz")
        self.assertEqual(reader.open().cls, "refused")
        reader.close()

    def test_a_setup_that_is_refused_is_a_refusal_not_a_description(self):
        outcome = rtsp.Outcome(rtsp.Response(200, "OK", {}), setup=400)
        self.assertEqual(outcome.cls, "refused")
        self.assertEqual(rtsp.Outcome(rtsp.Response(200, "OK", {}), setup=200, play=200, frames=3).cls, "plays")
        self.assertEqual(rtsp.Outcome(rtsp.Response(200, "OK", {}), setup=200, play=200).cls, "no-frames")

    def test_a_silent_server_is_a_timeout_not_a_refusal(self):
        port = serve_once(lambda conn: conn.recv(4096) and threading.Event().wait(1.5))
        reader = rtsp.Reader("127.0.0.1", port, "zzz", timeout=0.3)
        self.assertEqual(reader.open().cls, "timeout")
        reader.close()

    def test_a_close_without_an_answer_is_closed(self):
        port = serve_once(lambda conn: conn.recv(4096))
        reader = rtsp.Reader("127.0.0.1", port, "zzz")
        self.assertEqual(reader.open().cls, "closed")
        reader.close()

    def test_track_urls_are_resolved_against_the_content_base(self):
        sdp = "v=0\r\nm=video 0 RTP/AVP 96\r\na=control:trackID=0\r\nm=audio 0 RTP/AVP 97\r\na=control:rtsp://h/abs\r\n"
        self.assertEqual(rtsp.track_controls(sdp, "rtsp://h/p/"), ["rtsp://h/p/trackID=0", "rtsp://h/abs"])
        self.assertEqual(rtsp.track_controls("m=video 0\r\na=control:*\r\n", "rtsp://h/p"), ["rtsp://h/p"])


class FakeTarget:
    kind = "fake"
    version = "v-test"

    def __init__(self, port, accepted=True):
        self.rtsp_port, self.accepted, self.started, self.stopped = port, accepted, False, False

    def prepare(self):
        return self

    def config_text(self, paths, defaults, raw):
        return "x: 1\n"

    def validate(self, text):
        return {"accepted": True} if self.accepted else {"accepted": False, "message": "no"}

    def start(self, text):
        self.started = True

    def stop(self):
        self.stopped = True

    def selected(self, name):
        return "entry-" + name

    def paths(self):
        return []

    def log_lines(self):
        return []


class FakeCamera:
    authority = "127.0.0.1:9"

    def offset(self):
        return 0

    def requests_since(self, offset):
        return ["DESCRIBE /camera/1"]


class RunCase(unittest.TestCase):
    def test_a_refused_file_starts_nothing_and_asks_nothing(self):
        case = model.parse_case({"id": "r", "facts": ["M2"], "paths": {"a": {}}, "names": ["a"]})
        target = FakeTarget(1, accepted=False)
        golden = runner.run_case(case, target, FakeCamera(), "v")
        self.assertFalse(target.started)
        self.assertEqual(golden["validate"], {"accepted": False, "message": "no"})
        self.assertNotIn("names", golden)

    def test_a_name_is_probed_and_its_answer_recorded_under_the_text_written(self):
        def script(conn):
            conn.recv(4096)
            conn.sendall(b"RTSP/1.0 400 Bad Request\r\nCSeq: 1\r\n\r\n")

        case = model.parse_case({"id": "r", "facts": ["M1"], "paths": {"a": {"source": "rtsp://{camera}/x"}}, "names": ["cam{camera_port}"]})
        target, camera = FakeTarget(serve_once(script)), FakeCamera()
        golden = runner.run_case(case, target, camera, "v")
        self.assertTrue(target.started and target.stopped)
        entry = golden["names"]["cam{camera_port}"]
        self.assertEqual(entry["outcome"], {"class": "refused", "describe": {"status": 400}})
        self.assertEqual(entry["conf_name"], "entry-cam9")
        self.assertEqual(entry["captures"], ["DESCRIBE /camera/1"])
        self.assertIn("{camera}", golden["file"])
        self.assertNotIn("127.0.0.1:9", golden["file"])

    def test_ports_never_reach_a_golden(self):
        self.assertEqual(runner.mask_ports({"a": ["rtsp://127.0.0.1:5555/x"]}), {"a": ["rtsp://127.0.0.1:*/x"]})

    def test_an_unknown_action_is_an_error_not_a_skip(self):
        case = model.parse_case({"id": "r", "facts": ["M1"], "actions": [{"do": "nope"}]})
        with self.assertRaises(ValueError):
            runner.Run(case, FakeTarget(1), FakeCamera()).execute({"do": "nope"})


if __name__ == "__main__":
    unittest.main()
