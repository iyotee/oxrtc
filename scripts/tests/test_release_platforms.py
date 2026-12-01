"""The platforms beside Linux on x86-64 and 64-bit ARM: 32-bit x86 Linux, the
three other Windows machines and the two Macs (release_local.py).

Run: python -m unittest discover -s scripts/tests   (from the repository root)
"""

from __future__ import annotations

import sys
import tempfile
import unittest
import unittest.mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import release_local as release  # noqa: E402
import release_macho  # noqa: E402
from elf_fixture import make_elf  # noqa: E402
from macho_fixture import make_macho  # noqa: E402
from pe_fixture import make_pe  # noqa: E402

GLIBC_OK = {"libc.so.6": ["GLIBC_2.17", "GLIBC_2.34"], "libm.so.6": ["GLIBC_2.29"]}
SYSTEM = ["/usr/lib/libSystem.B.dylib", "/usr/lib/libiconv.2.dylib"]
WINDOWS_HOST = "x86_64-pc-windows-msvc"
LINUX_HOST = "x86_64-unknown-linux-gnu"
MAC_HOST = "aarch64-apple-darwin"


def check(name: str, data: bytes, host: str = LINUX_HOST, file: str = "oxrtc") -> str:
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / file
        path.write_bytes(data)
        return release.check_binary(release.PLATFORMS[name], path, host)


class Linux386(unittest.TestCase):
    def test_an_i386_binary_passes_for_its_loader_and_says_what_was_checked(self):
        line = check("linux-386", make_elf(3, "/lib/ld-linux.so.2", ["libm.so.6", "libc.so.6"], GLIBC_OK, wide=False))
        self.assertIn("ELF machine 3", line)
        self.assertIn("/lib/ld-linux.so.2", line)

    def test_an_x86_64_binary_or_another_loader_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, "machine 62"):
            check("linux-386", make_elf(62, "/lib/ld-linux.so.2", ["libc.so.6"], GLIBC_OK))
        with self.assertRaisesRegex(RuntimeError, "interpreter"):
            check("linux-386", make_elf(3, "/lib64/ld-linux-x86-64.so.2", ["libc.so.6"], GLIBC_OK, wide=False))

    def test_it_is_cross_built_with_zig_and_ships_the_unit_and_oxrtc_exec(self):
        platform = release.PLATFORMS["linux-386"]
        self.assertEqual(release.builder_for(platform, WINDOWS_HOST, "auto"), "zigbuild")
        self.assertEqual(platform.binaries, ("oxrtc", "oxrtc-exec"))
        self.assertTrue(platform.linux)


class FreeBSD(unittest.TestCase):
    LIBRARIES = ["libc.so.7", "libm.so.5", "libthr.so.3", "libgcc_s.so.1"]

    def test_a_binary_of_its_loader_and_the_base_system_s_libraries_passes(self):
        line = check("freebsd-amd64", make_elf(62, "/libexec/ld-elf.so.1", self.LIBRARIES, {}))
        self.assertIn("/libexec/ld-elf.so.1", line)
        self.assertIn("libthr.so.3", line)
        self.assertNotIn("glibc", line)

    def test_a_library_that_is_not_the_base_systems_or_a_linux_loader_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, "libssl"):
            check("freebsd-amd64", make_elf(62, "/libexec/ld-elf.so.1", self.LIBRARIES + ["libssl.so.111"], {}))
        with self.assertRaisesRegex(RuntimeError, "interpreter"):
            check("freebsd-amd64", make_elf(62, "/lib64/ld-linux-x86-64.so.2", self.LIBRARIES, {}))

    def test_it_is_cross_built_with_zig_for_the_bare_target_and_has_no_unit(self):
        platform = release.PLATFORMS["freebsd-amd64"]
        self.assertEqual(release.builder_for(platform, WINDOWS_HOST, "auto"), "zigbuild")
        self.assertTrue(platform.freebsd and not platform.linux and not platform.glibc)
        self.assertEqual(platform.binaries, ("oxrtc",))
        self.assertTrue(release.PLATFORMS["linux-386"].glibc)

    def test_the_arm64_one_is_read_for_its_own_machine(self):
        line = check("freebsd-arm64", make_elf(183, "/libexec/ld-elf.so.1", self.LIBRARIES, {}))
        self.assertIn("ELF machine 183", line)
        with self.assertRaisesRegex(RuntimeError, "machine 62"):
            check("freebsd-arm64", make_elf(62, "/libexec/ld-elf.so.1", self.LIBRARIES, {}))

    def test_zig_is_given_no_glibc_version_for_it(self):
        calls = []
        with unittest.mock.patch.object(release, "run", side_effect=lambda command, **kw: calls.append(command)), \
                unittest.mock.patch.object(release, "zig_environment", side_effect=lambda e: e), \
                unittest.mock.patch.object(release, "cmake_environment", side_effect=lambda e: e):
            release.build(release.PLATFORMS["freebsd-amd64"], "zigbuild")
            release.build(release.PLATFORMS["linux-386"], "zigbuild")
        self.assertEqual(calls[0][calls[0].index("--target") + 1], "x86_64-unknown-freebsd")
        self.assertEqual(calls[1][calls[1].index("--target") + 1], "i686-unknown-linux-gnu.2.35")


