"""hls_src/origin.py and replay.py: the origin the reference matrix reads servers against (HSPR1)."""

import gzip
import http.client
import ssl
import sys
import tempfile
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from hls_src.origin import Origin, Rule, client_hello, digest_ok, parse_range  # noqa: E402
from hls_src.replay import Replay, Vod  # noqa: E402

VOD = """#EXTM3U
#EXT-X-VERSION:7
#EXT-X-TARGETDURATION:2
#EXT-X-MEDIA-SEQUENCE:0
#EXT-X-PLAYLIST-TYPE:VOD
#EXT-X-MAP:URI="init.mp4"
#EXT-X-KEY:METHOD=AES-128,URI="k.key"
#EXTINF:2.000000,
s0.m4s
#EXTINF:2.000000,
s1.m4s
#EXT-X-DISCONTINUITY
#EXTINF:2.000000,
s2.m4s
#EXTINF:2.000000,
s3.m4s
#EXTINF:2.000000,
s4.m4s
#EXT-X-ENDLIST
"""


def get(url, headers=None, opener=None):
    request = urllib.request.Request(url, headers=headers or {})
    try:
        with (opener or urllib.request.build_opener()).open(request, timeout=10) as answer:
            return answer.status, dict(answer.headers), answer.read()
    except urllib.error.HTTPError as err:
        return err.code, dict(err.headers), err.read()


class OriginTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = Path(self.dir.name)
        (self.root / "a.ts").write_bytes(bytes(range(256)) * 4)
        (self.root / "p.m3u8").write_text("#EXTM3U\n" + "#EXTINF:2,\nseg.ts\n" * 20, encoding="utf-8")
        self.origin = Origin(root=self.root)

    def tearDown(self):
        self.origin.stop()
        self.dir.cleanup()

    def start(self, **kwargs):
        for key, value in kwargs.items():
            setattr(self.origin, key, value)
        return self.origin.start()

    def test_file_types_and_log(self):
        self.start()
        status, headers, body = get(self.origin.url + "/a.ts?x=1", {"User-Agent": "probe/1"})
        self.assertEqual((status, headers["Content-Type"], len(body)), (200, "video/mp2t", 1024))
        entry = self.origin.wait_for(1)[-1]
        self.assertEqual((entry["path"], entry["query"], entry["status"], entry["bytes"]), ("/a.ts", "x=1", 200, 1024))
        self.assertEqual(entry["headers"]["user-agent"], "probe/1")
        self.assertEqual(get(self.origin.url + "/missing.ts")[0], 404)

    def test_wrong_and_absent_content_type(self):
        self.start(types="wrong")
        self.assertEqual(get(self.origin.url + "/p.m3u8")[1]["Content-Type"], "application/octet-stream")
        self.origin.types = "none"
        self.assertNotIn("Content-Type", get(self.origin.url + "/p.m3u8")[1])

    def test_ranges(self):
        self.start()
        status, headers, body = get(self.origin.url + "/a.ts", {"Range": "bytes=10-19"})
        self.assertEqual((status, headers["Content-Range"], body), (206, "bytes 10-19/1024", bytes(range(10, 20))))
        self.assertEqual(get(self.origin.url + "/a.ts", {"Range": "bytes=-4"})[2], bytes([252, 253, 254, 255]))
        self.assertEqual(get(self.origin.url + "/a.ts", {"Range": "bytes=5000-"})[0], 416)
        self.assertEqual(parse_range("bytes=0-0,5-6", 100), None)
        self.assertEqual(parse_range("bytes=90-", 100), (90, 99))

    def test_etag_and_gzip(self):
        self.start()
        _, headers, _ = get(self.origin.url + "/a.ts")
        self.assertEqual(get(self.origin.url + "/a.ts", {"If-None-Match": headers["ETag"]})[0], 304)
        status, headers, body = get(self.origin.url + "/p.m3u8", {"Accept-Encoding": "gzip"})
        self.assertEqual((status, headers.get("Content-Encoding")), (200, "gzip"))
        self.assertTrue(gzip.decompress(body).startswith(b"#EXTM3U"))
        self.assertNotIn("Content-Encoding", get(self.origin.url + "/p.m3u8")[1])

    def test_rules_status_token_redirect_cookie(self):
        self.start(rules=[Rule("/a.ts", status=500, times=1), Rule("/p.m3u8", token="t1", cookie="sid=abc"),
                          Rule("/r", redirect="/a.ts")])
        self.assertEqual(get(self.origin.url + "/a.ts")[0], 500)
        self.assertEqual(get(self.origin.url + "/a.ts")[0], 200)  # `times=1`
        self.assertEqual(get(self.origin.url + "/p.m3u8")[0], 403)
        status, headers, _ = get(self.origin.url + "/p.m3u8?token=t1")
        self.assertEqual((status, headers["Set-Cookie"]), (200, "sid=abc"))
        self.assertEqual(get(self.origin.url + "/r")[0:1], (200,))  # urllib follows the 302

    def test_basic_and_digest(self):
        self.start(rules=[Rule("/a.ts", auth=("basic", "u", "p")), Rule("/p.m3u8", auth=("digest", "u", "p"))])
        self.assertEqual(get(self.origin.url + "/a.ts")[0], 401)
        self.assertEqual(get(self.origin.url + "/a.ts", {"Authorization": "Basic dTpw"})[0], 200)
        manager = urllib.request.HTTPPasswordMgrWithDefaultRealm()
        manager.add_password(None, self.origin.url, "u", "p")
        opener = urllib.request.build_opener(urllib.request.HTTPDigestAuthHandler(manager))
        self.assertEqual(get(self.origin.url + "/p.m3u8", opener=opener)[0], 200)
        bad = urllib.request.HTTPPasswordMgrWithDefaultRealm()
        bad.add_password(None, self.origin.url, "u", "wrong")
        self.assertEqual(get(self.origin.url + "/p.m3u8", opener=urllib.request.build_opener(urllib.request.HTTPDigestAuthHandler(bad)))[0], 401)
        self.assertFalse(digest_ok('Digest username="u"', "GET", "u", "p", set()))

    def test_truncate_endless_slow_and_drop(self):
        self.start(rules=[Rule("/a.ts", truncate=100, times=1), Rule("/p.m3u8", drop=True, times=1),
                          Rule("/e", endless=10 * 1024 * 1024 * 1024)])
        conn = http.client.HTTPConnection("127.0.0.1", self.origin.port, timeout=5)
        conn.request("GET", "/a.ts")
        answer = conn.getresponse()
        self.assertEqual(answer.getheader("Content-Length"), "1024")
        with self.assertRaises(http.client.IncompleteRead):
            answer.read()
        conn.close()
        with self.assertRaises((OSError, http.client.HTTPException)):
            get(self.origin.url + "/p.m3u8")
        conn = http.client.HTTPConnection("127.0.0.1", self.origin.port, timeout=5)
        conn.request("GET", "/e")
        answer = conn.getresponse()
        self.assertEqual(int(answer.getheader("Content-Length")), 10 * 1024 ** 3)
        self.assertEqual(len(answer.read(200000)), 200000)
        conn.close()
        self.assertEqual({e.get("fault") for e in self.origin.log if e["path"] in ("/a.ts", "/p.m3u8")}, {"truncate", "drop"})

    def test_rule_window_and_delay(self):
        self.start(rules=[Rule("/a.ts", status=503, start=0.0, end=0.4)])
        self.assertEqual(get(self.origin.url + "/a.ts")[0], 503)
        import time

        time.sleep(0.5)
        self.assertEqual(get(self.origin.url + "/a.ts")[0], 200)

    def test_keepalive_is_one_client_port(self):
        self.start()
        conn = http.client.HTTPConnection("127.0.0.1", self.origin.port, timeout=5)
        for _ in range(3):
            conn.request("GET", "/a.ts")
            conn.getresponse().read()
        conn.close()
        self.assertEqual(len({e["client"] for e in self.origin.log}), 1)

    def test_proxy_logs_what_it_forwards(self):
        self.start()
        front = Origin(upstream=self.origin.url).start()
        try:
            status, _, body = get(front.url + "/a.ts?_HLS_msn=3&_HLS_skip=YES")
            self.assertEqual((status, len(body)), (200, 1024))
            self.assertEqual(front.log[-1]["query"], "_HLS_msn=3&_HLS_skip=YES")
            self.assertTrue(front.log[-1]["proxied"])
        finally:
            front.stop()

    def test_tls_alpn_is_logged(self):
        self.start(tls=True, alpn=("http/1.1",))
        context = ssl.create_default_context()
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        context.set_alpn_protocols(["h2", "http/1.1"])
        conn = http.client.HTTPSConnection("127.0.0.1", self.origin.port, context=context, timeout=5)
        conn.request("GET", "/a.ts")
        conn.getresponse().read()
        conn.close()
        self.assertEqual(self.origin.log[-1]["alpn"], "http/1.1")
        self.assertEqual(urlsplit(self.origin.url).scheme, "https")

    def test_client_hello_names_alpn_and_server(self):
        context = ssl.create_default_context()
        context.set_alpn_protocols(["h2", "http/1.1"])
        incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
        wrapped = context.wrap_bio(incoming, outgoing, server_hostname="origin.test")
        with self.assertRaises(ssl.SSLWantReadError):
            wrapped.do_handshake()
        self.assertEqual(client_hello(outgoing.read()), {"alpn_offered": ["h2", "http/1.1"], "sni": "origin.test"})
        self.assertEqual(client_hello(b"GET / HTTP/1.1\r\n"), {"alpn_offered": [], "sni": None})
        self.assertEqual(client_hello(b"\x16\x03\x01"), {"alpn_offered": [], "sni": None})

    def test_a_failed_handshake_is_logged_with_its_alpn(self):
        self.start(tls=True)
        context = ssl.create_default_context()  # the origin's certificate is self-signed: this client refuses it
        context.set_alpn_protocols(["h2", "http/1.1"])
        with self.assertRaises((ssl.SSLError, OSError)):
            http.client.HTTPSConnection("127.0.0.1", self.origin.port, context=context, timeout=5).request("GET", "/a.ts")
        entry = self.origin.wait_for(1)[0]
        self.assertEqual((entry["method"], entry["alpn_offered"]), ("TLS", ["h2", "http/1.1"]))

    def test_alias_answers_as_another_path(self):
        self.start(aliases={"/stream": "/p.m3u8"})
        self.assertEqual(get(self.origin.url + "/stream?id=1")[2][:7], b"#EXTM3U")

    def test_path_cannot_leave_the_root(self):
        self.start()
        conn = http.client.HTTPConnection("127.0.0.1", self.origin.port, timeout=5)
        conn.request("GET", "/../origin.py")
        self.assertEqual(conn.getresponse().status, 404)


class ReplayTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = Path(self.dir.name)
        (self.root / "v.m3u8").write_text(VOD, encoding="utf-8")
        (self.root / "s0.m4s").write_bytes(b"x")

    def tearDown(self):
        self.dir.cleanup()

    def replay(self, **kwargs):
        return Replay(self.root, ["v.m3u8"], **{"lead": 0.0, **kwargs})

    def test_parse_keeps_entries_and_durations(self):
        vod = Vod.parse(VOD)
        self.assertEqual((len(vod.entries), vod.durations), (5, [2.0] * 5))
        self.assertIn("#EXT-X-DISCONTINUITY", vod.entries[2])
        self.assertNotIn("#EXT-X-ENDLIST", vod.header)

    def test_window_slides_one_segment_per_duration(self):
        r = self.replay(window=2, base_seq=100)
        text = r.playlist("v.m3u8", 0.0)
        self.assertIn("#EXT-X-MEDIA-SEQUENCE:100", text)
        self.assertEqual([ln for ln in text.splitlines() if ln.endswith(".m4s")], ["s0.m4s", "s1.m4s"])
        self.assertNotIn("#EXT-X-ENDLIST", text)
        later = r.playlist("v.m3u8", 4.1)
        self.assertIn("#EXT-X-MEDIA-SEQUENCE:102", later)
        self.assertEqual([ln for ln in later.splitlines() if ln.endswith(".m4s")], ["s2.m4s", "s3.m4s"])
        # the key and the map were stated once at the top of the VOD: a later window carries them
        self.assertIn('#EXT-X-MAP:URI="init.mp4"', later)
        self.assertIn('#EXT-X-KEY:METHOD=AES-128,URI="k.key"', later)
        self.assertNotIn("#EXT-X-DISCONTINUITY-SEQUENCE", later)  # the entry that carries it is still shown
        self.assertIn("#EXT-X-DISCONTINUITY-SEQUENCE:1", r.playlist("v.m3u8", 6.1))

    def test_stall_endlist_loop_and_restart(self):
        self.assertIn("s4.m4s", self.replay(window=2).playlist("v.m3u8", 500.0))
        self.assertNotIn("ENDLIST", self.replay(window=2).playlist("v.m3u8", 500.0))
        self.assertTrue(self.replay(window=2, on_end="endlist").playlist("v.m3u8", 500.0).rstrip().endswith("#EXT-X-ENDLIST"))
        restart = self.replay(window=2, restarts=[6.0])
        self.assertIn("#EXT-X-MEDIA-SEQUENCE:0", restart.playlist("v.m3u8", 6.2))
        self.assertIn("#EXT-X-MEDIA-SEQUENCE:2", restart.playlist("v.m3u8", 5.9))
        loop = self.replay(window=2, on_end="loop")
        self.assertIn("#EXT-X-MEDIA-SEQUENCE:0", loop.playlist("v.m3u8", 10.5))

    def test_default_lead_publishes_between_the_multiples_of_a_segment(self):
        r = Replay(self.root, ["v.m3u8"], window=2)  # 2 s segments, lead 1.1 s: a segment appears at 0.9 s, 2.9 s...
        names = lambda age: [ln for ln in r.playlist("v.m3u8", age).splitlines() if ln.endswith(".m4s")]  # noqa: E731
        self.assertEqual(names(0.0), ["s0.m4s", "s1.m4s"])
        self.assertEqual(names(0.85), ["s0.m4s", "s1.m4s"])
        self.assertEqual(names(0.95), ["s1.m4s", "s2.m4s"])
        self.assertEqual(names(2.85), ["s1.m4s", "s2.m4s"])
        self.assertEqual(names(2.95), ["s2.m4s", "s3.m4s"])

    def test_limit_ends_the_origin(self):
        r = self.replay(window=2, limit=3, on_end="endlist")
        self.assertEqual([ln for ln in r.playlist("v.m3u8", 100.0).splitlines() if ln.endswith(".m4s")], ["s1.m4s", "s2.m4s"])
        self.assertIn("ENDLIST", r.playlist("v.m3u8", 100.0))

    def test_freeze_repeats_one_playlist(self):
        r = self.replay(window=2, freeze=(2.0, 100.0))
        self.assertEqual(r.playlist("v.m3u8", 2.5), r.playlist("v.m3u8", 50.0))

    def test_origin_serves_a_replay_and_its_files(self):
        origin = Origin(replays={"/live/": self.replay(window=2)}).start()
        try:
            status, headers, body = get(origin.url + "/live/v.m3u8")
            self.assertEqual((status, headers["Content-Type"]), (200, "application/vnd.apple.mpegurl"))
            self.assertIn(b"s0.m4s", body)
            self.assertEqual(get(origin.url + "/live/s0.m4s")[2], b"x")
        finally:
            origin.stop()

    def test_wallclock_pdt(self):
        text = VOD.replace("#EXTINF:2.000000,\ns0", "#EXT-X-PROGRAM-DATE-TIME:2000-01-01T00:00:00.000Z\n#EXTINF:2.000000,\ns0")
        (self.root / "v.m3u8").write_text(text, encoding="utf-8")
        line = [ln for ln in self.replay(window=2, wallclock_pdt=True).playlist("v.m3u8", 0).splitlines() if "PROGRAM-DATE" in ln]
        self.assertFalse(line[0].startswith("#EXT-X-PROGRAM-DATE-TIME:2000"))


if __name__ == "__main__":
    unittest.main()
