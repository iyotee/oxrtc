"""The speaker camera's formats: G.711 against FFmpeg, and AAC, Opus and G.726 talks decoded back to sound."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import audio  # noqa: E402
import speaker_analysis as sa  # noqa: E402
from cams.speaker import SpeakerCamera  # noqa: E402
from cams.speaker_config import SpeakerConfig  # noqa: E402
from cams.speaker_formats import FORMATS, aac_config, build_sdp, parse_formats, sdp_media  # noqa: E402
from cams.speaker_wav import adts, aac_units, ogg_opus, opus_duration, render  # noqa: E402
from clients.rtsp_talk import RtspTalker  # noqa: E402
from speaker_support import FFMPEG, sendonly  # noqa: E402


def ffmpeg(*args: str, data: bytes | None = None) -> bytes:
    done = subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", *args], input=data, capture_output=True,
                          timeout=120, check=False)
    assert done.returncode == 0, done.stderr.decode()
    return done.stdout


class Sdp(unittest.TestCase):
    def test_every_format_has_an_rtpmap_and_a_sendonly_line(self):
        for name in FORMATS:
            with self.subTest(name):
                sdp = build_sdp(session_id=1, base="", video=None, backchannel=parse_formats(name))
                (media,) = sdp_media(sdp)
                self.assertEqual(media["direction"], "sendonly")
                (pt,) = media["pts"]
                self.assertIn(FORMATS[name].encoding, media["rtpmap"][pt])

    def test_clashing_dynamic_payload_types_are_renumbered(self):
        formats = parse_formats("l16,aac")
        self.assertEqual(len({f.pt for f in formats}), 2)

    def test_aac_config_is_the_audio_specific_config(self):
        self.assertEqual(aac_config(16000), "1408")
        self.assertEqual(aac_config(8000), "1588")
        self.assertIn("config=1408", FORMATS["aac"].fmtp)

    def test_unknown_format_is_refused(self):
        with self.assertRaises(ValueError):
            parse_formats("pcma,speex")
        with self.assertRaises(ValueError):
            SpeakerConfig(backchannel="maybe").validate()

    def test_opus_durations(self):
        self.assertEqual(opus_duration(bytes([0x78 | 0])), 960 * 1)  # config 15 (hybrid 20 ms), code 0
        self.assertEqual(opus_duration(bytes([(31 << 3) | 0])), 960)  # CELT 20 ms
        self.assertEqual(opus_duration(bytes([(16 << 3) | 1])), 240)  # CELT 2.5 ms, two frames


@unittest.skipUnless(FFMPEG, "ffmpeg not found")
class G711(unittest.TestCase):
    def test_the_python_decoders_equal_ffmpegs(self):
        everything = bytes(range(256))
        for name, decode in (("alaw", audio.alaw_decode), ("mulaw", audio.ulaw_decode)):
            with self.subTest(name):
                out = ffmpeg("-f", name, "-ar", "8000", "-ac", "1", "-i", "-", "-f", "s16le", "-", data=everything)
                reference = audio.l16_decode(bytes(b for i in range(0, len(out), 2) for b in (out[i + 1], out[i])))
                self.assertEqual(decode(everything), reference)

    def test_the_python_encoders_decode_to_what_went_in(self):
        samples = audio.tone(1000, 0.25, 8000)
        for name, encode in (("alaw", audio.alaw_encode), ("mulaw", audio.ulaw_encode)):
            with self.subTest(name):
                out = ffmpeg("-f", name, "-ar", "8000", "-ac", "1", "-i", "-", "-f", "s16le", "-", data=encode(samples))
                back = audio.l16_decode(bytes(b for i in range(0, len(out), 2) for b in (out[i + 1], out[i])))
                self.assertGreater(sa.tone_snr_db(back, 8000, 1000), 30)
                self.assertEqual(len(back), len(samples))


def ogg_packets(data: bytes) -> list[bytes]:
    """The packets of an Ogg file (lacing followed), headers included."""
    out, current, i = [], b"", 0
    while i < len(data):
        assert data[i : i + 4] == b"OggS"
        count = data[i + 26]
        lacing = data[i + 27 : i + 27 + count]
        body = i + 27 + count
        for lace in lacing:
            current += data[body : body + lace]
            body += lace
            if lace < 255:
                out.append(current)
                current = b""
        i = body
    return out


def talk_with(cam: SpeakerCamera, fmt_name: str, payloads: list[bytes], samples_per_packet: int):
    fmt = FORMATS[fmt_name]
    with RtspTalker(cam.url()) as c:
        line = sendonly(c.describe())
        assert c.setup(line["control"]).status == 200
        assert c.play().status == 200
        c.send_audio(payloads, fmt.pt, samples_per_packet, fmt.rate, ts_step=samples_per_packet)
        c.teardown()
    cam.wait_for(lambda cap: cap.talks and cap.talks[-1].end_reason is not None, 5)
    return cam.capture.talks[-1]


@unittest.skipUnless(FFMPEG, "ffmpeg not found")
class ThroughFfmpeg(unittest.TestCase):
    def check(self, t, rate, seconds, tolerance=0.06):
        with tempfile.TemporaryDirectory() as tmp:
            from cams.speaker_wav import chosen_format

            info = render(t, chosen_format(t), Path(tmp) / "talk.wav", FFMPEG)
            got_rate, samples = audio.read_wav(Path(tmp) / "talk.wav")
        self.assertEqual(info["decoder"], "ffmpeg")
        self.assertAlmostEqual(len(samples) / got_rate, seconds, delta=seconds * tolerance + 0.1)
        self.assertGreater(sa.tone_snr_db(samples[got_rate // 5 :], got_rate, 1000), 15)
        self.assertGreater(sa.tone_level_dbfs(samples[got_rate // 5 :], got_rate, 1000), -20, "the sent tone is -18 dBFS")

    def test_aac_hbr_packets_decode_to_the_tone(self):
        raw = ffmpeg("-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=16000:duration=1", "-ac", "1", "-c:a", "aac",
                     "-b:a", "32k", "-f", "adts", "-")
        units, i = [], 0
        while i + 7 <= len(raw):
            length = ((raw[i + 3] & 3) << 11) | (raw[i + 4] << 3) | (raw[i + 5] >> 5)
            units.append(raw[i + 7 : i + length])
            i += length
        payloads = [(16).to_bytes(2, "big") + (len(u) << 3).to_bytes(2, "big") + u for u in units]
        with SpeakerCamera(SpeakerConfig(formats="aac", video=False)) as cam:
            t = talk_with(cam, "aac", payloads, 1024)
        self.assertEqual(len(t.packets), len(units))
        self.assertEqual(aac_units(t.packets), units)
        self.assertEqual(adts(units, 16000)[:2], b"\xff\xf1")
        self.check(t, 16000, 1.0)

    def test_a_fragmented_aac_unit_is_joined(self):
        from cams.speaker_capture import Packet

        unit = bytes(range(200))
        header = (16).to_bytes(2, "big") + (len(unit) << 3).to_bytes(2, "big")
        a = Packet(0, 0, 1, 0, 1, False, 97, header + unit[:120])
        b = Packet(1, 1, 2, 0, 1, True, 97, header + unit[120:])
        self.assertEqual(aac_units([a, b]), [unit])

    def test_opus_packets_decode_to_the_tone(self):
        raw = ffmpeg("-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=48000:duration=1", "-ac", "1", "-c:a",
                     "libopus", "-b:a", "24k", "-frame_duration", "20", "-f", "ogg", "-")
        packets = ogg_packets(raw)[2:]
        self.assertGreaterEqual(len(packets), 49)
        with SpeakerCamera(SpeakerConfig(formats="opus", video=False)) as cam:
            t = talk_with(cam, "opus", packets, 960)
        self.assertEqual(len(t.packets), len(packets))
        self.check(t, 48000, 1.0)
        self.assertEqual(ogg_packets(ogg_opus([b"\x78\x01\x02"]))[2], b"\x78\x01\x02")

    def test_g726_packets_decode_to_the_tone(self):
        raw = ffmpeg("-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=8000:duration=1", "-ac", "1", "-c:a", "g726",
                     "-b:a", "32k", "-f", "g726", "-")
        payloads = [raw[i : i + 80] for i in range(0, len(raw) - 79, 80)]
        with SpeakerCamera(SpeakerConfig(formats="g726", video=False)) as cam:
            t = talk_with(cam, "g726", payloads, 160)
        self.check(t, 8000, 1.0)


if __name__ == "__main__":
    unittest.main()
