"""A KLV metadata track (SMPTE ST 336) in MPEG-TS, written from the specifications, no FFmpeg.

FFmpeg 8.0.1 has no way to make a data stream out of a file (`-f data` is an output), so the
bench's KLV fixtures (MPG1) come from here:

- `uas_packet(ts_us, n)`: one SMPTE ST 0601 (UAS datalink) local set inside its ST 336 packet: the
  16-byte universal label `06 0E 2B 34 02 0B 01 01 0E 01 03 01 01 00 00 00`, a BER length, the items
  precision time stamp (tag 2, 8 bytes, microseconds since the epoch), mission id (tag 3), platform
  heading (tag 5, 2 bytes), sensor latitude (tag 13, 4 bytes) and the checksum (tag 1, 2 bytes, last).
- `checksum(packet_without_checksum_value)` and `valid_checksum(packet)`: the ST 0601 running 16-bit
  sum (each byte added at the high or low half alternately), the one MediaMTX does not check.
- `parse_packets(buffer)`: a scan for whole ST 336 packets (key prefix `06 0E 2B 34`, BER short and
  long form), as the production parser of MPG2 will do; used by the bench to read what a server relays.
- `build_ts(...)`: an MPEG-TS holding PAT, PMT and one KLV elementary stream (stream type 0x06 with the
  `KLVA` registration descriptor, PES stream_id 0xBD, a PTS on each unit) or, with `synchronous`, the
  metadata form of ST 1402 (stream type 0x15, PES stream_id 0xFC, metadata descriptor). A video can
  be added by FFmpeg afterwards: `ffmpeg -i video -i klv.ts -map 0 -map 1 -c copy -f mpegts out.ts`.

    python bench/cams/klv_ts.py out.ts --seconds 4 --rate 10 [--synchronous]
"""

from __future__ import annotations

import argparse
import struct
import zlib
from collections.abc import Iterator
from pathlib import Path

UAS_KEY = bytes.fromhex("060e2b34020b01010e01030101000000")
KEY_PREFIX = bytes.fromhex("060e2b34")
MAX_VALUE = 64 * 1024
TS_PACKET = 188
PMT_PID = 0x1000
KLV_PID = 0x101


