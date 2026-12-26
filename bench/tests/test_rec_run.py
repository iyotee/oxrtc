"""rec_run.py and rec_crash.py: the driver's phases, the kill loop's parts and the figures they write (F19B2)."""

import subprocess
import sys
import tempfile
import threading
import time
import unittest
from datetime import UTC, datetime
from http.server import ThreadingHTTPServer
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import durability  # noqa: E402
import framecode  # noqa: E402
import rec_crash  # noqa: E402
import rec_run  # noqa: E402
from common import binary  # noqa: E402
from test_rec_client import Handler  # noqa: E402


class FakeServer:
    name = "fake"
    record = None
    playback = True
    playback_port = 0

    def __init__(self, workdir: Path, port: int, record=None):
        self.workdir, self.playback_port, self.record = workdir, port, record

    @classmethod
    def lacks(cls, feature):
        return None

    def stream(self, camera, want="copy", sub=False):
        return f"camera_{camera}"

    def record_dir(self) -> Path:
        return self.workdir / "rec"

    def record_pids(self):
        return []


class Driver(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.http = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        cls.port = cls.http.server_address[1]
        threading.Thread(target=cls.http.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.http.shutdown()
        cls.http.server_close()

    def driver(self, data: dict, tmp: str):
        run = SimpleNamespace(data={"id": "T", "cameras": {"count": 1}, **data}, profile=SimpleNamespace(width=640))
        sampler = SimpleNamespace(t0=time.monotonic())
        return rec_run.Driver(run, FakeServer(Path(tmp), self.port), sampler, None, time.time(), {"copy"})

    def test_nothing_extra_is_asked_of_a_plain_recording(self):
        self.assertFalse(rec_run.active({"record": {}}))
        self.assertTrue(rec_run.active({"probe": {}}))
        self.assertIsNone(rec_run.make(SimpleNamespace(data={"record": {}}), None, None, None, 0.0, set()))

    def test_the_playback_load_times_the_list_the_first_bytes_and_the_batch(self):
        with tempfile.TemporaryDirectory() as tmp:
            drv = self.driver({"record_tree": {"segments": 10}, "playback": True,
                               "playback_load": {"warm_lists": 3, "get_s": 60, "concurrent": 4, "repeats": 2}}, tmp)
            out = drv._playback_load()
        self.assertTrue(out["cold_list"]["ok"], out)
        self.assertEqual(len(out["warm_list_s"]), 3)
        self.assertEqual((len(out["ttfb_start_s"]), len(out["ttfb_middle_s"]), len(out["batches"])), (2, 2, 2))
        self.assertTrue(all(b["ok"] and b["count"] == 4 for b in out["batches"]), out["batches"])
        self.assertEqual(len(out["windows"]), 2)
        self.assertAlmostEqual(out["covered_s"], 90.5)

    def test_a_probe_lists_then_reads_the_newest_seconds(self):
        with tempfile.TemporaryDirectory() as tmp:
            probe = self.driver({"record": {}, "probe": {"every_s": 1, "get_s": 5}}, tmp)._probe_once(5)
        self.assertTrue(probe["list_ok"] and probe["get_ok"], probe)
        self.assertEqual(probe["bytes"], 3000)

    def test_a_probe_of_a_stream_nobody_recorded_is_a_failed_probe_not_a_crash(self):
        with tempfile.TemporaryDirectory() as tmp:
            drv = self.driver({"record": {}}, tmp)
            drv.stream = "boom"
            probe = drv._probe_once(5)
        self.assertFalse(probe["list_ok"])
        self.assertIn("500", probe["error"])

    def test_the_probe_loop_writes_one_probe_an_interval_and_stops_when_told(self):
        with tempfile.TemporaryDirectory() as tmp:
            drv = self.driver({"record": {}, "probe": {"every_s": 1, "get_s": 5}}, tmp)
            drv.go()
            time.sleep(2.6)
            out = drv.result()
        self.assertGreaterEqual(len(out["probes"]), 2)

    def test_a_server_without_a_playback_route_has_no_base_and_no_load(self):
        class NoRoute(FakeServer):
            @classmethod
            def lacks(cls, feature):
                return "no route"

        self.assertIsNone(rec_run.base_url(NoRoute(Path("x"), 1)))


class KillLoop(unittest.TestCase):
    def test_kill_tree_ends_a_process_and_its_child(self):
        parent = subprocess.Popen([sys.executable, "-c",
                                   "import subprocess,sys,time;"
                                   "subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)']);time.sleep(60)"])
        time.sleep(1.0)
        try:
            killed = rec_crash.kill_tree([parent.pid])
            self.assertGreaterEqual(len(killed), 2)
            self.assertIsNotNone(parent.wait(timeout=10))
        finally:
            if parent.poll() is None:
                parent.kill()

    def test_kill_tree_of_a_pid_that_is_gone_is_empty(self):
        self.assertEqual(rec_crash.kill_tree([999_999_999]), [])

    def test_wait_for_returns_the_answer_or_none(self):
        self.assertEqual(rec_crash.wait_for(lambda: 7, 1.0), 7)
        self.assertIsNone(rec_crash.wait_for(lambda: None, 0.2))

    def test_the_newest_file_is_the_one_written_last(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertIsNone(rec_crash.newest_file(root))
            (root / "a.mp4").write_bytes(b"x")
            time.sleep(0.05)
            (root / "b.mp4").write_bytes(b"yy")
            name, _, size = rec_crash.newest_file(root)
            self.assertEqual((name, size), ("b.mp4", 2))

    def test_the_summary_counts_valid_files_and_the_worst_of_each_time(self):
        kills = [{"file": {"valid": True, "clean": True}, "lost_s": 0.2, "resume_s": 2.0, "list_s": 3.0},
                 {"file": {"valid": True, "clean": False}, "lost_s": 0.8, "resume_s": 4.0, "list_s": None},
                 {"file": {"valid": False}, "lost_s": None, "resume_s": None, "list_s": None, "error": "no file"}]
        got = rec_crash.summary(kills)
        self.assertEqual((got["kills"], got["files_valid"], got["files_clean"]), (3, 2, 1))
        self.assertAlmostEqual(got["lost_s_mean"], 0.5)
        self.assertEqual((got["lost_s_max"], got["resume_s_max"], got["list_s_max"], got["resumed"]), (0.8, 4.0, 3.0, 2))
        self.assertEqual(got["errors"], ["no file"])


@unittest.skipUnless(binary("ffmpeg") and binary("ffprobe"), "ffmpeg and ffprobe write and read the file")
class FileState(unittest.TestCase):
    def _write(self, path: Path, seconds: int) -> None:
        argv = [binary("ffmpeg"), "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi",
                "-i", f"testsrc=size=320x180:rate=10:duration={seconds}", "-vf", framecode.ffmpeg_filter(),
                "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "10",
                "-movflags", "frag_keyframe+empty_moov", str(path)]
        subprocess.run(argv, check=True, timeout=120)

    def test_a_whole_file_is_valid_clean_and_as_long_as_it_was_written(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "a.mp4"
            self._write(path, 3)
            state = rec_crash.file_state(path)
        self.assertTrue(state["valid"] and state["clean"], state)
        self.assertAlmostEqual(state["playable_s"], 3.0, delta=0.3)

    def test_a_file_torn_in_the_middle_still_opens_and_holds_less(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "a.mp4"
            self._write(path, 4)
            data = path.read_bytes()
            path.write_bytes(data[: int(len(data) * 0.6)])
            state = rec_crash.file_state(path)
        self.assertTrue(state["valid"], state)
        self.assertLess(state["playable_s"], 4.0)

    def test_a_file_that_is_not_a_video_is_not_valid(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "junk.mp4"
            path.write_bytes(b"\0" * 500)
            self.assertFalse(rec_crash.file_state(path)["valid"])

    def test_a_file_that_is_gone_is_an_error_with_no_figure(self):
        state = rec_crash.file_state(Path(tempfile.gettempdir()) / "no-such-segment-f19b2.mp4")
        self.assertFalse(state["valid"])
        self.assertIn("error", state)


class OneKill(unittest.TestCase):
    """The loop's own arithmetic, with a server that is a dummy process and a recorder that is a thread writing a file."""

    def test_one_iteration_kills_reads_the_file_restarts_and_times_the_resume(self):
        with tempfile.TemporaryDirectory() as tmp:
            workdir = Path(tmp)
            server = FakeServer(workdir, 0, record={"part_ms": 500})
            dummy = subprocess.Popen([sys.executable, "-c", "import time;time.sleep(120)"])
            server.pid = dummy.pid
            sampler = durability.DurabilitySampler(server.record_dir(), interval=0.05).start()
            rec_dir = server.record_dir() / "camera_1"
            rec_dir.mkdir(parents=True)

            def writer():
                time.sleep(0.4)
                (rec_dir / "seg1.mp4").write_bytes(b"\0" * 100)  # a file that is not a picture: a torn start

            def restart():
                (rec_dir / "seg2.mp4").write_bytes(b"\0" * 10)  # the recorder writing again

            threading.Thread(target=writer, daemon=True).start()
            ctx = rec_crash.Context(server, sampler, {"after_s": 1, "resume_wait_s": 10}, {"part_ms": 500},
                                    stream="camera_1", base=None, headers=None, restart=restart)
            try:
                got = rec_crash.one_kill(ctx, 1)
            finally:
                sampler.stop()
                if dummy.poll() is None:
                    dummy.kill()
        self.assertIsNone(got["error"], got)
        self.assertGreaterEqual(got["killed"], 1)
        self.assertIsNotNone(dummy.poll(), "the server's process was killed")
        self.assertFalse(got["file"]["valid"], "the file the writer left is not a picture")
        self.assertIsNotNone(got["resume_s"])
        self.assertLess(got["resume_s"], 5)
        self.assertIsNone(got["list_s"])
        self.assertEqual(got["list_error"], "no playback route")
        self.assertEqual(got["part_ms"], 500)


if __name__ == "__main__":
    unittest.main()
