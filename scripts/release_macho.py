"""What a macOS release binary asks of the system that runs it, read from its
Mach-O headers: the CPU, the dynamic libraries it loads and the oldest macOS it
runs on.

release_local.py refuses a binary that loads a library of this machine rather
than of the system (a Homebrew path, a build directory) or one that needs a
newer macOS than the floor it builds for. Only thin 64-bit little-endian files
are read: what rustc links for aarch64-apple-darwin and x86_64-apple-darwin.
"""

from __future__ import annotations

import struct
from dataclasses import dataclass, field
from pathlib import Path

MH_MAGIC_64 = 0xFEEDFACF
CPU_TYPE_X86_64 = 0x01000007
CPU_TYPE_ARM64 = 0x0100000C

_LC_REQ_DYLD = 0x80000000
_DYLIB_COMMANDS = {0x0C, 0x18 | _LC_REQ_DYLD, 0x1F | _LC_REQ_DYLD, 0x23 | _LC_REQ_DYLD}  # LOAD, WEAK, REEXPORT, UPWARD
_LC_VERSION_MIN_MACOSX = 0x24
_LC_BUILD_VERSION = 0x32
_PLATFORM_MACOS = 1
# Bounds against a malformed file: a release binary has a few dozen commands.
_MAX_COMMANDS = 4096
_MAX_NAME = 1024


class MachoError(ValueError):
    """The file is not a thin 64-bit Mach-O this module reads."""


@dataclass
class MachoInfo:
    cpu: int
    libraries: list[str] = field(default_factory=list)
    # The oldest macOS the binary runs on, (major, minor), when it says.
    minimum_os: tuple[int, int] | None = None

    def foreign_libraries(self) -> list[str]:
        """The libraries that are not the system's (/usr/lib, /System/Library), sorted."""
        return sorted(name for name in self.libraries if not name.startswith(("/usr/lib/", "/System/Library/")))


def _unpack(fmt: str, data: bytes, offset: int) -> tuple:
    size = struct.calcsize(fmt)
    if offset < 0 or offset + size > len(data):
        raise MachoError(f"truncated at offset {offset}")
    return struct.unpack_from(fmt, data, offset)


def _version(packed: int) -> tuple[int, int]:
    return (packed >> 16, (packed >> 8) & 0xFF)


def parse(data: bytes) -> MachoInfo:
    """Read the fields above; raises MachoError on anything malformed."""
    magic, cpu, _subtype, _filetype, count, size, _flags, _reserved = _unpack("<IiiIIIII", data, 0)
    if magic != MH_MAGIC_64:
        raise MachoError(f"not a thin 64-bit little-endian Mach-O (magic {magic:#x})")
    info = MachoInfo(cpu=cpu & 0xFFFFFFFF)
    position = 32
    end = position + size
    if end > len(data):
        raise MachoError("load commands outside the file")
    for _ in range(min(count, _MAX_COMMANDS)):
        command, length = _unpack("<II", data, position)
        if length < 8 or position + length > end:
            raise MachoError(f"load command of {length} bytes at {position}")
        if command in _DYLIB_COMMANDS:
            (name_at,) = _unpack("<I", data, position + 8)
            start = position + name_at
            stop = data.find(b"\0", start, min(position + length, start + _MAX_NAME))
            if name_at < 24 or stop < 0:
                raise MachoError("a library name that is not inside its command")
            info.libraries.append(data[start:stop].decode("utf-8", "replace"))
        elif command == _LC_BUILD_VERSION:
            platform, minimum, _sdk, _tools = _unpack("<IIII", data, position + 8)
            if platform == _PLATFORM_MACOS:
                info.minimum_os = _version(minimum)
        elif command == _LC_VERSION_MIN_MACOSX:
            info.minimum_os = _version(_unpack("<I", data, position + 8)[0])
        position += length
    return info


def read(path: Path) -> MachoInfo:
    return parse(path.read_bytes())
