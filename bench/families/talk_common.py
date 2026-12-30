"""What the four two-way audio drivers (talk_play, talk_mic, talk_viewers, talk_hostile) share.

The speaker camera fixture of a run (cams/speaker.py: an ONVIF Profile T camera that records what is sent to its speaker),
the contender started with that fixture as its one camera, the sounds a scenario plays, and the figures read off what the
fixture recorded (speaker_analysis.py): start latency from the request, pacing, loss, reordering, tone fidelity.
"""

from __future__ import annotations

import subprocess
import threading
import time
from pathlib import Path

import psutil

import audio
import speaker_analysis as sa
from cams.speaker import SpeakerCamera
from cams.speaker_config import SpeakerConfig
from cams.speaker_wav import chosen_format, pcm_samples, render
from common import binary
from servers.base import Camera

#: A talk that has not begun after this long is a failure to play, not a slow start.
START_TIMEOUT_S = 20.0


def start_speaker(run, name: str = "speaker", **config) -> SpeakerCamera:
    """A speaker camera on 127.0.0.1 (ports from the OS), its recordings in the run's folder."""
    return SpeakerCamera(SpeakerConfig(**config), run.dir / name).start()


def start_server(run, speakers: list[SpeakerCamera], name: str = "server", talk: dict | None = None):
    """The contender with one stream per speaker camera (`server.stream(i)`), started and sampled.

    `talk` is the contender's own `talk:` section (oxrtc's `talk.media_dirs`, limits): go2rtc has none and ignores it."""
    cameras = [Camera(i, cam.url(), None) for i, cam in enumerate(speakers, start=1)]
    for attempt in (1, 2):  # a contender that is slow to answer its first health check (a busy machine) is started once more
        server = run.make_server(cameras, name=name if attempt == 1 else f"{name}-again", talk=talk or {}, plain_source=True)
        try:
            server.start({"copy"})
            break
        except RuntimeError:
            server.stop()
            if attempt == 2:
                raise
    run.start_sampling(server)
    return server


def stop_server(run, server) -> None:
    """Stop the contender and the sampler that watched it (the next case starts its own)."""
    if run.sampler is not None:
        run.sampler.stop()
        run.sampler = None
    server.stop()


def media_dir(run) -> Path:
    path = run.dir / "talk-media"
    path.mkdir(parents=True, exist_ok=True)
    return path


def make_input(run, spec: dict, freq: float) -> Path:
    """The file an input names: a tone of `seconds`, at the input's rate and channels, as WAV (made here) or MP3 (FFmpeg)."""
    rate, channels, fmt = int(spec.get("rate", 8000)), int(spec.get("channels", 1)), spec.get("format", "wav")
    seconds = float(spec.get("seconds", 30))
    path = media_dir(run) / f"{spec['name']}.{fmt}"
    if path.is_file():
        return path
    if fmt == "wav" and channels == 1:
        audio.write_wav(path, audio.tone(freq, seconds, rate), rate)
        return path
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        raise FileNotFoundError("ffmpeg not found")
    codec = ["-c:a", "libmp3lame", "-b:a", "128k"] if fmt == "mp3" else ["-c:a", "pcm_s16le"]
    subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i",
                    f"sine=frequency={freq}:sample_rate={rate}:duration={seconds}", "-ac", str(channels), *codec, str(path)],
                   check=True, timeout=120)
    return path


class FfmpegWatch:
    """The FFmpeg processes the server's tree starts while a window lasts: their distinct pids (a play that runs
    one is `1`; one that decodes in process is `0`)."""

    def __init__(self, pid: int):
        self.pid = pid
        self.seen: set[int] = set()
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._loop, daemon=True)

    def _loop(self) -> None:
        while not self._stop.is_set():
            try:
                for child in psutil.Process(self.pid).children(recursive=True):
                    try:
                        if child.name().lower().startswith("ffmpeg"):
                            self.seen.add(child.pid)
                    except psutil.Error:
                        continue
            except psutil.Error:
                pass
            self._stop.wait(0.1)

    def __enter__(self) -> "FfmpegWatch":
        self._thread.start()
        return self

    def __exit__(self, *exc) -> None:
        self._stop.set()
        self._thread.join(2)

    @property
    def count(self) -> int:
        return len(self.seen)


