"""The hooks timeline: records to rows, the unordered pairs, the comparison and its tolerance.

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from hooks import timeline  # noqa: E402


def ev(event, t, stream="cam", kind=""):
    return {"event": event, "stream": stream, "type": kind, "t": t}


class Normalise(unittest.TestCase):
    def test_gaps_and_order_in_milliseconds(self):
        rows = timeline.normalise([ev("stream.created", 10.0), ev("reader.started", 10.5, kind="rtspSession")])
        self.assertEqual([r.order for r in rows], [1, 2])
        self.assertEqual([r.gap for r in rows], [0.0, 500.0])
        self.assertEqual(rows[1].at, 500.0)

    def test_events_within_the_tolerance_are_one_cluster_in_a_fixed_order(self):
        a = timeline.normalise([ev("stream.available", 1.000), ev("stream.online", 1.010), ev("connection.opened", 1.030)])
        b = timeline.normalise([ev("connection.opened", 1.000), ev("stream.online", 1.004), ev("stream.available", 1.045)])
        self.assertEqual([r.event for r in a], [r.event for r in b])
        self.assertEqual([r.order for r in a], [1, 2, 3])

    def test_events_further_apart_keep_their_order(self):
        rows = timeline.normalise([ev("stream.online", 1.0), ev("stream.available", 1.5)])
        self.assertEqual([r.event for r in rows], ["stream.online", "stream.available"])

    def test_a_gap_is_never_negative(self):
        rows = timeline.normalise([ev("stream.online", 1.000), ev("connection.opened", 1.010)])
        self.assertTrue(all(r.gap >= 0 for r in rows))


def run(*specs, steps=(("a", 0.0), ("b", 10.0))):
    events = [ev(*s) if len(s) == 2 else ev(s[0], s[1], kind=s[2]) for s in specs]
    return {"events": events, "steps": [{"step": n, "t": t} for n, t in steps]}


class Compare(unittest.TestCase):
    def test_equal_runs_have_no_difference_whatever_the_order_inside_a_step(self):
        a = run(("stream.created", 0.0), ("reader.started", 1.0, "rtspSession"), ("connection.opened", 1.01, "rtspConn"))
        b = run(("stream.created", 0.0), ("connection.opened", 1.0, "rtspConn"), ("reader.started", 1.02, "rtspSession"))
        self.assertEqual(timeline.compare(a, b), [])

    def test_a_missing_event_and_an_extra_one_are_said_with_their_step(self):
        a = run(("stream.created", 0.0), ("reader.started", 11.0, "rtspSession"))
        b = run(("stream.created", 0.0), ("reader.stopped", 11.0, "rtspSession"))
        (line,) = timeline.compare(a, b)
        self.assertIn("step b", line)
        self.assertIn("reader.started", line)

    def test_an_event_in_another_step_is_a_difference(self):
        a = run(("reader.started", 1.0, "rtspSession"))
        b = run(("reader.started", 11.0, "rtspSession"))
        self.assertEqual(len(timeline.compare(a, b)), 2)

    def test_a_different_type_is_said(self):
        a = run(("reader.started", 0.0, "rtspSession"))
        b = run(("reader.started", 0.0, "webRTCSession"))
        self.assertTrue(any("webRTCSession" in line for line in timeline.compare(a, b)))

    def test_events_only_the_other_fires_are_dropped(self):
        a = run(("stream.created", 0.0))
        b = run(("stream.created", 0.0), ("source.state", 0.2))
        self.assertEqual(timeline.compare(a, b), [])

    def test_a_timer_interval_beyond_the_tolerance_is_said(self):
        a = run()
        a["events"] = [ev("reader.stopped", 1.0, "re7"), ev("stream.undemand", 3.0, "re7")]
        b = {"events": [ev("reader.stopped", 1.0, "re7"), ev("stream.undemand", 3.3, "re7")], "steps": a["steps"]}
        self.assertTrue(any("close-after" in line and "2000 ms" in line for line in timeline.compare(a, b)))
        b["events"][1]["t"] = 3.03
        self.assertEqual(timeline.compare(a, b), [])

    def test_an_interval_one_side_lacks_is_a_difference(self):
        a = run()
        a["events"] = [ev("reader.stopped", 1.0, "re7"), ev("stream.undemand", 3.0, "re7")]
        b = {"events": [ev("reader.stopped", 1.0, "re7")], "steps": a["steps"]}
        self.assertTrue(any("not measured" in line for line in timeline.compare(a, b)))

    def test_interval_ms(self):
        events = [ev("stream.demand", 1.0, "to9"), ev("stream.undemand", 4.0, "to9")]
        self.assertEqual(timeline.interval_ms(events, ("stream.demand", "to9"), ("stream.undemand", "to9")), 3000.0)
        self.assertIsNone(timeline.interval_ms(events, ("stream.demand", "re7"), ("stream.undemand", "re7")))

    def test_keep_drops_the_extra_events_and_gaps_follow(self):
        events = [ev("stream.created", 0.0), ev("source.state", 0.4), ev("reader.started", 1.0, kind="rtspSession")]
        rows = timeline.normalise(timeline.keep(events, {"stream.created", "reader.started"}))
        self.assertEqual([r.order for r in rows], [1, 2])
        self.assertEqual(rows[1].gap, 1000.0)


class Sources(unittest.TestCase):
    def test_a_command_record_becomes_an_event_with_its_type(self):
        record = {"t": 2.0, "hook": "runOnRead", "env": {"MTX_PATH": "cam", "MTX_READER_TYPE": "hlsSession"}}
        (event,) = timeline.from_command_records([record, {"t": 3.0, "hook": "runOnNothing", "env": {}}])
        self.assertEqual((event["event"], event["stream"], event["type"]), ("reader.started", "cam", "hlsSession"))

    def test_a_connection_event_has_no_stream(self):
        record = {"t": 2.0, "hook": "runOnConnect", "env": {"MTX_CONN_TYPE": "rtspConn"}}
        (event,) = timeline.from_command_records([record])
        self.assertEqual((event["stream"], event["type"]), ("", "rtspConn"))

    def test_a_sink_record_becomes_an_event(self):
        body = {"event": "reader.started", "stream": "cam", "data": {"reader_type": "rtspSession"}}
        (event,) = timeline.from_sink_records([{"t": 1.0, "body": body}, {"t": 2.0, "body": "junk"}])
        self.assertEqual((event["event"], event["type"]), ("reader.started", "rtspSession"))

    def test_every_mediamtx_hook_is_mapped_and_matches_the_crate(self):
        source = (BENCH.parent / "crates" / "hooks" / "src" / "mediamtx.rs").read_text(encoding="utf-8")
        for hook in timeline.HOOK_EVENTS:
            self.assertIn(f'"{hook}"', source, hook)


class CmdRecords(unittest.TestCase):
    def test_the_clock_reads_both_decimal_marks_and_a_padded_hour(self):
        now = timeline.time.time()
        a, b = timeline.cmd_clock(" 1:31:58.07", now), timeline.cmd_clock("1:31:58,07", now)
        self.assertAlmostEqual(a, b)
        self.assertAlmostEqual(timeline.cmd_clock("1:31:59,07", now) - a, 1.0)

    def test_a_clock_in_the_future_is_yesterdays(self):
        now = timeline.time.mktime((2026, 12, 15, 0, 10, 0, 0, 0, -1))
        self.assertAlmostEqual(now - timeline.cmd_clock("23:59:00,00", now), 11 * 60, delta=3700)  # across a DST change at most
        self.assertLess(timeline.cmd_clock("23:59:00,00", now), now)

    def test_a_line_is_a_record_and_an_unexpanded_variable_is_empty(self):
        d = Path(tempfile.mkdtemp(prefix="hooks-cmd-"))
        (d / "runOnRead-1.txt").write_text("runOnRead;cam;hlsSession;%MTX_SOURCE_TYPE%;%MTX_CONN_TYPE%;%MTX_QUERY%; 1:00:00,50\r\n", encoding="utf-8")
        (d / "junk.txt").write_text("not a record", encoding="utf-8")
        (record,) = timeline.load_cmd_records(d, now=timeline.time.time())
        self.assertEqual(record["hook"], "runOnRead")
        self.assertEqual(record["env"]["MTX_READER_TYPE"], "hlsSession")
        self.assertEqual(record["env"]["MTX_SOURCE_TYPE"], "")


class Records(unittest.TestCase):
    def test_a_torn_file_is_skipped_and_the_rest_sorted(self):
        d = Path(tempfile.mkdtemp(prefix="hooks-rec-"))
        (d / "1.json").write_text(json.dumps({"t": 2.0, "hook": "runOnRead"}), encoding="utf-8")
        (d / "2.json").write_text('{"t": 1.0, "hoo', encoding="utf-8")
        (d / "3.json").write_text(json.dumps({"t": 1.0, "hook": "runOnInit"}), encoding="utf-8")
        self.assertEqual([r["hook"] for r in timeline.load_records(d)], ["runOnInit", "runOnRead"])

    def test_the_recorder_script_writes_one_file_with_the_mtx_environment(self):
        d = Path(tempfile.mkdtemp(prefix="hooks-rec-"))
        import os

        env = {**os.environ, "MTX_PATH": "cam", "MTX_QUERY": "pq%3D1", "UNRELATED": "x"}
        subprocess.run([sys.executable, str(BENCH / "hooks" / "recorder.py"), str(d), "runOnOnline"], env=env, check=True)
        (record,) = timeline.load_records(d)
        self.assertEqual(record["hook"], "runOnOnline")
        self.assertEqual(record["env"]["MTX_QUERY"], "pq%3D1")
        self.assertNotIn("UNRELATED", record["env"])


if __name__ == "__main__":
    unittest.main()
