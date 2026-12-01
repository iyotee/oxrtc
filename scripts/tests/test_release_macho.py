"""release_macho.py: what the macOS binary asks of the system, read from its
Mach-O headers.

Run: python -m unittest discover -s scripts/tests   (from the repository root)
"""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import release_macho  # noqa: E402
from macho_fixture import make_macho  # noqa: E402

SYSTEM = ["/usr/lib/libSystem.B.dylib", "/usr/lib/libiconv.2.dylib", "/System/Library/Frameworks/Security.framework/Versions/A/Security"]


class Parse(unittest.TestCase):
    def test_the_cpu_the_libraries_and_the_floor_are_read(self):
        info = release_macho.parse(make_macho(release_macho.CPU_TYPE_ARM64, SYSTEM, (11, 0)))
        self.assertEqual(info.cpu, release_macho.CPU_TYPE_ARM64)
        self.assertEqual(info.libraries, SYSTEM)
        self.assertEqual(info.minimum_os, (11, 0))
        self.assertEqual(info.foreign_libraries(), [])

    def test_the_older_version_command_is_read_too(self):
        info = release_macho.parse(make_macho(release_macho.CPU_TYPE_X86_64, SYSTEM[:1], (10, 12), legacy=True))
        self.assertEqual(info.minimum_os, (10, 12))

    def test_a_library_outside_the_system_is_named(self):
        info = release_macho.parse(make_macho(release_macho.CPU_TYPE_ARM64, SYSTEM[:1] + ["/opt/homebrew/lib/libopus.0.dylib", "@rpath/x.dylib"]))
        self.assertEqual(info.foreign_libraries(), ["/opt/homebrew/lib/libopus.0.dylib", "@rpath/x.dylib"])

    def test_no_floor_is_none(self):
        self.assertIsNone(release_macho.parse(make_macho(release_macho.CPU_TYPE_ARM64, SYSTEM[:1], None)).minimum_os)


class Malformed(unittest.TestCase):
    def test_not_a_thin_64_bit_macho_is_refused(self):
        data = make_macho(release_macho.CPU_TYPE_ARM64, SYSTEM)
        for bad in (b"", b"\x7fELF" + data[4:], b"\xca\xfe\xba\xbe" + data[4:], data[:20]):
            with self.assertRaises(release_macho.MachoError):
                release_macho.parse(bad)

    def test_every_truncation_is_a_macho_error_never_a_crash(self):
        data = make_macho(release_macho.CPU_TYPE_ARM64, SYSTEM)
        for length in range(len(data)):
            try:
                release_macho.parse(data[:length])
            except release_macho.MachoError:
                pass

    def test_corrupt_bytes_are_a_macho_error_never_a_crash(self):
        data = make_macho(release_macho.CPU_TYPE_ARM64, SYSTEM)
        for position in range(len(data)):
            corrupt = bytearray(data)
            corrupt[position] ^= 0xFF
            try:
                release_macho.parse(bytes(corrupt))
            except release_macho.MachoError:
                pass


if __name__ == "__main__":
    unittest.main()
