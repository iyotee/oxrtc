"""The fixture is a camera go2rtc 1.9.15 can talk to: the validity proof of the speaker fixture.

go2rtc is the one reference with two-way audio. If its own client, with its
default backchannel, plays a file on the fixture and the fixture records the
tone for the right duration, the fixture behaves as a real ONVIF Profile T
camera does for the client that matters. Skipped without OXRTC_GO2RTC and
FFmpeg. The second half of the proof: FFmpeg and ffprobe read the fixture's
video as an ordinary RTSP camera (test_speaker.py, Video).
"""

from __future__ import annotations

import json
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import audio  # noqa: E402
import speaker_analysis as sa  # noqa: E402
from cams.speaker import SpeakerCamera  # noqa: E402
from cams.speaker_config import SpeakerConfig  # noqa: E402
from cams.speaker_wav import chosen_format, pcm_samples  # noqa: E402
from common import Child, free_port, free_udp_port, wait_until  # noqa: E402
from speaker_support import FFMPEG, GO2RTC  # noqa: E402


class Go2rtc:
    """A go2rtc with one stream, the fixture's camera."""

    def __init__(self, workdir: Path, camera_url: str, source_suffix: str = ""):
        self.api = free_port()
        config = {"api": {"listen": f"127.0.0.1:{self.api}"}, "rtsp": {"listen": f"127.0.0.1:{free_port()}"},
                  "webrtc": {"listen": f"127.0.0.1:{free_udp_port()}"}, "srtp": {"listen": ""},
                  "log": {"level": "info"}, "ffmpeg": {"bin": FFMPEG},
                  "streams": {"cam": [camera_url + source_suffix]}}
        path = workdir / "go2rtc.yaml"
        path.write_text(yaml.safe_dump(config), encoding="utf-8")
        self.child = Child("go2rtc", [GO2RTC, "-config", str(path)], workdir / "go2rtc.log", cwd=workdir).start()
        if not wait_until(lambda: self.get("/api") is not None, 15):
            raise RuntimeError(self.child.tail())

    def get(self, path: str):
        """The answer's JSON; an error status gives {"status": N, "body": text} (a camera with no media is a 500 to the probe)."""
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{self.api}{path}", timeout=10) as r:  # noqa: S310 - loopback
                return json.loads(r.read().decode("utf-8") or "null")
        except urllib.error.HTTPError as err:
            return {"status": err.code, "body": err.read().decode("utf-8", "replace")}

    def post(self, path: str) -> tuple[int, str]:
        req = urllib.request.Request(f"http://127.0.0.1:{self.api}{path}", method="POST")
        try:
            with urllib.request.urlopen(req, timeout=30) as r:  # noqa: S310 - loopback
                return r.status, r.read().decode("utf-8", "replace")
        except urllib.error.HTTPError as err:
            return err.code, err.read().decode("utf-8", "replace")

    def play(self, source: str) -> tuple[int, str]:
        """go2rtc's documented call. Its API answers before every module has registered its schemes, so for the
        first seconds the ffmpeg: one is 'unsupported scheme': asked again, as a client would."""
        for _ in range(40):
            status, body = self.post("/api/streams?dst=cam&src=" + urllib.parse.quote(source, safe=""))
            if "unsupported scheme" not in body:
                break
            time.sleep(0.25)
        return status, body

    def stop(self) -> None:
        self.child.stop()


