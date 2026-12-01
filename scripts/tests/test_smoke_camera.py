"""Tests of the smoke test's camera (scripts/smoke_camera.py)."""

import os
import shutil
import socket
import struct
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

import smoke_camera as camera  # noqa: E402

SPS = bytes([0x67, 0x42, 0xC0, 0x1E, 0xD9, 0x00, 0xA0, 0x47, 0xFE, 0xC8])
PPS = bytes([0x68, 0xCE, 0x3C, 0x80])
IDR = bytes([0x65]) + bytes(range(1, 250)) * 12  # needs fragmenting
SLICE = bytes([0x41]) + b"\x9a" * 90


def annexb(*units: bytes) -> bytes:
    return b"".join(b"\x00\x00\x00\x01" + unit for unit in units)


class Bitstream(unittest.TestCase):
    def test_nal_units_are_split_at_three_and_four_byte_start_codes(self):
        data = b"\x00\x00\x00\x01" + SPS + b"\x00\x00\x01" + PPS + b"\x00\x00\x00\x01" + SLICE
        self.assertEqual(camera.split_annexb(data), [SPS, PPS, SLICE])

    def test_a_picture_is_its_slice_with_what_comes_before_it(self):
        units = [SPS, PPS, IDR, SLICE, SLICE]
        self.assertEqual(camera.access_units(units), [[SPS, PPS, IDR], [SLICE], [SLICE]])

    def test_the_parameter_sets_are_found_or_refused(self):
        self.assertEqual(camera.parameter_sets([SPS, PPS, IDR]), (SPS, PPS))
        with self.assertRaises(ValueError):
            camera.parameter_sets([IDR])

    def test_the_description_names_the_profile_and_carries_the_sets(self):
        text = camera.sdp(SPS, PPS)
        self.assertIn("m=video 0 RTP/AVP 96", text)
        self.assertIn("profile-level-id=42c01e", text)
        self.assertIn("sprop-parameter-sets=", text)
        self.assertIn("a=control:trackID=0", text)


def reassemble(packets: list[bytes]) -> list[bytes]:
    """The NAL units a receiver rebuilds from RTP payloads (single and FU-A)."""
    units, partial = [], b""
    for packet in packets:
        payload = packet[12:]
        kind = payload[0] & 0x1F
        if kind == 28:
            if payload[1] & 0x80:
                partial = bytes([(payload[0] & 0xE0) | (payload[1] & 0x1F)])
            partial += payload[2:]
            if payload[1] & 0x40:
                units.append(partial)
        else:
            units.append(payload)
    return units


class Packets(unittest.TestCase):
    def test_a_large_unit_is_fragmented_and_rebuilt_whole(self):
        packets = camera.packetize([SPS, PPS, IDR], 65534, 1000, 7)
        self.assertGreater(len(packets), 3)
        self.assertEqual(reassemble(packets), [SPS, PPS, IDR])
        for packet in packets:
            self.assertLessEqual(len(packet) - 12, camera.MTU)

    def test_the_marker_is_on_the_last_packet_alone_and_the_sequence_wraps(self):
        packets = camera.packetize([SPS, PPS, IDR], 65534, 1000, 7)
        markers = [bool(packet[1] & 0x80) for packet in packets]
        self.assertEqual(markers, [False] * (len(packets) - 1) + [True])
        sequences = [struct.unpack(">H", packet[2:4])[0] for packet in packets]
        self.assertEqual(sequences[:3], [65534, 65535, 0])
        self.assertTrue(all(struct.unpack(">I", packet[4:8])[0] == 1000 for packet in packets))


def request(connection: socket.socket, text: str) -> tuple[str, bytes]:
    connection.sendall(text.encode())
    raw = b""
    while b"\r\n\r\n" not in raw:
        raw += connection.recv(65536)
    head, _, body = raw.partition(b"\r\n\r\n")
    length = 0
    for line in head.decode().split("\r\n"):
        if line.lower().startswith("content-length:"):
            length = int(line.split(":")[1])
    while len(body) < length:
        body += connection.recv(65536)
    return head.decode(), body


class Server(unittest.TestCase):
    def setUp(self):
        self.camera = camera.Camera(annexb(SPS, PPS, IDR, SLICE, SLICE, SLICE), frame_rate=60)
        self.port = self.camera.start(0, "127.0.0.1")

    def tearDown(self):
        self.camera.stop()

    def connect(self) -> socket.socket:
        connection = socket.create_connection(("127.0.0.1", self.port), timeout=10)
        self.addCleanup(connection.close)
        return connection

    def url(self) -> str:
        return f"rtsp://127.0.0.1:{self.port}/cam"

    def test_describe_answers_the_description(self):
        head, body = request(self.connect(), f"DESCRIBE {self.url()} RTSP/1.0\r\nCSeq: 1\r\n\r\n")
        self.assertTrue(head.startswith("RTSP/1.0 200 OK"), head)
        self.assertIn(b"m=video", body)
        self.assertIn(b"sprop-parameter-sets", body)

    def test_a_player_gets_interleaved_pictures_and_another_one_after_it_too(self):
        for _ in range(2):  # the second connection: the camera serves more than one
            connection = self.connect()
            head, _ = request(connection, f"SETUP {self.url()}/trackID=0 RTSP/1.0\r\nCSeq: 1\r\nTransport: RTP/AVP/TCP;unicast;interleaved=2-3\r\n\r\n")
            self.assertIn("interleaved=2-3", head)
            session = [line.split(": ")[1] for line in head.split("\r\n") if line.startswith("Session")][0]
            head, _ = request(connection, f"PLAY {self.url()} RTSP/1.0\r\nCSeq: 2\r\nSession: {session}\r\n\r\n")
            self.assertTrue(head.startswith("RTSP/1.0 200"), head)
            packets = []
            buffer = b""
            while len(packets) < 8:
                buffer += connection.recv(65536)
                while len(buffer) >= 4 and buffer[0] == 0x24:
                    size = struct.unpack(">H", buffer[2:4])[0]
                    if len(buffer) < 4 + size:
                        break
                    self.assertEqual(buffer[1], 2)
                    packets.append(buffer[4:4 + size])
                    buffer = buffer[4 + size:]
            self.assertEqual(reassemble(packets)[:3], [SPS, PPS, IDR])

    def test_a_player_that_cannot_use_tcp_is_told_so(self):
        head, _ = request(self.connect(), f"SETUP {self.url()}/trackID=0 RTSP/1.0\r\nCSeq: 1\r\nTransport: RTP/AVP;unicast;client_port=5000-5001\r\n\r\n")
        self.assertTrue(head.startswith("RTSP/1.0 461"), head)

    def test_the_committed_picture_is_a_stream_the_camera_takes(self):
        served = camera.Camera(camera.sample())
        self.assertEqual(len(served.pictures), 30)
        self.assertEqual(sum(1 for picture in served.pictures if any(unit[0] & 0x1F == 5 for unit in picture)), 2)
        self.assertIn("profile-level-id=42", served.description)
        packets = camera.packetize(served.pictures[0], 0, 0, 1)
        self.assertEqual(reassemble(packets), served.pictures[0])

    def test_ffmpeg_makes_a_stream_the_camera_takes(self):
        ffmpeg = shutil.which("ffmpeg")
        if ffmpeg is None:
            self.skipTest("no ffmpeg")
        stream = camera.make_stream(ffmpeg, seconds=2)
        served = camera.Camera(stream)
        self.assertGreaterEqual(len(served.pictures), 30)
        self.assertIn("m=video", served.description)


if __name__ == "__main__":
    unittest.main()
