"""bench/speaker_analysis.py on packets and sound made here: known answers."""

from __future__ import annotations

import math
import random
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import audio  # noqa: E402
import speaker_analysis as sa  # noqa: E402
from cams.speaker_capture import Packet, Talk  # noqa: E402
from cams.speaker_formats import FORMATS  # noqa: E402

PCMA = FORMATS["pcma"]
START_WALL = 1_700_000_000_000_000_000


def packets(n=100, step_ms=20.0, drift_ppm=0.0, jitter_ms=0.0, seed=1, ts_step=160, size=160, seq=0, ts=0):
    """`n` packets of 20 ms, arriving every `step_ms` (a sender that runs `drift_ppm` slow when positive)."""
    rng = random.Random(seed)
    out = []
    for i in range(n):
        t = round((i * step_ms * (1 + drift_ppm / 1e6) + rng.uniform(-jitter_ms, jitter_ms)) * 1e6) + 10**12
        out.append(Packet(t, START_WALL + t, (seq + i) & 0xFFFF, (ts + i * ts_step) & 0xFFFFFFFF, 1, False, 8, bytes(size)))
    return out


def talk_of(pkts):
    t = Talk(0, "s", "tcp", {"offered": [FORMATS["pcma"].__dict__]}, "127.0.0.1", 0, 0)
    t.packets = pkts
    return t


class Counting(unittest.TestCase):
    def test_a_clean_run_has_no_loss(self):
        loss = sa.loss_reorder(packets())
        self.assertEqual((loss["received"], loss["expected"], loss["lost"], loss["duplicates"], loss["reordered"]),
                         (100, 100, 0, 0, 0))

    def test_loss_duplicates_and_reordering(self):
        p = packets(20)
        lost = [x for i, x in enumerate(p) if i not in (4, 5, 12)]
        self.assertEqual(sa.loss_reorder(lost)["lost"], 3)
        self.assertAlmostEqual(sa.loss_reorder(lost)["loss_ratio"], 0.15)
        dup = p[:6] + [p[3]] + p[6:]
        self.assertEqual(sa.loss_reorder(dup)["duplicates"], 1)
        swapped = p[:5] + [p[6], p[5]] + p[7:]
        r = sa.loss_reorder(swapped)
        self.assertEqual((r["reordered"], r["max_reorder_distance"], r["lost"]), (1, 1, 0))

    def test_the_sequence_wrap_is_not_loss(self):
        loss = sa.loss_reorder(packets(30, seq=65520))
        self.assertEqual((loss["expected"], loss["lost"]), (30, 0))

    def test_the_timestamp_wrap_keeps_media_time_running(self):
        media, source = sa.media_offsets(packets(10, ts=2**32 - 400), PCMA)
        self.assertEqual(source, "rtp_timestamp")
        self.assertAlmostEqual(media[-1], 9 * 0.02)


class Timing(unittest.TestCase):
    def test_pacing_error_in_ppm(self):
        for drift in (0.0, 100.0, -250.0, 5000.0):
            with self.subTest(drift=drift):
                r = sa.pacing(packets(400, drift_ppm=drift), PCMA)
                self.assertAlmostEqual(r["ppm"], drift, delta=2.0)
                self.assertLess(r["residual_rms_ms"], 0.001)

    def test_a_noisy_sender_shows_its_noise_in_the_residual_and_the_jitter(self):
        r = sa.pacing(packets(500, jitter_ms=2.0), PCMA)
        self.assertGreater(r["residual_rms_ms"], 0.5)
        self.assertLess(abs(r["ppm"]), 2000)
        self.assertGreater(sa.jitter(packets(500, jitter_ms=2.0), PCMA)["jitter_ms"], 0.3)
        self.assertLess(sa.jitter(packets(500), PCMA)["jitter_ms"], 0.001)

    def test_the_largest_gap_is_found(self):
        p = packets(50)
        p = p[:25] + [Packet(x.t_ns + 300_000_000, x.wall_ns, x.seq, x.ts, x.ssrc, x.marker, x.pt, x.payload) for x in p[25:]]
        self.assertAlmostEqual(sa.jitter(p, PCMA)["max_gap_ms"], 320.0)

    def test_timestamp_zero_falls_back_on_the_payload(self):
        r = sa.pacing(packets(200, ts_step=0, size=1024, step_ms=128.0), PCMA)
        self.assertEqual(r["source"], "payload")
        self.assertAlmostEqual(r["ppm"], 0.0, delta=2.0)

    def test_duration_three_ways(self):
        d = sa.duration(packets(50), PCMA)
        self.assertAlmostEqual(d["payload_s"], 1.0)
        self.assertAlmostEqual(d["rtp_s"], 1.0)
        self.assertAlmostEqual(d["arrival_s"], 49 * 0.02 + 0.02)

    def test_chunking_tells_tcp_from_datagrams(self):
        p = packets(10)
        self.assertEqual(sa.chunking(p)["packets_per_stamp"], 1.0)
        for x in p[5:]:
            x.t_ns = p[5].t_ns
        self.assertGreater(sa.chunking(p)["packets_per_stamp"], 1.5)

    def test_start_latency_from_a_marked_request(self):
        t = talk_of(packets(5))
        self.assertAlmostEqual(sa.start_latency_ms(t, t.packets[0].wall_ns - 12_500_000), 12.5)
        self.assertIsNone(sa.start_latency_ms(talk_of([]), 0))


