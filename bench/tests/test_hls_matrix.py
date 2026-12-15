"""hls_src: the request-log summary, the run and row tables and the document generator (HSPR1)."""

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from hls_src import cells, docs, fixtures, summary  # noqa: E402
from hls_src.rows import ROWS  # noqa: E402


def entry(t, path, status=200, client=1, query="", **headers):
    return {"t": t, "method": "GET", "path": path, "query": query, "status": status, "bytes": 100, "client": client, "headers": headers}


class SummaryTest(unittest.TestCase):
    def test_counts_cadence_start_and_headers(self):
        log = [entry(0.0, "/live/index.m3u8", **{"user-agent": "Lavf", "accept-encoding": "gzip"}),
               entry(0.1, "/live/seg_003.ts", client=2), entry(1.0, "/live/index.m3u8", **{"if-none-match": '"a"'}),
               entry(2.1, "/live/index.m3u8", client=2, query="_HLS_msn=4"), entry(2.2, "/live/seg_004.ts", status=404),
               {"t": 0.0, "method": "TLS", "path": "", "query": "", "status": 0, "bytes": 0, "client": 3, "headers": {}, "alpn_offered": ["h2"]}]
        s = summary.summarize(log)
        self.assertEqual((s["requests"], s["counts"], s["connections"]), (5, {"playlist": 3, "media": 2}, 2))
        self.assertEqual((s["playlist"]["reload_ms_median"], s["playlist"]["reload_ms_min"], s["playlist"]["reload_ms_max"]), (1050, 1000, 1100))
        self.assertEqual((s["media"]["first"], s["media"]["first_index"], s["media"]["distinct"]), ("/live/seg_003.ts", 3, 2))
        self.assertEqual((s["headers"]["user_agent"], s["headers"]["conditional"]), (["", "Lavf"], 1))
        self.assertEqual((s["alpn_offered"], s["tls_handshakes"], s["statuses"]), (["h2"], 1, {200: 4, 404: 1}))
        self.assertEqual(s["playlist_query_keys"], {"_HLS_msn": 1})

    def test_empty_and_windows(self):
        self.assertEqual(summary.summarize([])["requests"], 0)
        log = [entry(1.0, "/a.m3u8"), entry(5.0, "/a.m3u8"), entry(6.0, "/s_1.ts")]
        self.assertEqual(summary.after(log, 4.0), 1)
        self.assertEqual(len(summary.window(log, 4.0, 7.0)), 2)

    def test_key_and_init_are_not_media(self):
        s = summary.summarize([entry(0.0, "/k/key.bin"), entry(0.1, "/seg_init.mp4"), entry(0.2, "/seg_000.m4s")])
        self.assertEqual(s["counts"], {"key": 1, "init": 1, "media": 1})


class SameTest(unittest.TestCase):
    def test_figures_may_move_words_may_not(self):
        self.assertTrue(docs.same("first picture 156 ms; CPU 0.3 % of a core", "first picture 190 ms; CPU 0.4 % of a core"))
        self.assertTrue(docs.same("16 loads", "15 loads"))
        self.assertFalse(docs.same("first picture 156 ms", "first picture 1100 ms"))
        self.assertFalse(docs.same("plays (500 packets)", "no media (500 packets)"))
        self.assertFalse(docs.same("0 backward steps", "9 backward steps"))
        self.assertFalse(docs.same("fetched r320", "fetched r160"))


class TablesTest(unittest.TestCase):
    def setUp(self):
        fixtures.build_all()
        self.runs = cells.define()

    def test_every_run_names_a_fixture_and_every_fixture_has_a_doc(self):
        for run in self.runs.values():
            self.assertIn(run.fixture, fixtures.FIXTURES, run.id)
        for fx in fixtures.FIXTURES.values():
            self.assertTrue(fx.doc and fx.build, fx.name)

    def test_every_row_names_a_run_and_known_figures(self):
        ids = [row[0] for row in ROWS]
        self.assertEqual(len(ids), len(set(ids)))
        for rid, _group, question, run_id, shows, read in ROWS:
            self.assertTrue(question, rid)
            if shows == ("static",):
                self.assertTrue(read and not run_id, rid)
                continue
            self.assertIn(run_id, self.runs, rid)
            for key in shows:
                self.assertIn(key, docs.SHOW, f"{rid}: {key}")
            self.assertLessEqual(set(read), {"go2rtc", "go2rtc_ffmpeg", "mediamtx"}, rid)

    def test_every_run_is_quoted_by_a_row(self):
        quoted = {row[3] for row in ROWS}
        self.assertEqual(set(self.runs) - quoted, set())

    def test_a_session_renders_and_a_missing_run_is_said(self):
        with tempfile.TemporaryDirectory() as folder:
            session = Path(folder)
            result = {"run": "ts_aac", "server": "mediamtx", "first_picture_ms": 1100,
                      "readback": {"streams": [{"codec_type": "video", "codec_name": "h264", "width": 320, "height": 240, "nb_read_packets": "500"},
                                               {"codec_type": "audio", "codec_name": "aac", "sample_rate": "44100", "nb_read_packets": "800"}],
                                   "video_packets": 500, "span_s": 19.5},
                      "origin": {"requests": 26, "per_second": 1.3, "counts": {"playlist": 13, "media": 13}, "headers": {"user_agent": ["Go-http-client/1.1"]}},
                      "resources": {"cpu_pct_mean": 1.7, "rss_mib_max": 38.1}}
            (session / "ts_aac.mediamtx.json").write_text(json.dumps(result), encoding="utf-8")
            table, data = docs.render(session)
            self.assertIn("plays (1300 packets, 19.5 s of picture); tracks: h264 320x240, aac 44100 Hz; first picture 1100 ms", table)
            self.assertEqual(data["c01"]["cells"]["go2rtc"], "not run")
            self.assertIn("User-Agent: `Go-http-client/1.1`", data["t01"]["cells"]["mediamtx"])
            self.assertTrue(data["c17"]["cells"]["go2rtc"].startswith("not measured"))

    def test_update_rewrites_only_between_the_markers(self):
        with tempfile.TemporaryDirectory() as folder:
            document = Path(folder) / "doc.md"
            document.write_text("before\n<!-- hls-src-matrix -->\nold\n<!-- /hls-src-matrix -->\nafter\n", encoding="utf-8")
            text = document.read_text(encoding="utf-8")
            table, _ = docs.render(Path(folder))
            document.write_text(docs.MARK.sub(lambda m: m.group(1) + table + m.group(3), text), encoding="utf-8")
            out = document.read_text(encoding="utf-8")
            self.assertTrue(out.startswith("before\n<!-- hls-src-matrix -->\n| Row |") and out.endswith("<!-- /hls-src-matrix -->\nafter\n"))


if __name__ == "__main__":
    unittest.main()
