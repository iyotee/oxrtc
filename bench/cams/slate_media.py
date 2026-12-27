"""The slate clip of `always: {file: grey}` (always_keys.py): a mid-grey picture in the camera's own shape.

MediaMTX's `alwaysAvailableFile` and oxrtc's `always_available.file` both take a progressive MP4 that is played on a
loop. The clip has the camera's codec, picture size and rate, a keyframe every second and, when the camera has sound,
silence in the camera's sound codec: MediaMTX refuses a static source whose tracks differ from the file's, and the
frame-code reader (framecode.classify) tells the clip from the camera because its twelve squares read mid-grey, which
no camera picture does. G.711 is not a file codec for MediaMTX (always_keys.FILE_AUDIO says so).

Encoding is done here, before a run, and cached under bench/media/ (git-ignored) as the cameras' files are.
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import always_keys  # noqa: E402
from cams.media import AUDIO_RATES, MEDIA, Profile  # noqa: E402
from common import binary  # noqa: E402

#: Bumped whenever `argv` changes what a clip contains: cached files are keyed by it.
CLIP_FORMAT = 1
#: How long the clip is: a loop of three keyframe groups (MediaMTX measured: no gap at the loop over 0.2 s).
CLIP_SECONDS = 3
#: The sound a clip carries, as FFmpeg writes each (the camera's own sound codec, silent).
AUDIO_CODECS = {
    "aac": ["-c:a", "aac", "-ar", "16000", "-ac", "1", "-b:a", "16k"],
    "opus": ["-c:a", "libopus", "-ar", "48000", "-ac", "1", "-b:a", "16k"],
}


def path(profile: Profile) -> Path:
    """Where the clip of this camera profile is cached."""
    audio = profile.audio
    fps = profile.fps.replace("/", "-")
    return MEDIA / f"slate-v{CLIP_FORMAT}-{profile.codec}-{profile.width}x{profile.height}-{fps}-{audio}.mp4"


def argv(profile: Profile, ffmpeg: str, out: Path) -> list[str]:
    """The FFmpeg invocation that encodes the clip."""
    if profile.codec not in always_keys.VIDEO:
        raise ValueError(f"no slate clip for the video codec {profile.codec!r}")
    if profile.audio not in always_keys.FILE_AUDIO:
        raise ValueError(f"no slate clip with {profile.audio!r} sound: MediaMTX refuses G.711 in a file")
    gop = max(1, round(float(eval_fps(profile.fps))))
    args = [
        ffmpeg, "-hide_banner", "-loglevel", "error", "-nostats", "-y",
        "-f", "lavfi", "-i", f"color=c={always_keys.GREY.replace('#', '0x')}:size={profile.width}x{profile.height}"
                             f":rate={profile.fps}:duration={CLIP_SECONDS}",
    ]
    if profile.audio != "none":
        args += ["-f", "lavfi", "-i", f"anullsrc=r={AUDIO_RATES[profile.audio]}:cl=mono", "-t", str(CLIP_SECONDS)]
    args += ["-map", "0:v"]
    if profile.audio != "none":
        args += ["-map", "1:a"]
    if profile.codec == "h264":
        args += ["-c:v", "libx264", "-preset", "veryfast", "-profile:v", "high", "-bf", "0", "-g", str(gop),
                 "-keyint_min", str(gop), "-sc_threshold", "0"]
    else:
        args += ["-c:v", "libx265", "-preset", "veryfast", "-tag:v", "hvc1",
                 "-x265-params", f"keyint={gop}:min-keyint={gop}:scenecut=0:bframes=0:log-level=error"]
    args += ["-pix_fmt", "yuv420p", *AUDIO_CODECS.get(profile.audio, []), "-t", str(CLIP_SECONDS),
             "-movflags", "+faststart", str(out)]
    return args


def eval_fps(fps: str) -> float:
    """A rate written as a number or a fraction (`25`, `100/7`)."""
    top, _, bottom = fps.partition("/")
    return float(top) / float(bottom or 1)


def build(profile: Profile, force: bool = False) -> Path:
    """The clip of this camera profile, encoded now unless already cached."""
    out = path(profile)
    if out.is_file() and not force:
        return out
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG)")
    MEDIA.mkdir(parents=True, exist_ok=True)
    partial = out.with_suffix(".partial.mp4")
    subprocess.run(argv(profile, ffmpeg, partial), check=True, timeout=600)  # noqa: S603
    partial.replace(out)
    return out
