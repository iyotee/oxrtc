"""The soak verdict (soak.py): synthetic 24 h runs that are flat, that climb, that stall.

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

import soak  # noqa: E402

DAY = 86_400
WALL0 = 1_800_000_000_000.0


def samples(rss=lambda t: 60.0, handles=lambda t: 300, threads=lambda t: 23, seconds=DAY):
    return [{"t": float(t), "rss_mb": rss(t), "handles": handles(t), "threads": threads(t)} for t in range(seconds)]


def viewer(fps=25.0, stride=32, seconds=DAY, label="cam1-copy-1", stall_after=None, freeze_s=0.0, dropped=0,
           ends_at=None, starts_at=0, sound_stalls_after=None, sound=True, concealed=0, bad_from=None, pps=50.0):
    """`freeze_s` and `dropped` appear at the last reading, or from `bad_from` seconds on."""
    out = []
    last_t = (seconds - 1) // stride * stride
    for t in range(starts_at, seconds if ends_at is None else ends_at, stride):
        live = t if stall_after is None else min(t, stall_after)
        heard = t if sound_stalls_after is None else min(t, sound_stalls_after)
        bad = t >= (last_t if bad_from is None else bad_from)
        out.append({"wall": WALL0 + t * 1000.0, "kind": "video", "framesDecoded": int(live * fps),
                    "framesDropped": dropped if bad else 0, "packetsReceived": 20 * t + 1,
                    "packetsLost": 0, "totalFreezesDuration": freeze_s if bad else 0.0})
        if sound:
            out.append({"wall": WALL0 + t * 1000.0, "kind": "audio", "packetsReceived": int(pps * heard),
                        "packetsLost": 0, "concealedSamples": concealed if bad else 0,
                        "totalSamplesReceived": 8000 * heard})
    return {"label": label, "stats": out, "statsStride": stride}


def run(sample_rows, viewers, **over):
    base = {"status": "ok", "server_alive_at_end": True, "faults": [], "duration_s": DAY, "profile": {"fps": "25"},
            "samples": sample_rows,
            "browser": {"raw": {"viewers": viewers, "error": None, "pageError": None, "launchedAt": WALL0,
                                "seconds": DAY}}}
    base.update(over)
    return base


def failed(checks):
    return sorted(c["name"] for c in checks if not c["ok"])


class SoakVerdictTest(unittest.TestCase):
    def test_a_flat_day_passes(self):
        self.assertEqual(failed(soak.judge(run(samples(), [viewer()]))), [])

    def test_the_windows_of_a_day_and_of_a_smoke(self):
        self.assertEqual(soak.windows(DAY), (7200, 3600))
        self.assertEqual(soak.windows(60), (10.0, 5.0))

    def test_a_memory_leak_fails(self):
        leaking = samples(rss=lambda t: 60.0 + 3.0 * t / 3600)  # 3 MiB an hour: 72 MiB a day
        self.assertEqual(failed(soak.judge(run(leaking, [viewer()]))), ["RSS growth"])

    def test_a_plateau_after_warm_up_passes(self):
        plateau = samples(rss=lambda t: 60.0 + min(t, 3600) / 3600 * 20)  # grows 20 MiB in the first hour
        self.assertEqual(failed(soak.judge(run(plateau, [viewer()]))), [])

    def test_a_handle_leak_fails_and_a_thread_leak_fails(self):
        self.assertEqual(failed(soak.judge(run(samples(handles=lambda t: 300 + t // 600), [viewer()]))), ["handles"])
        self.assertEqual(failed(soak.judge(run(samples(threads=lambda t: 23 + t // 3600), [viewer()]))), ["threads"])

    def test_a_viewer_whose_picture_stops_fails_on_its_closing_window(self):
        stalled = viewer(stall_after=DAY // 2)
        self.assertEqual(failed(soak.judge(run(samples(), [stalled]))), ["delivery cam1-copy-1"])

    def test_freezes_and_drops_fail(self):
        self.assertEqual(failed(soak.judge(run(samples(), [viewer(freeze_s=300.0)]))), ["delivery cam1-copy-1"])
        self.assertEqual(failed(soak.judge(run(samples(), [viewer(dropped=5000)]))), ["delivery cam1-copy-1"])

    def test_a_viewer_whose_readings_end_early_fails(self):
        # a session torn down reports nothing more: its own span still shows the camera's full rate
        gone = viewer(ends_at=DAY // 2)
        self.assertEqual(failed(soak.judge(run(samples(), [gone]))), ["delivery cam1-copy-1", "sound cam1-copy-1"])

    def test_a_viewer_that_arrives_late_fails(self):
        late = viewer(starts_at=3600)
        self.assertEqual(failed(soak.judge(run(samples(), [late]))), ["delivery cam1-copy-1", "sound cam1-copy-1"])

    def test_what_goes_wrong_only_in_the_closing_hour_is_not_averaged_away_by_the_day(self):
        # 30 s frozen, 200 frames dropped: under 0.1 % of the day, over it in the closing hour
        closing = DAY - 1800
        for bad in ({"freeze_s": 30.0}, {"dropped": 200}):
            checks = soak.judge(run(samples(), [viewer(bad_from=closing, **bad)]))
            self.assertEqual(failed(checks), ["delivery cam1-copy-1"], bad)

    def test_sound_that_stops_or_never_comes_or_is_concealed_fails(self):
        for bad in ({"sound_stalls_after": DAY // 2}, {"sound": False}, {"sound_stalls_after": 0},
                    {"concealed": 8000 * 3600}):
            checks = soak.judge(run(samples(), [viewer(**bad)]))
            self.assertEqual(failed(checks), ["sound cam1-copy-1"], bad)

    def test_sound_in_large_packets_passes(self):
        # go2rtc 1.9.15 sends the camera's G.711 to a browser as 7.8 packets a second, 128 ms each (measured)
        self.assertEqual(failed(soak.judge(run(samples(), [viewer(pps=7.8)]))), [])

    def test_a_camera_with_no_sound_is_not_judged_on_sound(self):
        silent = run(samples(), [viewer(sound=False)], profile={"fps": "25", "audio": "none"})
        self.assertEqual(failed(soak.judge(silent)), [])

    def test_a_sampler_that_stalled_fails_on_coverage(self):
        holes = samples()[: DAY // 2]
        self.assertIn("sample coverage", failed(soak.judge(run(holes, [viewer()]))))

    def test_a_run_that_did_not_end_well_fails(self):
        checks = soak.judge(run(samples(), [viewer()], status="error", server_alive_at_end=False))
        self.assertEqual(failed(checks), ["run status", "server alive at the end"])

    def test_no_viewer_is_a_failure(self):
        self.assertIn("viewers", failed(soak.judge(run(samples(), []))))

    def test_the_slope_is_per_hour(self):
        points = [(float(t), 10.0 + t / 3600) for t in range(0, 7200, 60)]
        self.assertAlmostEqual(soak.slope_per_hour(points), 1.0, places=6)
        self.assertIsNone(soak.slope_per_hour([(1.0, 1.0)]))


if __name__ == "__main__":
    unittest.main()
