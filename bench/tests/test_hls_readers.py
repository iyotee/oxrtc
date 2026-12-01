"""clients/hls_readers.py: the playlist parser a hundred readers share (H03)."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from clients import hls_readers  # noqa: E402

MASTER = """#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=2000000,CODECS="avc1.64001f,mp4a.40.2"
hls/playlist.m3u8?id=abc
"""

MEDIA = """#EXTM3U
#EXT-X-VERSION:9
#EXT-X-TARGETDURATION:1
#EXT-X-MEDIA-SEQUENCE:40
#EXT-X-MAP:URI="init.mp4?i=0"
#EXT-X-PART-INF:PART-TARGET=0.1
#EXTINF:1.000,
segment.m4s?id=abc&n=40
#EXTINF:1.000,
segment.m4s?id=abc&n=41
#EXT-X-PART:DURATION=0.1,URI="segment.m4s?id=abc&n=42&p=0"
#EXT-X-PRELOAD-HINT:TYPE=PART,URI="segment.m4s?id=abc&n=42&p=1"
"""


class Parse(unittest.TestCase):
    def test_a_master_playlist_names_its_media_playlist_against_its_own_address(self):
        pl = hls_readers.parse(MASTER, "http://127.0.0.1:1984/api/stream.m3u8?src=camera_1&mp4")
        self.assertEqual(pl.variants, ["http://127.0.0.1:1984/api/hls/playlist.m3u8?id=abc"])
        self.assertEqual(pl.segments, [])

    def test_a_media_playlist_lists_its_complete_segments_with_their_sequence_and_its_init(self):
        pl = hls_readers.parse(MEDIA, "http://h:1/api/hls/playlist.m3u8?id=abc")
        self.assertEqual(pl.segments, [(40, "http://h:1/api/hls/segment.m4s?id=abc&n=40"),
                                       (41, "http://h:1/api/hls/segment.m4s?id=abc&n=41")])
        self.assertEqual(pl.init, "http://h:1/api/hls/init.mp4?i=0")
        self.assertEqual(pl.target_s, 1.0)
        self.assertFalse(pl.endlist)

    def test_parts_and_hints_are_not_segments(self):
        pl = hls_readers.parse(MEDIA, "http://h/p.m3u8")
        self.assertFalse(any("p=" in uri for _, uri in pl.segments))

    def test_a_segment_already_fetched_is_not_asked_again(self):
        pl = hls_readers.parse(MEDIA, "http://h/p.m3u8")
        seen = {pl.segments[0][1]}
        self.assertEqual(hls_readers.fresh(pl, seen), [pl.segments[1][1]])

    def test_garbage_is_an_empty_playlist_not_an_error(self):
        pl = hls_readers.parse("\x00\x01 not a playlist\n#EXTINF:abc\n", "http://h/p.m3u8")
        self.assertEqual(pl.variants, [])
        self.assertEqual(pl.segments, [])  # an EXTINF with no name after it names no segment

    def test_a_gap_segment_is_skipped_but_counts_in_the_sequence(self):
        text = ("#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:7\n#EXTINF:1.0,\n#EXT-X-GAP\ngap.mp4\n#EXTINF:1.0,\nreal_seg8.mp4\n")
        pl = hls_readers.parse(text, "http://h/p.m3u8")
        self.assertEqual(pl.segments, [(8, "http://h/real_seg8.mp4")])

    def test_the_end_of_a_playlist_is_known(self):
        self.assertTrue(hls_readers.parse(MEDIA + "#EXT-X-ENDLIST\n", "http://h/p.m3u8").endlist)

    def test_an_attribute_with_a_comma_in_a_quoted_value(self):
        self.assertEqual(hls_readers._attribute('#EXT-X-MAP:URI="a,b.mp4",BYTERANGE="1@2"', "URI"), "a,b.mp4")


class Bounds(unittest.TestCase):
    def test_a_reader_whose_server_is_gone_ends_with_an_error_not_a_hang(self):
        results = hls_readers.run_readers("http://127.0.0.1:9/never", {}, 3, 1.0, ramp_s=0.1)
        self.assertEqual([r["status"] for r in results], ["error"] * 3)
        self.assertTrue(all(r["segments"] == 0 for r in results))


class StartingStream(unittest.TestCase):
    def test_a_first_playlist_answered_404_while_the_stream_starts_is_asked_again(self):
        import http.server
        import threading

        answers = iter([404, 503, 200])

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                code = next(answers, 200)
                body = b"#EXTM3U\n#EXT-X-ENDLIST\n" if code == 200 else b""
                self.send_response(code)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        results = hls_readers.run_readers(f"http://127.0.0.1:{server.server_address[1]}/x.m3u8", {}, 1, 3.0, 0.0)
        self.assertEqual(results[0]["status"], "ok")
        self.assertEqual(results[0]["retries"], 2)

    def test_a_404_that_stays_is_an_error_after_the_bound(self):
        import http.server
        import threading

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                self.send_response(404)
                self.send_header("Content-Length", "0")
                self.end_headers()

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        old = hls_readers.START_RETRY_S
        hls_readers.START_RETRY_S = 0.6
        self.addCleanup(setattr, hls_readers, "START_RETRY_S", old)
        results = hls_readers.run_readers(f"http://127.0.0.1:{server.server_address[1]}/x.m3u8", {}, 1, 3.0, 0.0)
        self.assertEqual(results[0]["status"], "error")
        self.assertGreaterEqual(results[0]["retries"], 1)
        self.assertIn("404", results[0]["errors"][0])


class Cookies(unittest.TestCase):
    """MediaMTX's HLS: a request without its cookie is redirected (cookieCheck) and, without the session
    cookie it sets (Secure, over http too), refused 401. A reader that keeps cookies as a player does gets in."""

    def serve(self):
        import http.server
        import threading

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                cookie = self.headers.get("Cookie", "")
                if "cookieCheck=1" not in cookie:
                    self.send_response(302)
                    self.send_header("Location", self.path.split("?")[0] + "?cookieCheck=1")
                    self.send_header("Set-Cookie", "cookieCheck=1; HttpOnly; Secure; SameSite=None")
                    self.send_header("Content-Length", "0")
                elif "hlsSession=s1" not in cookie and "second" in self.path:
                    self.send_response(401)
                    self.send_header("Content-Length", "0")
                else:
                    body = b"#EXTM3U\n"
                    self.send_response(200)
                    self.send_header("Set-Cookie", "hlsSession=s1; HttpOnly; Secure; SameSite=None")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    return
                self.end_headers()

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return f"http://127.0.0.1:{server.server_address[1]}"

    def test_a_reader_follows_the_cookie_check_and_sends_its_session_cookie_back(self):
        base = self.serve()
        reader = hls_readers.HlsReader(0, base + "/a/index.m3u8", {}, 1.0, 0.0)
        self.assertEqual(reader.fetch(base + "/a/index.m3u8"), b"#EXTM3U\n")
        self.assertEqual(reader.fetch(base + "/a/second.m3u8"), b"#EXTM3U\n")  # 401 without the session cookie

    def test_two_readers_do_not_share_their_cookies(self):
        base = self.serve()
        one = hls_readers.HlsReader(0, base, {}, 1.0, 0.0)
        two = hls_readers.HlsReader(1, base, {}, 1.0, 0.0)
        one.fetch(base + "/a/index.m3u8")
        with self.assertRaises(hls_readers.urllib.error.HTTPError):  # redirected, then no hlsSession cookie of its own
            two.fetch(base + "/a/second.m3u8")

    def test_a_client_without_cookies_is_refused(self):
        base = self.serve()
        with self.assertRaises(Exception):  # the redirect loops: no cookie is ever sent back
            hls_readers.urllib.request.urlopen(base + "/a/second.m3u8", timeout=3)


if __name__ == "__main__":
    unittest.main()
