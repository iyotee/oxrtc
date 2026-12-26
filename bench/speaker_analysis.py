"""Measurements on what a speaker camera (cams/speaker.py) recorded.

Two kinds of input: the packets of a talk (arrival stamps, sequence, RTP
timestamp, payload: what the NETWORK did) and the samples of its WAV (what
the SOUND is: a tone, bursts of it, its level and length). Standard library
only; the slowest call walks a few minutes of 8 kHz sound.

Conventions
- Time is seconds as floats, `*_ms` milliseconds, `*_ns` the fixture's integer clocks
  (`t_ns` perf_counter_ns, `wall_ns` time.time_ns).
- A talk's media time is read from the RTP timestamps; when they carry none
  (a doorbell profile sends timestamp 0 on every packet) from the payload's
  own length: `media_offsets` says which it used.
- Over TCP a chunk of several packets gets one arrival stamp; `pacing` and
  `jitter` of such a talk include that granularity (the socket's, not the
  fixture's: cams/speaker_capture.py).

    python bench/speaker_analysis.py <capture.json> [--talk N] [--freq 1000]
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import audio  # noqa: E402
from cams.speaker_capture import Capture, Packet, Talk  # noqa: E402
from cams.speaker_formats import Format  # noqa: E402
from cams.speaker_wav import chosen_format, pcm_samples  # noqa: E402


# -- packets ------------------------------------------------------------------


def unwrap(values: list[int], modulus: int) -> list[int]:
    """Extend a wrapping counter (16-bit sequence, 32-bit timestamp) into one that keeps counting."""
    out: list[int] = []
    previous = None
    offset = 0
    for v in values:
        if previous is not None:
            delta = v - previous
            if delta < -modulus // 2:
                offset += modulus
            elif delta > modulus // 2:
                offset -= modulus
        out.append(v + offset)
        previous = v
    return out


def loss_reorder(packets: list[Packet]) -> dict:
    """Loss, duplicates and reordering of the packets, in arrival order, from their sequence numbers."""
    if not packets:
        return {"received": 0, "expected": 0, "lost": 0, "duplicates": 0, "reordered": 0, "max_reorder_distance": 0,
                "loss_ratio": 0.0}
    seqs = unwrap([p.seq for p in packets], 0x10000)
    base = seqs[0]
    seen: set[int] = set()
    duplicates = reordered = distance = 0
    highest = seqs[0]
    for s in seqs:
        if s in seen:
            duplicates += 1
            continue
        seen.add(s)
        if s < highest:
            reordered += 1
            distance = max(distance, highest - s)
        highest = max(highest, s)
    expected = max(seen) - min(min(seen), base) + 1
    lost = expected - len(seen)
    return {"received": len(packets), "expected": expected, "lost": lost, "duplicates": duplicates,
            "reordered": reordered, "max_reorder_distance": distance, "loss_ratio": lost / expected if expected else 0.0}


def samples_in(packet: Packet, fmt: Format) -> int | None:
    """How many samples a payload holds, for the formats whose payload is raw samples."""
    return len(packet.payload) // fmt.sample_bytes if fmt.is_pcm else None


def media_offsets(packets: list[Packet], fmt: Format) -> tuple[list[float], str]:
    """Each packet's media time (seconds from the first) and where it came from: `"rtp_timestamp"` or `"payload"`."""
    if not packets:
        return [], "none"
    ts = unwrap([p.ts for p in packets], 1 << 32)
    if len(set(ts)) > 1:
        return [(t - ts[0]) / fmt.rate for t in ts], "rtp_timestamp"
    out, acc = [], 0
    for p in packets:
        out.append(acc / fmt.rate)
        acc += samples_in(p, fmt) or 0
    return out, "payload"


def _fit(xs: list[float], ys: list[float]) -> tuple[float, float]:
    """Least squares y = a + b x: (a, b)."""
    n = len(xs)
    mx, my = sum(xs) / n, sum(ys) / n
    sxx = sum((x - mx) ** 2 for x in xs)
    if sxx == 0:
        return my, 0.0
    b = sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / sxx
    return my - b * mx, b


