"""WEB1's tools and corpus: the clip matrix, the payload-descriptor readers, the VP9 header reader, the box walker,
and the corpus committed under crates/depacketize/tests/data/web_video/ (every capture is a coherent RTP stream).

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import json
import struct
import sys
import unittest
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))
sys.path.insert(0, str(BENCH / "web_video"))

import clips  # noqa: E402
import mp4_boxes  # noqa: E402
import rtsp_capture as cap  # noqa: E402
from common import REPO  # noqa: E402

DATA = REPO / "crates" / "depacketize" / "tests" / "data" / "web_video"


def vp9_key_frame(width: int, height: int, profile: int = 0, picture_id: bool = True) -> bytes:
    """A VP9 key frame's first RTP payload: descriptor (I, B, E) and the uncompressed header up to the frame size."""
    descriptor = bytes([0x80 | 0x08 | 0x04, 0x80 | 0x35, 0xAF]) if picture_id else bytes([0x08 | 0x04])
    low, high = profile & 1, (profile >> 1) & 1
    first = (2 << 6) | (low << 5) | (high << 4) | 0x00 | 0x00 | 0x00 | 0x00  # key frame, shown, not error resilient
    # color config: profile 2 starts with ten_or_twelve_bit; color_space 2 (BT.709) is 3 bits; color_range 1 bit
    bits = ""
    if profile >= 2:
        bits += "0"
    bits += "010" + "0"
    bits += format(width - 1, "016b") + format(height - 1, "016b")
    bits += "0" * (-len(bits) % 8)
    config = int(bits, 2).to_bytes(len(bits) // 8, "big")
    return descriptor + bytes([first, 0x49, 0x83, 0x42]) + config + b"\x00" * 8


class ClipMatrix(unittest.TestCase):
    def test_names_are_unique_and_codecs_known(self):
        names = [c.name for c in clips.MATRIX]
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual({c.codec for c in clips.MATRIX}, {"vp8", "vp9", "av1"})

    def test_the_matrix_of_the_plan(self):
        names = {c.name for c in clips.MATRIX}
        for want in ("vp8_rt_640x360", "vp8_rt_er_1280x720", "vp9_p0_640x360", "vp9_p2_640x360",
                     "vp9_ressw_640x360_1280x720", "vp9_tl2_640x360", "av1_640x360", "av1_1280x720",
                     "vp8_gop250_640x360", "vp9_gop250_640x360", "av1_gop250_640x360"):
            self.assertIn(want, names)
        p2 = clips.by_name("vp9_p2_640x360")
        self.assertEqual(p2.pix_fmt, "yuv420p10le")
        self.assertIn("-profile:v", p2.args)

    def test_a_long_gop_changes_only_the_gop(self):
        short, long = clips.by_name("av1_640x360"), clips.by_name("av1_gop250_640x360")
        self.assertEqual(short.args[short.args.index("-g") + 1], str(clips.GOP))
        self.assertEqual(long.args[long.args.index("-g") + 1], "250")
        self.assertEqual(long.args[long.args.index("-keyint_min") + 1], "250")

    def test_the_encode_burns_the_frame_code(self):
        argv = clips.argv_for(clips.by_name("vp8_rt_640x360"), "ffmpeg", (640, 360), 10, Path("out.mkv"))
        text = " ".join(argv)
        self.assertIn("drawbox", text)
        self.assertIn("trim=end_frame=250", text)
        self.assertIn("libvpx", argv)

    def test_a_switching_clip_joins_two_sizes(self):
        c = clips.by_name("vp9_ressw_640x360_1280x720")
        self.assertEqual(c.sizes, ((640, 360), (1280, 720)))


class Vp9Readers(unittest.TestCase):
    def test_key_frame_size_of_each_profile(self):
        for profile in (0, 2):
            payload = vp9_key_frame(640, 360, profile)
            self.assertEqual(cap.vp9_key_size(payload), (640, 360), profile)
            self.assertEqual(cap._vp9_descriptor(payload), (True, True), profile)

    def test_the_descriptor_p_bit_does_not_decide(self):
        # FFmpeg's payloader sends P = 0 on every frame; an inter frame has frame_type 1 in its header
        inter = bytes([0x08 | 0x04]) + bytes([(2 << 6) | 0x04 | 0x02, 0, 0, 0, 0])
        self.assertEqual(cap._vp9_descriptor(inter), (True, False))

    def test_descriptor_lengths(self):
        self.assertEqual(cap._vp9_descriptor_length(bytes([0x0C, 0x86, 0, 0])), 1)
        self.assertEqual(cap._vp9_descriptor_length(bytes([0x8C, 0xB5, 0xAF, 0x86])), 3)  # 15-bit picture id
        self.assertEqual(cap._vp9_descriptor_length(bytes([0x8C, 0x35, 0x86])), 2)  # 7-bit picture id
        self.assertIsNone(cap._vp9_descriptor_length(bytes([0x80])))  # cut inside the picture id

    def test_garbage_is_refused(self):
        self.assertIsNone(cap.vp9_key_size(b"\x00"))
        self.assertIsNone(cap.vp9_key_size(bytes([0x0C, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])))


class OtherDescriptors(unittest.TestCase):
    def test_vp8_key_frame_needs_the_frame_tag(self):
        # S=1 PID=0, X=1 with I (15-bit): descriptor is 4 bytes, then the frame tag whose bit 0 is 0 for a key frame
        key = bytes([0x90, 0x80, 0x80 | 0x12, 0x34, 0x10, 0x00, 0x00])
        inter = bytes([0x90, 0x80, 0x80 | 0x12, 0x34, 0x11, 0x00, 0x00])
        self.assertEqual(cap._vp8_descriptor(key), (True, True))
        self.assertEqual(cap._vp8_descriptor(inter), (True, False))
        self.assertEqual(cap._vp8_descriptor(bytes([0x00, 0x10])), (False, False))

    def test_av1_n_bit_marks_a_new_sequence(self):
        self.assertEqual(cap._av1_descriptor(bytes([0x18, 1])), (True, True))
        self.assertEqual(cap._av1_descriptor(bytes([0x10, 1])), (True, False))
        self.assertEqual(cap._av1_descriptor(bytes([0x80 | 0x10, 1])), (False, False))  # a continued fragment


class Boxes(unittest.TestCase):
    @staticmethod
    def box(kind: bytes, body: bytes) -> bytes:
        return struct.pack(">I4s", 8 + len(body), kind) + body

    def test_a_video_sample_entry_is_read(self):
        av1c = self.box(b"av1C", bytes.fromhex("81000c00"))
        entry_body = b"\x00" * 24 + struct.pack(">HH", 640, 360) + b"\x00" * 50 + av1c
        stsd = self.box(b"stsd", b"\x00\x00\x00\x00\x00\x00\x00\x01" + self.box(b"av01", entry_body))
        tree = mp4_boxes.boxes(self.box(b"moov", self.box(b"trak", self.box(b"mdia", self.box(b"minf", self.box(b"stbl", stsd))))))
        entries = mp4_boxes.sample_entries(tree)
        self.assertEqual([e["type"] for e in entries], ["av01"])
        self.assertEqual((entries[0]["width"], entries[0]["height"]), (640, 360))
        self.assertEqual(entries[0]["children"][0]["hex"], "81000c00")

    def test_a_truncated_box_does_not_loop(self):
        self.assertEqual(mp4_boxes.boxes(struct.pack(">I4s", 100, b"free") + b"\x00" * 4)[0]["truncated"], True)


class Corpus(unittest.TestCase):
    """Every committed capture is one coherent RTP stream (TCP interleaved: nothing is lost)."""

    files = sorted(DATA.glob("*__*.json"))

    def setUp(self):
        if not self.files:
            self.skipTest("no corpus committed")

    def test_each_capture_is_contiguous_and_starts_on_a_key_frame(self):
        for f in self.files:
            d = json.loads(f.read_text(encoding="utf-8"))
            packets = d["packets"]
            self.assertTrue(packets, f.name)
            for a, b in zip(packets, packets[1:], strict=False):
                self.assertEqual((a["seq"] + 1) & 0xFFFF, b["seq"], f"{f.name}: a gap after {a['seq']}")
                self.assertGreaterEqual((b["ts"] - a["ts"]) & 0xFFFFFFFF, 0)
                self.assertLess((b["ts"] - a["ts"]) & 0xFFFFFFFF, 90000, f"{f.name}: a jump of a second")
            self.assertTrue(packets[0]["frame_start"] and packets[0]["keyframe"], f.name)
            self.assertTrue(packets[-1]["marker"], f"{f.name}: ends inside a picture")
            for p in packets:
                self.assertEqual(len(p["payload"]), 2 * p["len"], f.name)

    def test_each_sdp_names_the_codec_of_its_clip(self):
        want = {"vp8": "VP8/90000", "vp9": "VP9/90000", "av1": "AV1/90000"}
        for f in self.files:
            d = json.loads(f.read_text(encoding="utf-8"))
            codec = clips.by_name(d["clip"]).codec
            self.assertIn(want[codec], d["describe"]["sdp"], f.name)

    def test_the_references_clip_names_exist(self):
        for f in self.files:
            clips.by_name(json.loads(f.read_text(encoding="utf-8"))["clip"])


class EdgeFindings(unittest.TestCase):
    """The counts that docs/COMPATIBILITY.md and D116 state, held against the committed Edge runs."""

    def summary(self, name: str = "edge_summary.json") -> dict:
        path = DATA / "edge" / name
        if not path.is_file():
            self.skipTest(f"{name} is not committed")
        return json.loads(path.read_text(encoding="utf-8"))

    def test_every_picture_edge_presented_carried_its_frame_code(self):
        for name in ("edge_summary.json", "edge_summary_latejoin.json", "edge_summary_transcode.json"):
            for key, runs in self.summary(name).items():
                for run in runs:
                    self.assertEqual(run["frames_presented"], run["frames_with_code"], f"{name} {key}")

    def test_go2rtc_plays_all_three_on_the_whole_offer_and_refuses_the_offer_cut_to_one(self):
        runs = {k: v[0] for k, v in self.summary().items() if k.startswith("go2rtc__")}
        whole = {k: r for k, r in runs.items() if k.endswith("__any")}
        cut = {k: r for k, r in runs.items() if not k.endswith("__any")}
        self.assertEqual((len(whole), len(cut)), (14, 14))
        for key, run in whole.items():
            self.assertEqual(run["answer_status"], 201, key)
            self.assertGreater(run["frames_presented"], 0, key)
            self.assertTrue(all("H264" in line for line in run["answer_video_lines"] if "rtpmap" in line), key)
        for key, run in cut.items():
            self.assertEqual(run["answer_status"], 500, key)
            self.assertIn("RTPSender created with no codecs", run["answer_text"], key)

    def test_mediamtx_answers_each_codec_with_its_own_line(self):
        for key, runs in self.summary().items():
            if not key.startswith("mediamtx__"):
                continue
            want = {"vp8": "VP8/90000", "vp9": "VP9/90000", "av1": "AV1/90000"}[key.split("__")[1].split("_")[0]]
            lines = [line for line in runs[0]["answer_video_lines"] if "rtpmap" in line]
            self.assertTrue(lines and all(want in line for line in lines), key)
            self.assertGreater(runs[0]["frames_presented"], 0, key)

    def test_the_vp9_path_of_mediamtx_drops_the_most_pictures(self):
        gaps: dict[str, int] = {}
        for key, runs in self.summary().items():
            if key.startswith("mediamtx__"):
                codec = key.split("__")[1].split("_")[0]
                gaps[codec] = gaps.get(codec, 0) + sum(r["code_gaps"] for r in runs)
        self.assertEqual(gaps, {"av1": 12, "vp8": 6, "vp9": 48})


if __name__ == "__main__":
    unittest.main()
