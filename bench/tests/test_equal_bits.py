"""bench/equal_bits.py: a transcode row is judged on the runs at equal bitrate only."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import equal_bits  # noqa: E402
import scoreboard  # noqa: E402
import tables  # noqa: E402


def real_run(name: str, kbps: float, cpu: float, imposed: int | None = 1800) -> dict:
    """A real run of `name` whose camera_5 viewers received `kbps`, its transcode costing `cpu`."""
    rate = f"#bitrate={imposed}k" if imposed else ""
    config = f"streams:\n  camera_5:\n  - ffmpeg:camera_5_src#video=h264/live{rate}#timeout=20\n"
    if name == "mediamtx":  # MediaMTX's configuration says it as FFmpeg arguments.
        config = f"paths:\n  camera_5:\n    runOnDemand: ffmpeg -b:v {imposed}k\n"
    return {"run_id": f"RC4_{name}_r1_x", "status": "ok", "server": {"name": name},
            "scenario": {"id": "RC4", "cameras": {"ids": [5], "labels": {5: "HTTP MJPEG webcam"}}},
            "server_config": config, "cameras": {"camera_5": {"reachable": True}},
            "per_camera": {"camera_5": {"reachable": True, "viewers": 10, "viewers_without_a_frame": 0,
                                        "video_kbps": kbps, "transcode_cpu_pct_core": cpu}}}


def session(go2rtc_kbps: float, mediamtx_kbps: float, imposed: int | None = 1800) -> dict:
    """Three runs of each contender, RC4's round 2 figures by default (CPU go2rtc lowest)."""
    return {"RC4": {"go2rtc": [real_run("go2rtc", go2rtc_kbps, c, imposed) for c in (9.0, 9.1, 9.2)],
                    "oxrtc": [real_run("oxrtc", 1850.0, c, imposed) for c in (11.0, 11.1, 11.2)],
                    "mediamtx": [real_run("mediamtx", mediamtx_kbps, c, imposed) for c in (13.0, 13.1, 13.2)]}}


def cpu_row(real: dict) -> tables.Row:
    rows = tables.rows_real(real)
    return next(r for r in rows if r.camera == "camera_5" and r.label == "camera_5: its FFmpeg children's CPU")


def csv_row(row: tables.Row) -> dict:
    head, lines = tables.csv_records([row], {})
    return {k: "" if v is None else str(v) for k, v in zip(head, lines[0])}


