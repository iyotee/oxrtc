"""release_local.py: the platforms, the builder chosen for each, zig found
where pip puts it, the checks of a built binary, and the contracts that keep
release.yml, deny.toml and about.toml on the script's terms.

Run: python -m unittest discover -s scripts/tests   (from the repository root)
"""

from __future__ import annotations

import json
import os
import re
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import release_local as release  # noqa: E402
from elf_fixture import make_elf  # noqa: E402
from pe_fixture import make_pe  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
GLIBC_OK = {"libc.so.6": ["GLIBC_2.17", "GLIBC_2.34"], "libm.so.6": ["GLIBC_2.29"]}


def _toml_list(text: str, key: str) -> list[str]:
    match = re.search(rf"^{key} = \[(.*?)\]", text, re.MULTILINE | re.DOTALL)
    if match is None:
        raise AssertionError(f"no {key} list")
    return re.findall(r'"([^"]+)"', re.sub(r"#.*", "", match.group(1)))


class Contracts(unittest.TestCase):
    def test_the_platforms_are_deny_tomls_targets(self):
        targets = _toml_list((ROOT / "deny.toml").read_text(encoding="utf-8"), "targets")
        self.assertEqual(sorted(targets), sorted(platform.target for platform in release.PLATFORMS.values()))

    def test_release_yml_builds_each_platform_through_this_script(self):
        workflow = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        matrix = dict(re.findall(r"- platform: (\S+)\n\s+os: \S+\n\s+target: (\S+)", workflow))
        self.assertEqual(matrix, {name: platform.target for name, platform in release.PLATFORMS.items()})
        self.assertIn('scripts/release_local.py --platform "${{ matrix.platform }}"', workflow)

    def test_the_tool_versions_are_the_same_here_and_in_release_yml(self):
        workflow = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        documented = release.__doc__ or ""
        for tool in ("cargo-about", "cargo-cyclonedx"):
            in_workflow = re.findall(rf"{tool}@(\S+)", workflow)
            in_script = re.findall(rf"{tool}@(\S+)", documented)
            self.assertEqual(len(in_workflow), 1, tool)
            self.assertEqual(in_workflow, in_script, tool)

    def test_the_notices_accept_exactly_the_licences_deny_toml_allows(self):
        allowed = _toml_list((ROOT / "deny.toml").read_text(encoding="utf-8"), "allow")
        accepted = _toml_list((ROOT / "scripts/about.toml").read_text(encoding="utf-8"), "accepted")
        self.assertEqual(accepted, allowed)

    def test_release_yml_builds_nothing_for_a_tag_that_already_has_a_release(self):
        # D33: a release made from a developer's machine (the fallback) is not
        # made again by the workflow, and a release's assets never change.
        workflow = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        self.assertIn('gh release view "$GITHUB_REF_NAME"', workflow)
        self.assertRegex(workflow, r"build:\n    needs: guard\n    if: needs\.guard\.outputs\.released != 'true'")
        self.assertEqual(workflow.count("gh release create"), 1)
        self.assertNotIn("--clobber", workflow)
        self.assertNotIn("gh release upload", workflow)
        self.assertNotIn("gh release", (ROOT / "scripts/release_local.py").read_text(encoding="utf-8").split('"""')[2])

    def test_the_sboms_cargo_cyclonedx_leaves_in_the_tree_are_ignored(self):
        self.assertIn("/apps/*/*.cdx.json", (ROOT / ".gitignore").read_text(encoding="utf-8").splitlines())


class Builder(unittest.TestCase):
    def test_the_hosts_own_target_builds_with_cargo(self):
        for platform in release.PLATFORMS.values():
            self.assertEqual(release.builder_for(platform, platform.target, "auto"), "cargo")

    def test_linux_from_another_host_builds_with_zigbuild(self):
        for name in ("linux-amd64", "linux-arm64"):
            self.assertEqual(release.builder_for(release.PLATFORMS[name], "x86_64-pc-windows-msvc", "auto"), "zigbuild")
        self.assertEqual(
            release.builder_for(release.PLATFORMS["linux-arm64"], "x86_64-unknown-linux-gnu", "auto"), "zigbuild"
        )

    def test_windows_builds_on_windows_only_and_a_choice_given_is_kept(self):
        with self.assertRaises(RuntimeError):
            release.builder_for(release.PLATFORMS["windows-amd64"], "x86_64-unknown-linux-gnu", "auto")
        self.assertEqual(release.builder_for(release.PLATFORMS["linux-arm64"], "x86_64-unknown-linux-gnu", "cargo"), "cargo")