class Windows(unittest.TestCase):
    def test_each_machine_is_read_for_its_own_platform_only(self):
        for name, machine, pe32 in (("windows-amd64", 0x8664, False), ("windows-386", 0x14C, True), ("windows-arm64", 0xAA64, False)):
            line = check(name, make_pe(machine, ["kernel32.dll"], pe32=pe32), LINUX_HOST, "oxrtc.exe")
            self.assertEqual(line, f"PE machine {machine:#x}, imports kernel32.dll, not run (another host)")
        with self.assertRaisesRegex(RuntimeError, "PE machine 0x14c, expected 0xaa64"):
            check("windows-arm64", make_pe(0x14C, ["kernel32.dll"], pe32=True), LINUX_HOST, "oxrtc.exe")

    def test_a_windows_host_builds_all_three_with_cargo_and_a_linux_one_none(self):
        for name in ("windows-amd64", "windows-386", "windows-arm64"):
            self.assertEqual(release.builder_for(release.PLATFORMS[name], WINDOWS_HOST, "auto"), "cargo")
            with self.assertRaises(RuntimeError):
                release.builder_for(release.PLATFORMS[name], LINUX_HOST, "auto")

    def test_they_link_the_c_runtime_in_and_ship_a_zip_with_no_unit(self):
        for name in ("windows-386", "windows-arm64"):
            platform = release.PLATFORMS[name]
            flags = release.build_environment(platform, {"PATH": "p"})[release.variable_for("CARGO_TARGET_", platform.target) + "_RUSTFLAGS"]
            self.assertIn("+crt-static", flags)
            self.assertTrue(platform.windows and not platform.linux and not platform.macos)
            self.assertEqual(platform.executable("oxrtc"), "oxrtc.exe")


class MacOS(unittest.TestCase):
    def test_each_cpu_is_read_for_its_own_platform_and_the_floor_is_said(self):
        for name, cpu in (("macos-arm64", release_macho.CPU_TYPE_ARM64), ("macos-amd64", release_macho.CPU_TYPE_X86_64)):
            line = check(name, make_macho(cpu, SYSTEM), LINUX_HOST)
            self.assertIn(f"Mach-O CPU {cpu:#x}", line)
            self.assertIn("macOS 11.0 and later", line)
            self.assertIn("not run (another host)", line)

    def test_another_cpu_a_library_of_the_builder_or_a_newer_floor_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, "Mach-O CPU 0x1000007, expected 0x100000c"):
            check("macos-arm64", make_macho(release_macho.CPU_TYPE_X86_64, SYSTEM))
        with self.assertRaisesRegex(RuntimeError, "not the system's.*libopus"):
            check("macos-arm64", make_macho(release_macho.CPU_TYPE_ARM64, SYSTEM + ["/opt/homebrew/lib/libopus.0.dylib"]))
        with self.assertRaisesRegex(RuntimeError, "floor is 11.0"):
            check("macos-arm64", make_macho(release_macho.CPU_TYPE_ARM64, SYSTEM, (14, 0)))
        with self.assertRaisesRegex(RuntimeError, "floor is 11.0"):
            check("macos-arm64", make_macho(release_macho.CPU_TYPE_ARM64, SYSTEM, None))

    def test_a_mac_builds_both_with_cargo_and_nothing_else_builds_them(self):
        for name in ("macos-arm64", "macos-amd64"):
            self.assertEqual(release.builder_for(release.PLATFORMS[name], MAC_HOST, "auto"), "cargo")
            for host in (LINUX_HOST, WINDOWS_HOST):
                with self.assertRaisesRegex(RuntimeError, "macOS only"):
                    release.builder_for(release.PLATFORMS[name], host, "auto")

    def test_the_build_names_its_floor_and_only_the_macs_do(self):
        mac = release.build_environment(release.PLATFORMS["macos-amd64"], {"PATH": "p"})
        self.assertEqual(mac["MACOSX_DEPLOYMENT_TARGET"], release.MACOS_FLOOR)
        self.assertNotIn("MACOSX_DEPLOYMENT_TARGET", release.build_environment(release.PLATFORMS["linux-amd64"], {"PATH": "p"}))

    def test_the_binary_is_oxrtc_alone_in_a_tar_gz_with_no_systemd_unit(self):
        for name in ("macos-arm64", "macos-amd64"):
            platform = release.PLATFORMS[name]
            self.assertEqual(platform.binaries, ("oxrtc",))
            self.assertTrue(platform.macos and not platform.linux and not platform.windows)
            self.assertEqual(platform.executable("oxrtc"), "oxrtc")


if __name__ == "__main__":
    unittest.main()