class Sound(unittest.TestCase):
    def test_the_level_of_a_tone_is_read_in_dbfs(self):
        for amp, db in ((0.5, -6.02), (0.1, -20.0), (1.0, 0.0)):
            level = sa.tone_level_dbfs(audio.tone(1000, 1.0, 8000, amp), 8000, 1000)
            self.assertAlmostEqual(level, db, delta=0.1)

    def test_another_frequency_reads_low(self):
        self.assertLess(sa.tone_level_dbfs(audio.tone(1000, 1.0, 8000), 8000, 1500), -50)

    def test_snr_falls_with_noise(self):
        rng = random.Random(3)
        clean = audio.tone(1000, 1.0, 8000)
        noisy = [s + round(rng.gauss(0, 16000)) for s in clean]
        self.assertGreater(sa.tone_snr_db(clean, 8000, 1000), 40)
        self.assertLess(sa.tone_snr_db(noisy, 8000, 1000), 3)

    def test_bursts_are_found_at_the_right_time(self):
        samples = audio.tone_bursts(1000, 0.2, 0.8, 4, 8000, lead_s=0.35)
        found = sa.tone_bursts(samples, 8000, 1000)
        self.assertEqual(len(found), 4)
        for i, (on, off) in enumerate(found):
            self.assertAlmostEqual(on, 0.35 + i, delta=0.004)
            self.assertAlmostEqual(off, 0.55 + i, delta=0.004)

    def test_bursts_in_g711_survive_the_codec(self):
        samples = audio.alaw_decode(audio.alaw_encode(audio.tone_bursts(1000, 0.1, 0.4, 3, 8000, lead_s=0.2)))
        self.assertEqual(len(sa.tone_bursts(samples, 8000, 1000)), 3)

    def test_silence_has_no_bursts(self):
        self.assertEqual(sa.tone_bursts(audio.silence(1.0, 8000), 8000, 1000), [])

    def test_the_arrival_of_the_packet_holding_an_onset(self):
        samples = audio.tone_bursts(1000, 0.1, 0.4, 2, 8000, lead_s=0.2)
        pkts = []
        for i in range(0, len(samples) - 159, 160):
            n = i // 160
            t = 10**12 + n * 20_000_000
            pkts.append(Packet(t, START_WALL + t, n, i, 1, False, 8, audio.alaw_encode(samples[i : i + 160])))
        talk = talk_of(pkts)
        wall = sa.onset_arrival_wall_ns(talk, PCMA, 0.5)  # 0.5 s is in the gap after the first burst: the packet holding that instant
        self.assertEqual(wall, pkts[25].wall_ns)
        self.assertEqual(sa.onset_arrival_wall_ns(talk, PCMA, 99.0), None)

    def test_summary_collects_the_numbers(self):
        samples = audio.tone(1000, 1.0, 8000)
        pkts = [Packet(10**12 + n * 20_000_000, START_WALL + n * 20_000_000, n, n * 160, 1, False, 8,
                       audio.alaw_encode(samples[n * 160 : n * 160 + 160])) for n in range(50)]
        s = sa.summary(talk_of(pkts), freq=1000.0, expected_s=1.0)
        self.assertEqual(s["format"], "pcma")
        self.assertEqual(s["loss"]["lost"], 0)
        self.assertAlmostEqual(s["duration"]["error_pct"], 0.0)
        self.assertGreater(s["tone"]["level_dbfs"], -7)
        self.assertTrue(math.isfinite(s["pacing"]["ppm"]))


if __name__ == "__main__":
    unittest.main()
