"""The test signal of the telephony and PCM measurements (AUD1), deterministic and two seconds long.

What it holds, so that one file serves the beep detector of a browser and the sample-exact checks of a decoder:

* a quiet bed (under 0.1 of full scale, which is what the browser probe's beep detector treats as silence): two
  slow-AM tones and a little pseudo-random noise, so that a decoder's adaptive state has something to follow;
* a loud 1 kHz beep of 120 ms at the start of each second: the onset the probe finds;
* a second, different bed on the right channel of a stereo file, so that a swapped or merged channel is visible.

The length is a whole number of cycles of every tone (frequencies are multiples of 0.5 Hz), so a looping publisher
has no seam. Every sample is quantised from float64 once; the files are kept in the repository
(crates/depacketize/tests/data/audio/sources), so a later platform's `sin` rounding cannot move them.
"""

from __future__ import annotations

import numpy as np

SECONDS = 2
RATES = (8000, 16000, 44100, 48000)
BEEP_HZ = 1000.0
BEEP_MS = 120
#: Left and right beds: (frequency Hz, amplitude) pairs, frequencies multiples of 0.5 Hz.
BEDS = (((220.0, 0.025), (330.5, 0.02), (1250.0, 0.012)), ((196.0, 0.025), (415.0, 0.02), (900.5, 0.012)))
NOISE = 0.006
BEEP_LEVEL = 0.6


def _noise(n: int, seed: int) -> np.ndarray:
    """A xorshift32 stream mapped to [-1, 1): reproducible without numpy's generator versions."""
    out = np.empty(n, dtype=np.float64)
    state = seed & 0xFFFFFFFF or 1
    for i in range(n):
        state ^= (state << 13) & 0xFFFFFFFF
        state ^= state >> 17
        state ^= (state << 5) & 0xFFFFFFFF
        out[i] = state / 2147483648.0 - 1.0
    return out


def signal(rate: int, channels: int, seconds: int = SECONDS) -> np.ndarray:
    """The float signal, shape (samples, channels), within [-1, 1)."""
    if channels not in (1, 2):
        raise ValueError("one or two channels")
    n = rate * seconds
    t = np.arange(n, dtype=np.float64) / rate
    columns = []
    for ch in range(channels):
        x = np.zeros(n)
        for hz, amp in BEDS[ch]:
            am = 0.6 + 0.4 * np.sin(2 * np.pi * 1.0 * t)
            x += amp * am * np.sin(2 * np.pi * hz * t)
        x += NOISE * _noise(n, 0x1234567 + ch)
        in_second = (t % 1.0) * 1000.0
        beeping = in_second < BEEP_MS
        envelope = np.where(beeping, np.minimum(1.0, np.minimum(in_second, BEEP_MS - in_second) / 4.0), 0.0)
        x += BEEP_LEVEL * envelope * np.sin(2 * np.pi * BEEP_HZ * t)
        columns.append(x)
    return np.stack(columns, axis=1)


def to_s16le(x: np.ndarray) -> bytes:
    """Interleaved little-endian 16-bit samples, rounded to nearest."""
    return np.clip(np.rint(x * 32767.0), -32768, 32767).astype("<i2").tobytes()


def to_s24le(x: np.ndarray) -> bytes:
    """Interleaved little-endian 24-bit samples, rounded to nearest."""
    v = np.clip(np.rint(x * 8388607.0), -8388608, 8388607).astype("<i4")
    raw = v.tobytes()
    return b"".join(raw[i : i + 3] for i in range(0, len(raw), 4))


def beep_onsets(pcm_s16le: bytes, rate: int, channels: int) -> list[float]:
    """Seconds at which a sample first passes 0.1 of full scale after at least half a second below it.

    The probe's own rule (clients/whep_probe.mjs listen()), applied to the first channel, so a test can say what
    a perfect listener would find in the source.
    """
    x = np.frombuffer(pcm_s16le, dtype="<i2").reshape(-1, channels)[:, 0].astype(np.float64) / 32768.0
    out: list[float] = []
    quiet = rate  # a start of file counts as long silence
    for i, v in enumerate(np.abs(x)):
        if v < 0.1:
            quiet += 1
            continue
        if quiet > rate / 2:
            out.append(i / rate)
        quiet = 0
    return out