class ShortPaths(unittest.TestCase):
    """cmake hands the C compiler 8.3 paths: a trim made of the long name alone
    leaves `C:\\Users\\RUNNER~1\\CARGO~1\\registry\\...` in `__FILE__`."""

    ENVIRON = {"HOME": "C:\\Users\\runneradmin", "CARGO_HOME": "C:\\Users\\runneradmin\\.cargo", "RUSTUP_HOME": "C:\\Users\\runneradmin\\.rustup"}

    def test_a_short_form_is_mapped_and_trimmed_as_well_as_the_long_one(self):
        shorts = {"C:\\Users\\runneradmin\\.cargo": "C:\\Users\\RUNNER~1\\CARGO~1"}
        with mock.patch.object(release, "short_form", side_effect=lambda path: shorts.get(path)):
            maps = release.path_prefix_maps(self.ENVIRON)
            made = release.build_environment(release.PLATFORMS["windows-amd64"], self.ENVIRON)
        self.assertIn(("C:\\Users\\RUNNER~1\\CARGO~1", "/cargo"), maps)
        self.assertIn(("C:\\Users\\runneradmin\\.cargo", "/cargo"), maps)
        self.assertIn("/d1trimfile:C:\\Users\\RUNNER~1\\CARGO~1", made["CFLAGS_x86_64_pc_windows_msvc"])
        self.assertIn("--remap-path-prefix=C:\\Users\\RUNNER~1\\CARGO~1=/cargo", made["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"])

    def test_off_windows_there_is_no_short_form(self):
        with mock.patch.object(sys, "platform", "linux"):
            self.assertIsNone(release.short_form("/home/runner/.cargo"))

    @unittest.skipUnless(sys.platform == "win32", "8.3 names are Windows'")
    def test_a_real_directory_with_a_long_name_has_a_short_one(self):
        with tempfile.TemporaryDirectory(prefix="a long directory name ") as scratch:
            short = release.short_form(scratch)
            if short is not None:  # a volume with 8.3 names turned off has none
                self.assertIn("~", short)
                self.assertLess(len(short), len(scratch))


class Zig(unittest.TestCase):
    def test_a_zig_already_named_or_on_the_path_is_used(self):
        named = {"CARGO_ZIGBUILD_ZIG_PATH": "/opt/zig", "PATH": ""}
        self.assertIs(release.zig_environment(named), named)
        with tempfile.TemporaryDirectory() as directory:
            zig = Path(directory) / ("zig.exe" if os.name == "nt" else "zig")
            zig.write_bytes(b"")
            zig.chmod(0o755)
            on_path = {"PATH": directory, "PATHEXT": ".EXE"}
            self.assertIs(release.zig_environment(on_path), on_path)

    def test_zig_from_pip_is_found_in_its_package(self):
        with tempfile.TemporaryDirectory() as directory:
            zig = Path(directory) / ("zig.exe" if os.name == "nt" else "zig")
            zig.write_bytes(b"")
            package = types.ModuleType("ziglang")
            package.__file__ = str(Path(directory) / "__init__.py")
            with mock.patch.dict(sys.modules, {"ziglang": package}):
                environment = release.zig_environment({"PATH": ""})
            self.assertEqual(environment["CARGO_ZIGBUILD_ZIG_PATH"], str(zig))

    def test_no_zig_anywhere_says_how_to_install_it(self):
        with mock.patch.dict(sys.modules, {"ziglang": None}), self.assertRaises(RuntimeError) as raised:
            release.zig_environment({"PATH": ""})
        self.assertIn("pip install --user ziglang", str(raised.exception))


