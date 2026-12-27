"""The fake camera and microphone of a browser publisher (PW1-PW4, PLAN-F11-WHIP.md WHIPQ1).

A browser started with `--use-file-for-fake-video-capture` and `--use-file-for-fake-audio-capture` shows a
file where a camera would be. `files(profile)` makes those two files, once and cached beside the profile's
own media (`cams/media.py`: bench/media/, git-ignored), from the very same picture:

- the video is the profile's main stream decoded to Y4M, frame for frame: the 12-bit frame code, the flash and
  every other pixel the synthetic cameras publish, so a viewer's latency is read off the same code (L01's
  method) whoever the publisher is. A raw 1280x720 picture is 1.4 MB, so the file of a 4096-frame cycle is 5.7
  GB: it is read from disk a frame at a time by the browser, never loaded;
- the audio is one second of silence with the camera's 1 kHz beep in its first 100 ms, which the browser
  repeats (a loop of a whole second keeps the beep on the second, whatever the length of the video's cycle).

Neither file is a measured contender's: they are the camera.
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from cams import media  # noqa: E402
from common import binary  # noqa: E402

#: Bumped when `video_argv` or `audio_argv` change what a file holds: cached files are keyed by it.
FORMAT = 1
#: The audio file's rate and channels: what a browser's fake device plays without converting.
AUDIO_RATE = 48000


def video_path(profile: media.Profile) -> Path:
    return media.MEDIA / f"{profile.key()}_capture{FORMAT}.y4m"


def audio_path() -> Path:
    return media.MEDIA / f"beep_{AUDIO_RATE}_capture{FORMAT}.wav"


def video_argv(ffmpeg: str, source: Path, out: Path) -> list[str]:
    """The main stream of the camera's own file, decoded, as it left the camera: 4:2:0, the frame rate kept."""
    return [ffmpeg, "-hide_banner", "-loglevel", "error", "-nostats", "-y", "-i", str(source),
            "-map", "0:v:0", "-an", "-pix_fmt", "yuv420p", "-f", "yuv4mpegpipe", str(out)]


def audio_argv(ffmpeg: str, out: Path) -> list[str]:
    """One second: the 1 kHz beep for 100 ms (the camera's), then silence; 16-bit mono PCM."""
    tone = f"aevalsrc='if(lt(mod(t\\,1)\\,0.1)\\,0.5*sin(2*PI*1000*t)\\,0)':s={AUDIO_RATE}:c=mono"
    return [ffmpeg, "-hide_banner", "-loglevel", "error", "-nostats", "-y", "-f", "lavfi", "-i", tone,
            "-t", "1", "-c:a", "pcm_s16le", str(out)]


def files(profile: media.Profile, force: bool = False) -> tuple[Path, Path]:
    """The profile's (video, audio) capture files, made now unless already cached."""
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG)")
    video, audio = video_path(profile), audio_path()
    if force or not video.is_file():
        source = media.build(profile)
        partial = video.with_suffix(".partial.y4m")
        subprocess.run(video_argv(ffmpeg, source, partial), check=True, timeout=3600)  # noqa: S603
        partial.replace(video)
    if force or not audio.is_file():
        partial = audio.with_suffix(".partial.wav")
        subprocess.run(audio_argv(ffmpeg, partial), check=True, timeout=60)  # noqa: S603
        partial.replace(audio)
    return video, audio


def browser_args(video: Path, audio: Path) -> list[str]:
    """The Chromium switches that put the two files where the camera and the microphone are."""
    return ["--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream",
            f"--use-file-for-fake-video-capture={video}", f"--use-file-for-fake-audio-capture={audio}"]


if __name__ == "__main__":
    print(*files(media.Profile(width=1280, height=720, fps="25", gop=25, bitrate="2500k", audio="opus")), sep="\n")