def pacing(packets: list[Packet], fmt: Format) -> dict:
    """The sender's clock against the real one: arrival time fitted on media time.

    `ppm` positive: the sender was slower than real time (media time ran slower than arrival time).
    `residual_rms_ms` is what the fit leaves: the packets' timing noise.
    """
    ordered = sorted(packets, key=lambda p: p.t_ns)
    if len(ordered) < 3:
        return {"ppm": None, "residual_rms_ms": None, "source": "none", "packets": len(ordered)}
    media, source = media_offsets(ordered, fmt)
    arrival = [(p.t_ns - ordered[0].t_ns) / 1e9 for p in ordered]
    a, b = _fit(media, arrival)
    residual = [(y - (a + b * x)) * 1000 for x, y in zip(media, arrival)]
    rms = math.sqrt(sum(r * r for r in residual) / len(residual))
    return {"ppm": (b - 1.0) * 1e6, "residual_rms_ms": rms, "source": source, "packets": len(ordered)}


def jitter(packets: list[Packet], fmt: Format) -> dict:
    """RFC 3550's interarrival jitter (the smoothed mean deviation of the transit time), in ms, and the largest gap between arrivals."""
    ordered = sorted(packets, key=lambda p: p.t_ns)
    if len(ordered) < 2:
        return {"jitter_ms": None, "max_gap_ms": None}
    media, _ = media_offsets(ordered, fmt)
    transit = [(p.t_ns - ordered[0].t_ns) / 1e9 - m for p, m in zip(ordered, media)]
    j = 0.0
    for before, after in zip(transit, transit[1:]):
        j += (abs(after - before) - j) / 16
    gaps = [(b.t_ns - a.t_ns) / 1e6 for a, b in zip(ordered, ordered[1:])]
    return {"jitter_ms": j * 1000, "max_gap_ms": max(gaps)}


def duration(packets: list[Packet], fmt: Format) -> dict:
    """How long the talk's sound lasts: by the payload (raw-sample formats), by the RTP timestamps, and by the clock on the wall."""
    ordered = sorted(packets, key=lambda p: p.t_ns)
    if not ordered:
        return {"payload_s": 0.0, "rtp_s": 0.0, "arrival_s": 0.0}
    counts = [samples_in(p, fmt) for p in ordered]
    payload = sum(counts) / fmt.rate if all(c is not None for c in counts) else None
    ts = unwrap([p.ts for p in ordered], 1 << 32)
    last = (counts[-1] or 0) / fmt.rate
    return {"payload_s": payload, "rtp_s": (ts[-1] - ts[0]) / fmt.rate + last,
            "arrival_s": (ordered[-1].t_ns - ordered[0].t_ns) / 1e9 + last}


def start_latency_ms(talk: Talk, request_wall_ns: int) -> float | None:
    """From a request made at `request_wall_ns` (time.time_ns) to the first audio packet, in ms."""
    if not talk.packets:
        return None
    first = min(p.wall_ns for p in talk.packets)
    return (first - request_wall_ns) / 1e6


def chunking(packets: list[Packet]) -> dict:
    """How many packets share an arrival stamp: 1.0 for datagrams, more where TCP delivered several at once."""
    if not packets:
        return {"stamps": 0, "packets_per_stamp": 0.0}
    stamps = len({p.t_ns for p in packets})
    return {"stamps": stamps, "packets_per_stamp": len(packets) / stamps}


# -- sound --------------------------------------------------------------------


def goertzel(samples: list[int], rate: int, freq: float) -> float:
    """Amplitude of the sinusoid at `freq` in `samples`, 1.0 = full scale (a full-scale sine reads 1.0)."""
    n = len(samples)
    if n == 0:
        return 0.0
    k = 2 * math.cos(2 * math.pi * freq / rate)
    s1 = s2 = 0.0
    for x in samples:
        s1, s2 = x + k * s1 - s2, s1
    power = s1 * s1 + s2 * s2 - k * s1 * s2
    return 2 * math.sqrt(max(power, 0.0)) / n / 32768


def dbfs(amplitude: float) -> float:
    return 20 * math.log10(amplitude) if amplitude > 0 else float("-inf")


def rms(samples: list[int]) -> float:
    return math.sqrt(sum(s * s for s in samples) / len(samples)) / 32768 if samples else 0.0


def tone_level_dbfs(samples: list[int], rate: int, freq: float) -> float:
    return dbfs(goertzel(samples, rate, freq))


def tone_snr_db(samples: list[int], rate: int, freq: float) -> float:
    """Power of the tone at `freq` against everything else in the samples, dB."""
    if not samples:
        return float("-inf")
    tone_power = (goertzel(samples, rate, freq) ** 2) / 2
    total = rms(samples) ** 2
    rest = max(total - tone_power, 1e-12)
    return 10 * math.log10(max(tone_power, 1e-12) / rest)


