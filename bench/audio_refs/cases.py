"""The cases of AUD1: one FFmpeg audio encoder at one sample rate and channel count, pushed to a reference server.

A case id is stable (the fixtures are named by it): `<codec>-<rate>-<channels>` for the PCM family and G.711,
`<codec>-<bit rate>` for the ADPCM ones. FFmpeg's RTP muxer is what a camera's firmware is stood in for by; what
it writes for each encoder is the measured part (docs/COMPATIBILITY.md, 'Telephony and PCM codecs').
"""

from __future__ import annotations

from dataclasses import dataclass

from .signal import RATES


@dataclass(frozen=True)
class Case:
    id: str
    #: FFmpeg encoder (`-c:a`).
    encoder: str
    #: Sample rate and channel count of the encoded stream (also those of the source file).
    rate: int
    channels: int
    #: Extra encoder arguments (`-b:a 32k`).
    extra: tuple[str, ...] = ()
    #: Width of the source samples the encoder reads: 16, or 24 for the encoders that keep 24 bits.
    source_bits: int = 16
    #: The family the results are grouped by.
    family: str = ""
    #: The RTP packet size FFmpeg is asked for (`-pkt_size`, header included): the 20 ms packets a camera sends,
    #: where FFmpeg's default fills 1472 bytes (half a second of G.726).
    pkt_size: int | None = None

    def encode_args(self) -> list[str]:
        packets = ["-pkt_size", str(self.pkt_size)] if self.pkt_size else []
        return ["-c:a", self.encoder, "-ar", str(self.rate), "-ac", str(self.channels), *self.extra, *packets]


def _pcm(encoder: str, tag: str, bits: int) -> list[Case]:
    return [
        Case(f"{tag}-{rate}-{channels}", encoder, rate, channels, source_bits=bits, family=tag)
        for rate in RATES
        for channels in (1, 2)
    ]


def all_cases() -> list[Case]:
    cases: list[Case] = [
        Case("g722-16000-1", "g722", 16000, 1, family="g722"),
        Case("pcma-8000-1", "pcm_alaw", 8000, 1, family="g711"),
        Case("pcmu-8000-1", "pcm_mulaw", 8000, 1, family="g711"),
    ]
    for kbit in (16, 24, 32, 40):
        cases.append(Case(f"g726-{kbit}", "g726", 8000, 1, ("-b:a", f"{kbit}k"), family="g726"))
        cases.append(Case(f"g726le-{kbit}", "g726le", 8000, 1, ("-b:a", f"{kbit}k"), family="g726"))
    cases += _pcm("pcm_s16be", "l16", 16)
    cases += _pcm("pcm_s24be", "l24", 24)
    cases += _pcm("pcm_s16le", "s16le", 16)
    cases += _pcm("pcm_u8", "u8", 16)
    # What a camera's firmware sends: 20 ms of sound in a packet (FFmpeg's default is whole kilobytes)
    for kbit in (16, 24, 32, 40):
        for tag, enc in (("g726", "g726"), ("g726le", "g726le")):
            cases.append(Case(f"{tag}-{kbit}-20ms", enc, 8000, 1, ("-b:a", f"{kbit}k"), family="g726",
                              pkt_size=12 + kbit * 20 // 8))
    cases += [
        Case("l16-8000-1-20ms", "pcm_s16be", 8000, 1, family="l16", pkt_size=12 + 320),
        Case("l24-16000-1-20ms", "pcm_s24be", 16000, 1, source_bits=24, family="l24", pkt_size=12 + 960),
        Case("s16le-16000-1-20ms", "pcm_s16le", 16000, 1, family="s16le", pkt_size=12 + 640),
        Case("u8-8000-1-20ms", "pcm_u8", 8000, 1, family="u8", pkt_size=12 + 160),
    ]
    cases += [
        Case("speex-8000-1", "libspeex", 8000, 1, family="other"),
        Case("speex-16000-1", "libspeex", 16000, 1, family="other"),
        Case("amrnb-8000-1", "libopencore_amrnb", 8000, 1, family="other"),
        Case("vorbis-48000-2", "libvorbis", 48000, 2, family="other"),
    ]
    ids = [c.id for c in cases]
    if len(ids) != len(set(ids)):
        raise ValueError("duplicate case id")
    return cases


def by_id(case_id: str) -> Case:
    for case in all_cases():
        if case.id == case_id:
            return case
    raise KeyError(case_id)


#: Cases whose fixtures hold the whole two seconds at the cost of a few kilobytes each; the high-rate PCM ones are
#: cut shorter (run.py) so that the repository does not carry megabytes of the same sine.
def is_heavy(case: Case) -> bool:
    return case.family in ("l16", "l24", "s16le", "u8") and case.rate * case.channels * max(1, case.source_bits // 8) > 32000
