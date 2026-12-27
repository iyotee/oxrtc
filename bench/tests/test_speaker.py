"""The speaker camera fixture (cams/speaker.py): every mode, with a Python RTSP client.

Run: python -m unittest discover -s bench/tests   (from the repository root)
The talks, UDP, authentication, faults, marks and video are in test_speaker_faults.py.
Tests that need FFmpeg are skipped without it.
"""

from __future__ import annotations

import sys
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import audio  # noqa: E402
import speaker_analysis as sa  # noqa: E402
from cams.speaker import SpeakerCamera  # noqa: E402
from cams.speaker_config import SpeakerConfig  # noqa: E402
from cams.speaker_wav import chosen_format, pcm_samples  # noqa: E402
from clients.rtsp_talk import ONVIF, RtspTalker, rtp_packet  # noqa: E402
from common import FORBIDDEN_PORTS  # noqa: E402
from speaker_support import sendonly, talk  # noqa: E402


def camera(**settings) -> SpeakerCamera:
    settings.setdefault("video", False)
    return SpeakerCamera(SpeakerConfig(**settings)).start()


class Describe(unittest.TestCase):
    def test_a_plain_describe_offers_no_backchannel(self):
        with camera() as cam, RtspTalker(cam.url()) as c:
            reply = c.describe(backchannel=False)
            self.assertEqual(reply.status, 200)
            self.assertIsNone(sendonly(reply))
            self.assertNotIn("sendonly", reply.text)

    def test_require_onvif_gets_a_sendonly_pcma_line(self):
        with camera() as cam, RtspTalker(cam.url()) as c:
            reply = c.describe()
            line = sendonly(reply)
            self.assertEqual(line["kind"], "audio")
            self.assertEqual(line["pts"], [8])
            self.assertEqual(line["rtpmap"][8], "PCMA/8000")
            self.assertTrue(line["control"].startswith("trackID="))
            self.assertEqual(reply.headers["content-type"], "application/sdp")
            self.assertTrue(reply.headers["content-base"].endswith("/cam/"))

    def test_551_mode_refuses_the_require_and_answers_a_plain_describe(self):
        with camera(backchannel="551") as cam, RtspTalker(cam.url()) as c:
            reply = c.describe()
            self.assertEqual(reply.status, 551)
            self.assertEqual(reply.headers["unsupported"], ONVIF)
            self.assertEqual(c.describe(backchannel=False).status, 200, "go2rtc dials again without the header")

    def test_a_require_of_another_feature_is_551_with_its_name(self):
        with camera() as cam, RtspTalker(cam.url()) as c:
            reply = c.describe(require="com.example.secret")
            self.assertEqual(reply.status, 551)
            self.assertEqual(reply.headers["unsupported"], "com.example.secret")

    def test_ignore_mode_is_a_camera_that_has_no_speaker(self):
        with camera(backchannel="ignore") as cam, RtspTalker(cam.url()) as c:
            reply = c.describe()
            self.assertEqual(reply.status, 200)
            self.assertIsNone(sendonly(reply))

    def test_always_mode_offers_the_line_to_everyone(self):
        with camera(backchannel="always") as cam, RtspTalker(cam.url()) as c:
            self.assertIsNotNone(sendonly(c.describe(backchannel=False)))

    def test_another_path_is_404(self):
        with camera() as cam, RtspTalker(cam.url() + "x") as c:
            self.assertEqual(c.describe().status, 404)

    def test_options_lists_the_methods(self):
        with camera() as cam, RtspTalker(cam.url()) as c:
            public = c.options().headers["public"]
            for method in ("DESCRIBE", "SETUP", "PLAY", "TEARDOWN"):
                self.assertIn(method, public)

    def test_the_camera_own_microphone_line_is_offered_recvonly(self):
        with camera(camera_audio="pcmu") as cam, RtspTalker(cam.url()) as c:
            medias = c.describe().medias
            self.assertEqual([m["direction"] for m in medias], ["recvonly", "sendonly"])
            self.assertEqual(medias[0]["rtpmap"][0], "PCMU/8000")

    def test_the_listener_is_on_loopback_and_not_one_of_the_owners_ports(self):
        with camera() as cam:
            self.assertNotIn(cam.port, FORBIDDEN_PORTS)
            self.assertTrue(cam.url().startswith("rtsp://127.0.0.1:"))