def tone_bursts(samples: list[int], rate: int, freq: float, window_ms: float = 10.0, hop_ms: float = 2.5,
                fraction: float = 0.5) -> list[tuple[float, float]]:
    """Where a tone starts and stops: `[(onset_s, offset_s), ...]`.

    A window of `window_ms` slides by `hop_ms`; the tone is present while its
    Goertzel amplitude is above `fraction` of the loudest window. A window is
    half full of tone when its centre is at the edge of the burst, so the
    onset is the centre of the first window to cross `fraction` = 0.5, within
    one hop.
    """
    window = max(8, round(rate * window_ms / 1000))
    hop = max(1, round(rate * hop_ms / 1000))
    levels = [(i + window / 2, goertzel(samples[i : i + window], rate, freq)) for i in range(0, len(samples) - window + 1, hop)]
    if not levels:
        return []
    threshold = max(a for _, a in levels) * fraction
    if threshold <= 0:
        return []
    bursts: list[tuple[float, float]] = []
    start = None
    for centre, amplitude in levels:
        if amplitude >= threshold and start is None:
            start = centre / rate
        elif amplitude < threshold and start is not None:
            bursts.append((start, centre / rate))
            start = None
    if start is not None:
        bursts.append((start, levels[-1][0] / rate))
    return bursts


def onset_arrival_wall_ns(talk: Talk, fmt: Format, onset_s: float) -> int | None:
    """The wall clock of the arrival of the packet that holds the sample at `onset_s` of the talk's sound (raw-sample formats).

    The sound is the packets in sequence order; samples lost are counted as in
    the WAV (silence where the timestamps say), so `onset_s` is a time in the WAV.
    """
    from cams.speaker_wav import ordered

    if not fmt.is_pcm:
        return None
    index = round(onset_s * fmt.rate)
    position = 0
    prev: Packet | None = None
    for p in ordered([q for q in talk.packets if q.pt == fmt.pt]):
        if prev is not None and p.ts != prev.ts:
            gap = ((p.ts - prev.ts) & 0xFFFFFFFF) - len(prev.payload) // fmt.sample_bytes
            if 0 < gap <= 5 * fmt.rate:
                position += gap
        count = len(p.payload) // fmt.sample_bytes
        if position <= index < position + count:
            return p.wall_ns
        position += count
        prev = p
    return None


# -- everything ----------------------------------------------------------------


def summary(talk: Talk, fmt: Format | None = None, freq: float | None = None, expected_s: float | None = None) -> dict:
    """The numbers of a talk, as a JSON-able dict."""
    fmt = fmt or chosen_format(talk)
    if fmt is None:
        return {"talk": talk.index, "packets": len(talk.packets), "format": None, "end_reason": talk.end_reason}
    packets = [p for p in talk.packets if p.pt == fmt.pt]
    out = {"talk": talk.index, "format": fmt.name, "transport": talk.transport, "end_reason": talk.end_reason,
           "packets": len(packets), "loss": loss_reorder(packets), "pacing": pacing(packets, fmt),
           "jitter": jitter(packets, fmt), "duration": duration(packets, fmt), "chunking": chunking(packets),
           "counts": talk.counts, "rtcp": len(talk.rtcp)}
    if expected_s:
        d = out["duration"]["payload_s"] or out["duration"]["rtp_s"]
        out["duration"]["expected_s"] = expected_s
        out["duration"]["error_pct"] = (d - expected_s) / expected_s * 100
    if freq and fmt.is_pcm:
        samples = pcm_samples(talk, fmt)
        out["tone"] = {"freq": freq, "level_dbfs": tone_level_dbfs(samples, fmt.rate, freq),
                       "snr_db": tone_snr_db(samples, fmt.rate, freq), "bursts": tone_bursts(samples, fmt.rate, freq)[:50]}
    return out


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Numbers from a speaker camera's capture.json")
    parser.add_argument("capture")
    parser.add_argument("--talk", type=int, default=None)
    parser.add_argument("--freq", type=float, default=None)
    parser.add_argument("--expected-s", type=float, default=None)
    ns = parser.parse_args(argv)
    capture = Capture.read(ns.capture)
    talks = [t for t in capture.talks if ns.talk is None or t.index == ns.talk]
    print(json.dumps([summary(t, None, ns.freq, ns.expected_s) for t in talks], indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
