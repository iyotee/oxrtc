"""bench/cams/stall_proxy.py: a keyframe held back, the pictures behind it released with it (W8)."""

from __future__ import annotations

import socket
import sys
import threading
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import scenario  # noqa: E402
from cams import stall_proxy  # noqa: E402


def rtp(kind: int, stamp: int, seq: int = 0, channel: int = 0) -> bytes:
    """An interleaved RTP packet whose payload is one NAL of type `kind`."""
    body = bytes([0x80, 96]) + seq.to_bytes(2, "big") + stamp.to_bytes(4, "big") + b"\0\0\0\1" + bytes([kind, 0x88, 1, 2])
    return b"$" + bytes([channel]) + len(body).to_bytes(2, "big") + body


class Parsing(unittest.TestCase):
    def test_what_starts_a_keyframe(self):
        self.assertEqual(stall_proxy.starts_a_keyframe(rtp(0x67, 90))[0], True, "an SPS")
        self.assertEqual(stall_proxy.starts_a_keyframe(rtp(0x65, 90))[0], True, "an IDR slice")
        self.assertEqual(stall_proxy.starts_a_keyframe(rtp(0x41, 90)), (False, 90), "a P slice")
        stap = bytes([0x78, 0, 2, 0x67, 1, 0, 2, 0x68, 2])
        self.assertEqual(stall_proxy.nal_types(stap), [7, 8], "a STAP-A of SPS and PPS")
        self.assertEqual(stall_proxy.nal_types(bytes([0x7C, 0x85, 1])), [5], "an FU-A that starts an IDR")
        self.assertEqual(stall_proxy.nal_types(bytes([0x7C, 0x05, 1])), [], "an FU-A in the middle")
        self.assertEqual(stall_proxy.starts_a_keyframe(b"$\0\0\1x"), (False, None), "too short to be RTP")

    def test_a_message_and_a_packet_are_split_off_the_front(self):
        message = b"RTSP/1.0 200 OK\r\nCSeq: 2\r\nContent-Length: 3\r\n\r\nabc"
        got, rest = stall_proxy.StallProxy._split(message + rtp(0x41, 1, 1))
        self.assertEqual((got, rest), (message, rtp(0x41, 1, 1)))
        self.assertEqual(stall_proxy.StallProxy._split(message[:-1]), (None, message[:-1]), "a message not whole yet")
        packet = rtp(0x41, 1, 1)
        self.assertEqual(stall_proxy.StallProxy._split(packet[:-1]), (None, packet[:-1]))


class Proxy(unittest.TestCase):
    def serve(self, script) -> int:
        server = socket.socket()
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        self.addCleanup(server.close)

        def run() -> None:
            conn, _ = server.accept()
            with conn:
                script(conn)

        threading.Thread(target=run, daemon=True).start()
        return server.getsockname()[1]

    def test_a_keyframe_and_what_follows_it_wait_and_come_together(self):
        def camera(conn: socket.socket) -> None:
            conn.recv(4096)
            conn.sendall(b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nContent-Length: 0\r\n\r\n")
            start = time.monotonic()
            # A picture every 50 ms; the 4th is a keyframe (SPS first).
            for n in range(12):
                time.sleep(max(0, start + 0.05 * n - time.monotonic()))
                conn.sendall(rtp(0x67 if n == 3 else 0x41, 3600 * n, n))
            time.sleep(0.3)

        proxy = stall_proxy.StallProxy(self.serve(camera), 400).start()
        self.addCleanup(proxy.stop)
        client = socket.create_connection(("127.0.0.1", proxy.port))
        self.addCleanup(client.close)
        client.sendall(b"PLAY rtsp://x/y RTSP/1.0\r\nCSeq: 1\r\n\r\n")
        client.settimeout(3)
        begun, arrived, buf = time.monotonic(), [], b""
        while len(arrived) < 13:
            data = client.recv(65536)
            if not data:
                break
            buf += data
            now = time.monotonic() - begun
            while True:
                packet, buf = stall_proxy.StallProxy._split(buf)
                if packet is None:
                    break
                arrived.append((now, packet))
        self.assertEqual(len(arrived), 13, "the response and the twelve pictures")
        times = [at for at, packet in arrived[1:]]
        self.assertLess(times[2], 0.25, "the pictures before the keyframe are not held")
        self.assertGreater(times[3], 0.15 + 0.35, "the keyframe is held for the stall")
        self.assertLess(times[11] - times[3], 0.1, "the pictures behind it come at once with it")
        self.assertEqual(proxy.keyframes, 1)

    def test_a_setup_that_is_not_tcp_is_answered_461_and_a_tcp_one_goes_through(self):
        seen: list[bytes] = []

        def camera(conn: socket.socket) -> None:
            seen.append(conn.recv(4096))
            conn.sendall(b"RTSP/1.0 200 OK\r\nCSeq: 3\r\nContent-Length: 0\r\n\r\n")

        proxy = stall_proxy.StallProxy(self.serve(camera), 100).start()
        self.addCleanup(proxy.stop)
        client = socket.create_connection(("127.0.0.1", proxy.port))
        self.addCleanup(client.close)
        client.settimeout(3)
        client.sendall(b"SETUP rtsp://x/y/trackID=0 RTSP/1.0\r\nCSeq: 2\r\nTransport: RTP/AVP;unicast;client_port=5000-5001\r\n\r\n")
        self.assertTrue(client.recv(4096).startswith(b"RTSP/1.0 461"))
        client.sendall(b"SETUP rtsp://x/y/trackID=0 RTSP/1.0\r\nCSeq: 3\r\nTransport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n\r\n")
        self.assertTrue(client.recv(4096).startswith(b"RTSP/1.0 200"))
        self.assertEqual(len(seen), 1, "only the TCP one reached the camera server")


class Scenarios(unittest.TestCase):
    def test_w8_stalls_the_keyframes_and_the_others_do_not(self):
        data = scenario.load("W8")
        self.assertEqual(scenario.keyframe_stall_ms(data), 600)
        self.assertEqual(data["cameras"]["profile"]["gop"], 160, "6.4 s at 25 a second: the XM cameras' group")
        self.assertEqual(scenario.keyframe_stall_ms(scenario.load("L01")), 0)

    def test_a_stall_is_bounded_and_for_the_plain_layout(self):
        base = scenario.load("W8")
        for bad in ({"keyframe_ms": 0}, {"keyframe_ms": scenario.MAX_STALL_MS + 1}, {"keyframe_ms": "600"},
                    {"keyframe_ms": 600, "every": 3}, [600]):
            with self.assertRaises(scenario.ScenarioError, msg=str(bad)):
                scenario.validate({**base, "stall": bad})
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate({**base, "layout": "openivr"})
        scenario.validate({**base, "stall": {"keyframe_ms": scenario.MAX_STALL_MS}})


if __name__ == "__main__":
    unittest.main()
