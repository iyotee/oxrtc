"""A talk's packets to a WAV file.

G.711 and L16 are decoded here, in Python, packet by packet; AAC (RFC 3640
access units re-framed as ADTS), Opus (packets in an Ogg file written here,
RFC 7845) and G.726 go through FFmpeg. A gap of lost packets becomes silence
where the RTP timestamps say how long it was; duplicates are dropped; packets
come out in sequence order, not in arrival order (the analysis reads arrival
order from the packets themselves).
"""

from __future__ import annotations

import subprocess
import tempfile
from pathlib import Path

import audio
from cams.speaker_capture import Packet, Talk
from cams.speaker_formats import AAC_RATES, Format

MAX_GAP_S = 5.0  # a larger hole in the timestamps is not filled: it is not a gap of loss


def ordered(packets: list[Packet]) -> list[Packet]:
    """The packets in sequence order (16-bit wrap followed), duplicates removed."""
    if not packets:
        return []
    base = packets[0].seq
    seen: dict[int, Packet] = {}
    for p in packets:
        rel = (p.seq - base + 0x8000) % 0x10000 - 0x8000  # signed distance from the first packet
        seen.setdefault(rel, p)
    return [seen[k] for k in sorted(seen)]


def pcm_samples(talk: Talk, fmt: Format, fill_gaps: bool = True) -> list[int]:
    """The decoded samples of a PCM talk (G.711, L16)."""
    decode = {"PCMA": audio.alaw_decode, "PCMU": audio.ulaw_decode, "L16": audio.l16_decode}[fmt.encoding]
    packets = [p for p in ordered(talk.packets) if p.pt == fmt.pt]
    out: list[int] = []
    prev: Packet | None = None
    for p in packets:
        samples = decode(p.payload)
        if fill_gaps and prev is not None:
            expected = len(prev.payload) // fmt.sample_bytes
            gap = ((p.ts - prev.ts) & 0xFFFFFFFF) - expected
            if 0 < gap <= MAX_GAP_S * fmt.rate and p.ts != prev.ts:
                out += [0] * gap
        out += samples
        prev = p
    return out


def aac_units(packets: list[Packet]) -> list[bytes]:
    """The access units of RFC 3640 AAC-hbr packets (13-bit size, 3-bit index headers), fragments joined."""
    units: list[bytes] = []
    pending = b""
    for p in ordered(packets):
        data = p.payload
        if len(data) < 2:
            continue
        headers_bits = int.from_bytes(data[:2], "big")
        count = headers_bits // 16
        offset = 2 + 2 * count
        if len(data) < offset:
            continue
        sizes = [int.from_bytes(data[2 + 2 * i : 4 + 2 * i], "big") >> 3 for i in range(count)]
        for size in sizes:
            chunk = data[offset : offset + size]
            offset += len(chunk)
            if len(chunk) < size or pending:  # a fragment: the header repeats the whole unit's size
                pending += chunk
                if len(pending) >= size:
                    units.append(pending[:size])
                    pending = b""
                continue
            units.append(chunk)
    return units


def adts(units: list[bytes], rate: int, channels: int = 1) -> bytes:
    """AAC-LC access units with ADTS headers, for FFmpeg's `-f aac`."""
    freq = AAC_RATES.index(rate)
    out = bytearray()
    for unit in units:
        length = len(unit) + 7
        out += bytes((0xFF, 0xF1, (1 << 6) | (freq << 2) | (channels >> 2), ((channels & 3) << 6) | (length >> 11),
                      (length >> 3) & 0xFF, ((length & 7) << 5) | 0x1F, 0xFC)) + unit
    return bytes(out)


_OGG_CRC: list[int] = []


def _ogg_crc(data: bytes) -> int:
    if not _OGG_CRC:
        for i in range(256):
            r = i << 24
            for _ in range(8):
                r = ((r << 1) ^ 0x04C11DB7) if r & 0x80000000 else (r << 1)
            _OGG_CRC.append(r & 0xFFFFFFFF)
    crc = 0
    for b in data:
        crc = ((crc << 8) & 0xFFFFFFFF) ^ _OGG_CRC[((crc >> 24) ^ b) & 0xFF]
    return crc


def opus_duration(packet: bytes) -> int:
    """Samples at 48 kHz in an Opus packet (RFC 6716 section 3.1)."""
    if not packet:
        return 0
    toc = packet[0]
    config = toc >> 3
    if config < 12:
        size = (480, 960, 1920, 2880)[config % 4]
    elif config < 16:
        size = (480, 960)[config % 2]
    else:
        size = (120, 240, 480, 960)[config % 4]
    code = toc & 3
    frames = 1 if code == 0 else 2 if code in (1, 2) else (packet[1] & 0x3F if len(packet) > 1 else 0)
    return size * frames


