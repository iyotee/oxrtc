"""The harness on the real path: the lab up, one process inside its namespace, one outside (NT2).

Linux as root with `ip` and `tc` only (the Debian distribution of bench/netem/README.md); it imports nothing
but the standard library and bench/netem_lab.py, so it runs where the bench's own Python packages are absent.
What it proves with the same `Lab` the runner uses: a client run behind `Lab.wrap` reaches the server on the lab's
address with the figures the scenario asked for (R03: 300 ms of delay each way, 2 % loss), a client run beside it
on the same address does not feel them, and `stop()` leaves no `oxn-` object. No browser is involved: the
WebRTC viewer's own proof is R03's smoke run (NT3).

Run as root in Debian: python3 -m unittest bench.tests.test_netem_harness_live
"""

from __future__ import annotations

import os
import shutil
import socket
import subprocess
import sys
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import netem_lab  # noqa: E402

SPEC = {"viewer": 1, "delay_ms": 300, "loss_pct": 2}
PACKETS = 2000

# One datagram a millisecond to the server's address; prints how many it sent. A first one-byte datagram and a
# pause let the neighbour (ARP) exchange cross the shaped link before the count starts: a real viewer has
# signalled over TCP by the time its media flows, and the kernel holds only a few packets while it resolves.
SENDER = (
    "import socket,sys,time\n"
    "s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM)\n"
    "s.sendto(b'w',(sys.argv[1],int(sys.argv[2])))\n"
    "time.sleep(1.5)\n"
    "for i in range(%d):\n"
    "    s.sendto(b'x'*100,(sys.argv[1],int(sys.argv[2])))\n"
    "    time.sleep(0.001)\n"
    "print(%d)\n" % (PACKETS, PACKETS)
)
# A TCP connect to the server's address: prints the seconds it took.
CONNECT = (
    "import socket,sys,time\n"
    "t=time.monotonic()\n"
    "socket.create_connection((sys.argv[1],int(sys.argv[2])),timeout=10).close()\n"
    "print(time.monotonic()-t)\n"
)


def leftovers() -> str:
    out = subprocess.run(["bash", "-c", "ip netns list; ip -o link"], capture_output=True, text=True, check=False)
    return "\n".join(ln for ln in out.stdout.splitlines() if "oxn-" in ln)


@unittest.skipUnless(
    sys.platform.startswith("linux") and hasattr(os, "geteuid") and os.geteuid() == 0
    and shutil.which("ip") and shutil.which("tc") and shutil.which("python3"),
    "needs Linux, root, ip, tc and python3",
)
class LiveHarness(unittest.TestCase):
    def setUp(self) -> None:
        self.assertEqual(leftovers(), "", "a lab is already up: take it down first (bench/netem/lab.sh down)")
        self.lab = netem_lab.Lab(SPEC).start()
        self.addCleanup(self.lab.stop)
        self.tcp = socket.socket()
        self.tcp.bind((netem_lab.SERVER_ADDR, 0))  # a port the OS chose, on the lab's address only
        self.tcp.listen(8)
        self.tcp.settimeout(0.2)
        self.addCleanup(self.tcp.close)
        self.udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.udp.bind((netem_lab.SERVER_ADDR, 0))
        self.udp.settimeout(0.5)
        self.addCleanup(self.udp.close)

    def run_client(self, code: str, port: int, inside: bool) -> str:
        argv = ["python3", "-c", code, netem_lab.SERVER_ADDR, str(port)]
        argv = self.lab.wrap(argv) if inside else argv
        netem_lab.check_target(f"http://{netem_lab.SERVER_ADDR}:{port}/")
        return subprocess.run(argv, capture_output=True, text=True, timeout=60, check=True).stdout.strip()

    def accept_one(self) -> None:
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            try:
                self.tcp.accept()[0].close()
                return
            except TimeoutError:
                continue

    def connect_seconds(self, inside: bool) -> float:
        port = self.tcp.getsockname()[1]
        import threading

        t = threading.Thread(target=self.accept_one, daemon=True)
        t.start()
        took = float(self.run_client(CONNECT, port, inside))
        t.join(timeout=10)
        return took

    def received(self, inside: bool) -> int:
        import threading

        count = [0]
        stop = threading.Event()

        def drain() -> None:
            while not stop.is_set():
                try:
                    count[0] += len(self.udp.recvfrom(2048)[0]) > 1  # the warm-up datagram is one byte
                except TimeoutError:
                    continue
                except OSError:
                    return

        t = threading.Thread(target=drain, daemon=True)
        t.start()
        self.run_client(SENDER, self.udp.getsockname()[1], inside)
        time.sleep(1.0)  # the last datagram is still 300 ms from the server
        stop.set()
        t.join(timeout=5)
        return count[0]

    def test_the_viewer_inside_feels_the_delay_and_the_one_outside_does_not(self) -> None:
        # The SYN and its answer each cross the 300 ms link: a connect takes at least about 0.6 s.
        shaped = self.connect_seconds(inside=True)
        free = self.connect_seconds(inside=False)
        self.assertGreater(shaped, 0.55, f"inside the namespace: {shaped:.3f} s")
        self.assertLess(free, 0.1, f"beside it: {free:.3f} s")

    def test_the_viewer_inside_loses_about_two_percent_and_the_one_outside_nothing(self) -> None:
        shaped = self.received(inside=True)
        free = self.received(inside=False)
        lost = 100.0 * (PACKETS - shaped) / PACKETS
        self.assertEqual(free, PACKETS, "the datagrams sent from beside the namespace were shaped")
        # 2 % of 2000 is 40 (standard deviation 6): a wide band, so that the test is not a coin toss.
        self.assertTrue(0.3 <= lost <= 8.0, f"{lost:.2f} % lost inside the namespace")

    def test_stop_leaves_no_lab_object(self) -> None:
        self.assertIn("oxn-", leftovers())
        self.lab.stop()
        self.assertEqual(leftovers(), "")
        self.lab.stop()  # idempotent


if __name__ == "__main__":
    unittest.main()
