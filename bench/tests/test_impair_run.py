"""What a run does with the impairment relay (pull_run.py, udp_impair.py's command line): a run whose media went
round the relay says nothing of loss, its record never holds the machine's address, and the tool's own command line
relays without being told an address."""

from __future__ import annotations

import http.client
import json
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from types import SimpleNamespace

BENCH = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCH))
sys.path.insert(0, str(BENCH / "clients"))

import pull_run  # noqa: E402
from clients.browser import analyze_viewer  # noqa: E402
from udp_impair import Impairment, Relay  # noqa: E402

LOCAL = "127.0.0.1"
ANSWER = (b"v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n"
          b"a=candidate:1 1 udp 1 127.0.0.1 40000 typ host\r\n")


def rtp(seq: int) -> bytes:
    return bytes([0x80, 96]) + seq.to_bytes(2, "big") + bytes(4) + (7).to_bytes(4, "big") + b"picture"


def impaired(workdir: Path) -> pull_run.Impaired:
    camera_server = SimpleNamespace(signalling_port=1, host=LOCAL)
    return pull_run.Impaired({"loss": 0.0}, camera_server, workdir)


class Run(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def test_a_run_whose_media_did_not_cross_the_relay_is_no_result(self):
        record = {"status": "ok"}
        pull_run.finish(record, impaired(Path(self.tmp.name)))
        self.assertEqual(record["status"], "error")
        self.assertIn("did not cross the impairment relay", record["error"])
        self.assertEqual(record["impair"]["answers"], 0)

    def test_a_run_that_failed_keeps_its_own_cause(self):
        record = {"status": "error", "error": "no picture"}
        pull_run.finish(record, impaired(Path(self.tmp.name)))
        self.assertEqual(record["error"], "no picture")

    def test_media_through_the_relay_is_a_result_and_no_address_is_recorded(self):
        run = impaired(Path(self.tmp.name))
        server = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        puller = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.addCleanup(server.close)
        self.addCleanup(puller.close)
        for s in (server, puller):
            s.bind((LOCAL, 0))
            s.settimeout(5)
        port = run.relay.open(server.getsockname(), LOCAL)
        puller.sendto(b"\x00\x01" + bytes(18), (LOCAL, port))  # a STUN check: the relay learns the puller
        _, back = server.recvfrom(2048)
        server.sendto(rtp(1), back)
        self.assertEqual(puller.recv(2048), rtp(1))
        record = {"status": "ok"}
        pull_run.finish(record, run)
        self.assertEqual(record["status"], "ok", record.get("error"))
        self.assertEqual(record["impair"]["sessions"][0]["target"], f"127.0.0.x:{server.getsockname()[1]}")
        self.assertNotIn("127.0.0.1", json.dumps(record))


class Freezes(unittest.TestCase):
    """What loss costs the viewer counts the wait it was still in when the run ended."""

    def test_a_picture_that_never_comes_back_is_the_longest_wait(self):
        frames = [[1000 + 40 * n, -1, 0, 0] for n in range(50)]  # two seconds of pictures, then none
        figures = analyze_viewer({"frames": frames}, None, 40.0, end_ms=62_960)
        self.assertEqual(figures["longest_gap_ms"], 60_000)
        self.assertEqual(figures["freezes_1s"], 1)

    def test_without_the_runs_end_only_the_waits_between_pictures_count(self):
        frames = [[1000, -1, 0, 0], [1040, -1, 0, 0]]
        self.assertEqual(analyze_viewer({"frames": frames}, None, 40.0)["longest_gap_ms"], 40)
        self.assertEqual(analyze_viewer({"frames": frames}, None, 40.0, end_ms=1050)["longest_gap_ms"], 40)


class Stopping(unittest.TestCase):
    def test_the_figures_are_read_once_every_session_is_closed(self):
        relay = Relay(Impairment())
        relay.open((LOCAL, 9), LOCAL)
        open_at_reading: list[int] = []
        read = relay.stats

        def spy():
            open_at_reading.append(len(relay.sessions))
            return read()

        relay.stats = spy
        relay._loop.call_soon_threadsafe(time.sleep, 0.3)  # a loop that is late, as on a loaded PC
        stats = relay.stop()
        self.assertEqual(open_at_reading, [0])
        self.assertEqual(len(stats["sessions"]), 1)


class CameraServerStandIn(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        self.send_response(201)
        self.send_header("Content-Type", "application/sdp")
        self.send_header("Content-Length", str(len(ANSWER)))
        self.end_headers()
        self.wfile.write(ANSWER)


class CommandLine(unittest.TestCase):
    def test_serve_relays_without_a_media_host(self):
        upstream = HTTPServer((LOCAL, 0), CameraServerStandIn)
        threading.Thread(target=upstream.serve_forever, daemon=True).start()
        self.addCleanup(upstream.server_close)
        self.addCleanup(upstream.shutdown)
        tool = subprocess.Popen([sys.executable, str(BENCH / "clients" / "udp_impair.py"), "serve", "--upstream",
                                 f"{LOCAL}:{upstream.server_address[1]}"],
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.addCleanup(tool.wait, 10)
        self.addCleanup(tool.kill)
        self.addCleanup(tool.stdout.close)
        port = json.loads(tool.stdout.readline())["signalling_port"]
        conn = http.client.HTTPConnection(LOCAL, port, timeout=10)
        self.addCleanup(conn.close)
        conn.request("POST", "/api/webrtc?src=cam", body=b"v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n",
                     headers={"Content-Type": "application/sdp"})
        response = conn.getresponse()
        answer = response.read().decode()
        self.assertEqual(response.status, 201)
        self.assertIn(f" {LOCAL} ", answer)
        self.assertNotIn(" 40000 typ host", answer, "the camera server's own port goes round the relay")


if __name__ == "__main__":
    unittest.main()