class Talks(unittest.TestCase):
    def test_a_tcp_talk_is_recorded_packet_by_packet(self):
        with camera() as cam:
            t = talk(cam, seconds=1.0)
        self.assertEqual(len(t.packets), 50)
        self.assertEqual(t.transport, "tcp")
        self.assertEqual(t.end_reason, "teardown")
        seqs = [p.seq for p in t.packets]
        self.assertEqual(seqs, list(range(1000, 1050)))
        self.assertEqual([p.ts for p in t.packets][:3], [0, 160, 320])
        self.assertEqual({p.ssrc for p in t.packets}, {0x1234ABCD})
        self.assertEqual({p.pt for p in t.packets}, {8})
        self.assertTrue(all(len(p.payload) == 160 for p in t.packets))
        arrivals = [p.t_ns for p in t.packets]
        self.assertEqual(arrivals, sorted(arrivals))
        self.assertTrue(all(abs(p.wall_ns - time.time_ns()) < 60e9 for p in t.packets), "the wall clock is stamped too")

    def test_the_recorded_sound_is_the_tone_that_was_sent(self):
        with camera() as cam:
            t = talk(cam, seconds=1.0, freq=1000)
        fmt = chosen_format(t)
        samples = pcm_samples(t, fmt)
        self.assertEqual(len(samples), 8000)
        self.assertGreater(sa.tone_level_dbfs(samples, 8000, 1000), -7.0, "0.5 of full scale is -6 dBFS")
        self.assertLess(sa.tone_level_dbfs(samples, 8000, 2000), -40, "A-law's own noise is about -45 dBFS")
        self.assertGreater(sa.tone_snr_db(samples, 8000, 1000), 30)

    def test_marker_ssrc_and_start_are_kept_as_sent(self):
        with camera() as cam:
            t = talk(cam, seconds=0.2, marker_first=True, ssrc=7, seq=65530, ts=4294967200)
        self.assertEqual([p.marker for p in t.packets], [True] + [False] * 9)
        self.assertEqual(t.packets[0].seq, 65530)
        self.assertEqual(t.packets[6].seq, 0, "the sequence wraps")
        self.assertEqual(t.packets[0].ts, 4294967200)

    def test_pcmu_and_l16_talks(self):
        for fmt, rate in (("pcmu", 8000), ("l16", 16000), ("pcma16", 16000)):
            with self.subTest(fmt=fmt), camera(formats=fmt) as cam:
                t = talk(cam, seconds=0.5, fmt=fmt)
                self.assertEqual(chosen_format(t).name, fmt)
                samples = pcm_samples(t, chosen_format(t))
                self.assertEqual(len(samples), rate // 2)
                self.assertGreater(sa.tone_snr_db(samples, rate, 1000), 25)

    def test_two_formats_on_one_line_the_client_picks_one(self):
        with camera(formats="pcma,pcmu") as cam:
            with RtspTalker(cam.url()) as c:
                line = sendonly(c.describe())
                self.assertEqual(line["pts"], [8, 0])
                self.assertEqual(line["rtpmap"], {8: "PCMA/8000", 0: "PCMU/8000"})
            t = talk(cam, seconds=0.4, fmt="pcmu")
        self.assertEqual({p.pt for p in t.packets}, {0})
        self.assertEqual(chosen_format(t).name, "pcmu")
        self.assertEqual(t.counts["unknown_pt"], 0)

    def test_a_payload_type_that_was_not_offered_is_counted(self):
        with camera() as cam:
            t = talk(cam, seconds=0.1, fmt="pcmu")
        self.assertEqual(t.counts["unknown_pt"], 5)

    def test_the_log_and_the_wav_are_written_when_a_talk_ends(self):
        import tempfile

        with tempfile.TemporaryDirectory() as out, camera(out_dir=out) as cam:
            t = talk(cam, seconds=0.5)
            for _ in range(100):
                if (Path(out) / "talk-0.wav").is_file():
                    break
                time.sleep(0.05)
            from cams.speaker_capture import Capture

            capture = Capture.read(Path(out) / "capture.json")
            rate, samples = audio.read_wav(Path(out) / "talk-0.wav")
        self.assertEqual(rate, 8000)
        self.assertEqual(len(samples), 4000)
        self.assertEqual(len(capture.talks[0].packets), len(t.packets))
        self.assertEqual(capture.talks[0].packets[3].payload, t.packets[3].payload)
        self.assertEqual(capture.config["formats"], "pcma")

    def test_a_lost_packet_becomes_silence_in_the_wav_and_is_counted(self):
        with camera() as cam:
            t = talk(cam, seconds=0.4, wait=False)
            # drop packet 10 of the record, as if the network had lost it
            del t.packets[10]
        loss = sa.loss_reorder(t.packets)
        self.assertEqual((loss["expected"], loss["lost"], loss["received"]), (20, 1, 19))
        self.assertEqual(len(pcm_samples(t, chosen_format(t))), 3200, "160 samples of silence where it was")

    def test_a_talk_without_audio_packets_ends_clean(self):
        with camera() as cam, RtspTalker(cam.url()) as c:
            line = sendonly(c.describe())
            self.assertEqual(c.setup(line["control"]).status, 200)
            self.assertEqual(c.play().status, 200)
            self.assertEqual(c.teardown().status, 200)
            time.sleep(0.1)
            self.assertEqual(cam.capture.talks[0].packets, [])
            self.assertEqual(cam.capture.talks[0].end_reason, "teardown")

    def test_a_closed_connection_ends_the_talk(self):
        with camera() as cam:
            talk(cam, seconds=0.2, teardown=False)
            self.assertTrue(cam.wait_for(lambda c: c.talks and c.talks[0].end_reason == "closed", 5))

    def test_garbage_and_non_rtp_frames_are_counted_not_recorded(self):
        with camera() as cam, RtspTalker(cam.url()) as c:
            line = sendonly(c.describe())
            c.setup(line["control"])
            c.play()
            c.send_packet(b"\x00" * 40, channel=0)
            c.send_packet(rtp_packet(b"\xd5" * 160, 8, 1, 0, 9), channel=0)
            c.teardown()
        t = cam.capture.talks[0]
        self.assertEqual(t.counts["malformed"], 1)
        self.assertEqual(len(t.packets), 1)


if __name__ == "__main__":
    unittest.main()
