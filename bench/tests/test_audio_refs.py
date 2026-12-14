"""AUD1's instruments: the signal, the RTSP tap, the SDP reader, the relation of a relay to its camera, the fixtures.

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import socket
import sys
import tempfile
import threading
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from audio_refs import analysis, fixtures, rtsp_tap, signal  # noqa: E402
from audio_refs.cases import all_cases, by_id  # noqa: E402


def rtp(seq: int, ts: int, payload: bytes, pt: int = 96, marker: bool = False) -> bytes:
    return bytes([0x80, (0x80 if marker else 0) | pt]) + seq.to_bytes(2, "big") + ts.to_bytes(4, "big") + b"\x00\x00\x00\x01" + payload


class Signal(unittest.TestCase):
    def test_the_same_call_gives_the_same_bytes(self):
        a = signal.to_s16le(signal.signal(8000, 1))
        self.assertEqual(a, signal.to_s16le(signal.signal(8000, 1)))
        self.assertEqual(len(a), 8000 * 2 * 2)

    def test_a_perfect_listener_finds_one_beep_a_second(self):
        for rate in (8000, 48000):
            pcm = signal.to_s16le(signal.signal(rate, 2))
            onsets = signal.beep_onsets(pcm, rate, 2)
            self.assertEqual(len(onsets), 2, rate)
            self.assertAlmostEqual(onsets[1] - onsets[0], 1.0, delta=0.01)

    def test_the_bed_is_quiet_enough_not_to_be_taken_for_a_beep(self):
        x = signal.signal(16000, 1)
        quiet = x[int(0.3 * 16000) : int(0.9 * 16000)]
        self.assertLess(abs(quiet).max(), 0.1)

    def test_the_two_channels_differ(self):
        x = signal.signal(8000, 2)
        self.assertGreater(abs(x[:, 0] - x[:, 1]).max(), 0.01)

    def test_a_24_bit_file_is_three_bytes_a_sample_and_keeps_the_low_bits(self):
        x = signal.signal(8000, 1)
        raw = signal.to_s24le(x)
        self.assertEqual(len(raw), 8000 * 2 * 3)
        self.assertTrue(any(raw[i] != 0 for i in range(0, len(raw), 3)))  # the low byte is not just padding


class Cases(unittest.TestCase):
    def test_ids_are_unique_and_the_plan_s_codecs_are_all_there(self):
        ids = [c.id for c in all_cases()]
        self.assertEqual(len(ids), len(set(ids)))
        for want in ("g722-16000-1", "g726-32", "g726le-32", "l16-48000-2", "l24-44100-1", "s16le-16000-1", "u8-8000-1"):
            self.assertIn(want, ids)

    def test_the_four_adpcm_rates_exist_in_both_packings(self):
        ids = {c.id for c in all_cases()}
        for kbit in (16, 24, 32, 40):
            self.assertIn(f"g726-{kbit}", ids)
            self.assertIn(f"g726le-{kbit}", ids)

    def test_every_pcm_family_has_the_four_rates_in_mono_and_stereo(self):
        ids = {c.id for c in all_cases()}
        for family in ("l16", "l24", "s16le", "u8"):
            for rate in (8000, 16000, 44100, 48000):
                for ch in (1, 2):
                    self.assertIn(f"{family}-{rate}-{ch}", ids)

    def test_only_the_24_bit_family_reads_a_24_bit_source(self):
        self.assertEqual(by_id("l24-8000-1").source_bits, 24)
        self.assertEqual(by_id("l16-8000-1").source_bits, 16)

    def test_the_encode_arguments_carry_the_rate_and_channels(self):
        self.assertEqual(by_id("g726-32").encode_args(), ["-c:a", "g726", "-ar", "8000", "-ac", "1", "-b:a", "32k"])


class Packets(unittest.TestCase):
    def test_a_plain_rtp_packet(self):
        p = rtsp_tap.parse_rtp(1.5, rtp(7, 1000, b"abc", pt=9, marker=True))
        self.assertEqual((p.seq, p.timestamp, p.pt, p.marker, p.payload), (7, 1000, 9, True, b"abc"))

    def test_extension_and_padding_are_not_payload(self):
        raw = bytearray(rtp(1, 2, b""))
        raw[0] |= 0x10 | 0x20
        raw = bytes(raw[:12]) + b"\xbe\xde\x00\x01" + b"\x00\x00\x00\x00" + b"DATA" + b"\x00\x00\x03"
        p = rtsp_tap.parse_rtp(0.0, raw)
        self.assertEqual(p.payload, b"DATA")

    def test_not_rtp_is_refused(self):
        self.assertIsNone(rtsp_tap.parse_rtp(0.0, b"\x00" * 20))
        self.assertIsNone(rtsp_tap.parse_rtp(0.0, b"\x80\x00"))


SDP_G722 = "v=0\r\ns=x\r\nt=0 0\r\nm=audio 0 RTP/AVP 9\r\na=control:trackID=0\r\na=rtpmap:9 G722/8000\r\n"
SDP_BARE = "v=0\r\nm=audio 5004 RTP/AVP 97\r\nb=AS:256\r\n"


class Sdp(unittest.TestCase):
    def test_the_media_line_rtpmap_fmtp_and_bandwidth(self):
        m = analysis.audio_media(SDP_G722)
        self.assertEqual(m["payload_types"], [9])
        self.assertEqual(m["rtpmap"], {"9": "G722/8000"})
        m = analysis.audio_media(SDP_BARE)
        self.assertEqual((m["payload_types"], m["rtpmap"], m["bandwidth"]), ([97], {}, 256))

    def test_the_control_url_is_made_absolute_against_the_content_base(self):
        control, lines = rtsp_tap.audio_control(SDP_G722, "rtsp://h:1/p")
        self.assertEqual(control, "rtsp://h:1/p/trackID=0")
        self.assertIn("m=audio", lines)

    def test_a_stream_without_audio_has_no_control(self):
        self.assertIsNone(rtsp_tap.audio_control("v=0\r\nm=video 0 RTP/AVP 96\r\n", "rtsp://h/p")[0])


def packets(payloads: list[bytes], step: int = 80) -> list[rtsp_tap.Packet]:
    return [rtsp_tap.Packet(0.0, i, i * step, 96, False, 1, p) for i, p in enumerate(payloads)]


class Relation(unittest.TestCase):
    CAMERA = packets([bytes((i * 5 + j * 3) % 251 for j in range(160)) for i in range(15)])

    def test_the_same_bytes_from_the_middle_are_identity(self):
        out = analysis.relation(self.CAMERA, self.CAMERA[3:9])
        self.assertEqual(out["same_bytes_as"], "identity")
        self.assertTrue(out["same_packet_sizes"])

    def test_a_byte_swapped_relay_is_found_as_swap16(self):
        swapped = [rtsp_tap.Packet(0.0, p.seq, p.timestamp, 96, False, 1, analysis._swap(p.payload, 2)) for p in self.CAMERA[2:6]]
        self.assertEqual(analysis.relation(self.CAMERA, swapped)["same_bytes_as"], "swap16")

    def test_unrelated_bytes_match_nothing(self):
        other = packets([bytes([255 - (i * 3) % 251 for i in range(160)]) for _ in range(3)])
        out = analysis.relation(self.CAMERA, other)
        self.assertIsNone(out["same_bytes_as"])

    def test_a_repacketised_relay_has_other_sizes(self):
        joined = b"".join(p.payload for p in self.CAMERA[1:5])
        out = analysis.relation(self.CAMERA, packets([joined[:320], joined[320:]]))
        self.assertEqual(out["same_bytes_as"], "identity")
        self.assertFalse(out["same_packet_sizes"])


class TrimPolicy(unittest.TestCase):
    def test_light_cases_keep_everything_and_heavy_ones_the_first_half_second(self):
        self.assertIsNone(fixtures.keep_seconds(by_id("g722-16000-1")))
        self.assertIsNone(fixtures.keep_seconds(by_id("l16-16000-2")))  # 64 kB a second is the edge
        self.assertEqual(fixtures.keep_seconds(by_id("l24-48000-2")), 0.5)
        self.assertEqual(fixtures.keep_seconds(by_id("l24-48000-2"), relay=True), 0.25)

    def test_packets_are_cut_by_their_timestamp_across_the_32_bit_wrap(self):
        start = 0xFFFFFF00
        pk = [rtsp_tap.Packet(0.0, i, (start + i * 1000) & 0xFFFFFFFF, 97, False, 1, b"x") for i in range(100)]
        kept = fixtures.trim_packets(pk, 48000, 0.5)  # 24000 ticks: 24 packets of 1000
        self.assertEqual(len(kept), 24)
        self.assertEqual(fixtures.trim_packets(pk, 48000, None), pk)

    def test_a_source_is_cut_on_a_whole_frame_of_every_width(self):
        case = by_id("l24-44100-2")
        with tempfile.TemporaryDirectory() as d:
            path = fixtures.write_source(Path(d), case, bytes(44100 * 6 * 2))
            import gzip

            self.assertEqual(len(gzip.decompress(path.read_bytes())) % 6, 0)
            self.assertEqual(len(gzip.decompress(path.read_bytes())), int(0.5 * 44100 * 6) // 6 * 6)


class FakeServer:
    """An RTSP server in a thread: DESCRIBE, SETUP, PLAY, then `count` interleaved RTP packets."""

    def __init__(self, sdp: str, count: int, answer_describe: int = 200):
        self.sdp, self.count, self.answer = sdp, count, answer_describe
        self.listener = socket.socket()
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen(1)
        self.port = self.listener.getsockname()[1]
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self) -> None:
        conn, _ = self.listener.accept()
        try:
            self.talk(conn)
        finally:
            conn.close()
            self.listener.close()

    def talk(self, conn: socket.socket) -> None:
        buf = b""
        while True:
            while b"\r\n\r\n" not in buf:
                data = conn.recv(4096)
                if not data:
                    return
                buf += data
            head, _, buf = buf.partition(b"\r\n\r\n")
            lines = head.decode().split("\r\n")
            method, cseq = lines[0].split()[0], next(ln for ln in lines if ln.startswith("CSeq")).split(":")[1].strip()
            if method == "DESCRIBE":
                body = self.sdp.encode()
                status = "RTSP/1.0 %d X\r\n" % self.answer
                conn.sendall((status + f"CSeq: {cseq}\r\nContent-Type: application/sdp\r\nContent-Length: {len(body)}\r\n\r\n").encode() + body)
                if self.answer != 200:
                    return
            elif method == "SETUP":
                conn.sendall(f"RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: abc;timeout=60\r\nTransport: RTP/AVP/TCP;interleaved=0-1\r\n\r\n".encode())
            elif method == "PLAY":
                conn.sendall(f"RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: abc\r\n\r\n".encode())
                for i in range(self.count):
                    data = rtp(i, i * 160, bytes([i]) * 160, pt=9)
                    conn.sendall(b"$\x00" + len(data).to_bytes(2, "big") + data)
                    conn.sendall(b"$\x01\x00\x04abcd")  # an RTCP-channel frame
                return


class Tap(unittest.TestCase):
    def test_it_reads_the_sdp_and_every_interleaved_packet(self):
        server = FakeServer(SDP_G722, 5)
        out = rtsp_tap.tap("127.0.0.1", server.port, "p", 0.8)
        self.assertEqual((out.describe_status, out.setup_status, out.play_status), (200, 200, 200))
        self.assertEqual([p.seq for p in out.packets], [0, 1, 2, 3, 4])
        self.assertEqual(out.packets[2].payload, bytes([2]) * 160)
        self.assertEqual(out.other_channels, 5)
        self.assertIn("G722/8000", out.sdp)

    def test_a_refused_describe_is_reported_with_its_status(self):
        server = FakeServer("", 0, answer_describe=404)
        out = rtsp_tap.tap("127.0.0.1", server.port, "p", 0.5)
        self.assertEqual(out.describe_status, 404)
        self.assertEqual(out.packets, [])

    def test_a_closed_port_is_an_error_not_an_exception(self):
        s = socket.socket()
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
        s.close()
        self.assertIsNotNone(rtsp_tap.tap("127.0.0.1", port, "p", 0.2).error)


class Fixtures(unittest.TestCase):
    def test_a_corpus_round_trips_and_is_the_same_bytes_every_time(self):
        case = by_id("g722-16000-1")
        pk = packets([b"\x01\x02", b"\x03"])
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            fixtures.write_camera(root, case, SDP_G722, pk, "ffmpeg test")
            first = (root / "camera" / "g722-16000-1.json.gz").read_bytes()
            fixtures.write_camera(root, case, SDP_G722, pk, "ffmpeg test")
            self.assertEqual(first, (root / "camera" / "g722-16000-1.json.gz").read_bytes())
            import gzip
            import json

            doc = json.loads(gzip.decompress(first))
            back = fixtures.packets_from_json(doc["packets"])
            self.assertEqual([p.payload for p in back], [b"\x01\x02", b"\x03"])
            self.assertEqual(doc["encoder_args"][:2], ["-c:a", "g722"])


if __name__ == "__main__":
    unittest.main()
