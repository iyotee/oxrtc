"""rec_client.py: the playback client times what it asks and never raises on a network failure (F19B2).

A stand-in server speaks MediaMTX's `/list` and `/get` shapes on a free port of this process.
"""

from __future__ import annotations

import json
import sys
import threading
import time
import unittest
from datetime import UTC, datetime, timedelta
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

import rec_client  # noqa: E402

START = datetime(2026, 12, 1, 10, 0, 0, tzinfo=UTC)


class Handler(BaseHTTPRequestHandler):
    seen: list[tuple[str, dict, dict]] = []

    def log_message(self, *args):  # noqa: D401 - silence the test server
        pass

    def do_GET(self):  # noqa: N802
        parts = urlsplit(self.path)
        query = {k: v[0] for k, v in parse_qs(parts.query).items()}
        Handler.seen.append((parts.path, query, dict(self.headers)))
        if parts.path == "/list":
            if query.get("path") == "boom":
                self.send_response(500)
                self.end_headers()
                self.wfile.write(b"internal error")
                return
            if query.get("path") == "garbage":
                body = b"{not json"
            elif query.get("path") == "object":
                body = b'{"a": 1}'
            else:
                body = json.dumps([
                    {"start": START.isoformat(), "duration": 60.0, "url": "http://x/get"},
                    {"start": (START + timedelta(seconds=60)).isoformat(), "duration": 30.5, "url": "http://x/get"},
                ]).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif parts.path == "/get":
            if query.get("path") == "none":
                self.send_response(404)
                self.end_headers()
                self.wfile.write(b"no recording")
                return
            if query.get("path") == "empty":
                self.send_response(200)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            time.sleep(0.05)  # the first byte is not instant
            self.send_response(200)
            self.send_header("Content-Length", str(3 * 1000))
            self.end_headers()
            try:
                for _ in range(3):
                    self.wfile.write(b"x" * 1000)
                    self.wfile.flush()
            except ConnectionError:
                pass  # the first-byte probe hangs up after one byte: that is its design
        else:
            self.send_response(404)
            self.end_headers()


class ClientTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        cls.base = f"http://127.0.0.1:{cls.server.server_address[1]}"
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        Handler.seen.clear()

    def test_list_returns_the_spans_and_how_long_it_took(self):
        got = rec_client.list_spans(self.base, "camera_1", {"X-Test": "1"})
        self.assertTrue(got["ok"], got)
        self.assertEqual(len(got["spans"]), 2)
        self.assertGreaterEqual(got["seconds"], 0)
        self.assertEqual(Handler.seen[0][1], {"path": "camera_1"})
        self.assertEqual(Handler.seen[0][2].get("X-Test"), "1", "the credentials of the run are sent")

    def test_a_500_is_a_figure_not_an_exception(self):
        got = rec_client.list_spans(self.base, "boom")
        self.assertFalse(got["ok"])
        self.assertEqual(got["status"], 500)
        self.assertIn("internal error", got["error"])

    def test_a_list_that_is_not_json_or_not_an_array_is_an_error(self):
        for name in ("garbage", "object"):
            got = rec_client.list_spans(self.base, name)
            self.assertFalse(got["ok"], name)
            self.assertTrue(got["error"], name)

    def test_a_refused_connection_is_a_figure_not_an_exception(self):
        got = rec_client.list_spans("http://127.0.0.1:1", "camera_1", timeout=2)
        self.assertFalse(got["ok"])
        self.assertIsNone(got["status"])
        self.assertTrue(got["error"])

    def test_the_bounds_of_the_spans_run_from_the_first_start_to_the_last_end(self):
        spans = rec_client.list_spans(self.base, "camera_1")["spans"]
        first, seconds = rec_client.span_bounds(spans)
        self.assertEqual(first, START)
        self.assertAlmostEqual(seconds, 90.5)
        self.assertIsNone(rec_client.span_bounds([]))

    def test_a_start_without_a_timezone_is_refused_before_it_is_sent(self):
        with self.assertRaises(ValueError):
            rec_client.iso(datetime(2026, 12, 1, 10, 0, 0))

    def test_a_z_suffix_and_an_offset_parse_to_the_same_instant(self):
        self.assertEqual(rec_client.parse_start("2026-12-01T10:00:00.000000Z"),
                         rec_client.parse_start("2026-12-01T11:00:00.000000+01:00"))

    def test_get_times_the_first_byte_and_counts_the_body(self):
        got = rec_client.get_range(self.base, "camera_1", START, 600)
        self.assertTrue(got["ok"], got)
        self.assertEqual(got["bytes"], 3000)
        self.assertGreaterEqual(got["ttfb_s"], 0.04)
        self.assertGreaterEqual(got["seconds"], got["ttfb_s"])
        query = Handler.seen[0][1]
        self.assertEqual((query["path"], query["duration"], query["format"]), ("camera_1", "600", "fmp4"))
        self.assertTrue(query["start"].startswith("2026-12-01T10:00:00"))

    def test_a_first_byte_probe_stops_after_one_byte(self):
        got = rec_client.get_range(self.base, "camera_1", START, 600, read=False)
        self.assertTrue(got["ok"])
        self.assertEqual(got["bytes"], 1)

    def test_a_404_and_an_empty_body_are_errors_with_their_cause(self):
        missing = rec_client.get_range(self.base, "none", START, 60)
        self.assertFalse(missing["ok"])
        self.assertEqual(missing["status"], 404)
        empty = rec_client.get_range(self.base, "empty", START, 60)
        self.assertFalse(empty["ok"])
        self.assertEqual(empty["error"], "an empty body")

    def test_concurrent_gets_all_read_to_the_end(self):
        got = rec_client.concurrent_gets(self.base, "camera_1", START, 60, None, 8)
        self.assertTrue(got["ok"], got)
        self.assertEqual((got["count"], got["bytes"]), (8, 8 * 3000))
        self.assertGreater(got["bytes_per_s"], 0)

    def test_one_failed_get_among_many_fails_the_batch(self):
        got = rec_client.concurrent_gets(self.base, "none", START, 60, None, 3)
        self.assertFalse(got["ok"])
        self.assertEqual(got["bytes"], 0)


if __name__ == "__main__":
    unittest.main()
