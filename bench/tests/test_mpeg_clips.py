"""MPG1's clips and the KLV track builder: the checksum, the BER forms, the TS structure, the table.

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import json
import struct
import subprocess
import sys
import unittest
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from cams import klv_ts  # noqa: E402
from common import binary  # noqa: E402
from mpeg import clips  # noqa: E402


class KlvPacketTest(unittest.TestCase):
    def test_ber_length_short_and_long_forms(self) -> None:
        self.assertEqual(klv_ts.ber_length(0), b"\x00")
        self.assertEqual(klv_ts.ber_length(127), b"\x7f")
        self.assertEqual(klv_ts.ber_length(128), b"\x81\x80")
        self.assertEqual(klv_ts.ber_length(0x1234), b"\x82\x12\x34")

    def test_packet_starts_with_the_universal_label_and_checks_out(self) -> None:
        packet = klv_ts.uas_packet(1_700_000_000_000_000, 7)
        self.assertTrue(packet.startswith(bytes.fromhex("060e2b34020b01010e01030101000000")))
        self.assertEqual(packet[16], len(packet) - 17)  # short-form BER length covers the rest
        self.assertTrue(klv_ts.valid_checksum(packet))

    def test_a_flipped_byte_breaks_the_checksum(self) -> None:
        packet = bytearray(klv_ts.uas_packet(1, 1))
        packet[30] ^= 0x01
        self.assertFalse(klv_ts.valid_checksum(bytes(packet)))

    def test_checksum_alternates_the_two_halves(self) -> None:
        # bytes at even offsets weigh 256, at odd offsets 1 (ST 0601 bcc_16)
        self.assertEqual(klv_ts.checksum(bytes([1, 0, 0])), 0x0100)
        self.assertEqual(klv_ts.checksum(bytes([0, 1, 0])), 0x0001)
        self.assertEqual(klv_ts.checksum(bytes([0xFF] * 4)), 0xFFFE)  # 2 * 255 * 257 modulo 65536

    def test_two_packets_differ(self) -> None:
        self.assertNotEqual(klv_ts.uas_packet(1, 1), klv_ts.uas_packet(2, 2))

    def test_parse_finds_whole_packets_in_noise(self) -> None:
        units = [klv_ts.uas_packet(i, i) for i in range(4)]
        blob = b"\x00\x06\x0e" + b"".join(units[:2]) + b"junk" + b"".join(units[2:]) + units[0][:20]
        self.assertEqual(list(klv_ts.parse_packets(blob)), units)

    def test_parse_reads_the_long_ber_form_and_refuses_a_truncated_value(self) -> None:
        body = b"\x05" * 300
        packet = klv_ts.KEY_PREFIX + bytes(12) + klv_ts.ber_length(len(body)) + body
        self.assertEqual(list(klv_ts.parse_packets(packet)), [packet])
        self.assertEqual(list(klv_ts.parse_packets(packet[:-1])), [])

    def test_parse_bounds_the_value(self) -> None:
        huge = klv_ts.KEY_PREFIX + bytes(12) + klv_ts.ber_length(klv_ts.MAX_VALUE + 1)
        self.assertEqual(list(klv_ts.parse_packets(huge + b"\x00" * (klv_ts.MAX_VALUE + 1))), [])


class KlvTsTest(unittest.TestCase):
    def test_every_ts_packet_is_188_bytes_with_a_sync_byte(self) -> None:
        for synchronous in (False, True):
            ts = klv_ts.build_ts(klv_ts.make_units(2, 10), synchronous)
            self.assertEqual(len(ts) % 188, 0)
            self.assertTrue(all(ts[i] == 0x47 for i in range(0, len(ts), 188)))

    def test_continuity_counters_run_on_each_pid(self) -> None:
        ts = klv_ts.build_ts(klv_ts.make_units(3, 10))
        last: dict[int, int] = {}
        for i in range(0, len(ts), 188):
            pid = ((ts[i + 1] & 0x1F) << 8) | ts[i + 2]
            counter = ts[i + 3] & 0x0F
            if pid in last:
                self.assertEqual(counter, (last[pid] + 1) & 15, f"pid {pid:#x} at packet {i // 188}")
            last[pid] = counter

    def test_mpeg_crc_of_a_section_with_its_crc_is_zero(self) -> None:
        pat = klv_ts._section(0x00, 1, struct.pack(">HH", 1, 0xE000 | klv_ts.PMT_PID))
        self.assertEqual(klv_ts._mpeg_crc(pat), 0)

    def test_the_payloads_come_back_through_the_pes(self) -> None:
        units = klv_ts.make_units(2, 10)
        ts = klv_ts.build_ts(units)
        payload = bytearray()
        for i in range(0, len(ts), 188):
            pid = ((ts[i + 1] & 0x1F) << 8) | ts[i + 2]
            if pid != klv_ts.KLV_PID:
                continue
            start = 4 + (1 + ts[i + 4] if ts[i + 3] & 0x20 else 0)
            payload += ts[i + start:i + 188]
        # PES headers sit in between; the packets are found by the scan, as a demuxer's consumer does
        self.assertEqual(list(klv_ts.parse_packets(bytes(payload))), [u for _, u in units])


@unittest.skipIf(binary("ffprobe") is None, "ffprobe not found")
class KlvFfprobeTest(unittest.TestCase):
    def test_ffprobe_names_the_stream_klv(self) -> None:
        out = Path(__file__).with_name("_klv_probe.ts")
        try:
            out.write_bytes(klv_ts.build_ts(klv_ts.make_units(1, 10)))
            done = subprocess.run(  # noqa: S603
                [binary("ffprobe") or "", "-v", "error", "-show_streams", "-of", "json", str(out)],
                capture_output=True, check=True, timeout=60,
            )
            stream = json.loads(done.stdout)["streams"][0]
            self.assertEqual(stream["codec_name"], "klv")
            self.assertEqual(stream["codec_type"], "data")
        finally:
            out.unlink(missing_ok=True)


class ClipTableTest(unittest.TestCase):
    def test_names_are_unique_and_kinds_known(self) -> None:
        names = [c.name for c in clips.CLIPS]
        self.assertEqual(len(names), len(set(names)))
        self.assertTrue(all(c.kind in ("video", "audio") for c in clips.CLIPS))

    def test_the_plans_matrix_is_all_there(self) -> None:
        names = {c.name for c in clips.CLIPS}
        for want in ("mpeg4_bf0", "mpeg4_bf2", "mpeg2_prog_bf2", "mpeg2_interlaced_bf2", "mpeg2_422_bf2", "mpeg1_bf2",
                     "mp2_44k_st", "mp3_cbr_22k_mono", "mp3_cbr_44k_st", "mp3_cbr_48k_st", "mp3_vbr_44k_st",
                     "ac3_st", "ac3_51", "eac3_st", "aac_48k_st"):
            self.assertIn(want, names)

    def test_the_frame_code_fits_every_picture(self) -> None:
        for c in clips.CLIPS:
            if c.kind == "video":
                self.assertLessEqual(12 * c.square + 2 * c.square, c.width, c.name)
                self.assertEqual(c.reference_width * c.square // 36, c.width)

    def test_the_encoders_are_bit_exact_and_write_raw(self) -> None:
        for c in clips.CLIPS:
            argv = clips.build_argv(c, "ffmpeg", Path("out"))
            self.assertIn("+bitexact", argv)
            self.assertEqual(argv[-3:-1], ["-f", c.muxer])

    def test_mpeg1_is_25_fps(self) -> None:
        self.assertEqual(clips.FPS, 25)  # MPEG-1 refuses 10 fps


@unittest.skipIf(binary("ffmpeg") is None, "ffmpeg not found")
class ClipEncodeTest(unittest.TestCase):
    """One video and one audio clip through the real encoders, the code and the beep read back."""

    def test_mpeg4_with_b_frames_keeps_the_frame_code(self) -> None:
        clip = clips.BY_NAME["mpeg4_bf2"]
        clips.build(clip)
        self.assertEqual(clips.check(clip), "")

    def test_mp3_keeps_the_beep(self) -> None:
        clip = clips.BY_NAME["mp3_cbr_44k_st"]
        clips.build(clip)
        self.assertEqual(clips.check(clip), "")


if __name__ == "__main__":
    unittest.main()
