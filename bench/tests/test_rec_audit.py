"""rec_audit.py: the frame-code audit of a recording (F19B2).

The pure part is held with codes written by hand; the decode is held on a real file FFmpeg writes with the bench's
own frame code burnt in, with and without pictures taken out of it.
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

import framecode  # noqa: E402
import rec_audit  # noqa: E402
from common import binary  # noqa: E402

WIDTH, HEIGHT, FPS = 640, 360, 10


class AuditCodes(unittest.TestCase):
    def test_consecutive_codes_lose_nothing(self):
        got = rec_audit.audit_codes(list(range(100, 160)))
        self.assertEqual((got["frames"], got["missing"], got["emitted"]), (60, 0, 60))
        self.assertEqual(got["ratio"], 1.0)

    def test_a_step_of_three_is_two_pictures_missing(self):
        got = rec_audit.audit_codes([10, 11, 12, 15, 16, 17])
        self.assertEqual((got["frames"], got["missing"], got["emitted"]), (6, 2, 8))
        self.assertAlmostEqual(got["ratio"], 6 / 8)

    def test_the_code_wraps_at_4096_without_a_loss(self):
        got = rec_audit.audit_codes([4093, 4094, 4095, 0, 1, 2])
        self.assertEqual(got["missing"], 0)

    def test_what_precedes_the_first_picture_is_not_a_loss(self):
        got = rec_audit.audit_codes(list(range(2000, 2030)))  # the camera had emitted 2000 pictures before
        self.assertEqual(got["missing"], 0)

    def test_a_picture_repeated_is_one_picture_and_no_loss(self):
        got = rec_audit.audit_codes([5, 6, 7, 7, 8, 9])
        self.assertEqual((got["frames"], got["missing"], got["repeats"], got["breaks"]), (5, 0, 1, 0))
        self.assertEqual(got["ratio"], 1.0)

    def test_a_jump_no_loss_explains_is_a_break(self):
        got = rec_audit.audit_codes(list(range(0, 10)) + list(range(3000, 3010)))
        self.assertEqual(got["missing"], 0)
        self.assertEqual(got["breaks"], 1)

    def test_an_unreadable_picture_is_counted_apart_and_never_as_lost(self):
        got = rec_audit.audit_codes([20, 21, -1, 22, 23])
        self.assertEqual((got["frames"], got["unreadable"], got["missing"]), (4, 1, 0))
        self.assertEqual(rec_audit.audit_codes([20, 21, -1, 22, 23])["emitted"], 4)

    def test_no_picture_gives_no_ratio(self):
        got = rec_audit.audit_codes([])
        self.assertEqual((got["frames"], got["emitted"]), (0, 0))
        self.assertIsNone(got["ratio"])


@unittest.skipUnless(binary("ffmpeg"), "ffmpeg is needed to write the file the audit decodes")
class DecodeARealFile(unittest.TestCase):
    def _write(self, path: Path, *, seconds: int, drop: tuple[int, int] | None = None) -> None:
        chain = framecode.ffmpeg_filter()
        if drop:
            chain += f",select='not(between(n\\,{drop[0]}\\,{drop[1]}))',setpts=N/({FPS}*TB)"
        argv = [binary("ffmpeg"), "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi",
                "-i", f"testsrc=size={WIDTH}x{HEIGHT}:rate={FPS}:duration={seconds}", "-vf", chain,
                "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", str(FPS), str(path)]
        subprocess.run(argv, check=True, timeout=120)

    def test_every_picture_of_a_whole_file_is_read_and_none_is_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "a.mp4"
            self._write(path, seconds=3)
            codes = rec_audit.decoded_codes(path, WIDTH)
            got = rec_audit.audit_codes(codes)
            self.assertEqual(got["frames"], 3 * FPS, codes)
            self.assertEqual((got["missing"], got["ratio"]), (0, 1.0))

    def test_pictures_taken_out_of_a_file_are_counted_as_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "a.mp4"
            self._write(path, seconds=3, drop=(10, 14))
            got = rec_audit.audit_codes(rec_audit.decoded_codes(path, WIDTH))
            self.assertEqual((got["frames"], got["missing"]), (3 * FPS - 5, 5), got)

    def test_a_file_that_is_not_a_video_reads_as_no_pictures(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "junk.mp4"
            path.write_bytes(b"\x00" * 2000)
            self.assertEqual(rec_audit.decoded_codes(path, WIDTH), [])

    def test_a_tree_merges_its_files_per_stream_and_adds_the_streams_up(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "camera_1").mkdir()
            (root / "camera_2").mkdir()
            self._write(root / "camera_1" / "a.mp4", seconds=2)
            self._write(root / "camera_2" / "a.mp4", seconds=2, drop=(5, 6))
            got = rec_audit.audit_tree(root, WIDTH)
            self.assertEqual(sorted(got["streams"]), ["camera_1", "camera_2"])
            self.assertEqual((got["frames"], got["missing"]), (2 * FPS * 2 - 2, 2), got)
            self.assertAlmostEqual(got["ratio"], (4 * FPS - 2) / (4 * FPS))

    def test_a_directory_that_does_not_exist_is_an_empty_audit(self):
        got = rec_audit.audit_tree(Path(tempfile.gettempdir()) / "no-such-rec-dir-f19b2", WIDTH)
        self.assertEqual((got["streams"], got["frames"]), ({}, 0))
        self.assertIsNone(got["ratio"])


if __name__ == "__main__":
    unittest.main()
