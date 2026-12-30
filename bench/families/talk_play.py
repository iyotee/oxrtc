"""TW01: a sound played on a camera's speaker by an API call.

The speaker camera fixture is the contender's one camera. For each input the scenario lists (a 30 s tone at 8 kHz, the
same tone as a 48 kHz stereo MP3, a live stream of another camera's sound) and each spelling of the call (go2rtc's
`POST /api/streams?dst=&src=` and `POST /api/ffmpeg?dst=&file=|live=`), the driver makes the request, waits for the
sound at the camera and for its end, and reads off what the camera recorded: the request to the first RTP packet, the
pacing against the audio clock, loss and reordering, the tone's signal to noise ratio, the length. The tree's CPU and
memory over the play and the FFmpeg processes it started are the contender's cost. One play at a time, a pause between.
"""

from __future__ import annotations

import threading
import time

import talk_keys
from cams import media
from cams.publisher import CameraServer, Publisher, stream_names

from . import talk_common as tc

OWN_CAMERAS = True
MANAGES_SERVER = True
#: A play's sound is waited for this long beyond its length.
SLACK_S = 12.0
PAUSE_S = 2.0


def _live_source(run):
    """A camera of its own whose sound is played: the bench's camera server and one FFmpeg publisher (with sound)."""
    server = CameraServer(run.dir / "cams", 1)
    server.start()
    profile = run.profiles[0]
    publisher = Publisher(1, media.build(profile), profile, server, run.dir / "cams").start()
    publisher.wait_ready()
    return server, publisher


def drive(run, _server, record) -> None:
    cfg = talk_keys.settings(run.data)
    scale = min(1.0, float(run.duration) / float(run.data["duration_s"]))
    speaker = tc.start_speaker(run, formats=cfg["speaker"])
    live = None
    server = None
    cases: dict[str, dict] = {}
    try:
        if any(i["kind"] == "live" for i in cfg["inputs"]):
            live = _live_source(run)
        server = tc.start_server(run, [speaker], talk={"media_dirs": [str(tc.media_dir(run))]})
        stream = server.stream(1)
        server.talk_prepare(stream)
        time.sleep(1.0)
        for spec in cfg["inputs"]:
            seconds = max(4.0, float(spec.get("seconds", 30)) * scale)
            if spec["kind"] == "file":
                value = tc.make_input(run, {**spec, "seconds": seconds}, float(cfg["freq"])).as_posix()
            else:
                value = live[0].url(stream_names(1)[0])
            for spelling in cfg["spellings"]:
                key = f"{spec['name']}.{spelling}"
                cases[key] = play_once(run, server, speaker, stream, spelling, spec["kind"], value, seconds,
                                       float(cfg["freq"]) if spec["kind"] == "file" else None, cfg["speaker"])
                time.sleep(PAUSE_S)
        record["server_alive_at_end"] = server.child.alive() if server.child else False
    finally:
        speaker.stop()
        if server is not None:
            tc.stop_server(run, server)
        if live is not None:
            live[1].stop()
            live[0].stop()
    record["family"].update({"cases": cases, "speaker": cfg["speaker"], "spellings": cfg["spellings"],
                             "scale": round(scale, 3)})
    failed = [k for k, v in cases.items() if not v.get("figures", {}).get("played")]
    if len(failed) == len(cases):
        record["family"]["problem"] = "no case played any sound at the camera: " + "; ".join(
            f"{k}: {cases[k].get('answer', {}).get('status')} {cases[k].get('answer', {}).get('body', '')[:100]}" for k in failed)


def play_once(run, server, speaker, stream: str, spelling: str, kind: str, value: str, seconds: float,
              freq: float | None, codec: str) -> dict:
    """One request, its sound at the camera and its stop; every figure of it. A refused request is the case's answer."""
    answer: dict = {}
    cpu_from = time.time() * 1000
    with tc.FfmpegWatch(server.pid) as watch:
        speaker.mark("request")
        t0 = time.time_ns()

        def ask():
            began = time.monotonic()
            status, body = server.talk_start(stream, spelling, kind, value, codec)
            answer.update(status=status, body=body.decode("utf-8", "replace")[:300], ms=round((time.monotonic() - began) * 1000, 1))

        thread = threading.Thread(target=ask, daemon=True)
        thread.start()
        sounded = tc.wait_for_sound(speaker, t0, tc.START_TIMEOUT_S)
        if sounded:
            if kind == "live":  # a live sound does not end: each contender is stopped after the same length of it
                time.sleep(seconds)
            else:
                tc.wait_for_quiet(speaker, t0, 2.0, seconds + tc.START_TIMEOUT_S + SLACK_S)
        thread.join(5)
        stopped = server.talk_stop(stream)
        time.sleep(0.5)
    cpu_to = time.time() * 1000
    talks = tc.talks_since(speaker, t0)
    out = {"answer": answer, "stop_status": stopped[0], "ffmpeg_started": watch.count,
           "window": run.window(cpu_from, cpu_to, skip_s=1.0), "talks": len(talks)}
    if talks:
        # a live sound has no length asked for and no tone of ours: its pace, loss and start are what is read
        out["figures"] = tc.play_figures(talks[0], t0, freq, seconds if kind == "file" else None)
    else:
        out["figures"] = {"played": False, "packets": 0}
    return out
