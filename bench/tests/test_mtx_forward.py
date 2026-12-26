"""MediaMTX as a WHIP client (clients/mtx_forward.py): the configuration it is given, the log it is read from, the
verdict on what came back. No server is started here: `python bench/clients/mtx_forward.py --to go2rtc` does that."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from clients import mtx_forward  # noqa: E402

LOG = """2026/12/26 18:11:21 DEB [path fwd] [WHIP dest 1 09e26817] [c->s] OPTIONS /fwd/whip HTTP/1.1
Host: 127.0.0.1:57652
2026/12/26 18:11:21 DEB [path fwd] [WHIP dest 1 09e26817] [s->c] HTTP/1.1 204 No Content
2026/12/26 18:11:21 DEB [path fwd] [WHIP dest 1 09e26817] [c->s] POST /fwd/whip HTTP/1.1
2026/12/26 18:11:22 DEB [path fwd] [WHIP dest 1 09e26817] [s->c] HTTP/1.1 201 Created
2026/12/26 18:11:22 DEB [path fwd] [WHIP dest 1 09e26817] [c->s] PATCH /fwd/whip/a4253fe0-b061-4077-8dad-3f0d8221e7dd HTTP/1.1
2026/12/26 18:11:22 DEB [path fwd] [WHIP dest 1 09e26817] [s->c] HTTP/1.1 204 No Content
2026/12/26 18:11:22 DEB [RTSP] [conn 127.0.0.1:57687] [c->s] OPTIONS rtsp://127.0.0.1:57682/fwd RTSP/1.0
2026/12/26 18:11:30 DEB [path fwd] [WHIP dest 1 09e26817] [c->s] DELETE /fwd/whip/a4253fe0-b061-4077-8dad-3f0d8221e7dd HTTP/1.1
2026/12/26 18:11:30 DEB [path fwd] [WHIP dest 1 09e26817] [s->c] HTTP/1.1 200 OK
"""


class Exchange(unittest.TestCase):
    def test_the_whip_requests_and_their_statuses_in_order(self):
        self.assertEqual(mtx_forward.whip_exchange(LOG), [
            "OPTIONS /fwd/whip -> 204", "POST /fwd/whip -> 201", "PATCH /fwd/whip/<id> -> 204", "DELETE /fwd/whip/<id> -> 200"])

    def test_another_protocols_requests_are_not_the_whip_clients(self):
        self.assertEqual(mtx_forward.whip_exchange("2026 DEB [RTSP] [conn x] [c->s] OPTIONS rtsp://x/y RTSP/1.0\n"), [])

    def test_a_request_without_an_answer_is_not_listed(self):
        self.assertEqual(mtx_forward.whip_exchange("x [WHIP dest 1 a] [c->s] POST /a/whip HTTP/1.1\n"), [])


class Verdict(unittest.TestCase):
    GOOD = {"video": {"codec": "h264", "frames": 190}, "audio": {"codec": "opus", "frames": 400}}

    def test_a_picture_and_a_sound_pass(self):
        self.assertEqual(mtx_forward.verdict(self.GOOD, 8), {"picture": True, "sound": True})

    def test_a_picture_with_too_few_frames_fails(self):
        back = {**self.GOOD, "video": {"codec": "h264", "frames": 10}}
        self.assertFalse(mtx_forward.verdict(back, 8)["picture"])

    def test_another_codec_fails_on_both_tracks(self):
        back = {"video": {"codec": "vp8", "frames": 200}, "audio": {"codec": "pcm_mulaw", "frames": 400}}
        self.assertEqual(mtx_forward.verdict(back, 8), {"picture": False, "sound": False})

    def test_nothing_read_fails(self):
        self.assertEqual(mtx_forward.verdict({"video": None, "audio": None}, 8), {"picture": False, "sound": False})


class Config(unittest.TestCase):
    def forwarder(self, **kw):
        return mtx_forward.Forwarder(Path("w"), "whip://127.0.0.1:9/api/webrtc?dst=fwd", **kw)

    def test_the_path_forwards_to_the_destination_and_nothing_else_listens(self):
        cfg = self.forwarder().config("C:/ffmpeg/ffmpeg.exe")
        self.assertEqual(cfg["paths"]["fwd"]["forward"], [{"dest": "whip://127.0.0.1:9/api/webrtc?dst=fwd"}])
        for key in ("webrtc", "hls", "rtmp", "srt", "moq"):
            self.assertIs(cfg[key], False, key)
        self.assertTrue(cfg["rtspAddress"].startswith("127.0.0.1:"))

    def test_a_bearer_token_is_carried_by_the_forward_entry(self):
        cfg = self.forwarder(bearer="tok").config("ffmpeg")
        self.assertEqual(cfg["paths"]["fwd"]["forward"][0]["whipBearerToken"], "tok")

    def test_the_feed_is_baseline_without_b_frames_and_opus(self):
        line = self.forwarder().feed_command("C:/Program Files/ffmpeg.exe")
        for part in ("-profile:v baseline", "-bf 0", "-g 25", "-pix_fmt yuv420p", "-c:a libopus", "$MTX_PATH"):
            self.assertIn(part, line)
        self.assertTrue(line.startswith('"C:/Program Files/ffmpeg.exe"'))


if __name__ == "__main__":
    unittest.main()
