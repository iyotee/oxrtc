"""TW03: starting a talk does not disturb the viewers of the camera.

Three WebRTC viewers (headless Edge, clients/whep_probe.mjs) watch the speaker camera fixture's picture through the
contender; at `start_s` a file is played on the camera's speaker and at `stop_s` it is stopped. Measured, per viewer: the
longest wait between two new pictures over the whole run and over the talk, and whether the viewer was dropped (its pictures
stopped, or its session was lost); and the camera's connection count before and during the talk. To be measured, not
assumed: go2rtc plays a sound by reconnecting the camera's one session with the speaker line added, so its viewers probably
see a gap; oxrtc opens a session of its own for the speaker and leaves the reading session alone.
"""

from __future__ import annotations

import time

import talk_keys
from clients.browser import BrowserProbe, Viewer

from . import talk_common as tc

OWN_CAMERAS = True
MANAGES_SERVER = True
#: The browser's start and its viewers' connection, before the scenario's own clock begins.
WARMUP_S = 25.0
#: A viewer whose last picture is older than this at the end was dropped.
DROPPED_AFTER_MS = 4000


def gaps(frames: list, a_ms: float, b_ms: float) -> float | None:
    """The longest wait between two consecutive presented pictures that lie inside [a_ms, b_ms] (wall ms)."""
    times = [f[0] for f in frames if a_ms <= f[0] <= b_ms]
    return max((y - x for x, y in zip(times, times[1:])), default=None)


def drive(run, _server, record) -> None:
    cfg = talk_keys.settings(run.data)
    scale = min(1.0, float(run.duration) / float(run.data["duration_s"]))
    # A shortened (smoke) run keeps the viewers at least 8 s before the talk, 8 s under it and 6 s after it.
    start_s, stop_s, total = (cfg[k] * scale for k in ("start_s", "stop_s", "seconds"))
    start_s = max(8.0, start_s)
    stop_s = max(stop_s, start_s + 8.0)
    total = max(total, stop_s + 6.0)
    speaker = tc.start_speaker(run, formats=cfg["speaker"])
    server = probe = None
    try:
        server = tc.start_server(run, [speaker], talk={"media_dirs": [str(tc.media_dir(run))]})
        stream = server.stream(1)
        wav = tc.make_input(run, {"name": "tw03", "rate": 8000, "channels": 1, "format": "wav", "seconds": cfg["file_seconds"]}, 1000.0)
        origin = "/".join(server.whep_url("x").split("/", 3)[:3])
        viewers = [Viewer(label=f"tw03-{k + 1}", url=server.whep_url(stream), headers=server.auth_header(),
                          reference_width=run.profiles[0].width, decode=False) for k in range(int(cfg["viewers"]))]
        probe = BrowserProbe(run.dir / "clients", origin, viewers, total + WARMUP_S, channel=run.probe_channel()).start()
        t0 = time.time()
        time.sleep(max(0.0, WARMUP_S + start_s - 3.0))
        # The speaker is probed now, as a user's page does it just before a talk, and not before the viewers came: go2rtc
        # 1.9.15 panics in Stream.AddConsumer (add_consumer.go) when a consumer is added while its producers' list grew.
        server.talk_prepare(stream)
        time.sleep(max(0.0, t0 + WARMUP_S + start_s - time.time()))
        before = _connections(speaker)
        speaker.mark("talk_request")
        asked_ns, asked_ms = time.time_ns(), time.time() * 1000
        answer = dict(zip(("status", "body"), server.talk_start(stream, "streams", "file", wav.as_posix(), cfg["speaker"])))
        answer["body"] = answer["body"].decode("utf-8", "replace")[:200]
        sounded = tc.wait_for_sound(speaker, asked_ns, tc.START_TIMEOUT_S)
        time.sleep(1.0)
        during = _connections(speaker)
        time.sleep(max(0.0, t0 + WARMUP_S + stop_s - time.time()))
        stopped_ms = time.time() * 1000
        stop_status = server.talk_stop(stream)[0]
        page = probe.wait(grace=60)
        record["family"].update({
            "viewers": _viewers(page, asked_ms, stopped_ms, t0 * 1000 + WARMUP_S * 1000, None),
            "talk": {"answer": answer, "sounded": sounded, "stop_status": stop_status, "start_s": start_s, "stop_s": stop_s,
                     "seconds": total, "packets": sum(len(t.packets) for t in tc.talks_since(speaker, asked_ns))},
            "camera_connections": {"before": before, "during": during,
                                   "describes": sum(1 for e in speaker.capture.events if e["what"] == "describe"),
                                   "sessions": sum(1 for e in speaker.capture.events if e["what"] == "session")},
            "window_before": run.window(t0 * 1000 + WARMUP_S * 1000, asked_ms, skip_s=2.0),
            "window_talk": run.window(asked_ms + 2000, stopped_ms, skip_s=0.0),
        })
        if page.get("error"):
            record["family"]["problem"] = page["error"]
    finally:
        if probe is not None:
            probe.stop()
        speaker.stop()
        if server is not None:
            tc.stop_server(run, server)


def _connections(speaker) -> int:
    return len(speaker.camera.connections) if speaker.camera is not None else 0


def _viewers(page: dict, asked_ms: float, stopped_ms: float, steady_ms: float, ended_ms: float | None) -> list[dict]:
    out = []
    #: A viewer is dropped when its pictures stopped before the others' did (the probe's own shutdown is not the server's).
    if ended_ms is None:
        ended_ms = max((f[0] for v in page.get("viewers") or [] for f in (v.get("frames") or [])[-1:]), default=0.0)
    for v in page.get("viewers") or []:
        frames = v.get("frames") or []
        last = frames[-1][0] if frames else None
        out.append({
            "label": v.get("label"), "frames": len(frames), "error": v.get("error"),
            "gap_all_ms": gaps(frames, steady_ms, ended_ms),
            "gap_before_ms": gaps(frames, steady_ms, asked_ms),
            "gap_talk_ms": gaps(frames, asked_ms - 1000, stopped_ms + 3000),
            "dropped": last is None or ended_ms - last > DROPPED_AFTER_MS or bool(v.get("resets")),
            "resets": len(v.get("resets") or []) if isinstance(v.get("resets"), list) else v.get("resets"),
        })
    return out
