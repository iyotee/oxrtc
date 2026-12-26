"""The speaker camera fixture (cams/speaker.py): UDP, authentication, faults, marks and the video, with a Python RTSP client.

Run: python -m unittest discover -s bench/tests   (from the repository root)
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
from clients.rtsp_talk import ONVIF, RtspTalker  # noqa: E402
from speaker_support import FFMPEG, FFPROBE, sendonly, talk  # noqa: E402


def camera(**settings) -> SpeakerCamera:
    settings.setdefault("video", False)
    return SpeakerCamera(SpeakerConfig(**settings)).start()


class Udp(unittest.TestCase):
    def test_a_udp_talk_arrives_on_the_cameras_port_with_rtcp(self):
        with camera() as cam:
            with RtspTalker(cam.url()) as c:
                line = sendonly(c.describe())
                reply = c.setup(line["control"], "udp")
                self.assertEqual(reply.status, 200)
                self.assertIn("server_port=", reply.headers["transport"])
                self.assertEqual(c.play().status, 200)
                sr = bytes([0x80, 200, 0, 6]) + (9).to_bytes(4, "big") + bytes(20)
                c.send_packet(sr, line["control"], rtcp=True)
                samples = audio.tone(1000, 0.4, 8000)
                payloads = [audio.alaw_encode(samples[i : i + 160]) for i in range(0, 3200, 160)]
                c.send_audio(payloads, 8, 160, 8000, control=line["control"])
                time.sleep(0.2)
                c.teardown()
        t = cam.capture.talks[0]
        self.assertEqual(t.transport, "udp")
        self.assertEqual(len(t.packets), 20)
        self.assertEqual(t.counts["foreign_source"], 0)
        self.assertEqual(t.counts.get("odd_source_port", 0), 0)
        self.assertEqual([r["pt"] for r in t.rtcp], [200])
        self.assertEqual(t.rtcp[0]["ssrc"], 9)
        self.assertGreater(sa.tone_snr_db(pcm_samples(t, chosen_format(t)), 8000, 1000), 25)

    def test_udp_ports_are_released_when_the_session_ends(self):
        with camera() as cam:
            ports = []
            for _ in range(5):
                with RtspTalker(cam.url()) as c:
                    line = sendonly(c.describe())
                    reply = c.setup(line["control"], "udp")
                    ports.append(c.udp[line["control"]]["server"][1])
                    self.assertEqual(reply.status, 200)
                    c.teardown()
            self.assertTrue(cam.wait_for(lambda cap: not cam.camera.sessions, 3))
        import socket

        for port in ports:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
                s.bind(("127.0.0.1", port))  # free again: the fixture closed it

    def test_transports_can_be_limited(self):
        with camera(transports="tcp") as cam, RtspTalker(cam.url()) as c:
            line = sendonly(c.describe())
            self.assertEqual(c.setup(line["control"], "udp").status, 461)
            self.assertEqual(c.setup(line["control"], "tcp").status, 200)
        with camera(transports="udp") as cam, RtspTalker(cam.url()) as c:
            line = sendonly(c.describe())
            self.assertEqual(c.setup(line["control"], "tcp").status, 461)


class Authentication(unittest.TestCase):
    def test_no_credential_is_401_with_the_challenge(self):
        with camera(user="admin", password="pw", auth="both") as cam, RtspTalker(cam.url()) as c:
            reply = c.request("DESCRIBE", headers={"Require": ONVIF})
            self.assertEqual(reply.status, 401)
            challenge = reply.headers["www-authenticate"]
            self.assertIn("Digest realm=", challenge)
            self.assertIn("Basic realm=", challenge)
            self.assertEqual(c.options().status, 200, "OPTIONS needs no credential")

    def test_digest_with_and_without_qop_and_basic_talk(self):
        for settings in ({"auth": "digest"}, {"auth": "digest", "digest_qop": False}, {"auth": "basic"}):
            with self.subTest(settings), camera(user="admin", password="pw", **settings) as cam:
                t = talk(cam, user="admin", password="pw", seconds=0.2)
                self.assertEqual(len(t.packets), 10)

    def test_a_wrong_password_stays_401(self):
        for scheme in ("digest", "basic"):
            with self.subTest(scheme), camera(user="admin", password="pw", auth=scheme) as cam:
                with RtspTalker(cam.url(), "admin", "nope") as c:
                    self.assertEqual(c.describe().status, 401)
                with RtspTalker(cam.url(), "root", "pw") as c:
                    self.assertEqual(c.describe().status, 401)
                self.assertTrue(any(e["what"] == "unauthorized" for e in cam.capture.events))

    def test_a_nonce_the_camera_never_issued_is_refused(self):
        from cams.speaker_rtsp import digest_response

        with camera(user="admin", password="pw") as cam, RtspTalker(cam.url()) as c:
            nonce = "00" * 16
            url = c.base
            response = digest_response("admin", "pw", "oxrtc-speaker", nonce, "DESCRIBE", url, "auth", "00000001", "ab")
            reply = c.request("DESCRIBE", headers={"Authorization": (
                f'Digest username="admin", realm="oxrtc-speaker", nonce="{nonce}", uri="{url}", response="{response}", '
                f'qop=auth, nc=00000001, cnonce="ab"')}, retry_auth=False)
            self.assertEqual(reply.status, 401)

    def test_the_credential_in_the_url_is_used(self):
        with camera(user="admin", password="pw") as cam, RtspTalker(cam.url("admin", "pw")) as c:
            self.assertEqual(c.describe().status, 200)


class Faults(unittest.TestCase):
    def test_453_mode_refuses_the_backchannel_setup_and_keeps_the_video(self):
        with camera(setup_audio_status=453) as cam, RtspTalker(cam.url()) as c:
            line = sendonly(c.describe())
            self.assertEqual(c.setup(line["control"]).status, 453)
            self.assertEqual(cam.capture.talks, [])

    def test_a_second_backchannel_connection_gets_453_when_the_camera_allows_one(self):
        with camera(single_backchannel=True) as cam:
            with RtspTalker(cam.url()) as a, RtspTalker(cam.url()) as b:
                line = sendonly(a.describe())
                self.assertEqual(a.setup(line["control"]).status, 200)
                self.assertEqual(b.setup(sendonly(b.describe())["control"]).status, 453)
                a.teardown()
                self.assertTrue(cam.wait_for(lambda cap: not cam.camera.sessions, 3))
                self.assertEqual(b.setup(sendonly(b.describe())["control"]).status, 200)

    def test_reolink_profile_expects_1024_byte_packets_with_timestamp_zero_and_marker(self):
        with camera(profile="reolink") as cam, RtspTalker(cam.url()) as c:
            line = sendonly(c.describe())
            self.assertEqual(line["ptime"], "128")
            c.setup(line["control"])
            c.play()
            c.send_audio([b"\xd5" * 1024] * 4, 8, 1024, 8000, ts_step=0, marker_all=True, pace=False)
            c.send_audio([b"\xd5" * 160] * 3, 8, 160, 8000, seq=2000, pace=False)
            c.teardown()
        t = cam.capture.talks[0]
        self.assertEqual(len(t.packets), 7)
        self.assertEqual(t.counts["off_profile"], 3)

    def test_a_strict_reolink_camera_drops_what_is_off_profile(self):
        with camera(profile="reolink", profile_strict=True) as cam, RtspTalker(cam.url()) as c:
            line = sendonly(c.describe())
            c.setup(line["control"])
            c.play()
            c.send_audio([b"\xd5" * 1024] * 4, 8, 1024, 8000, ts_step=0, marker_all=True, pace=False)
            c.send_audio([b"\xd5" * 160] * 3, 8, 160, 8000, seq=2000, pace=False)
            c.teardown()
        t = cam.capture.talks[0]
        self.assertEqual(len(t.packets), 4)
        self.assertEqual(sa.pacing(t.packets, chosen_format(t))["source"], "payload", "timestamp 0: media time from the payload")

    def test_a_stalled_camera_stops_reading_then_catches_up(self):
        with camera(stall_after_packets=5, stall_s=0.7) as cam:
            t = talk(cam, seconds=0.6, pace=False, wait=False)
            self.assertTrue(cam.wait_for(lambda c: c.talks and len(c.talks[0].packets) == 30, 8))
        self.assertTrue(any(e["what"] == "stall" for e in cam.capture.events))
        gap = (t.packets[5].t_ns - t.packets[4].t_ns) / 1e9
        self.assertGreater(gap, 0.5, "the sixth packet was read after the stall")
        self.assertEqual([p.seq for p in t.packets], list(range(1000, 1030)), "nothing lost, nothing reordered")

    def test_a_camera_that_closes_in_the_middle_of_a_talk(self):
        with camera(close_after_packets=10) as cam:
            with RtspTalker(cam.url()) as c:
                line = sendonly(c.describe())
                c.setup(line["control"])
                c.play()
                samples = audio.tone(1000, 2.0, 8000)
                payloads = [audio.alaw_encode(samples[i : i + 160]) for i in range(0, 16000, 160)]
                with self.assertRaises(OSError):
                    for _ in range(50):  # until the closed connection is noticed
                        c.send_audio(payloads[:20], 8, 160, 8000, pace=True)
            t = cam.capture.talks[0]
            self.assertEqual(t.end_reason, "close_mid_talk")
            self.assertEqual(len(t.packets), 10)

    def test_a_camera_that_resets_the_connection(self):
        with camera(close_after_packets=4, close_kind="rst") as cam:
            try:
                talk(cam, seconds=0.5, pace=False, wait=False, teardown=False)
            except OSError:
                pass  # the reset reached the client while it was still sending
            self.assertTrue(cam.wait_for(lambda c: c.talks and c.talks[0].end_reason == "close_mid_talk", 5))
            self.assertEqual(len(cam.capture.talks[0].packets), 4, "what the same read still held was not recorded")

    def test_close_after_seconds(self):
        with camera(close_after_s=0.3) as cam:
            try:
                talk(cam, seconds=1.0, wait=False, teardown=False)
            except OSError:
                pass  # the camera closed while the client was still sending
            self.assertTrue(cam.wait_for(lambda c: c.talks and c.talks[0].end_reason == "close_mid_talk", 5))
            self.assertLess(len(cam.capture.talks[0].packets), 25)

    def test_an_idle_session_times_out(self):
        with camera(session_timeout_s=0.6) as cam, RtspTalker(cam.url()) as c:
            line = sendonly(c.describe())
            c.setup(line["control"])
            c.play()
            self.assertTrue(cam.wait_for(lambda cap: cap.talks and cap.talks[0].end_reason == "timeout", 5))

    def test_connections_and_requests_are_bounded(self):
        with camera(max_connections=2) as cam:
            a, b = RtspTalker(cam.url()).connect(), RtspTalker(cam.url()).connect()
            self.assertEqual(a.options().status, 200)
            self.assertEqual(b.options().status, 200)
            c = RtspTalker(cam.url(), timeout=2).connect()
            with self.assertRaises(OSError):
                c.options()
            self.assertEqual(cam.camera.refused_connections, 1)
            for x in (a, b, c):
                x.close()

    def test_a_malformed_request_closes_the_connection_not_the_fixture(self):
        with camera() as cam:
            with RtspTalker(cam.url()) as c:
                c.send_raw(b"GARBAGE\r\n\r\n")
                time.sleep(0.2)
            with RtspTalker(cam.url()) as c:
                self.assertEqual(c.options().status, 200)


class Mark(unittest.TestCase):
    def test_a_mark_carries_both_clocks_and_start_latency_is_read_from_it(self):
        with camera() as cam:
            mark = cam.mark("request")
            t = talk(cam, seconds=0.2)
        self.assertEqual(mark["what"], "mark")
        latency = sa.start_latency_ms(t, mark["w"])
        self.assertGreater(latency, 0)
        self.assertLess(latency, 3000)


@unittest.skipUnless(FFMPEG, "ffmpeg not found")
class Video(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cam = camera(video=True, ffmpeg=FFMPEG)

    @classmethod
    def tearDownClass(cls):
        cls.cam.stop()

    def test_describe_carries_h264_with_parameter_sets(self):
        with RtspTalker(self.cam.url()) as c:
            reply = c.describe()
        video = reply.medias[0]
        self.assertEqual(video["kind"], "video")
        self.assertEqual(video["direction"], "recvonly")
        pt = video["pts"][0]
        self.assertIn("H264/90000", video["rtpmap"][pt])
        self.assertIn("sprop-parameter-sets=", video["fmtp"][pt])
        self.assertIsNotNone(sendonly(reply))

    def test_tcp_interleaved_video_flows_and_a_talk_runs_beside_it(self):
        with RtspTalker(self.cam.url()) as c:
            reply = c.describe()
            self.assertEqual(c.setup(reply.medias[0]["control"], "tcp", (0, 1)).status, 200)
            back = sendonly(reply)
            self.assertEqual(c.setup(back["control"], "tcp", (2, 3)).status, 200)
            self.assertEqual(c.play().status, 200)
            samples = audio.tone(1000, 0.4, 8000)
            payloads = [audio.alaw_encode(samples[i : i + 160]) for i in range(0, 3200, 160)]
            c.send_audio(payloads, 8, 160, 8000, channel=2)
            frames = c.read_frames(1.5)
            c.teardown()
        video = [d for ch, d in frames if ch == 0]
        self.assertGreater(len(video), 20)
        self.assertTrue(all(d[0] >> 6 == 2 and d[1] & 0x7F == 96 for d in video))
        self.assertEqual(len(self.cam.capture.talks[-1].packets), 20)

    def test_udp_video_arrives_on_the_clients_port(self):
        with RtspTalker(self.cam.url()) as c:
            reply = c.describe()
            control = reply.medias[0]["control"]
            self.assertEqual(c.setup(control, "udp").status, 200)
            self.assertEqual(c.play().status, 200)
            sock = c.udp[control]["rtp"]
            sock.settimeout(3)
            data, addr = sock.recvfrom(2000)
            self.assertEqual(data[0] >> 6, 2)
            self.assertEqual(addr[1], c.udp[control]["server"][1])
            c.teardown()

    @unittest.skipUnless(FFPROBE, "ffprobe not found")
    def test_ffprobe_and_ffmpeg_read_it_as_an_ordinary_rtsp_camera(self):
        import json
        import subprocess

        probe = subprocess.run([FFPROBE, "-v", "error", "-rtsp_transport", "tcp", "-show_streams", "-of", "json",
                                self.cam.url()], capture_output=True, timeout=60, check=False)
        self.assertEqual(probe.returncode, 0, probe.stderr)
        streams = json.loads(probe.stdout)["streams"]
        self.assertEqual([s["codec_name"] for s in streams], ["h264"], "no backchannel without the Require header")
        self.assertEqual((streams[0]["width"], streams[0]["height"]), (320, 240))
        decode = subprocess.run([FFMPEG, "-v", "error", "-rtsp_transport", "tcp", "-i", self.cam.url(), "-t", "3", "-f",
                                 "null", "-"], capture_output=True, timeout=60, check=False)
        self.assertEqual(decode.returncode, 0, decode.stderr)


if __name__ == "__main__":
    unittest.main()
