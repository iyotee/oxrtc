"""TW02: a browser's microphone to a camera's speaker.

Headless Edge opens a fake microphone that plays a WAV of tone bursts (clients/mic_bench.mjs), sends it over WebRTC to the
contender (go2rtc's WebSocket dialect, which both servers speak) and the speaker camera fixture records what arrives. One run
of the browser a speaker format: a camera that takes A-law (both servers pass the sound through), and one that takes only
L16 or only AAC (go2rtc converts nothing: "codecs not matched", a failed row; oxrtc adapts L16 in process: its row stands
alone, a feature win and not a tie; AAC waits for the FFmpeg pipe encoder, F12A4/F12C4, and is refused by both until then). Measured: mic to camera latency by the onset of each burst (relative between contenders with the
same browser: the fake device's own start-up is in both), fidelity (the tone's SNR), loss, the pace, the server tree's CPU.
"""

from __future__ import annotations

import bisect
import time

import audio
import speaker_analysis as sa
import talk_keys
from cams.speaker_wav import chosen_format

from . import talk_common as tc
from .probe import CLIENTS, run_node

OWN_CAMERAS = True
MANAGES_SERVER = True
SCRIPT = CLIENTS / "mic_bench.mjs"
RATE = 48000
LEAD_S = 1.0
#: How far ahead of the page's own hearing a packet may arrive: the page's audio graph hears a sound later than WebRTC takes it,
#: so a figure can be a few tens of ms below zero. A latency of a whole period minus this or more would read one period low.
EARLY_MS = 200.0
#: The shortest sound a run plays, however much it is scaled down.
MIN_SECONDS = 16.0
#: What the page needs beyond the file's length: the page, the offer, ICE, the answer.
SETUP_S = 6.0


