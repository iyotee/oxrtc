"""A minimal thin 64-bit Mach-O with the parts release_macho.py reads: the CPU,
dylib commands and a build version."""

from __future__ import annotations

import struct

MH_MAGIC_64 = 0xFEEDFACF


def _padded(text: str) -> bytes:
    raw = text.encode() + b"\0"
    return raw + bytes(-len(raw) % 8)


def make_macho(cpu: int, libraries: list[str], minimum: tuple[int, int] | None = (11, 0), legacy: bool = False) -> bytes:
    commands = b""
    count = 0
    for name in libraries:
        body = struct.pack("<IIII", 24, 0, 0x10000, 0x10000) + _padded(name)
        commands += struct.pack("<II", 0x0C, 8 + len(body)) + body
        count += 1
    if minimum is not None:
        packed = (minimum[0] << 16) | (minimum[1] << 8)
        if legacy:
            commands += struct.pack("<IIII", 0x24, 16, packed, 0)
        else:
            commands += struct.pack("<IIIIII", 0x32, 24, 1, packed, packed, 0)
        count += 1
    header = struct.pack("<IiiIIIII", MH_MAGIC_64, cpu, 0, 2, count, len(commands), 0, 0)
    return header + commands