def _ogg_page(serial: int, seq: int, granule: int, flags: int, packet: bytes) -> bytes:
    # one packet per page, at most 255 segments: a packet over 65 KB is not an Opus packet
    lacing = [255] * (len(packet) // 255) + [len(packet) % 255]
    header = (b"OggS" + bytes((0, flags)) + granule.to_bytes(8, "little", signed=False) + serial.to_bytes(4, "little")
              + seq.to_bytes(4, "little") + b"\0\0\0\0" + bytes((len(lacing),)) + bytes(lacing))
    page = header + packet
    crc = _ogg_crc(page).to_bytes(4, "little")
    return page[:22] + crc + page[26:]


def ogg_opus(packets: list[bytes], channels: int = 1) -> bytes:
    """An Ogg Opus file (RFC 7845) holding the packets as they are."""
    head = (b"OpusHead" + bytes((1, channels)) + (312).to_bytes(2, "little") + (48000).to_bytes(4, "little")
            + (0).to_bytes(2, "little") + bytes((0,)))
    tags = b"OpusTags" + (6).to_bytes(4, "little") + b"oxrtc" + b"x" + (0).to_bytes(4, "little")
    out = bytearray(_ogg_page(1, 0, 0, 2, head) + _ogg_page(1, 1, 0, 0, tags))
    granule = 312
    for i, packet in enumerate(packets):
        granule += opus_duration(packet)
        last = i == len(packets) - 1
        out += _ogg_page(1, 2 + i, granule, 4 if last else 0, packet)
    return bytes(out)


def ffmpeg_wav(ffmpeg: str, source: Path, out: Path, input_args: list[str], rate: int) -> None:
    argv = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *input_args, "-i", str(source), "-ac", "1", "-ar", str(rate),
            "-c:a", "pcm_s16le", str(out)]
    done = subprocess.run(argv, capture_output=True, timeout=120, check=False)  # noqa: S603 - argument vector
    if done.returncode != 0:
        raise RuntimeError(f"ffmpeg could not decode the talk: {done.stderr.decode('utf-8', 'replace')[-300:]}")


def chosen_format(talk: Talk) -> Format | None:
    """The format the client sent: the payload type most of the talk's packets carry, among the offered ones."""
    offered = [Format(**d) for d in talk.format.get("offered", [])]
    counts: dict[int, int] = {}
    for p in talk.packets:
        counts[p.pt] = counts.get(p.pt, 0) + 1
    for pt in sorted(counts, key=counts.get, reverse=True):
        for fmt in offered:
            if fmt.pt == pt:
                return fmt
    return None


def render(talk: Talk, fmt: Format, out: Path, ffmpeg: str | None) -> dict:
    """Write `out` (a 16-bit mono WAV) and say what it holds: `{"rate", "samples", "seconds", "decoder"}`."""
    packets = [p for p in talk.packets if p.pt == fmt.pt]
    if fmt.is_pcm:
        samples = pcm_samples(talk, fmt)
        audio.write_wav(out, samples, fmt.rate)
        return {"rate": fmt.rate, "samples": len(samples), "seconds": len(samples) / fmt.rate, "decoder": "python"}
    if ffmpeg is None:
        raise RuntimeError(f"{fmt.name} needs FFmpeg (OXRTC_FFMPEG)")
    rate = 16000 if fmt.name.startswith("aac") else fmt.rate
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(tmp) / "talk.bin"
        if fmt.name.startswith("aac"):
            source.write_bytes(adts(aac_units(packets), fmt.rate))
            args = ["-f", "aac"]
        elif fmt.name == "opus":
            source.write_bytes(ogg_opus([p.payload for p in ordered(packets)]))
            args, rate = ["-f", "ogg"], 48000
        elif fmt.name == "g726":
            source.write_bytes(b"".join(p.payload for p in ordered(packets)))
            args = ["-f", "g726", "-code_size", "4", "-ar", "8000", "-ac", "1"]
        else:
            raise RuntimeError(f"no decoder for {fmt.name}")
        ffmpeg_wav(ffmpeg, source, out, args, rate)
    rate_out, samples = audio.read_wav(out)
    return {"rate": rate_out, "samples": len(samples), "seconds": len(samples) / rate_out, "decoder": "ffmpeg"}