class CMake(unittest.TestCase):
    def test_a_generator_already_named_is_kept(self):
        named = {"CMAKE_GENERATOR": "Unix Makefiles", "PATH": ""}
        self.assertIs(release.cmake_environment(named), named)

    def test_ninja_on_the_path_or_from_pip_is_the_generator(self):
        with tempfile.TemporaryDirectory() as directory:
            ninja = Path(directory) / ("ninja.exe" if os.name == "nt" else "ninja")
            ninja.write_bytes(b"")
            ninja.chmod(0o755)
            environment = release.cmake_environment({"PATH": directory, "PATHEXT": ".EXE"})
            self.assertEqual(environment["CMAKE_GENERATOR"], "Ninja")
            self.assertEqual(environment["PATH"], directory)
            package = types.ModuleType("ninja")
            package.BIN_DIR = directory  # type: ignore[attr-defined]
            with mock.patch.dict(sys.modules, {"ninja": package}), mock.patch.object(release.shutil, "which", return_value=None):
                environment = release.cmake_environment({"PATH": "elsewhere"})
            self.assertEqual(environment["CMAKE_GENERATOR"], "Ninja")
            self.assertEqual(environment["PATH"].split(os.pathsep)[0], directory)

    def test_no_ninja_anywhere_says_how_to_install_it(self):
        with mock.patch.dict(sys.modules, {"ninja": None}), mock.patch.object(release.shutil, "which", return_value=None):
            with self.assertRaises(RuntimeError) as raised:
                release.cmake_environment({"PATH": ""})
        self.assertIn("pip install --user ninja", str(raised.exception))


