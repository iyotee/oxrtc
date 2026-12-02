"""What a Linux release binary asks of the system that runs it, read from its
ELF headers: the machine, the program interpreter, the shared libraries and
the highest glibc symbol version.

A cross-built binary cannot be run on the build machine, so this is how
release_local.py checks that it is the architecture it claims to be and that
it starts on the oldest glibc the release promises (2.35: Ubuntu 22.04, and so
Debian 12 / Raspberry Pi OS Bookworm). ELF64 and ELF32 little-endian are read:
the Linux targets are x86-64 and AArch64 (64-bit) and ARMv7 and ARMv6 (32-bit).
"""

from __future__ import annotations

import re
import struct
from dataclasses import dataclass, field
from pathlib import Path

EM_386 = 3
EM_X86_64 = 62
EM_AARCH64 = 183
EM_ARM = 40
# Tag_CPU_arch of the ARM build attributes (ARM IHI 0045): the architecture a
# 32-bit ARM binary may be run on, which the *newest* object linked into it sets.
ARM_V6 = 6
ARM_V6K = 9
ARM_V7 = 10

_PT_LOAD = 1
_PT_INTERP = 3
_SHT_DYNAMIC = 6
_SHT_GNU_VERNEED = 0x6FFFFFFE
_DT_NULL = 0
_DT_NEEDED = 1
_SHT_ARM_ATTRIBUTES = 0x70000003
_TAG_FILE = 1
_TAG_CPU_ARCH = 6
# The attributes whose value is a string, not a number (the rest below 32 and
# the even ones from 32 up are numbers, ARM IHI 0045 "Build Attributes").
_STRING_TAGS = {4, 5, 32, 65, 67}
# Bounds against a malformed file: a release binary has a few dozen of each.
_MAX_ENTRIES = 65536


class ElfError(ValueError):
    """The file is not an ELF little-endian executable this module reads."""


@dataclass
class ElfInfo:
    machine: int
    interpreter: str | None
    needed: list[str] = field(default_factory=list)
    # Versions required from each library: {"libc.so.6": {"GLIBC_2.34", ...}}.
    versions: dict[str, set[str]] = field(default_factory=dict)
    # The loadable segments: (file offset, virtual address, alignment).
    loads: list[tuple[int, int, int]] = field(default_factory=list)
    # The numeric file-level ARM build attributes (tag -> value); empty off ARM.
    arm: dict[int, int] = field(default_factory=dict)

    def arm_cpu_arch(self) -> int | None:
        """Tag_CPU_arch: 10 for ARMv7, 6 to 9 for ARMv6 and its extensions."""
        return self.arm.get(_TAG_CPU_ARCH)

    def misaligned(self, page: int) -> list[tuple[int, int, int]]:
        """The segments a kernel with `page`-byte pages cannot map: aligned
        below the page, or offset and address not congruent modulo it."""
        return [load for load in self.loads if load[2] < page or (load[0] - load[1]) % page != 0]

    def max_glibc(self) -> tuple[int, ...] | None:
        """The highest GLIBC_x.y[.z] symbol version required, if any."""
        found = [
            parsed
            for names in self.versions.values()
            for name in names
            if (parsed := glibc_version(name)) is not None
        ]
        return max(found) if found else None


def glibc_version(name: str) -> tuple[int, ...] | None:
    """`GLIBC_2.34` -> (2, 34); anything else (GLIBC_PRIVATE, GCC_3.0) -> None."""
    match = re.fullmatch(r"GLIBC_(\d+(?:\.\d+)+)", name)
    return tuple(int(part) for part in match.group(1).split(".")) if match else None


def _uleb(data: bytes, position: int) -> tuple[int, int]:
    value = shift = 0
    while True:
        if position >= len(data) or shift > 63:
            raise ElfError("truncated ULEB128")
        byte = data[position]
        position += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if byte & 0x80 == 0:
            return value, position


def arm_attributes(blob: bytes) -> dict[int, int]:
    """The numeric file attributes of a `.ARM.attributes` section: a version
    byte (`A`), then vendor subsections, the `aeabi` one holding file, section
    and symbol attribute lists."""
    found: dict[int, int] = {}
    if not blob or blob[0:1] != b"A":
        return found
    position = 1
    for _ in range(_MAX_ENTRIES):
        if position >= len(blob):
            break
        (length,) = _unpack("<I", blob, position)
        end = position + length
        if length < 5 or end > len(blob):
            raise ElfError("ARM attributes subsection outside its section")
        vendor_end = blob.find(b"\0", position + 4, end)
        if vendor_end < 0:
            raise ElfError("unterminated ARM attributes vendor")
        if blob[position + 4 : vendor_end] == b"aeabi":
            cursor = vendor_end + 1
            while cursor < end:
                start = cursor
                tag, cursor = _uleb(blob, cursor)
                (size,) = _unpack("<I", blob, cursor)
                # The size counts the tag byte and itself, as well as the list.
                list_end = min(max(start + size, cursor + 4), end)
                cursor += 4
                while cursor < list_end:
                    attribute, cursor = _uleb(blob, cursor)
                    if attribute in _STRING_TAGS or (attribute >= 32 and attribute % 2 == 1):
                        stop = blob.find(b"\0", cursor, list_end)
                        if stop < 0:
                            raise ElfError("unterminated ARM attribute string")
                        cursor = stop + 1
                    else:
                        value, cursor = _uleb(blob, cursor)
                        if tag == _TAG_FILE:
                            found[attribute] = value
                cursor = list_end
        position = end
    return found