class EqualBits(unittest.TestCase):
    def test_the_rate_imposed_is_read_from_the_configuration_given(self):
        self.assertEqual(equal_bits.imposed_kbps(session(24.0, 1800.0)["RC4"], "camera_5"), 1800)
        self.assertIsNone(equal_bits.imposed_kbps(session(24.0, 1800.0, imposed=None)["RC4"], "camera_5"))
        # camera_5's line is not camera_51's.
        self.assertIsNone(equal_bits.imposed_kbps(session(24.0, 1800.0)["RC4"], "camera_51"))

    def test_a_transcode_that_sent_a_seventieth_of_the_rate_is_left_out_of_the_verdict(self):
        # RC4 of round 2: go2rtc's viewers received 24 kbit/s of 1800, its FFmpeg's CPU the lowest.
        row = cpu_row(session(24.0, 1790.0))
        self.assertEqual(row.unequal, {"go2rtc": equal_bits.LeftOut((0, 1, 2), 3, 24.0, 1800)})
        text, winner = tables.verdict(row)
        self.assertEqual(text, "oxrtc better [not at equal bitrate, 1800 kbit/s imposed, left out: go2rtc 3 of 3 runs"
                               " (24 kbit/s)]")
        self.assertEqual(winner, "oxrtc")
        self.assertEqual(scoreboard.classify(csv_row(row)), "won")
        # The CPU per picture is judged the same way; the bitrate row itself is not.
        rows = tables.rows_real(session(24.0, 1790.0))
        per_picture = next(r for r in rows if "per picture" in r.label)
        bits = next(r for r in rows if "bitrate" in r.label)
        self.assertEqual(per_picture.unequal, row.unequal)
        self.assertEqual(bits.unequal, {})

    def test_with_every_other_left_out_there_is_no_verdict(self):
        row = cpu_row(session(24.0, 1081.0))
        text, winner = tables.verdict(row)
        self.assertTrue(text.startswith("[not at equal bitrate, 1800 kbit/s imposed, left out: go2rtc 3 of 3 runs"
                                        " (24 kbit/s), MediaMTX 3 of 3 runs (1081"), text)
        self.assertIsNone(winner)
        self.assertEqual(scoreboard.classify(csv_row(row)), "without verdict")

    def test_at_the_rate_or_with_nothing_imposed_every_contender_is_judged(self):
        for real in (session(1797.0, 1500.0), session(24.0, 1081.0, imposed=None)):
            row = cpu_row(real)
            self.assertEqual(row.unequal, {})
            text, winner = tables.verdict(row)
            self.assertEqual((text, winner), ("go2rtc better", "go2rtc"))
            self.assertEqual(scoreboard.classify(csv_row(row)), "lost")

    def test_a_camera_that_cannot_fill_the_rate_leaves_nobody_out(self):
        # RC5 of round 2, the owner's ESP32: 907, 907 and 892 kbit/s of 2400.
        real = session(907.0, 892.0)
        for run in real["RC4"]["oxrtc"]:
            run["per_camera"]["camera_5"]["video_kbps"] = 907.0
        self.assertEqual(cpu_row(real).unequal, {})

    def test_the_rule_is_oxrtcs_too(self):
        real = session(1800.0, 1790.0)
        for run in real["RC4"]["oxrtc"]:
            run["per_camera"]["camera_5"]["video_kbps"] = 900.0
        row = cpu_row(real)
        self.assertEqual(set(row.unequal), {"oxrtc"})
        self.assertEqual(scoreboard.classify(csv_row(row)), "without verdict")

    def test_each_run_is_judged_not_the_contenders_mean(self):
        # RC1 of round 2: go2rtc's camera_5 transcode met the rate in four runs and sent 24 kbit/s in two,
        # its FFmpeg's CPU the lowest of all in those two. Its mean (1206 of 1800) is no contender's rate.
        real = session(1797.0, 1790.0)
        for run, (kbps, cpu) in zip(real["RC4"]["go2rtc"], ((1797.0, 14.6), (24.0, 2.0), (1800.0, 14.4))):
            run["per_camera"]["camera_5"].update(video_kbps=kbps, transcode_cpu_pct_core=cpu)
        real["RC4"]["go2rtc"] += [real_run("go2rtc", 1795.0, cpu) for cpu in (14.5, 14.7, 14.3)]
        row = cpu_row(real)
        self.assertEqual(row.unequal, {"go2rtc": equal_bits.LeftOut((1,), 6, 24.0, 1800)})
        # Judged on its five runs at the rate, go2rtc's transcode costs more than oxrtc's; with the sixth
        # (a mean of 1504 kbit/s, over 80 % of 1800) the intervals overlapped and the row was a tie.
        self.assertEqual(tables.verdict(row), ("oxrtc better [not at equal bitrate, 1800 kbit/s imposed, left out:"
                                               " go2rtc 1 of 6 runs (24 kbit/s)]", "oxrtc"))
        # Its figures stay in the table: all six runs.
        self.assertEqual(tables.interval(row, "go2rtc").n, 6)

    def test_a_contender_above_the_rate_is_not_judged_against_those_at_it(self):
        # MediaMTX coding twice the rate imposed (and its CPU with it) is no win for oxrtc.
        real = session(24.0, 3719.0)
        for run, cpu in zip(real["RC4"]["mediamtx"], (13.0, 13.1, 13.2)):
            run["per_camera"]["camera_5"]["transcode_cpu_pct_core"] = cpu
        row = cpu_row(real)
        self.assertEqual(set(row.unequal), {"go2rtc", "mediamtx"})
        self.assertEqual(tables.verdict(row)[1], None)
        self.assertEqual(scoreboard.classify(csv_row(row)), "without verdict")
        # Nor is oxrtc's own: its 3719 kbit/s of 1800 is not judged against go2rtc's 1790 and MediaMTX's 1700,
        # and sets no bar above the rate (the others, at it, stay in).
        real = session(1790.0, 1700.0)
        for run in real["RC4"]["oxrtc"]:
            run["per_camera"]["camera_5"]["video_kbps"] = 3719.0
        row = cpu_row(real)
        self.assertEqual(set(row.unequal), {"oxrtc"})
        self.assertEqual(scoreboard.classify(csv_row(row)), "without verdict")
        # Within a fifth of the rate above it (MediaMTX's 2155 of 1800 in RC1 of round 2) is at the rate.
        self.assertEqual(cpu_row(session(1797.0, 2155.0)).unequal, {})

    def test_a_run_that_read_no_bitrate_is_left_out(self):
        real = session(1797.0, 1790.0)
        del real["RC4"]["mediamtx"][2]["per_camera"]["camera_5"]["video_kbps"]
        self.assertEqual(cpu_row(real).unequal, {"mediamtx": equal_bits.LeftOut((2,), 3, None, 1800)})
        self.assertIn("MediaMTX 1 of 3 runs (no bitrate read)", tables.verdict(cpu_row(real))[0])


if __name__ == "__main__":
    unittest.main()