def talks_since(cam: SpeakerCamera, wall_ns: int) -> list:
    """The talks of the fixture that carry sound and began after `wall_ns` (a probe session carries none)."""
    return [t for t in cam.capture.talks if t.packets and min(p.wall_ns for p in t.packets) >= wall_ns]


def wait_for_sound(cam: SpeakerCamera, wall_ns: int, timeout: float = START_TIMEOUT_S) -> bool:
    return cam.wait_for(lambda c: any(t.packets and min(p.wall_ns for p in t.packets) >= wall_ns for t in c.talks), timeout)


def wait_for_end(cam: SpeakerCamera, wall_ns: int, timeout: float) -> bool:
    """True once every talk that began after `wall_ns` has ended (the connection or the session closed)."""
    return cam.wait_for(lambda c: all(t.end_reason is not None for t in c.talks if t.packets and min(
        p.wall_ns for p in t.packets) >= wall_ns), timeout)


def wait_for_quiet(cam: SpeakerCamera, wall_ns: int, quiet_s: float, timeout: float) -> bool:
    """True once the sound of the talks since `wall_ns` has stopped growing for `quiet_s` (the sound ended, whether or
    not the speaker's session was closed: oxrtc keeps it for talk.idle_seconds)."""
    deadline = time.monotonic() + timeout
    last, last_change = -1, time.monotonic()
    while time.monotonic() < deadline:
        count = sum(len(t.packets) for t in talks_since(cam, wall_ns))
        if count != last:
            last, last_change = count, time.monotonic()
        elif count and time.monotonic() - last_change >= quiet_s:
            return True
        time.sleep(0.1)
    return False


def samples_of(talk, fmt, workdir: Path) -> tuple[int, list[int]] | None:
    """The sound a talk recorded as (rate, samples): in Python for G.711 and L16, through FFmpeg for the rest."""
    if fmt.is_pcm:
        return fmt.rate, pcm_samples(talk, fmt)
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        return None
    out = workdir / f"talk-{talk.index}.wav"
    try:
        render(talk, fmt, out, ffmpeg)
        return audio.read_wav(out)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
        return None


def play_figures(talk, request_wall_ns: int, freq: float | None, expected_s: float | None) -> dict:
    """What one talk at the camera says of the play that was asked for at `request_wall_ns`."""
    fmt = chosen_format(talk)
    if fmt is None:
        return {"played": False, "packets": len(talk.packets)}
    out = sa.summary(talk, fmt, freq, expected_s)
    tone = out.get("tone") or {}
    return {
        "played": True, "format": fmt.name, "packets": out["packets"], "start_ms": sa.start_latency_ms(talk, request_wall_ns),
        "pacing_ppm": out["pacing"]["ppm"], "pacing_residual_ms": out["pacing"]["residual_rms_ms"],
        "lost": out["loss"].get("lost"), "reordered": out["loss"].get("reordered"), "duplicates": out["loss"].get("duplicates"),
        "jitter_ms": out["jitter"]["jitter_ms"], "max_gap_ms": out["jitter"]["max_gap_ms"],
        "duration_s": out["duration"]["payload_s"] or out["duration"]["rtp_s"],
        "duration_error_pct": out["duration"].get("error_pct"),
        "tone_snr_db": tone.get("snr_db"), "tone_dbfs": tone.get("level_dbfs"), "end_reason": talk.end_reason,
    }


def mean(values) -> float | None:
    values = [v for v in values if v is not None]
    return sum(values) / len(values) if values else None