@unittest.skipUnless(GO2RTC and FFMPEG, "go2rtc (OXRTC_GO2RTC) and ffmpeg are needed")
class Go2rtcAsClient(unittest.TestCase):
    def setUp(self):
        # a Windows file that the just-killed go2rtc or its FFmpeg still holds is not worth failing a test for
        self.tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.dir = Path(self.tmp.name)
        self.addCleanup(self.tmp.cleanup)

    def run_play(self, config: SpeakerConfig, wav_rate: int, seconds: float, source_suffix: str = "", option: str = "#audio=pcma#input=file"):
        wav = self.dir / "tone.wav"
        audio.write_wav(wav, audio.tone(1000, seconds, wav_rate), wav_rate)
        with SpeakerCamera(config) as cam:
            go = Go2rtc(self.dir, cam.url(), source_suffix)
            self.addCleanup(go.stop)
            go.get("/api/streams?src=cam&video=all&audio=all&microphone")  # the probe link: go2rtc dials the camera
            status, body = go.play(f"ffmpeg:{wav.as_posix()}{option}")
            self.assertEqual(status, 200, body)
            # the probe link above opened a session of its own that ended with no packet: the talk is the one that has some
            self.assertTrue(cam.wait_for(lambda c: any(t.end_reason is not None and t.packets for t in c.talks), seconds + 15),
                            "the talk never ended")
            return [t for t in cam.capture.talks if t.packets][0]

    def test_go2rtcs_documented_call_plays_a_file_on_the_fixture(self):
        t = self.run_play(SpeakerConfig(video=False), 8000, 3.0)
        fmt = chosen_format(t)
        self.assertEqual(fmt.name, "pcma")
        samples = pcm_samples(t, fmt)
        d = sa.duration(t.packets, fmt)
        print(f"go2rtc 1.9.15 -> fixture: {len(t.packets)} packets, {d['payload_s']:.3f} s, tone "
              f"{sa.tone_level_dbfs(samples, 8000, 1000):.1f} dBFS, pacing {sa.pacing(t.packets, fmt)['ppm']:.0f} ppm, "
              f"end {t.end_reason}", file=sys.stderr)
        self.assertAlmostEqual(d["payload_s"], 3.0, delta=0.15)
        self.assertGreater(sa.tone_level_dbfs(samples, 8000, 1000), -9)
        self.assertGreater(sa.tone_snr_db(samples[800:], 8000, 1000), 25)
        self.assertEqual(sa.loss_reorder(t.packets)["lost"], 0)
        self.assertEqual(t.transport, "tcp")

    def test_a_48k_file_is_resampled_to_the_cameras_format(self):
        t = self.run_play(SpeakerConfig(video=False), 48000, 2.0)
        fmt = chosen_format(t)
        self.assertAlmostEqual(sa.duration(t.packets, fmt)["payload_s"], 2.0, delta=0.15)
        self.assertGreater(sa.tone_snr_db(pcm_samples(t, fmt)[800:], 8000, 1000), 25)

    def test_with_the_fixtures_video_beside_the_talk(self):
        t = self.run_play(SpeakerConfig(ffmpeg=FFMPEG), 8000, 2.0)
        self.assertAlmostEqual(sa.duration(t.packets, chosen_format(t))["payload_s"], 2.0, delta=0.15)

    def test_a_camera_that_answers_551_makes_go2rtc_dial_again_without_the_header(self):
        wav = self.dir / "tone.wav"
        audio.write_wav(wav, audio.tone(1000, 1.0, 8000), 8000)
        with SpeakerCamera(SpeakerConfig(video=False, backchannel="551")) as cam:
            go = Go2rtc(self.dir, cam.url())
            self.addCleanup(go.stop)
            info = go.get("/api/streams?src=cam&video=all&audio=all&microphone")
            self.assertTrue(cam.wait_for(lambda c: any(e["what"] == "describe_551" for e in c.events), 5))
            self.assertTrue(cam.wait_for(lambda c: any(e["what"] == "describe" and not e["require"] for e in c.events), 5))
            status, body = go.play(f"ffmpeg:{wav.as_posix()}#audio=pcma#input=file")
        self.assertNotEqual(status, 200, body)
        self.assertEqual(cam.capture.talks, [])
        self.assertTrue(info is not None)

    def test_go2rtc_with_backchannel_off_never_asks(self):
        with SpeakerCamera(SpeakerConfig(video=False)) as cam:
            go = Go2rtc(self.dir, cam.url(), "#backchannel=0")
            self.addCleanup(go.stop)
            go.get("/api/streams?src=cam&video=all&audio=all")
            self.assertTrue(cam.wait_for(lambda c: any(e["what"] == "describe" for e in c.events), 8))
            time.sleep(0.5)
        self.assertTrue(all(not e.get("require") for e in cam.capture.events if e["what"] == "describe"))


if __name__ == "__main__":
    unittest.main()