def ber_length(n: int) -> bytes:
    """BER length: short form below 128, else 0x80 | byte count and the big-endian value."""
    if n < 0x80:
        return bytes([n])
    body = n.to_bytes((n.bit_length() + 7) // 8, "big")
    return bytes([0x80 | len(body)]) + body


def checksum(data: bytes) -> int:
    """The ST 0601 checksum over `data` (key through the checksum item's length byte)."""
    total = 0
    for i, byte in enumerate(data):
        total += byte << (8 * ((i + 1) % 2))
    return total & 0xFFFF


def _item(tag: int, value: bytes) -> bytes:
    return bytes([tag]) + ber_length(len(value)) + value


def uas_packet(ts_us: int, n: int) -> bytes:
    """One UAS local set; `n` varies the heading and latitude so that no two packets are equal."""
    items = (
        _item(2, struct.pack(">Q", ts_us))
        + _item(3, b"OXRTC MPG1")
        + _item(5, struct.pack(">H", (n * 655) & 0xFFFF))
        + _item(13, struct.pack(">i", 0x1000000 + n * 1000))
    )
    # The checksum item is last: tag 1, length 2; the sum covers everything before its value.
    body_len = len(items) + 4
    head = UAS_KEY + ber_length(body_len) + items + bytes([1, 2])
    return head + struct.pack(">H", checksum(head))


def valid_checksum(packet: bytes) -> bool:
    """True when the packet ends with an ST 0601 checksum item whose value matches."""
    return len(packet) > 4 and packet[-4:-2] == b"\x01\x02" and (
        struct.unpack(">H", packet[-2:])[0] == checksum(packet[:-2])
    )


def parse_packets(buffer: bytes) -> Iterator[bytes]:
    """Whole ST 336 packets found in `buffer` (key prefix, BER length within 4 bytes, value <= 64 KiB)."""
    pos = 0
    while pos + 17 <= len(buffer):
        if buffer[pos:pos + 4] != KEY_PREFIX:
            pos += 1
            continue
        first = buffer[pos + 16]
        if first < 0x80:
            size, head = first, 17
        else:
            count = first & 0x7F
            if count == 0 or count > 4 or pos + 17 + count > len(buffer):
                pos += 1
                continue
            size, head = int.from_bytes(buffer[pos + 17:pos + 17 + count], "big"), 17 + count
        end = pos + head + size
        if size > MAX_VALUE or end > len(buffer):
            pos += 1
            continue
        yield buffer[pos:end]
        pos = end


def _mpeg_crc(data: bytes) -> int:
    # MPEG-2 CRC-32 (poly 0x04C11DB7, init all ones, no reflection) via the reflected zlib one is not
    # possible: computed bitwise, the sections are tiny.
    crc = 0xFFFFFFFF
    for byte in data:
        crc ^= byte << 24
        for _ in range(8):
            crc = ((crc << 1) ^ 0x04C11DB7) & 0xFFFFFFFF if crc & 0x80000000 else (crc << 1) & 0xFFFFFFFF
    return crc


def _section(table_id: int, ident: int, body: bytes) -> bytes:
    length = 5 + len(body) + 4
    head = bytes([table_id, 0xB0 | (length >> 8), length & 0xFF]) + struct.pack(">H", ident) + bytes([0xC1, 0, 0])
    section = head + body
    return section + struct.pack(">I", _mpeg_crc(section))


def _ts_packets(pid: int, payload: bytes, counter: list[int], pcr: int | None = None) -> bytes:
    """Cut `payload` (a PSI section or a PES) into 188-byte packets; the last is padded by stuffing
    in its adaptation field; the first carries a PCR when `pcr` (90 kHz ticks) is given."""
    out = bytearray()
    pos, first = 0, True
    while first or pos < len(payload):
        adaptation = bytearray()
        has_af = False
        if first and pcr is not None:
            adaptation = bytearray([0x10]) + ((pcr & ((1 << 33) - 1)) << 15 | 0x7E00).to_bytes(6, "big")
            has_af = True
        room = 184 - ((1 + len(adaptation)) if has_af else 0)
        remaining = len(payload) - pos
        if remaining < room:
            need = room - remaining
            if not has_af:
                has_af = True
                adaptation = bytearray() if need == 1 else bytearray([0x00]) + b"\xff" * (need - 2)
            else:
                adaptation += b"\xff" * need
            chunk = payload[pos:]
        else:
            chunk = payload[pos:pos + room]
        pos += len(chunk)
        flags = 0x30 if has_af else 0x10
        out += bytes([0x47, (0x40 if first else 0) | (pid >> 8), pid & 0xFF, flags | counter[0]])
        if has_af:
            out += bytes([len(adaptation)]) + adaptation
        out += chunk
        counter[0] = (counter[0] + 1) & 15
        first = False
    return bytes(out)


def _pes(stream_id: int, pts: int, payload: bytes) -> bytes:
    p = pts & ((1 << 33) - 1)
    stamp = bytes([
        0x21 | ((p >> 30) & 0x0E), (p >> 22) & 0xFF, 0x01 | ((p >> 14) & 0xFE),
        (p >> 7) & 0xFF, 0x01 | ((p << 1) & 0xFE),
    ])
    body = bytes([0x80, 0x80, len(stamp)]) + stamp + payload
    return b"\x00\x00\x01" + bytes([stream_id]) + struct.pack(">H", len(body)) + body


def build_ts(packets: list[tuple[int, bytes]], synchronous: bool = False) -> bytes:
    """A TS of PAT, PMT and one KLV stream; `packets` is (pts in 90 kHz ticks, KLV bytes) per unit."""
    if synchronous:
        # ST 1402 style: stream type 0x15 with a metadata descriptor (tag 0x26: application format 0xFFFF,
        # identifier KLVA, metadata format 0xFF, identifier 'KLVA' per ISO 13818-1 2.6.58).
        stream_type, stream_id = 0x15, 0xFC
        desc = bytes([0x26, 0x0F]) + struct.pack(">H", 0xFFFF) + b"KLVA" + bytes([0xFF]) + b"KLVA" + bytes([0x0F, 0xFF, 0xFF])
    else:
        stream_type, stream_id = 0x06, 0xBD
        desc = bytes([0x05, 0x04]) + b"KLVA"
    pat = _section(0x00, 1, struct.pack(">HH", 1, 0xE000 | PMT_PID))
    es = bytes([stream_type]) + struct.pack(">H", 0xE000 | KLV_PID) + struct.pack(">H", 0xF000 | len(desc)) + desc
    pmt = _section(0x02, 1, struct.pack(">H", 0xE000 | KLV_PID) + struct.pack(">H", 0xF000) + es)
    c_pat, c_pmt, c_klv = [0], [0], [0]
    out = bytearray()
    out += _ts_packets(0, b"\x00" + pat, c_pat)
    out += _ts_packets(PMT_PID, b"\x00" + pmt, c_pmt)
    for i, (pts, unit) in enumerate(packets):
        if i and i % 25 == 0:  # the tables again every 25 units, as a muxer repeats them
            out += _ts_packets(0, b"\x00" + pat, c_pat) + _ts_packets(PMT_PID, b"\x00" + pmt, c_pmt)
        out += _ts_packets(KLV_PID, _pes(stream_id, pts, unit), c_klv, pcr=pts)
    return bytes(out)


def make_units(seconds: float, rate: int, epoch_us: int = 1_700_000_000_000_000) -> list[tuple[int, bytes]]:
    """`rate` units a second for `seconds`: (PTS ticks starting at one second, packet bytes)."""
    count = int(seconds * rate)
    return [(90_000 + i * 90_000 // rate, uas_packet(epoch_us + i * 1_000_000 // rate, i)) for i in range(count)]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("out", type=Path)
    parser.add_argument("--seconds", type=float, default=4.0)
    parser.add_argument("--rate", type=int, default=10)
    parser.add_argument("--synchronous", action="store_true")
    ns = parser.parse_args()
    ns.out.write_bytes(build_ts(make_units(ns.seconds, ns.rate), ns.synchronous))
    print(ns.out)


if __name__ == "__main__":
    main()
