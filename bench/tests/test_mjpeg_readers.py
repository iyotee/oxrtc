"""clients/mjpeg_readers.py: the cutter of a multipart Motion JPEG body, and a reader against a server of its own."""

import http.server
import sys
import threading
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from clients import mjpeg_readers  # noqa: E402

# SOI, an APP1 segment holding a thumbnail's own SOI and EOI (an EXIF picture), a scan with a stuffed FF, EOI.
THUMB = b"\xff\xd8\xff\xd9"
PICTURE = (b"\xff\xd8" + b"\xff\xe1" + (len(THUMB) + 2).to_bytes(2, "big") + THUMB
           + b"\xff\xda\x00\x04ab" + b"\x11\xff\x00\x22\xff\xd0\x33" + b"\xff\xd9")
PART = b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: %d\r\n\r\n" % len(PICTURE) + PICTURE + b"\r\n"


class Cutter(unittest.TestCase):
    def test_pictures_are_cut_whatever_the_chunking(self):
        body = PART * 5
        for step in (1, 3, 7, 64, len(body)):
            cutter = mjpeg_readers.PictureCutter()
            sizes = []
            for i in range(0, len(body), step):
                sizes += cutter.feed(body[i:i + step])
            self.assertEqual(sizes, [len(PICTURE)] * 5, f"chunks of {step}")
            self.assertEqual(cutter.pictures, 5)

    def test_a_thumbnail_inside_a_segment_does_not_end_the_picture(self):
        cutter = mjpeg_readers.PictureCutter()
        self.assertEqual(cutter.feed(PICTURE), [len(PICTURE)])

    def test_a_body_with_no_picture_gives_none(self):
        cutter = mjpeg_readers.PictureCutter()
        self.assertEqual(cutter.feed(b"HTTP nothing here" * 100), [])
        self.assertEqual(cutter.pictures, 0)

    def test_an_endless_picture_is_bounded(self):
        cutter = mjpeg_readers.PictureCutter()
        old = mjpeg_readers.MAX_PICTURE
        mjpeg_readers.MAX_PICTURE = 1000
        try:
            cutter.feed(b"\xff\xd8\xff\xda\x00\x04ab")
            for _ in range(20):
                cutter.feed(b"x" * 200)
            self.assertTrue(cutter.overflow)
            self.assertLessEqual(len(cutter.buffer), 1000)
        finally:
            mjpeg_readers.MAX_PICTURE = old


class Server(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):  # noqa: D102
        pass

    def do_GET(self):  # noqa: N802
        if self.path.startswith("/empty"):
            self.send_response(200)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Type", "multipart/x-mixed-replace; boundary=frame")
        self.end_headers()
        if self.path.startswith("/burst"):
            # What a server with a cached group of pictures does: many at once, then the camera's own pace.
            try:
                self.wfile.write(PART * 100)
                until = time.monotonic() + 2.5
                while time.monotonic() < until:
                    time.sleep(0.05)
                    self.wfile.write(PART)
                    self.wfile.flush()
            except OSError:
                pass
            return
        try:
            for _ in range(10):
                self.wfile.write(PART)
                self.wfile.flush()
        except OSError:
            pass


class Readers(unittest.TestCase):
    def setUp(self):
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Server)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.server.server_address[1]}"

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()

    def test_three_readers_count_ten_pictures_each_and_the_first_one_is_timed(self):
        results = mjpeg_readers.run_readers(self.base + "/stream", {}, 3, 3.0)
        self.assertEqual([r["pictures"] for r in results], [10, 10, 10])
        self.assertTrue(all(r["first_picture_ms"] is not None for r in results))
        self.assertTrue(all(r["content_type"].startswith("multipart/x-mixed-replace") for r in results))

    def test_the_rate_leaves_out_the_pictures_sent_at_the_join(self):
        old = mjpeg_readers.SETTLE_S
        mjpeg_readers.SETTLE_S = 0.5
        try:
            (result,) = mjpeg_readers.run_readers(self.base + "/burst", {}, 1, 2.0)
        finally:
            mjpeg_readers.SETTLE_S = old
        self.assertGreater(result["pictures"], 100)  # every picture is counted
        self.assertTrue(5 < result["pictures_per_s"] < 25, result["pictures_per_s"])  # the pace after the join: 20

    def test_a_stream_that_ends_before_it_settled_has_no_rate(self):
        (result,) = mjpeg_readers.run_readers(self.base + "/stream", {}, 1, 2.0)
        self.assertEqual((result["pictures"], result["pictures_per_s"]), (10, None))

    def test_an_empty_body_is_a_reader_with_no_picture(self):
        (result,) = mjpeg_readers.run_readers(self.base + "/empty", {}, 1, 2.0)
        self.assertEqual((result["status"], result["pictures"], result["first_picture_ms"]), (200, 0, None))


if __name__ == "__main__":
    unittest.main()
