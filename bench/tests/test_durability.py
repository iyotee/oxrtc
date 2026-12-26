"""durability.py: the newest-file walk and the polling sampler (F19B1)."""

import sys
import tempfile
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import durability  # noqa: E402


class NewestMtime(unittest.TestCase):
    def test_none_for_a_directory_that_does_not_exist_yet(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertIsNone(durability.newest_mtime(Path(tmp) / "not-there"))

    def test_none_for_an_empty_directory(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertIsNone(durability.newest_mtime(Path(tmp)))

    def test_the_latest_of_several_nested_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            older = root / "camera_1" / "a.mp4"
            newer = root / "camera_1" / "b.mp4"
            older.parent.mkdir(parents=True)
            older.write_bytes(b"x")
            time.sleep(0.05)
            newer.write_bytes(b"y")
            found = durability.newest_mtime(root)
            self.assertIsNotNone(found)
            self.assertAlmostEqual(found, newer.stat().st_mtime, delta=0.01)

    def test_bounded_walk_stops_counting_past_max_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for i in range(5):
                (root / f"f{i}.bin").write_bytes(b"x")
            # a cap of 2 still returns *a* mtime (one of the first two seen), never raises.
            self.assertIsNotNone(durability.newest_mtime(root, max_files=2))


class Sampler(unittest.TestCase):
    def test_a_sample_before_anything_exists_has_no_lag(self):
        with tempfile.TemporaryDirectory() as tmp:
            sampler = durability.DurabilitySampler(Path(tmp) / "rec")
            sample = sampler.sample_once()
            self.assertIsNone(sample["lag_s"])
            self.assertIsInstance(sample["t"], float)

    def test_a_sample_after_a_write_has_a_small_non_negative_lag(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "seg.mp4").write_bytes(b"x")
            sampler = durability.DurabilitySampler(root)
            sample = sampler.sample_once()
            self.assertIsNotNone(sample["lag_s"])
            self.assertGreaterEqual(sample["lag_s"], 0.0)
            self.assertLess(sample["lag_s"], 5.0)

    def test_start_then_stop_collects_samples_at_the_polled_interval(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            root.mkdir(exist_ok=True)
            sampler = durability.DurabilitySampler(root, interval=0.05).start()
            time.sleep(0.3)
            samples = sampler.stop()
            self.assertGreaterEqual(len(samples), 3)
            self.assertTrue(all(s["lag_s"] is None for s in samples))

    def test_stop_is_safe_before_start(self):
        sampler = durability.DurabilitySampler(Path("x"))
        self.assertEqual(sampler.stop(), [])

    def test_max_samples_bounds_a_long_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            sampler = durability.DurabilitySampler(Path(tmp), interval=0.01, max_samples=3).start()
            time.sleep(0.3)
            samples = sampler.stop()
            self.assertEqual(len(samples), 3)


class TreeSummary(unittest.TestCase):
    def test_no_directory_yet_is_all_zeros_and_no_delay(self):
        with tempfile.TemporaryDirectory() as tmp:
            summary = durability.tree_summary(Path(tmp) / "rec", began_at=time.time())
            self.assertEqual((summary["files"], summary["bytes"]), (0, 0))
            self.assertIsNone(summary["first_file_delay_s"])
            self.assertEqual(summary["segment_lengths_s"], [])

    def test_files_bytes_delay_and_segment_lengths(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            began = time.time()
            time.sleep(0.05)
            first = root / "s1.mp4"
            first.write_bytes(b"a" * 10)
            first_mtime = first.stat().st_mtime
            time.sleep(0.15)
            second = root / "s2.mp4"
            second.write_bytes(b"b" * 20)
            second_mtime = second.stat().st_mtime
            third = root / "s3.mp4"  # the newest: still "open" at the moment of the scan
            third.write_bytes(b"c" * 5)
            summary = durability.tree_summary(root, began_at=began)
            self.assertEqual(summary["files"], 3)
            self.assertEqual(summary["bytes"], 35)
            self.assertAlmostEqual(summary["first_file_delay_s"], first_mtime - began, delta=0.05)
            # one gap (s1 -> s2): s2 -> s3 is left out, s3 being the file still open.
            self.assertEqual(len(summary["segment_lengths_s"]), 1)
            self.assertAlmostEqual(summary["segment_lengths_s"][0], second_mtime - first_mtime, delta=0.05)

    def test_a_single_file_has_no_segment_length_yet(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "only.mp4").write_bytes(b"x")
            summary = durability.tree_summary(root, began_at=time.time())
            self.assertEqual(summary["files"], 1)
            self.assertEqual(summary["segment_lengths_s"], [])


class Retention(unittest.TestCase):
    """REC4: the sampler counts the files on disk and dates every deletion it sees."""

    def test_a_sample_counts_the_files_and_their_bytes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "camera_1").mkdir()
            (root / "camera_1" / "a.mp4").write_bytes(b"xx")
            (root / "camera_1" / "b.mp4").write_bytes(b"yyy")
            sample = durability.DurabilitySampler(root).sample_once()
            self.assertEqual((sample["files"], sample["bytes"]), (2, 5))

    def test_a_file_that_disappears_is_dated_by_the_first_poll_that_misses_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            old = root / "old.mp4"
            old.write_bytes(b"abcd")
            sampler = durability.DurabilitySampler(root)
            sampler.sample_once()
            self.assertEqual(sampler.deleted, [])
            old.unlink()
            before = time.time()
            sampler.sample_once()
            self.assertEqual(len(sampler.deleted), 1)
            gone = sampler.deleted[0]
            self.assertEqual((gone["name"], gone["size"]), ("old.mp4", 4))
            self.assertGreaterEqual(gone["deleted_at"], before)
            sampler.sample_once()
            self.assertEqual(len(sampler.deleted), 1, "a deletion is reported once")

    def test_a_file_that_never_existed_in_a_poll_is_not_a_deletion(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            sampler = durability.DurabilitySampler(root)
            sampler.sample_once()
            (root / "new.mp4").write_bytes(b"x")
            (root / "new.mp4").unlink()
            sampler.sample_once()
            self.assertEqual(sampler.deleted, [])


if __name__ == "__main__":
    unittest.main()
