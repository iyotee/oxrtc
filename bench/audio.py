"""Plain PCM helpers of the bench: G.711, WAV files, tones. Standard library only.

The speaker camera fixture (cams/speaker.py) and its analysis
(speaker_analysis.py) need to decode what a server sent to a camera and the
tests need to make sound to send: G.711 (ITU-T, the reference algorithm),
16-bit mono WAV files and sine tones. Nothing here is fast; the longest thing
it handles is a few minutes of 8 kHz speech.
"""

from __future__ import annotations

import array
import math
import struct
import sys
import wave
from functools import lru_cache
from pathlib import Path

_ALAW_SEG_END = (0x1F, 0x3F, 0x7F, 0xFF, 0x1FF, 0x3FF, 0x7FF, 0xFFF)
_ULAW_SEG_END = (0x3F, 0x7F, 0xFF, 0x1FF, 0x3FF, 0x7FF, 0xFFF, 0x1FFF)
_ULAW_BIAS = 0x84
_ULAW_CLIP = 8159


def _segment(value: int, ends: tuple[int, ...]) -> int:
    for index, end in enumerate(ends):
        if value <= end:
            return index
    return 8


def linear_to_alaw(sample: int) -> int:
    """One 16-bit sample to its A-law byte."""
    sample >>= 3
    if sample >= 0:
        mask = 0xD5
    else:
        mask = 0x55
        sample = -sample - 1
    seg = _segment(sample, _ALAW_SEG_END)
    if seg >= 8:
        return 0x7F ^ mask
    value = seg << 4
    value |= (sample >> 1) & 0x0F if seg < 2 else (sample >> seg) & 0x0F
    return value ^ mask


def alaw_to_linear(byte: int) -> int:
    byte ^= 0x55
    value = (byte & 0x0F) << 4
    seg = (byte & 0x70) >> 4
    if seg == 0:
        value += 8
    else:
        value = (value + 0x108) << (seg - 1)
    return value if byte & 0x80 else -value


def linear_to_ulaw(sample: int) -> int:
    sample >>= 2
    if sample < 0:
        sample = -sample
        mask = 0x7F
    else:
        mask = 0xFF
    sample = min(sample, _ULAW_CLIP) + (_ULAW_BIAS >> 2)
    seg = _segment(sample, _ULAW_SEG_END)
    if seg >= 8:
        return 0x7F ^ mask
    return (((seg << 4) | ((sample >> (seg + 1)) & 0x0F))) ^ mask


def ulaw_to_linear(byte: int) -> int:
    byte = ~byte & 0xFF
    value = ((byte & 0x0F) << 3) + _ULAW_BIAS
    value <<= (byte & 0x70) >> 4
    return _ULAW_BIAS - value if byte & 0x80 else value - _ULAW_BIAS


@lru_cache(maxsize=1)
def _decode_tables() -> tuple[tuple[int, ...], tuple[int, ...]]:
    return (tuple(alaw_to_linear(b) for b in range(256)), tuple(ulaw_to_linear(b) for b in range(256)))


@lru_cache(maxsize=1)
def _encode_tables() -> tuple[bytes, bytes]:
    """A-law and u-law byte of every 16-bit sample, indexed by sample + 32768."""
    return (bytes(linear_to_alaw(s) for s in range(-32768, 32768)),
            bytes(linear_to_ulaw(s) for s in range(-32768, 32768)))


def alaw_decode(data: bytes) -> list[int]:
    table = _decode_tables()[0]
    return [table[b] for b in data]


def ulaw_decode(data: bytes) -> list[int]:
    table = _decode_tables()[1]
    return [table[b] for b in data]


def alaw_encode(samples: list[int]) -> bytes:
    table = _encode_tables()[0]
    return bytes(table[_clip16(s) + 32768] for s in samples)


def ulaw_encode(samples: list[int]) -> bytes:
    table = _encode_tables()[1]
    return bytes(table[_clip16(s) + 32768] for s in samples)


def _clip16(sample: int) -> int:
    return max(-32768, min(32767, int(sample)))


def l16_decode(data: bytes) -> list[int]:
    """RTP L16 (RFC 3551): 16-bit samples, network byte order."""
    count = len(data) // 2
    return list(struct.unpack(f">{count}h", data[: count * 2]))


def l16_encode(samples: list[int]) -> bytes:
    return struct.pack(f">{len(samples)}h", *(_clip16(s) for s in samples))


def pcm16_bytes(samples: list[int]) -> bytes:
    """Little-endian 16-bit samples, a WAV file's body."""
    out = array.array("h", (_clip16(s) for s in samples))
    if sys.byteorder == "big":
        out.byteswap()
    return out.tobytes()


def write_wav(path: Path | str, samples: list[int], rate: int) -> None:
    """A 16-bit mono WAV file."""
    with wave.open(str(path), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(rate)
        out.writeframes(pcm16_bytes(samples))


def read_wav(path: Path | str) -> tuple[int, list[int]]:
    """(rate, samples) of a 16-bit WAV file; several channels are averaged into one."""
    with wave.open(str(path), "rb") as src:
        channels, width, rate = src.getnchannels(), src.getsampwidth(), src.getframerate()
        raw = src.readframes(src.getnframes())
    if width != 2:
        raise ValueError(f"{path}: {width * 8}-bit WAV, 16-bit expected")
    count = len(raw) // 2
    samples = array.array("h")
    samples.frombytes(raw[: count * 2])
    if sys.byteorder == "big":
        samples.byteswap()
    if channels == 1:
        return rate, list(samples)
    return rate, [sum(samples[i : i + channels]) // channels for i in range(0, len(samples) - channels + 1, channels)]


def tone(freq: float, seconds: float, rate: int, amplitude: float = 0.5, phase: float = 0.0) -> list[int]:
    """A sine, `amplitude` of full scale."""
    count = round(seconds * rate)
    step = 2 * math.pi * freq / rate
    peak = amplitude * 32767
    return [round(peak * math.sin(phase + step * i)) for i in range(count)]


def silence(seconds: float, rate: int) -> list[int]:
    return [0] * round(seconds * rate)


def tone_bursts(freq: float, burst_s: float, gap_s: float, count: int, rate: int,
                amplitude: float = 0.5, lead_s: float = 0.0) -> list[int]:
    """`count` bursts of a tone, each followed by `gap_s` of silence, after `lead_s` of silence."""
    out = silence(lead_s, rate)
    for _ in range(count):
        out += tone(freq, burst_s, rate, amplitude)
        out += silence(gap_s, rate)
    return out
