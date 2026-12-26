"""What the speaker camera's tests share: a talk in one call, the FFmpeg path, packet helpers."""

from __future__ import annotations

import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import audio  # noqa: E402
from cams.speaker import SpeakerCamera  # noqa: E402
from cams.speaker_formats import FORMATS  # noqa: E402
from clients.rtsp_talk import RtspTalker  # noqa: E402
from common import binary  # noqa: E402

FFMPEG = binary("ffmpeg")
FFPROBE = binary("ffprobe")
GO2RTC = binary("go2rtc")


def sendonly(reply):
    """The backchannel media section of a DESCRIBE answer."""
    found = [m for m in reply.medias if m["direction"] == "sendonly"]
    return found[0] if found else None


def talk(cam: SpeakerCamera, *, user=None, password=None, transport="tcp", seconds=1.0, freq=1000.0, fmt="pcma",
         pace=True, teardown=True, wait=True, **send):
    """One complete talk: DESCRIBE with Require, SETUP, PLAY, a tone as G.711/L16, TEARDOWN. Returns the recorded Talk."""
    chosen = FORMATS[fmt]
    rate = chosen.rate
    samples = audio.tone(freq, seconds, rate)
    step = rate // 50
    encode = {"PCMA": audio.alaw_encode, "PCMU": audio.ulaw_encode, "L16": audio.l16_encode}[chosen.encoding]
    payloads = [encode(samples[i : i + step]) for i in range(0, len(samples) - step + 1, step)]
    count = len(cam.capture.talks)
    with RtspTalker(cam.url(), user, password) as client:
        reply = client.describe()
        assert reply.status == 200, reply
        media = sendonly(reply)
        assert media is not None, reply.text
        assert client.setup(media["control"], transport).status == 200
        assert client.play().status == 200
        client.send_audio(payloads, chosen.pt, step, rate, control=media["control"] if transport == "udp" else None,
                          pace=pace, **send)
        if teardown:
            assert client.teardown().status == 200
        if wait:
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline and (len(cam.capture.talks) <= count or
                                                   len(cam.capture.talks[count].packets) < len(payloads)):
                time.sleep(0.02)
    return cam.capture.talks[count]
