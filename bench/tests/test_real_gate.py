"""The reachability gate of a real session: every camera answers before the first run, or the session says which does not."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import real  # noqa: E402
import real_run  # noqa: E402
import run  # noqa: E402
from servers import oxrtc  # noqa: E402

EVERY_CAMERA = {"streams": {f"camera_{i}_src": [f"rtsp://user:s3cret@192.0.2.{i}:554/live"]
                            for i in (1, 2, 4, 5, 11, 12)}}  # RC1's six
CONFIG = {"streams": {f"camera_{i}_src": [f"rtsp://user:s3cret@192.0.2.{i}:554/live"] for i in (1, 4, 12)}}


class Clock:
    """A clock the gate's waiting moves, and the answers a camera gives: no real network, no real time."""

    def __init__(self, answers: dict[int, list[bool]]):
        self.now = 0.0
        self.answers = {k: list(v) for k, v in answers.items()}
        self.asked: list[tuple[float, int]] = []

    def probe(self, cam: real.RealCamera) -> bool:
        self.asked.append((self.now, cam.id))
        queue = self.answers[cam.id]
        return queue.pop(0) if len(queue) > 1 else queue[0]

    def sleep(self, seconds: float) -> None:
        self.now += seconds

    def clock(self) -> float:
        return self.now


class Gate(unittest.TestCase):
    def setUp(self):
        self.cams = real.load_cameras([1, 4, 12], CONFIG)

    def gate(self, answers, wait_s=60.0):
        fake = Clock(answers)
        silent = real.wait_for_cameras(self.cams, wait_s, 5.0, fake.probe, fake.sleep, fake.clock)
        return silent, fake

    def test_every_camera_answering_costs_one_look_each(self):
        silent, fake = self.gate({1: [True], 4: [True], 12: [True]})
        self.assertEqual(silent, [])
        self.assertEqual(len(fake.asked), 3)
        self.assertEqual(fake.now, 0.0)

    def test_a_camera_that_comes_back_within_the_wait_is_waited_for(self):
        # The ESP32 off for 20 s: looked at again every 5 s, and the others not again.
        silent, fake = self.gate({1: [True], 4: [True], 12: [False, False, False, False, True]})
        self.assertEqual(silent, [])
        self.assertEqual(fake.now, 20.0)
        self.assertEqual([cid for _, cid in fake.asked].count(1), 1)
        self.assertEqual([cid for _, cid in fake.asked].count(12), 5)

    def test_a_camera_still_down_when_the_wait_ends_is_named(self):
        silent, fake = self.gate({1: [True], 4: [False], 12: [False]}, wait_s=30.0)
        self.assertEqual(silent, ["camera_4", "camera_12"])
        self.assertEqual(fake.now, 30.0)  # bounded: never waits past its time

    def test_a_wait_of_zero_looks_once(self):
        silent, fake = self.gate({1: [True], 4: [False], 12: [True]}, wait_s=0.0)
        self.assertEqual(silent, ["camera_4"])
        self.assertEqual(len(fake.asked), 3)

    def test_the_error_names_the_camera_and_never_an_address(self):
        with self.assertRaises(real.CamerasDown) as ctx:
            real.require_cameras(self.cams, 0.0, probe=lambda cam: cam.id != 12)
        text = str(ctx.exception)
        self.assertIn("camera_12", text)
        self.assertNotIn("camera_1,", text)
        self.assertNotIn("192.0.2", text)
        self.assertNotIn("s3cret", text)
        self.assertEqual(ctx.exception.names, ["camera_12"])

    def test_the_scenarios_cameras_are_the_ones_checked(self):
        data = {"id": "RC1", "layout": "real", "cameras": {"ids": [1, 12]}}
        from unittest import mock

        with mock.patch.object(real, "load_config", return_value=CONFIG), \
                mock.patch.object(real.RealCamera, "reachable", lambda self, timeout=3.0: self.id == 1):
            with self.assertRaises(real.CamerasDown) as ctx:
                real_run.check_cameras(data, 0.0)
        self.assertEqual(ctx.exception.names, ["camera_12"])


class SessionStops(unittest.TestCase):
    def test_a_silent_camera_ends_the_session_with_an_error_before_any_run(self):
        import tempfile
        from unittest import mock

        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.object(run, "RESULTS", Path(tmp)), \
                mock.patch.object(real, "load_config", return_value=EVERY_CAMERA), \
                mock.patch.object(oxrtc.ADAPTER, "available", classmethod(lambda cls: True)), \
                mock.patch.object(real.RealCamera, "reachable", lambda self, timeout=3.0: self.id == 1):
            code = run.main(["--scenarios", "RC1", "--servers", "oxrtc", "--session", "gate", "--camera-wait", "0"])
            self.assertEqual(code, 2)
            session = (Path(tmp) / "gate" / "session.json").read_text(encoding="utf-8")
            self.assertIn("camera_12", session)
            self.assertEqual(list((Path(tmp) / "gate").glob("RC1_*.json")), [], "no run was made")

    def test_the_flag_that_accepts_silent_cameras_is_there(self):
        ns = run.arguments().parse_args(["--accept-silent-cameras"])
        self.assertTrue(ns.accept_silent_cameras)
        self.assertEqual(run.arguments().parse_args([]).camera_wait, 180.0)


if __name__ == "__main__":
    unittest.main()
