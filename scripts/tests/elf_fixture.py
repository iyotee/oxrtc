"""A minimal ELF little-endian file (ELF64, or ELF32 with wide=False) with the
parts release_elf.py reads: a program interpreter, loadable segments,
DT_NEEDED entries and a GNU version-needs section."""

from __future__ import annotations

import struct

SHT_STRTAB = 3
SHT_DYNAMIC = 6
SHT_GNU_VERNEED = 0x6FFFFFFE
SHT_ARM_ATTRIBUTES = 0x70000003
# What cargo-zigbuild's and GNU ld's AArch64 binaries carry: 64 KiB.
ALIGNED = [(0, 0, 0x10000), (0x23C240, 0x24C240, 0x10000)]


def arm_attributes(cpu_arch: int) -> bytes:
    """A `.ARM.attributes` section as GNU ld and zig write it: the CPU name
    (a string), Tag_CPU_arch, Tag_ARM_ISA_use and Tag_FP_arch."""
    body = b"\x05" + b"generic\0" + bytes([6, cpu_arch, 8, 1, 10, 3])
    file_list = b"\x01" + struct.pack("<I", 1 + 4 + len(body)) + body
    vendor = b"aeabi\0"
    subsection = struct.pack("<I", 4 + len(vendor) + len(file_list)) + vendor + file_list
    return b"A" + subsection


def make_elf(
    machine: int,
    interpreter: str | None,
    needed: list[str],
    versions: dict[str, list[str]],
    loads: list[tuple[int, int, int]] | None = None,
    wide: bool = True,
    arm_arch: int | None = None,
) -> bytes:
    loads = ALIGNED if loads is None else loads
    strings = bytearray(b"\0")
    offsets: dict[str, int] = {}

    def string(text: str) -> int:
        if text not in offsets:
            offsets[text] = len(strings)
            strings.extend(text.encode() + b"\0")
        return offsets[text]

    dyn = "<qQ" if wide else "<iI"
    dynamic = b"".join(struct.pack(dyn, 1, string(name)) for name in needed) + struct.pack(dyn, 0, 0)
    verneed = bytearray()
    libraries = list(versions.items())
    for index, (library, names) in enumerate(libraries):
        last = index == len(libraries) - 1
        entry_size = 16 + 16 * len(names)
        verneed += struct.pack("<HHIII", 1, len(names), string(library), 16, 0 if last else entry_size)
        for position, name in enumerate(names):
            following = 0 if position == len(names) - 1 else 16
            verneed += struct.pack("<IHHII", 0, 0, 0, string(name), following)

    attributes = arm_attributes(arm_arch) if arm_arch is not None else b""
    header_size, phdr_size, shdr_size = (64, 56, 64) if wide else (52, 32, 40)
    phnum = (1 if interpreter is not None else 0) + len(loads)
    cursor = header_size + phnum * phdr_size
    interp = (interpreter.encode() + b"\0") if interpreter is not None else b""
    interp_offset = cursor
    cursor += len(interp)
    strings_offset = cursor
    cursor += len(strings)
    dynamic_offset = cursor
    cursor += len(dynamic)
    verneed_offset = cursor
    cursor += len(verneed)
    attributes_offset = cursor
    cursor += len(attributes)
    shoff = cursor

    def section(sh_type: int, offset: int, size: int, link: int, info: int, align: int, entsize: int) -> bytes:
        if wide:
            return struct.pack("<IIQQQQIIQQ", 0, sh_type, 0, 0, offset, size, link, info, align, entsize)
        return struct.pack("<IIIIIIIIII", 0, sh_type, 0, 0, offset, size, link, info, align, entsize)

    sections = [
        section(0, 0, 0, 0, 0, 0, 0),
        section(SHT_STRTAB, strings_offset, len(strings), 0, 0, 1, 0),
        section(SHT_DYNAMIC, dynamic_offset, len(dynamic), 1, 0, 8 if wide else 4, 16 if wide else 8),
    ]
    if attributes:
        sections.append(section(SHT_ARM_ATTRIBUTES, attributes_offset, len(attributes), 0, 0, 1, 0))
    if libraries:
        sections.append(section(SHT_GNU_VERNEED, verneed_offset, len(verneed), 1, len(libraries), 4, 0))
    if wide:
        ident = b"\x7fELF" + bytes([2, 1, 1]) + bytes(9)
        header = struct.pack(
            "<16sHHIQQQIHHHHHH", ident, 3, machine, 1, 0, header_size, shoff, 0,
            header_size, phdr_size, phnum, shdr_size, len(sections), 0,
        )
        program = struct.pack("<IIQQQQQQ", 3, 4, interp_offset, 0, 0, len(interp), len(interp), 1) if interp else b""
        program += b"".join(struct.pack("<IIQQQQQQ", 1, 5, offset, address, address, 0, 0, align) for offset, address, align in loads)
    else:
        ident = b"\x7fELF" + bytes([1, 1, 1]) + bytes(9)
        header = struct.pack(
            "<16sHHIIIIIHHHHHH", ident, 3, machine, 1, 0, header_size, shoff, 0,
            header_size, phdr_size, phnum, shdr_size, len(sections), 0,
        )
        program = struct.pack("<IIIIIIII", 3, interp_offset, 0, 0, len(interp), len(interp), 4, 1) if interp else b""
        program += b"".join(struct.pack("<IIIIIIII", 1, offset, address, address, 0, 0, 5, align) for offset, address, align in loads)
    return header + program + interp + bytes(strings) + dynamic + bytes(verneed) + attributes + b"".join(sections)