class CheckBinary(unittest.TestCase):
    def check(self, name: str, data: bytes) -> str:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "oxrtc"
            path.write_bytes(data)
            return release.check_binary(release.PLATFORMS[name], path, "x86_64-pc-windows-msvc")

    def test_a_binary_for_its_platform_passes_and_says_what_was_checked(self):
        line = self.check("linux-arm64", make_elf(183, "/lib/ld-linux-aarch64.so.1",
                                                  ["libm.so.6", "libc.so.6", "ld-linux-aarch64.so.1"], GLIBC_OK))
        self.assertIn("ELF machine 183", line)
        self.assertIn("glibc symbols up to 2.34", line)

    def test_another_architecture_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, "machine 62"):
            self.check("linux-arm64", make_elf(62, "/lib/ld-linux-aarch64.so.1", ["libc.so.6"], GLIBC_OK))

    def test_a_glibc_above_the_floor_is_refused(self):
        newer = {"libc.so.6": ["GLIBC_2.17", "GLIBC_2.36"]}
        with self.assertRaisesRegex(RuntimeError, "above the floor"):
            self.check("linux-amd64", make_elf(62, "/lib64/ld-linux-x86-64.so.2", ["libc.so.6"], newer))

    def test_a_library_the_system_may_not_have_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, "libssl"):
            self.check("linux-amd64", make_elf(62, "/lib64/ld-linux-x86-64.so.2", ["libc.so.6", "libssl.so.3"], GLIBC_OK))

    def test_arm64_segments_a_16_kib_page_kernel_cannot_map_are_refused(self):
        # The Raspberry Pi 5's kernel uses 16 KiB pages: 4 KiB alignment does not load there.
        four_kib = [(0, 0, 0x1000), (0x23C240, 0x23D240, 0x1000)]
        with self.assertRaisesRegex(RuntimeError, "not aligned to 65536"):
            self.check("linux-arm64", make_elf(183, "/lib/ld-linux-aarch64.so.1", ["libc.so.6"], GLIBC_OK, four_kib))
        incongruent = [(0, 0, 0x10000), (0x23C240, 0x23D240, 0x10000)]
        with self.assertRaisesRegex(RuntimeError, "not aligned to 65536"):
            self.check("linux-arm64", make_elf(183, "/lib/ld-linux-aarch64.so.1", ["libc.so.6"], GLIBC_OK, incongruent))
        four_kib_amd64 = [(0, 0, 0x1000), (0x1F40, 0x2F40, 0x1000)]
        self.assertIn("segments aligned to 4096", self.check(
            "linux-amd64", make_elf(62, "/lib64/ld-linux-x86-64.so.2", ["libc.so.6"], GLIBC_OK, four_kib_amd64)))

    def test_a_32_bit_arm_binary_passes_for_the_level_it_claims(self):
        armhf = ["libm.so.6", "libc.so.6"]
        for name, level in (("linux-armv7", 10), ("linux-armv6", 6), ("linux-armv6", 9)):
            line = self.check(name, make_elf(40, "/lib/ld-linux-armhf.so.3", armhf, GLIBC_OK, wide=False, arm_arch=level))
            self.assertIn("ELF machine 40", line)
            self.assertIn(f"ARM architecture {level}", line)

    def test_a_newer_object_linked_into_an_armv6_binary_or_an_older_one_into_armv7_is_refused(self):
        # The linker records the newest ARM level of any object: one ARMv7
        # object from the C compiler and the Raspberry Pi Zero stops at its first
        # instruction, with no message.
        armhf = ["libc.so.6"]
        with self.assertRaisesRegex(RuntimeError, "ARM architecture 10.*expected 6 to 9"):
            self.check("linux-armv6", make_elf(40, "/lib/ld-linux-armhf.so.3", armhf, GLIBC_OK, wide=False, arm_arch=10))
        with self.assertRaisesRegex(RuntimeError, "ARM architecture 6.*expected 10"):
            self.check("linux-armv7", make_elf(40, "/lib/ld-linux-armhf.so.3", armhf, GLIBC_OK, wide=False, arm_arch=6))
        with self.assertRaisesRegex(RuntimeError, "ARM architecture None"):
            self.check("linux-armv7", make_elf(40, "/lib/ld-linux-armhf.so.3", armhf, GLIBC_OK, wide=False))

    def test_another_interpreter_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, "interpreter"):
            self.check("linux-amd64", make_elf(62, "/lib/ld-musl-x86_64.so.1", ["libc.so.6"], GLIBC_OK))

    def windows(self, data: bytes) -> str:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "oxrtc.exe"
            path.write_bytes(data)
            return release.check_binary(release.PLATFORMS["windows-amd64"], path, "x86_64-unknown-linux-gnu")

    def test_windows_is_read_not_run_from_another_host(self):
        line = self.windows(make_pe(0x8664, ["kernel32.dll", "ws2_32.dll"]))
        self.assertEqual(line, "PE machine 0x8664, imports kernel32.dll ws2_32.dll, not run (another host)")

    def test_windows_needing_the_c_runtime_from_the_system_is_refused(self):
        # oxrtc.exe of 71a7a61: VCRUNTIME140.dll is not on a fresh Windows.
        with self.assertRaisesRegex(RuntimeError, "VCRUNTIME140.dll.*crt-static"):
            self.windows(make_pe(0x8664, ["kernel32.dll", "VCRUNTIME140.dll", "api-ms-win-crt-heap-l1-1-0.dll"]))

    def test_windows_for_another_machine_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, "PE machine 0xaa64"):
            self.windows(make_pe(0xAA64, ["kernel32.dll"]))

    def test_the_windows_build_links_the_c_runtime_in_for_its_target_only(self):
        windows = release.PLATFORMS["windows-amd64"]
        environment = release.build_environment(windows, {"PATH": "p"})
        flags = environment["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"]
        self.assertTrue(flags.endswith("-C target-feature=+crt-static"), flags)
        self.assertNotIn("RUSTFLAGS", environment)
        kept = release.build_environment(windows, {"CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS": "-C debuginfo=1"})
        self.assertTrue(kept["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"].startswith("-C debuginfo=1 "))
        self.assertTrue(kept["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"].endswith("-C target-feature=+crt-static"))
        # Linux: the C runtime is the system's, and only the paths are remapped.
        linux = release.build_environment(release.PLATFORMS["linux-arm64"], {"PATH": "p"})
        self.assertNotIn("crt-static", linux["CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS"])

    def test_no_path_of_the_builder_reaches_the_binary_rustc_or_the_c_compilers_write(self):
        # --remap-path-prefix for rustc, -ffile-prefix-map for clang and zig,
        # /d1trimfile for cl: the checkout, cargo's and rustup's directories, each
        # in both separators (the first release of a path a developer's machine
        # wrote into a published file would be one nobody can take back).
        environ = {"PATH": "p", "HOME": "/home/builder", "CARGO_HOME": "/home/builder/.cargo", "RUSTUP_HOME": "/home/builder/.rustup"}
        for name, platform in release.PLATFORMS.items():
            made = release.build_environment(platform, environ)
            rust = made[release.variable_for("CARGO_TARGET_", platform.target) + "_RUSTFLAGS"]
            c = made[release.variable_for("CFLAGS_", platform.target)]
            for source, replacement in (("/home/builder/.cargo", "/cargo"), ("/home/builder/.rustup", "/rustup"), (str(release.ROOT), "/oxrtc")):
                self.assertIn(f"--remap-path-prefix={source}={replacement}", rust, name)
                if platform.windows and platform.target.startswith("aarch64"):
                    # clang-cl has no /d1trimfile: its own option, through /clang:
                    # (the windows-arm64 binary of a dry run named the runner's
                    # cargo directory in its 8.3 form with the cl option).
                    self.assertIn(f"/clang:-ffile-prefix-map={source}={replacement}", c, name)
                    self.assertNotIn("/d1trimfile", c, name)
                elif platform.windows:
                    self.assertIn(f"/d1trimfile:{source}", c, name)
                else:
                    self.assertIn(f"-ffile-prefix-map={source}={replacement}", c, name)

    def test_a_path_with_a_space_is_left_out_not_split_in_two(self):
        environ = {"PATH": "p", "HOME": "/home/some one", "CARGO_HOME": "/home/some one/.cargo", "RUSTUP_HOME": "/r"}
        made = release.build_environment(release.PLATFORMS["linux-amd64"], environ)
        flags = made["CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS"]
        self.assertNotIn("some", flags)
        self.assertIn("--remap-path-prefix=/r=/rustup", flags)

    def test_the_c_flags_a_platform_needs_come_with_the_callers_own(self):
        armv7 = release.build_environment(release.PLATFORMS["linux-armv7"], {"CFLAGS_armv7_unknown_linux_gnueabihf": "-O1"})
        flags = armv7["CFLAGS_armv7_unknown_linux_gnueabihf"].split()
        self.assertEqual(flags[0], "-O1")
        self.assertIn("-mcpu=generic+v7a+vfp3+neon+thumb2", flags)

    def test_a_binary_naming_a_path_of_the_machine_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "oxrtc"
            binary.write_bytes(make_elf(62, "/lib64/ld-linux-x86-64.so.2", ["libc.so.6"], GLIBC_OK) + str(release.ROOT).encode())
            with mock.patch.object(release, "notices", side_effect=AssertionError("must stop before the notices")):
                with self.assertRaisesRegex(RuntimeError, "names a path of this machine"):
                    release.assemble(release.PLATFORMS["linux-amd64"], "v0", Path(directory), Path(directory), 0, "x86_64-unknown-linux-gnu")


