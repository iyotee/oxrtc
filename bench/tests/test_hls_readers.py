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

    def test_the_end_of_a_playlist_is_known(self):
        self.assertTrue(hls_readers.parse(MEDIA + "#EXT-X-ENDLIST\n", "http://h/p.m3u8").endlist)

    def test_an_attribute_with_a_comma_in_a_quoted_value(self):
        self.assertEqual(hls_readers._attribute('#EXT-X-MAP:URI="a,b.mp4",BYTERANGE="1@2"', "URI"), "a,b.mp4")


class Bounds(unittest.TestCase):
    def test_a_reader_whose_server_is_gone_ends_with_an_error_not_a_hang(self):
        results = hls_readers.run_readers("http://127.0.0.1:9/never", {}, 3, 1.0, ramp_s=0.1)
        self.assertEqual([r["status"] for r in results], ["error"] * 3)
        self.assertTrue(all(r["segments"] == 0 for r in results))


if __name__ == "__main__":
    unittest.main()
