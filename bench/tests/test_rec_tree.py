"""rec_tree.py: the mtxi box reader/patcher and the synthetic multi-segment tree builder (F19B1).

No MediaMTX process runs here: the fixture is a small ISOBMFF tree built by hand, the same shape
go2rtc_boxes.go (refs/mediamtx) writes - a smoke run proves it against a real one."""

import sys
import tempfile
import unittest
from datetime import UTC, datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import rec_tree  # noqa: E402

STREAM_ID = bytes(range(16))


def _box(typ: bytes, content: bytes) -> bytes:
    return (8 + len(content)).to_bytes(4, "big") + typ + content


def _mtxi(stream_id: bytes = STREAM_ID, segment_number: int = 0, dts_ns: int = 1_000, ntp_ns: int = 2_000) -> bytes:
    content = (
        b"\x00\x00\x00\x00" + stream_id + segment_number.to_bytes(8, "big")
        + int(dts_ns).to_bytes(8, "big", signed=True) + int(ntp_ns).to_bytes(8, "big", signed=True)
    )
    return _box(b"mtxi", content)


def fixture_bytes(**mtxi_kwargs) -> bytes:
    moov = _box(b"moov", _box(b"udta", _mtxi(**mtxi_kwargs)) + _box(b"mvhd", b"\x00" * 100))
    ftyp = _box(b"ftyp", b"mp42" + (0).to_bytes(4, "big") + b"isommp41mp42")
    mdat = _box(b"mdat", b"\xAB" * 32)
    return ftyp + moov + mdat


class BoxWalk(unittest.TestCase):
    def test_find_box_walks_nested_types(self):
        data = fixture_bytes()
        found = rec_tree.find_box(data, [b"moov", b"udta", b"mtxi"])
        self.assertIsNotNone(found)
        start, end = found
        self.assertEqual(end - start, rec_tree.MTXI_CONTENT_LEN)

    def test_find_box_is_none_for_a_missing_path(self):
        data = fixture_bytes()
        self.assertIsNone(rec_tree.find_box(data, [b"moov", b"udta", b"zzzz"]))
        self.assertIsNone(rec_tree.find_box(data, [b"nope"]))

    def test_an_empty_path_is_the_whole_range(self):
        data = fixture_bytes()
        self.assertEqual(rec_tree.find_box(data, []), (0, len(data)))


class Mtxi(unittest.TestCase):
    def test_read_mtxi(self):
        data = fixture_bytes(segment_number=3, dts_ns=123_456, ntp_ns=789_012)
        mtxi = rec_tree.read_mtxi(data)
        self.assertEqual(mtxi["stream_id"], STREAM_ID)
        self.assertEqual(mtxi["segment_number"], 3)
        self.assertEqual(mtxi["dts_ns"], 123_456)
        self.assertEqual(mtxi["ntp_ns"], 789_012)

    def test_no_mtxi_is_refused(self):
        data = _box(b"ftyp", b"x") + _box(b"moov", _box(b"mvhd", b"\x00" * 10))
        with self.assertRaises(rec_tree.NoMtxi):
            rec_tree.read_mtxi(data)

    def test_patch_mtxi_changes_only_the_three_fields(self):
        data = bytearray(fixture_bytes(segment_number=0, dts_ns=0, ntp_ns=0))
        before = rec_tree.read_mtxi(bytes(data))
        rec_tree.patch_mtxi(data, before["offset"], segment_number=7, dts_ns=-5, ntp_ns=999)
        after = rec_tree.read_mtxi(bytes(data))
        self.assertEqual(after["stream_id"], before["stream_id"])
        self.assertEqual(after["segment_number"], 7)
        self.assertEqual(after["dts_ns"], -5)
        self.assertEqual(after["ntp_ns"], 999)
        self.assertEqual(len(data), len(fixture_bytes()), "patch_mtxi never changes the file's length")


class SegmentName(unittest.TestCase):
    def test_the_template(self):
        wall = datetime(2026, 12, 8, 10, 30, 1, 500000, tzinfo=UTC)
        self.assertEqual(rec_tree.segment_name(wall, "mp4"), "2026-12-08_10-30-01-500000_+0000.mp4")

    def test_a_naive_datetime_is_refused(self):
        with self.assertRaises(ValueError):
            rec_tree.segment_name(datetime(2026, 12, 8), "mp4")


class Build(unittest.TestCase):
    def test_a_tree_of_consecutive_segments(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fixture = tmp_path / "fixture.mp4"
            fixture.write_bytes(fixture_bytes(segment_number=0, dts_ns=1_000_000_000, ntp_ns=2_000_000_000))
            dest = tmp_path / "rec"
            start = datetime(2026, 1, 1, tzinfo=UTC)
            paths = rec_tree.build(fixture, dest, count=5, segment_s=60, stream="camera_1", start=start)
            self.assertEqual(len(paths), 5)
            self.assertTrue(all(p.is_file() for p in paths))
            self.assertEqual([p.parent for p in paths], [dest / "camera_1"] * 5)
            # consecutive mtxi numbers, each segment_s apart, one run (the stream id never changes)
            infos = [rec_tree.read_mtxi(p.read_bytes()) for p in paths]
            self.assertEqual([info["segment_number"] for info in infos], [0, 1, 2, 3, 4])
            self.assertEqual({info["stream_id"] for info in infos}, {STREAM_ID})
            step_ns = 60 * rec_tree.NS_PER_S
            self.assertEqual([info["dts_ns"] for info in infos], [1_000_000_000 + i * step_ns for i in range(5)])
            self.assertEqual([info["ntp_ns"] for info in infos], [2_000_000_000 + i * step_ns for i in range(5)])
            # wall names: strictly increasing, 60 s apart
            names = sorted(p.name for p in paths)
            self.assertEqual(names, [rec_tree.segment_name(start + timedelta(seconds=60 * i), "mp4") for i in range(5)])

    def test_a_fixture_with_no_mtxi_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            fixture = Path(tmp) / "no_mtxi.mp4"
            fixture.write_bytes(_box(b"ftyp", b"x") + _box(b"moov", _box(b"mvhd", b"\x00" * 4)))
            with self.assertRaises(rec_tree.NoMtxi):
                rec_tree.build(fixture, Path(tmp) / "rec", count=1, segment_s=60)

    def test_count_zero_writes_nothing(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fixture = tmp_path / "fixture.mp4"
            fixture.write_bytes(fixture_bytes())
            self.assertEqual(rec_tree.build(fixture, tmp_path / "rec", count=0, segment_s=60), [])

    def test_negative_count_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fixture = tmp_path / "fixture.mp4"
            fixture.write_bytes(fixture_bytes())
            with self.assertRaises(ValueError):
                rec_tree.build(fixture, tmp_path / "rec", count=-1, segment_s=60)


if __name__ == "__main__":
    unittest.main()
