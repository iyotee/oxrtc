"""O01's wait for a server to listen: its own resolution, not the operating system's connect retries."""

import socket
import sys
import threading
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from common import free_port  # noqa: E402
from families import start  # noqa: E402


class StartTests(unittest.TestCase):
    def test_a_port_that_starts_to_listen_is_seen_at_once(self):
        # On Windows a connect to a port nobody listens on is retried for half a second and more before it fails or
        # succeeds, so a poll that waits for each attempt reads every server's start-up as the same half second.
        port = free_port()
        listener = socket.socket()
        listening_at = []

        def listen_later():
            time.sleep(0.12)
            listener.bind(("127.0.0.1", port))
            listener.listen(64)
            listening_at.append(time.perf_counter())

        thread = threading.Thread(target=listen_later)
        thread.start()
        try:
            deadline = time.perf_counter() + 10
            while not start.listening(port) and time.perf_counter() < deadline:
                time.sleep(0.005)
            seen = time.perf_counter()
            thread.join()
            self.assertLess((seen - listening_at[0]) * 1000, 120)
        finally:
            thread.join()
            listener.close()

    def test_a_port_nobody_listens_on_costs_one_short_attempt(self):
        port = free_port()
        began = time.perf_counter()
        self.assertFalse(start.listening(port))
        self.assertLess((time.perf_counter() - began) * 1000, 120)


if __name__ == "__main__":
    unittest.main()
