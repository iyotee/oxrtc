"""clients/hls_probe.mjs presents a headless Chromium as the browser it is when a person runs it.

go2rtc's /api/stream.mp4 answers a user agent with " Safari/" and no " Chrome/" with a 301 to HLS (it takes it for
Safari), and a headless Chromium's is "HeadlessChrome/n Safari/..": without the probe's change M02's go2rtc cells were
six runs of "no supported source was found" (Edge plays no HLS). The stub below answers as go2rtc does.

Skipped where node, Playwright, the player libraries, ffmpeg or a browser are not installed.
"""

from __future__ import annotations

import http.server
import json
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from common import binary  # noqa: E402

PROBE = BENCH / "clients" / "hls_probe.mjs"


class Stub(http.server.BaseHTTPRequestHandler):
    media = b""
    seen: list[tuple[str, int]] = []

    def do_GET(self):  # noqa: N802
        ua = self.headers.get("User-Agent", "")
        safari = " Safari/" in ua and " Chrome/" not in ua
        if self.path.startswith("/x.mp4") and safari:
            self.send_response(301)
            self.send_header("Location", "/x.m3u8")
            self.send_header("Content-Length", "0")
            self.end_headers()
            Stub.seen.append((ua, 301))
            return
        if self.path.startswith("/x.mp4"):
            self.send_response(200)
            self.send_header("Content-Type", "video/mp4")
            self.send_header("Content-Length", str(len(Stub.media)))
            self.end_headers()
            self.wfile.write(Stub.media)
            Stub.seen.append((ua, 200))
            return
        self.send_response(404)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def log_message(self, *args):
        pass


class ProbeUserAgent(unittest.TestCase):
    def test_a_headless_chromium_is_not_taken_for_safari(self):
        node, ffmpeg = binary("node"), binary("ffmpeg")
        if node is None or ffmpeg is None:
            self.skipTest("node or ffmpeg not found")
        if not (BENCH / "clients" / "node_modules" / "hls.js").is_dir():
            self.skipTest("the player libraries are not installed (npm install in bench/clients)")
        with tempfile.TemporaryDirectory() as tmp:
            mp4 = Path(tmp) / "x.mp4"
            made = subprocess.run([ffmpeg, "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25",
                                   "-t", "3", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-movflags", "+faststart",
                                   str(mp4)], capture_output=True, timeout=60)
            if made.returncode:
                self.skipTest("ffmpeg could not make a clip")
            Stub.media, Stub.seen = mp4.read_bytes(), []
            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            job = {"channel": "msedge", "plays": [{"name": "p", "kind": "mp4", "wave": 0, "seconds": 4, "pre_ms": 0,
                                                     "upstream": f"http://127.0.0.1:{server.server_address[1]}",
                                                     "auth": None, "url": "/x.mp4", "width": 320}]}
            (Path(tmp) / "job.json").write_text(json.dumps(job), encoding="utf-8")
            try:
                subprocess.run([node, str(PROBE), str(Path(tmp) / "job.json"), str(Path(tmp) / "out.json")],
                               capture_output=True, timeout=90)
            finally:
                server.shutdown()
            try:
                out = json.loads((Path(tmp) / "out.json").read_text(encoding="utf-8"))
            except (OSError, ValueError):
                self.skipTest("the probe wrote no answer (no Playwright or no browser here)")
        if out.get("error"):
            self.skipTest("the probe could not start a browser: " + out["error"][:80])
        self.assertTrue(Stub.seen, "the stub was never asked")
        self.assertTrue(all(code == 200 for _, code in Stub.seen), Stub.seen)
        self.assertIsNotNone(out["plays"][0].get("first_picture_ms") if "first_picture_ms" in out["plays"][0] else None,
                             out)


if __name__ == "__main__":
    unittest.main()