def _unpack(fmt: str, data: bytes, offset: int) -> tuple:
    size = struct.calcsize(fmt)
    if offset < 0 or offset + size > len(data):
        raise ElfError(f"truncated at offset {offset}")
    return struct.unpack_from(fmt, data, offset)


def _string(data: bytes, table: tuple[int, int], index: int) -> str:
    start, size = table
    if index < 0 or index >= size:
        raise ElfError(f"string index {index} outside its table")
    end = data.find(b"\0", start + index, start + size)
    if end < 0:
        raise ElfError("unterminated string")
    return data[start + index : end].decode("utf-8", "replace")


def parse(data: bytes) -> ElfInfo:
    """Read the fields above; raises ElfError on anything malformed."""
    if data[:4] != b"\x7fELF":
        raise ElfError("not an ELF file")
    if data[4:6] not in (b"\x02\x01", b"\x01\x01"):
        raise ElfError("not ELF64 or ELF32 little-endian")
    wide = data[4] == 2
    (machine,) = _unpack("<H", data, 0x12)
    if wide:
        (phoff, shoff) = _unpack("<QQ", data, 0x20)
        (phentsize, phnum, shentsize, shnum) = _unpack("<HHHH", data, 0x36)
    else:
        (phoff, shoff) = _unpack("<II", data, 0x1C)
        (phentsize, phnum, shentsize, shnum) = _unpack("<HHHH", data, 0x2A)

    interpreter = None
    loads = []
    for i in range(min(phnum, _MAX_ENTRIES)):
        if wide:
            p_type, _flags, p_offset, p_vaddr, _paddr, p_filesz, _memsz, p_align = _unpack(
                "<IIQQQQQQ", data, phoff + i * phentsize
            )
        else:
            p_type, p_offset, p_vaddr, _paddr, p_filesz, _memsz, _flags, p_align = _unpack(
                "<IIIIIIII", data, phoff + i * phentsize
            )
        if p_type == _PT_LOAD:
            loads.append((p_offset, p_vaddr, p_align))
        if p_type == _PT_INTERP:
            if p_offset + p_filesz > len(data):
                raise ElfError("interpreter outside the file")
            interpreter = data[p_offset : p_offset + p_filesz].rstrip(b"\0").decode("utf-8", "replace")

    sections = []
    for i in range(min(shnum, _MAX_ENTRIES)):
        if wide:
            _name, sh_type, _flags, _addr, sh_offset, sh_size, sh_link, sh_info = _unpack(
                "<IIQQQQII", data, shoff + i * shentsize
            )
        else:
            _name, sh_type, _flags, _addr, sh_offset, sh_size, sh_link, sh_info = _unpack(
                "<IIIIIIII", data, shoff + i * shentsize
            )
        sections.append((sh_type, sh_offset, sh_size, sh_link, sh_info))

    def strtab(link: int) -> tuple[int, int]:
        if link >= len(sections):
            raise ElfError(f"section link {link} outside the table")
        _type, offset, size, _link, _info = sections[link]
        if offset + size > len(data):
            raise ElfError("string table outside the file")
        return (offset, size)

    # A dynamic entry is a tag and a value, each 8 bytes wide in ELF64, 4 in ELF32.
    dynamic_format, dynamic_size = ("<qQ", 16) if wide else ("<iI", 8)
    info = ElfInfo(machine=machine, interpreter=interpreter, loads=loads)
    for sh_type, offset, size, link, count in sections:
        if sh_type == _SHT_DYNAMIC:
            strings = strtab(link)
            for i in range(min(size // dynamic_size, _MAX_ENTRIES)):
                tag, value = _unpack(dynamic_format, data, offset + i * dynamic_size)
                if tag == _DT_NULL:
                    break
                if tag == _DT_NEEDED:
                    info.needed.append(_string(data, strings, value))
        elif sh_type == _SHT_ARM_ATTRIBUTES:
            if offset + size > len(data):
                raise ElfError("ARM attributes outside the file")
            info.arm = arm_attributes(data[offset : offset + size])
        elif sh_type == _SHT_GNU_VERNEED:
            strings = strtab(link)
            entry = offset
            for _ in range(min(count, _MAX_ENTRIES)):
                _version, aux_count, file_name, aux, next_entry = _unpack("<HHIII", data, entry)
                names = info.versions.setdefault(_string(data, strings, file_name), set())
                aux_entry = entry + aux
                for _ in range(min(aux_count, _MAX_ENTRIES)):
                    _hash, _flags, _other, name, aux_next = _unpack("<IHHII", data, aux_entry)
                    names.add(_string(data, strings, name))
                    if aux_next == 0:
                        break
                    aux_entry += aux_next
                if next_entry == 0:
                    break
                entry += next_entry
    return info


def read(path: Path) -> ElfInfo:
    return parse(path.read_bytes())