def bursts_for(seconds: float, burst_ms: float, gap_ms: float) -> int:
    return max(1, int((seconds - LEAD_S) * 1000 // (burst_ms + gap_ms)))


def latency_figures(talk, fmt, freq: float, gum_wall_ms: float, burst_ms: float, gap_ms: float, workdir,
                    page_onsets: list[float] | None = None) -> dict:
    """The mic-to-camera latency of each burst heard at the camera: the packet that holds an onset arrived this long after the
    page heard it (`page_onsets`: the page's own analyser, wall ms, absolute) or, without them, after the moment the page opened
    its fake device plus the burst's place in the file (relative: the fake device's own start-up is in it, the same in both
    contenders). `burst_snr_db` is the mean of each burst's tone-to-noise ratio (the gaps are silence by design)."""
    got = tc.samples_of(talk, fmt, workdir)
    if got is None:
        return {"heard": None, "why": "the sound of this format could not be decoded here"}
    rate, samples = got
    bursts = sa.tone_bursts(samples, rate, freq)
    onsets = [a for a, _ in bursts]
    period = (burst_ms + gap_ms) / 1000
    out: dict = {"heard": len(onsets), "latency_ms": [], "relative_ms": [], "page_onsets": len(page_onsets or [])}
    if not onsets:
        return out
    # each burst on its own (joined, their phases would cancel), the margins of a burst's edges left out
    levels = [sa.tone_snr_db(part, rate, freq) for a, b in bursts
              if len(part := samples[int((a + 0.03) * rate):int((b - 0.03) * rate)]) > rate // 50]
    out["burst_snr_db"] = tc.mean(levels)
    if not fmt.is_pcm:
        out["why"] = "the arrival of an onset is read from G.711 and L16 packets only"
        return out
    start_ms = gum_wall_ms + LEAD_S * 1000  # when the file's first burst plays
    for onset in onsets:
        arrival = sa.onset_arrival_wall_ns(talk, fmt, onset)
        if arrival is None:
            continue
        ms = arrival / 1e6
        # the burst this packet carries is the latest one that had begun by then, not the n-th one heard: the camera misses the
        # bursts played while the connection was still being made
        if ms + EARLY_MS >= start_ms:
            k = int((ms + EARLY_MS - start_ms) // (period * 1000))
            out["relative_ms"].append(round(ms - (start_ms + k * period * 1000), 1))
        i = bisect.bisect_right(page_onsets or [], ms + EARLY_MS)
        if i:
            out["latency_ms"].append(round(ms - page_onsets[i - 1], 1))
    shown = out["latency_ms"] or out["relative_ms"]
    out["absolute"] = bool(out["latency_ms"])
    out["mean_ms"] = tc.mean(shown)
    out["first_ms"] = shown[0] if shown else None
    return out


def drive(run, _server, record) -> None:
    cfg, mic = talk_keys.settings(run.data), talk_keys.mic(run.data)
    scale = min(1.0, float(run.duration) / float(run.data["duration_s"]))
    # a short smoke run still plays enough bursts for some to fall after the connection is made (seconds on a busy machine)
    seconds = max(MIN_SECONDS, float(mic["seconds"]) * scale)
    freq = float(mic["freq"])
    count = bursts_for(seconds, mic["burst_ms"], mic["gap_ms"])
    wav = tc.media_dir(run) / "mic.wav"
    audio.write_wav(wav, audio.tone_bursts(freq, mic["burst_ms"] / 1000, mic["gap_ms"] / 1000, count, RATE, lead_s=LEAD_S), RATE)
    modes: dict[str, dict] = {}
    for mode in mic["modes"]:
        try:
            modes[mode] = one_mode(run, mode, wav, seconds, freq, mic, count)
        except Exception as err:  # noqa: BLE001 - one mode that could not start is that mode's row, not the run's
            modes[mode] = {"figures": {"played": False}, "refused": f"the run of this mode failed: {type(err).__name__}: {err}"[:300]}
        time.sleep(2.0)
    record["family"].update({"modes": modes, "bursts_sent": count, "seconds": seconds})
    if not any(m.get("figures", {}).get("played") or m.get("refused") for m in modes.values()):
        record["family"]["problem"] = "no mode put any sound at the camera, and none was refused with a reason: " + "; ".join(
            f"{k}: {v.get('page', {}).get('error') or v.get('page', {}).get('errors')}" for k, v in modes.items())


def one_mode(run, mode: str, wav, seconds: float, freq: float, mic: dict, count: int) -> dict:
    speaker = tc.start_speaker(run, f"speaker-{mode}", formats=mode)
    server = None
    try:
        server = tc.start_server(run, [speaker], name=f"server-{mode}")
        stream = server.stream(1)
        server.talk_prepare(stream)
        time.sleep(1.0)
        began = time.time() * 1000
        job = {"upstream": f"http://127.0.0.1:{server.api_port}", "auth": server.auth_header().get("Authorization"),
               "wsPath": server.ws_path(stream), "wav": str(wav), "seconds": seconds + SETUP_S, "channel": run.probe_channel()}
        page = run_node(run, SCRIPT, job, f"mic-{mode}", seconds + SETUP_S)
        ended = time.time() * 1000
        window = run.window(began, ended, skip_s=1.0)
        out: dict = {"page": {k: page.get(k) for k in ("error", "errors", "answer", "state", "wsClosed", "messages")}, "window": window}
        stats = page.get("stats") or []
        out["packets_sent"] = max((s.get("packetsSent") or 0 for s in stats), default=0)
        offer_ns = int((page.get("offerWallMs") or began) * 1e6)
        talks = tc.talks_since(speaker, offer_ns - 1_000_000_000)
        if not talks:
            out["figures"] = {"played": False, "packets": 0}
            refusals = [m for m in (page.get("messages") or []) if m.get("type") == "error" or "unavailable" in str(m.get("value"))]
            out["refused"] = (page.get("errors") or [None])[0] or (str(refusals[0].get("value"))[:200] if refusals else None)
            return out
        talk = talks[0]
        fmt = chosen_format(talk)
        out["figures"] = tc.play_figures(talk, offer_ns, freq, None)
        if fmt is not None and page.get("gumWallMs"):
            out["latency"] = latency_figures(talk, fmt, freq, float(page["gumWallMs"]), mic["burst_ms"], mic["gap_ms"],
                                             run.dir, page.get("onsets"))
            out["bursts_heard"] = out["latency"].get("heard")
        return out
    finally:
        speaker.stop()
        if server is not None:
            tc.stop_server(run, server)
