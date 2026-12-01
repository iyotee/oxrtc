"""bench/rate_probe.py: what it reads of an FFmpeg trace (P1 BENCHFIX item 7)."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import rate_probe  # noqa: E402

TRACE = """
[trace_headers @ 0000] 0         forbidden_zero_bit                                          0 = 0
[trace_headers @ 0000] 28        num_units_in_tick                    00000000000000000000001111101000 = 1000
[trace_headers @ 0000] 60        time_scale                           00000000000000000111100001011010 = 30874
[trace_headers @ 0000] Slice Header
[trace_headers @ 0000] Slice Header
[trace_headers @ 0000] 28        num_units_in_tick                    00000000000000000000001111101000 = 1000
[trace_headers @ 0000] 60        time_scale                           00000000000000000000000000000000 = 60000
"""


class Probe(unittest.TestCase):
    def test_the_sps_timing_is_the_pictures_a_second_the_encoder_was_told(self):
        rates = rate_probe.sps_rates(TRACE)
        self.assertEqual(len(rates), 2)
        self.assertAlmostEqual(rates[0], 15.437, places=3)
        self.assertAlmostEqual(rates[1], 30.0, places=3)

    def test_a_trace_without_timing_has_no_rate(self):
        self.assertEqual(rate_probe.sps_rates("nothing here"), [])

    def test_pictures_are_the_slice_headers(self):
        self.assertEqual(len(rate_probe.PICTURE.findall(TRACE)), 2)

    def test_bitrate(self):
        self.assertAlmostEqual(rate_probe.kbps(250_000, 10.0), 200.0)
        self.assertEqual(rate_probe.kbps(1, 0.0), 0.0)


if __name__ == "__main__":
    unittest.main()