class Command(unittest.TestCase):
    def test_a_dirty_tree_is_refused_before_anything_is_built(self):
        def output(command):
            return " M crates/core/src/lib.rs" if command[:2] == ["git", "status"] else ""

        with tempfile.TemporaryDirectory() as directory, \
                mock.patch.object(release, "output", side_effect=output), \
                mock.patch.object(release, "build") as build, \
                mock.patch("sys.stderr"):
            self.assertEqual(release.main(["--out", directory]), 1)
        build.assert_not_called()

    def test_every_crate_of_the_lock_file_is_fetched_before_anything_runs_offline(self):
        # The v0.1.1 and v0.1.2 runs of release.yml: cargo-about, offline, did
        # not find the crates of the platforms the runner had not built for.
        calls: list[list[str]] = []

        def output(command):
            return "1700000000" if command[:2] == ["git", "log"] else ""

        def build(*_):
            calls.append(["build"])
            return Path(".")

        def assemble(*_):
            calls.append(["assemble"])
            return []

        with tempfile.TemporaryDirectory() as directory, \
                mock.patch.object(release, "output", side_effect=output), \
                mock.patch.object(release, "host_target", return_value="x86_64-unknown-linux-gnu"), \
                mock.patch.object(release, "run", side_effect=lambda command, **_: calls.append(command)), \
                mock.patch.object(release, "build", side_effect=build), \
                mock.patch.object(release, "assemble", side_effect=assemble):
            arguments = ["--out", directory, "--platform", "linux-amd64", "--version", "v0", "--no-sums"]
            self.assertEqual(release.main(arguments), 0)
        self.assertEqual(calls, [["cargo", "fetch", "--locked"], ["build"], ["assemble"]])

    def archive_names(self, platform_name: str) -> list[str]:
        """The names in the archive assemble() writes for a platform, with the
        builds, the checks, the notices and the SBOMs stood in for."""
        import tarfile
        import zipfile

        platform = release.PLATFORMS[platform_name]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binaries, out = root / "bin", root / "out"
            binaries.mkdir()
            out.mkdir()
            for binary in platform.binaries:
                (binaries / platform.executable(binary)).write_bytes(b"binary")
            with mock.patch.object(release, "check_binary", return_value="ok"), \
                    mock.patch.object(release, "notices", return_value="notices"), \
                    mock.patch.object(release, "sboms", return_value={binary: "{}" for binary in platform.binaries}), \
                    mock.patch.object(release, "committed", side_effect=lambda name: name.encode()):
                written = release.assemble(platform, "v0", binaries, out, 0, "x86_64-unknown-linux-gnu")
            archive = next(name for name in written if name.endswith((".tar.gz", ".zip")))
            if archive.endswith(".zip"):
                with zipfile.ZipFile(out / archive) as opened:
                    return opened.namelist()
            with tarfile.open(out / archive) as opened:
                return opened.getnames()

    def test_every_linux_archive_carries_the_systemd_unit_and_the_windows_one_does_not(self):
        for name in ("linux-amd64", "linux-arm64", "linux-armv7", "linux-armv6"):
            names = self.archive_names(name)
            self.assertIn(f"oxrtc-v0-{name}/packaging/systemd/oxrtc.service", names, name)
            self.assertIn(f"oxrtc-v0-{name}/oxrtc-exec", names, name)
        self.assertFalse([n for n in self.archive_names("windows-amd64") if "systemd" in n])

    def test_the_notices_are_made_offline_from_the_locked_graph(self):
        commands: list[list[str]] = []
        with tempfile.TemporaryDirectory() as directory, \
                mock.patch.object(release, "run", side_effect=lambda command, **_: commands.append(command)), \
                mock.patch.object(release, "workspace_members", return_value=set()), \
                mock.patch.object(release.release_notices, "render_files", return_value="notices"):
            release.notices(release.PLATFORMS["linux-arm64"], "title", Path(directory))
        self.assertEqual(len(commands), 2, "one report per shipped binary")
        for command in commands:
            self.assertEqual(command[:3], ["cargo", "about", "generate"])
            self.assertIn("--offline", command)
            self.assertIn("--locked", command)
            self.assertIn("aarch64-unknown-linux-gnu", command)

    def test_the_notices_leave_out_the_members_only_not_a_patched_path_crate(self):
        metadata = {
            "workspace_members": ["path+file:///oxrtc/crates/core#oxrtc-core@0.1.0"],
            "packages": [
                {"name": "oxrtc-core", "id": "path+file:///oxrtc/crates/core#oxrtc-core@0.1.0"},
                {"name": "h264-reader", "id": "path+file:///oxrtc/third_party/h264-reader#0.9.0"},
            ],
        }
        with mock.patch.object(release, "output", return_value=json.dumps(metadata)) as output:
            self.assertEqual(release.workspace_members(), {"oxrtc-core"})
        self.assertIn("--no-deps", output.call_args.args[0])

    def test_the_shipped_binaries_are_oxrtc_and_on_linux_its_wrapper(self):
        self.assertEqual(release.PLATFORMS["windows-amd64"].binaries, ("oxrtc",))
        self.assertEqual(release.PLATFORMS["windows-amd64"].executable("oxrtc"), "oxrtc.exe")
        for name in ("linux-amd64", "linux-arm64"):
            self.assertEqual(release.PLATFORMS[name].binaries, ("oxrtc", "oxrtc-exec"))


if __name__ == "__main__":
    unittest.main()
