"""MPG1's table writer (bench/mpeg/docs.py) on a small invented run: every cell comes from the result, none is invented.

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from mpeg import docs  # noqa: E402

RESULT = {
    "feed": "mp3_cbr_44k_st",
    "mediamtx_path": {"tracks": ["MPEG-1/2 Audio"]},
    "mediamtx": {
        "rtsp": {"media": [{"m": "m=audio 0 RTP/AVP 14", "rtpmap": [], "fmtp": []}]},
        "ffprobe_rtsp": {"streams": [{"codec_name": "mp3"}]},
        "rtmp": {"streams": [], "error": "rtmp://x/cam: I/O error"},
        "recording_mpegts": {"files": [{"name": "a.ts", "probe": {"streams": [{"codec_name": "mp3"}]}}]},
    },
    "go2rtc": {
        "rtsp": {"media": [{"m": "m=audio 0 RTP/AVP 96", "rtpmap": ["96 MPA/90000"], "fmtp": []}]},
        "stream.mp4": {"streams": [], "error": "http://x: Server returned 5XX Server Error reply"},
    },
    "browser_lowLatency": {
        "mediamtx hls (lowLatency)": {"first_picture_ms": None, "first_audio_ms": 298, "frames": 0, "errors": []},
        "go2rtc webrtc": {"first_picture_ms": None, "first_audio_ms": None, "frames": 0, "errors": ["WHEP 500 streams: codecs not matched"]},
    },
}


class DocsTables(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        results = Path(self.tmp.name) / "results"
        results.mkdir()
        (results / "mp3_cbr_44k_st.json").write_text(json.dumps(RESULT), encoding="utf-8")
        (results / "mp3_cbr_44k_st_mtx_packets.json").write_text("{}", encoding="utf-8")
        self.results = docs._load(Path(self.tmp.name))

    def test_packet_files_are_not_results(self) -> None:
        self.assertEqual(list(self.results), ["mp3_cbr_44k_st"])

    def test_rtsp_table_names_the_static_type_and_the_dynamic_map(self) -> None:
        row = docs.table_rtsp(self.results).splitlines()[-1]
        self.assertIn("static 14", row)
        self.assertIn("96 MPA/90000", row)
        self.assertIn("| mp3 |", row)

    def test_outputs_table_gives_the_reason_of_a_refusal(self) -> None:
        row = docs.table_outputs(self.results).splitlines()[-1]
        self.assertIn("no: I/O error", row)
        self.assertIn("no: HTTP 5xx", row)
        self.assertIn("ts: mp3", row)

    def test_browser_table_tells_playing_from_refusing(self) -> None:
        row = docs.table_browser(self.results).splitlines()[-1]
        self.assertIn("plays, sound 298 ms", row)
        self.assertIn("no: WHEP 500", row)

    def test_missing_support_file_is_said(self) -> None:
        self.assertIn("support.json", docs.table_support(Path(self.tmp.name)))

    def test_update_rewrites_only_the_marked_blocks(self) -> None:
        document = Path(self.tmp.name) / "doc.md"
        document.write_text("keep\n<!-- mpeg-table:rtsp -->\nold\n<!-- /mpeg-table -->\nalso keep\n", encoding="utf-8")
        self.assertEqual(docs.update(document, self.results, Path(self.tmp.name)), 1)
        text = document.read_text(encoding="utf-8")
        self.assertTrue(text.startswith("keep\n<!-- mpeg-table:rtsp -->\n| clip |"))
        self.assertTrue(text.endswith("<!-- /mpeg-table -->\nalso keep\n"))
        self.assertNotIn("old", text)


if __name__ == "__main__":
    unittest.main()
