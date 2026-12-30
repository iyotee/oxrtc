"""TW04: many speakers and hostile talkers.

Four phases against one contender with two speaker cameras, each ended by the same questions (is it alive, how much memory
and how many handles does its tree hold, did the API answer):

- takeover: `talkers` plays asked at once on one speaker. Statuses, and the most plays the camera heard at one moment
  (oxrtc's default replaces the older play; go2rtc's play stops the previous one: both should end at one).
- flood: an RTSP client that talks to the contender's own back channel `speed` times faster than real time. What the camera
  received against what was sent (oxrtc caps a talker at twice real time and drops what is past it).
- requests: `requests` play requests in `window_s` seconds, the statuses and their latency, the memory before and after.
- stuck: a camera that stops reading its speaker (TCP back-pressure). The API's answers while it is stuck, a play on the other
  camera meanwhile, and the stop of the stuck play.

The bench measures what each contender does, it asserts nothing about go2rtc: a refusal, a hang or a crash is its row.
"""

from __future__ import annotations

import concurrent.futures as futures
import threading
import time
from collections import Counter

import audio
import speaker_analysis as sa
import talk_keys
from cams.speaker_formats import FORMATS
from cams.speaker_wav import chosen_format
from clients.rtsp_talk import RtspTalker, rtp_packet, sleep_until

from . import talk_common as tc

OWN_CAMERAS = True
MANAGES_SERVER = True
SERVER_MAY_DIE = True
#: Requests not yet made this long after the window closed are not made (their status is -1): the phase stays bounded.
DEADLINE_S = 120.0


def concurrent_plays(speaker, since_ns: int) -> int:
    """The most plays the camera was hearing at one moment (talks whose first and last packets overlap)."""
    spans = sorted((min(p.wall_ns for p in t.packets), max(p.wall_ns for p in t.packets)) for t in tc.talks_since(speaker, since_ns))
    best, live = 0, []
    for start, end in spans:
        live = [e for e in live if e > start] + [end]
        best = max(best, len(live))
    return best


def tree(run) -> dict:
    """The server tree's memory, handles and threads now (the sampler's last reading)."""
    last = (run.sampler.samples[-1] if run.sampler and run.sampler.samples else {})
    return {k: last.get(k) for k in ("rss_mb", "handles", "threads")}


def alive(server) -> bool:
    return bool(server.child and server.child.alive())


def api_ms(server) -> float | None:
    began = time.monotonic()
    status, _ = server.request("GET", f"http://127.0.0.1:{server.api_port}/api/streams", timeout=5)
    return round((time.monotonic() - began) * 1000, 1) if status == 200 else None


def drive(run, _server, record) -> None:
    cfg = talk_keys.settings(run.data)
    scale = min(1.0, float(run.duration) / float(run.data["duration_s"]))
    speaker = tc.start_speaker(run, "speaker", formats=cfg["speaker"])
    stuck = tc.start_speaker(run, "speaker-stuck", formats=cfg["speaker"], stall_after_packets=20)
    server = None
    try:
        server = tc.start_server(run, [speaker, stuck], talk={"media_dirs": [str(tc.media_dir(run))]})
        s1, s2 = server.stream(1), server.stream(2)
        for name in (s1, s2):
            server.talk_prepare(name)
        time.sleep(1.0)
        wav = tc.make_input(run, {"name": "tw04", "rate": 8000, "channels": 1, "format": "wav",
                                  "seconds": max(8.0, cfg["file_seconds"] * scale)}, 1000.0).as_posix()
        phases = record["family"].setdefault("phases", {})
        base = tree(run)
        for name, phase in (
            ("takeover", lambda: takeover(server, speaker, s1, wav, int(cfg["talkers"]), cfg["speaker"])),
            ("flood", lambda: flood(server, speaker, s1, cfg["speaker"], max(3.0, cfg["flood"]["seconds"] * scale),
                                    float(cfg["flood"]["speed"]))),
            ("requests", lambda: requests_phase(server, s1, wav, max(20, int(cfg["requests"] * scale)),
                                                max(5.0, cfg["window_s"] * scale), cfg["speaker"])),
            ("stuck", lambda: stuck_phase(server, speaker, s1, s2, wav, max(5.0, cfg["stuck"]["seconds"] * scale),
                                          cfg["speaker"])),
        ):
            phases[name] = phase()
            time.sleep(1.5)  # the sampler reads once a second: what the phase left behind is in the next reading
            phases[name].update(tree=tree(run), alive=alive(server))
        record["family"].update({"tree_start": base, "tree_end": tree(run), "alive": alive(server),
                                 "window": run.window(0.0, time.time() * 1000)})
    finally:
        speaker.stop()
        stuck.stop()
        if server is not None:
            tc.stop_server(run, server)


def takeover(server, speaker, stream: str, wav: str, talkers: int, codec: str) -> dict:
    began = time.time_ns()
    statuses: list[int] = []
    bodies: dict[int, str] = {}
    gate = threading.Barrier(talkers)

    def ask(_):
        gate.wait(10)
        status, body = server.talk_start(stream, "streams", "file", wav, codec)
        statuses.append(status)
        bodies.setdefault(status, body.decode("utf-8", "replace")[:160])

    with futures.ThreadPoolExecutor(talkers) as pool:
        list(pool.map(ask, range(talkers)))
    tc.wait_for_sound(speaker, began, 10)
    time.sleep(3.0)
    out = {"asked": talkers, "statuses": dict(Counter(statuses)), "answers": bodies, "concurrent_plays": concurrent_plays(speaker, began),
           "talks_at_camera": len(tc.talks_since(speaker, began))}
    out["stop_status"] = server.talk_stop(stream)[0]
    time.sleep(1.0)
    return out


