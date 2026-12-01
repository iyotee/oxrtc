"""bench/clients/arrivals.py and the packet reader's rate in wall-clock time (M4 fix round 2, G2)."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from clients import rtsp_reader  # noqa: E402
from clients.arrivals import ArrivalCounter  # noqa: E402


def packet(kind: str = "video", index: int = 0) -> str:
    """One packet as ffprobe's JSON writer gives it (the timestamps are not asked for, so none is written)."""
    return f'        {{\n            "codec_type": "{kind}",\n            "stream_index": {index}\n        }},\n'


class Counter(unittest.TestCase):
    def feed_at_pace(self, counter: ArrivalCounter, fps: float, seconds: float, start: float = 100.0,
                     audio_every: int = 0, chunk: int = 1) -> None:
        """Packets that arrive one by one at `fps`, `chunk` of them per look at the file."""
        total = int(fps * seconds)
        pending: list[str] = []
        for i in range(total):
            pending.append(packet("video", 0))
            if audio_every and i % audio_every == 0:
                pending.append(packet("audio", 1))
            if len(pending) >= chunk:
                counter.feed("".join(pending), start + i / fps)
                pending = []

    def test_timestamps_that_step_back_do_not_move_the_rate(self):
        # What ffprobe reads carries timestamps that step back by 0.79 s every 40 packets (MediaMTX's
        # camera_N_rec), which stretches its window of stream time; the arrival is a camera's, 14.3 a second.
        # The rate is the arrival rate, and the timestamps are never looked at.
        counter = ArrivalCounter()
        self.feed_at_pace(counter, 14.3, 120.0)
        rate = counter.rate(100.0)
        self.assertAlmostEqual(rate, 14.3, delta=0.05)

    def test_the_packets_read_ahead_by_the_probe_are_not_the_stream_s_pace(self):
        # ffprobe writes the 36 packets it buffered while probing in one go, then the stream's own.
        counter = ArrivalCounter()
        counter.feed("".join(packet() for _ in range(36)), 100.0)
        self.feed_at_pace(counter, 14.3, 60.0, start=100.05)
        self.assertAlmostEqual(counter.rate(50.0), 14.3, delta=0.1)

    def test_only_the_first_video_stream_is_counted(self):
        counter = ArrivalCounter()
        self.feed_at_pace(counter, 10.0, 30.0, audio_every=1)
        counter.feed(packet("video", 2), 131.0)  # a second picture track, never counted
        self.assertAlmostEqual(counter.rate(20.0), 10.0, delta=0.1)

    def test_a_packet_cut_between_two_looks_is_counted_once(self):
        counter = ArrivalCounter()
        text = packet() * 100
        step = 37  # cuts through the middle of a packet again and again
        for k, i in enumerate(range(0, len(text), step)):
            counter.feed(text[i:i + step], 100.0 + 0.01 * k)
        self.assertEqual(len(counter.arrivals), 100)

    def test_what_follows_the_packets_is_not_a_packet(self):
        counter = ArrivalCounter()
        counter.feed(packet() * 3 + '    ],\n    "programs": [\n { "streams": [ {"codec_type": "video", "stream_index": 0}', 1.0)
        counter.feed(packet() * 3, 2.0)
        self.assertEqual(len(counter.arrivals), 3)

    def test_a_stream_that_stops_reads_low_and_says_the_window_was_cut(self):
        counter = ArrivalCounter()
        self.feed_at_pace(counter, 15.0, 20.0)
        count, read_s = counter.window(40.0)
        self.assertLess(read_s, 40.0)
        self.assertAlmostEqual(counter.rate(40.0), 15.0 * 19.0 / 40.0, delta=0.2)

    def test_no_packet_no_rate(self):
        self.assertIsNone(ArrivalCounter().rate(10.0))
        self.assertEqual(ArrivalCounter().window(10.0), (0, 0.0))


FAKE = Path(__file__).resolve().parent / "data" / "fake_ffprobe.py"


class FakeReader(rtsp_reader.RtspReader):
    fps: float = 20.0
    run_s: float = 9.0

    def argv(self, ffprobe, seconds=None):
        return [sys.executable, str(FAKE), str(self.fps), str(self.run_s)]


class Reader(unittest.TestCase):
    def test_the_rate_is_what_arrived_in_the_window_whatever_ffprobe_counted(self):
        with tempfile.TemporaryDirectory() as tmp:
            reader = FakeReader("cam1-rec-1", "rtsp://127.0.0.1:1/x", 5.0, Path(tmp))
            with mock.patch.object(rtsp_reader, "binary", return_value="ffprobe"):
                reader.start()
                result = reader.result()
        self.assertEqual(result["counted"], "packets")
        self.assertEqual(result["codec"], "h264")
        self.assertEqual(result["tracks"], ["video:h264", "audio:aac"])
        # ffprobe's own count is all 180 packets (9 s); the window of 5 s that begins 1 s after the first
        # holds 5 s of the stream's 20 a second.
        self.assertEqual(result["count"], 180)
        self.assertAlmostEqual(result["per_s"], 20.0, delta=2.0)
        self.assertAlmostEqual(result["count_window"], 100, delta=10)
        self.assertFalse(result["window_cut_short"])
        self.assertEqual(result["per_s_stream_time"], 180 / 5.0)
        self.assertGreater(result["per_s_stream_time"], result["per_s"] * 1.5)
        self.assertEqual(json.loads(json.dumps(result))["label"], "cam1-rec-1")


if __name__ == "__main__":
    unittest.main()