def sending_line(medias: list[dict], encoding: str, pt: int) -> tuple[dict | None, int]:
    """The contender's sending line for `encoding` and the payload type it gave it (go2rtc 1.9.15 lists A-law as type 0, and
    drops what is sent as 8); the first sending line and `pt` when none names the encoding."""
    sending = [m for m in medias if m["direction"] == "sendonly"]
    for media in sending:
        for number, name in media["rtpmap"].items():
            if name.upper().startswith(f"{encoding.upper()}/"):
                return media, number
    return (sending[0] if sending else None), pt


def rtp_channel(transport: str) -> int:
    """The interleaved RTP channel the SETUP answer gave the track: the server's choice, not the one asked for (go2rtc
    1.9.15 numbers it from the track, 2 for the sending line, and ignores what arrives on 0)."""
    for part in transport.split(";"):
        key, _, value = part.strip().partition("=")
        if key == "interleaved" and value.partition("-")[0].isdigit():
            return int(value.partition("-")[0])
    return 0


def sound_seconds(talks: list) -> float:
    """How much sound the camera heard, by its payload: a contender may pack the talker's 20 ms packets into longer ones."""
    return sum(sa.duration(t.packets, chosen_format(t))["payload_s"] or 0.0 for t in talks)


def flood(server, speaker, stream: str, codec: str, seconds: float, speed: float) -> dict:
    fmt = FORMATS[codec]
    step = fmt.rate // 50
    encode = {"PCMA": audio.alaw_encode, "PCMU": audio.ulaw_encode, "L16": audio.l16_encode}[fmt.encoding]
    chunk = encode(audio.tone(1000.0, 0.02, fmt.rate))
    began = time.time_ns()
    sent, error = 0, None
    try:
        with RtspTalker(f"rtsp://127.0.0.1:{server.rtsp_port}/{stream}?backchannel=1", timeout=10) as client:
            reply = client.describe()
            media, pt = sending_line(reply.medias, fmt.encoding, fmt.pt)
            if reply.status != 200 or media is None:
                return {"error": f"DESCRIBE answered {reply.status} with no sending line", "sent": 0}
            setup = client.setup(media["control"], "tcp")
            if setup.status != 200 or client.play().status != 200:
                return {"error": "SETUP or PLAY refused", "sent": 0}
            channel = rtp_channel(setup.headers.get("transport", ""))
            start = time.perf_counter_ns()
            step_ns = int(step * 1e9 / fmt.rate / speed)
            while time.perf_counter_ns() - start < seconds * 1e9:
                sleep_until(start + sent * step_ns)
                client.send_packet(rtp_packet(chunk, pt, 1000 + sent, sent * step, 0x1234ABCD), None, channel)
                sent += 1
    except OSError as err:
        error = f"{type(err).__name__}: {err}"[:200]
    time.sleep(1.0)
    talks = [t for t in tc.talks_since(speaker, began) if t.packets]
    got = sum(len(t.packets) for t in talks)
    return {"seconds": seconds, "speed": speed, "sent": sent, "received": got, "error": error,
            "received_x_real_time": round(sound_seconds(talks) / seconds, 2) if seconds else None}


def requests_phase(server, stream: str, wav: str, count: int, window_s: float, codec: str) -> dict:
    statuses: list[int] = []
    bodies: dict[int, str] = {}
    latencies: list[float] = []
    lock = threading.Lock()

    def ask(i: int):
        sleep = i * window_s / count - (time.monotonic() - t0)
        if sleep > 0:
            time.sleep(sleep)
        if time.monotonic() - t0 > window_s + DEADLINE_S:  # a contender that answers a play in seconds is not made to wait for 1000
            with lock:
                statuses.append(-1)
            return
        began = time.monotonic()
        status, body = server.talk_start(stream, "streams", "file", wav, codec)
        with lock:
            bodies.setdefault(status, body.decode("utf-8", "replace")[:160])
            statuses.append(status)
            latencies.append((time.monotonic() - began) * 1000)

    t0 = time.monotonic()
    with futures.ThreadPoolExecutor(32) as pool:
        list(pool.map(ask, range(count)))
    server.talk_stop(stream)
    latencies.sort()
    pick = lambda q: round(latencies[min(len(latencies) - 1, int(q * len(latencies)))], 1) if latencies else None  # noqa: E731
    return {"asked": count, "window_s": window_s, "took_s": round(time.monotonic() - t0, 1), "statuses": dict(Counter(statuses)),
            "answers": bodies, "latency_p50_ms": pick(0.5), "latency_p95_ms": pick(0.95), "latency_max_ms": pick(1.0)}


def stuck_phase(server, speaker, stream: str, stuck_stream: str, wav: str, seconds: float, codec: str) -> dict:
    outcome: dict = {}

    def ask():
        began = time.monotonic()
        status, _ = server.talk_start(stuck_stream, "streams", "file", wav, codec)
        outcome.update(status=status, ms=round((time.monotonic() - began) * 1000, 1))

    thread = threading.Thread(target=ask, daemon=True)
    thread.start()
    api = []
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        api.append(api_ms(server))
        time.sleep(0.5)
    other_began = time.time_ns()
    status, _ = server.talk_start(stream, "streams", "file", wav, codec)
    other_ok = status == 200 and tc.wait_for_sound(speaker, other_began, 10)
    server.talk_stop(stream)
    began = time.monotonic()
    stop_status = server.talk_stop(stuck_stream)[0]
    thread.join(10)
    answered = [v for v in api if v is not None]
    return {"seconds": seconds, "play_answer": outcome, "api_max_ms": max(answered, default=None),
            "api_unanswered": len(api) - len(answered), "other_camera_played": other_ok,
            "stop_status": stop_status, "stop_ms": round((time.monotonic() - began) * 1000, 1)}
