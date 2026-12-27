"""Build oxrtc's release assets: linux-amd64, linux-386, linux-arm64
(Raspberry Pi 4 and 5), linux-armv7 (Raspberry Pi 2 and later with a 32-bit
system), linux-armv6 (Raspberry Pi Zero and 1), windows-amd64, windows-386,
windows-arm64, macos-arm64 and macos-amd64 archives, a CycloneDX SBOM per
binary, the third-party notices in each archive (R16), and SHA256SUMS.

It runs on a developer's machine (GitHub Actions minutes are not required)
and in .github/workflows/release.yml, one platform per job, so that both
produce the same files. From Windows the Linux targets are cross-compiled with
cargo-zigbuild, zig serving as linker and as the C compiler aws-lc-sys needs
(R15); nothing needs administrator rights or a system-wide toolchain:

    python -m pip install --user ziglang==0.17.1 ninja==1.13.0
    cargo install --locked cargo-zigbuild@0.24.0
    cargo install --locked cargo-about@0.9.3 --features cli
    cargo install --locked cargo-cyclonedx@0.5.10

    python scripts/release_local.py --out <directory>       # every platform
    python scripts/release_local.py --platform linux-arm64 --out <directory>

The tree must be clean (the archives name the commit) unless --allow-dirty.
Nothing is tagged or published: a release is published by release.yml when
its tag is pushed, and from here only when Actions cannot run (docs/DECISIONS.md
D33 says how, so that the two never both publish).
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import release_elf  # noqa: E402
import release_macho  # noqa: E402
import release_notices  # noqa: E402
import release_package  # noqa: E402
import release_paths  # noqa: E402
import release_pe  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
# The oldest glibc the Linux binaries run on: Ubuntu 22.04's, so Debian 12 /
# Raspberry Pi OS Bookworm (2.36) and newer too. zigbuild links against it;
# release.yml builds on ubuntu-22.04 for the same floor.
GLIBC_FLOOR = (2, 35)
# The oldest macOS the macOS binaries run on (Apple silicon's first, 2020):
# exported as MACOSX_DEPLOYMENT_TARGET to rustc and to the C compiler alike.
MACOS_FLOOR = "11.0"
# What a Linux binary may ask of the system: glibc and its loader, nothing else
# (no OpenSSL, no C++ runtime: aws-lc is linked in).
ALLOWED_LIBRARIES = {"libc.so.6", "libm.so.6", "libdl.so.2", "libpthread.so.0", "librt.so.1", "libgcc_s.so.1"}

@dataclass(frozen=True)
class Platform:
    name: str
    target: str
    # The binaries shipped: oxrtc-exec only matters on Linux (R13, R29).
    binaries: tuple[str, ...]
    elf_machine: int | None = None
    interpreter: str | None = None
    # The largest page a kernel of the platform may use: every loadable
    # segment must be aligned to it. 64 KiB on 64-bit ARM: the Raspberry Pi
    # 5's kernel uses 16 KiB pages, some ARM servers' 64 KiB.
    page: int = 4096
    # Windows: the PE machine the image must say; macOS: the Mach-O CPU type.
    pe_machine: int | None = None
    macho_cpu: int | None = None
    # 32-bit ARM: the architecture the ELF attributes must say (Tag_CPU_arch:
    # 10 is ARMv7, at most 9 is ARMv6 with its extensions), and the C compiler's
    # flags that make the C code (libopus) that architecture. ARMv7 here is
    # ARMv7-A with VFPv3 and NEON, every Raspberry Pi 2 and later: Rust's own
    # armv7 target leaves NEON off, and libopus' NEON code needs it on.
    arm_arch: tuple[int, int] | None = None
    cflags: str = ""

    @property
    def windows(self) -> bool:
        return self.target.endswith("-windows-msvc")

    @property
    def macos(self) -> bool:
        return self.target.endswith("-apple-darwin")

    @property
    def linux(self) -> bool:
        return "-linux-" in self.target

    def executable(self, binary: str) -> str:
        return f"{binary}.exe" if self.windows else binary


PLATFORMS = {
    platform.name: platform
    for platform in (
        Platform(
            "linux-amd64",
            "x86_64-unknown-linux-gnu",
            ("oxrtc", "oxrtc-exec"),
            release_elf.EM_X86_64,
            "/lib64/ld-linux-x86-64.so.2",
        ),
        Platform(
            "linux-arm64",
            "aarch64-unknown-linux-gnu",
            ("oxrtc", "oxrtc-exec"),
            release_elf.EM_AARCH64,
            "/lib/ld-linux-aarch64.so.1",
            page=65536,
        ),
        Platform(
            "linux-armv7",
            "armv7-unknown-linux-gnueabihf",
            ("oxrtc", "oxrtc-exec"),
            release_elf.EM_ARM,
            "/lib/ld-linux-armhf.so.3",
            arm_arch=(release_elf.ARM_V7, release_elf.ARM_V7),
            cflags="-mcpu=generic+v7a+vfp3+neon+thumb2",
        ),
        Platform(
            "linux-armv6",
            "arm-unknown-linux-gnueabihf",
            ("oxrtc", "oxrtc-exec"),
            release_elf.EM_ARM,
            "/lib/ld-linux-armhf.so.3",
            arm_arch=(release_elf.ARM_V6, release_elf.ARM_V6K),
        ),
        Platform(
            "linux-386",
            "i686-unknown-linux-gnu",
            ("oxrtc", "oxrtc-exec"),
            release_elf.EM_386,
            "/lib/ld-linux.so.2",
        ),
        Platform("windows-amd64", "x86_64-pc-windows-msvc", ("oxrtc",), pe_machine=release_pe.IMAGE_FILE_MACHINE_AMD64),
        Platform("windows-386", "i686-pc-windows-msvc", ("oxrtc",), pe_machine=release_pe.IMAGE_FILE_MACHINE_I386),
        Platform("windows-arm64", "aarch64-pc-windows-msvc", ("oxrtc",), pe_machine=release_pe.IMAGE_FILE_MACHINE_ARM64),
        Platform("macos-arm64", "aarch64-apple-darwin", ("oxrtc",), macho_cpu=release_macho.CPU_TYPE_ARM64),
        Platform("macos-amd64", "x86_64-apple-darwin", ("oxrtc",), macho_cpu=release_macho.CPU_TYPE_X86_64),
    )
}


def run(command: list[str], **kwargs) -> subprocess.CompletedProcess:
    print("+", " ".join(command), flush=True)
    return subprocess.run(command, cwd=ROOT, check=True, **kwargs)


def output(command: list[str]) -> str:
    return subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip()


def committed(name: str) -> bytes:
    """A file as HEAD has it: LF line endings whatever core.autocrlf does."""
    return subprocess.run(["git", "show", f"HEAD:{name}"], cwd=ROOT, check=True, capture_output=True).stdout


def host_target() -> str:
    for line in output(["rustc", "-vV"]).splitlines():
        if line.startswith("host: "):
            return line.removeprefix("host: ")
    raise RuntimeError("rustc -vV names no host")


def builder_for(platform: Platform, host: str, choice: str) -> str:
    """`cargo` for the host's own target and for another architecture of the host's
    own system (MSVC and Apple's toolchains build for all of theirs), `zigbuild`
    to cross-compile Linux."""
    if choice != "auto":
        return choice
    if platform.target == host:
        return "cargo"
    if platform.windows:
        if host.endswith("-windows-msvc"):
            return "cargo"
        raise RuntimeError(f"{platform.name} builds on Windows only (MSVC); this host is {host}")
    if platform.macos:
        if host.endswith("-apple-darwin"):
            return "cargo"
        raise RuntimeError(f"{platform.name} builds on macOS only (Apple's linker and SDK); this host is {host}")
    return "zigbuild"


def zig_environment(environ: dict[str, str]) -> dict[str, str]:
    """cargo-zigbuild finds `zig` on the PATH or in $CARGO_ZIGBUILD_ZIG_PATH;
    zig from pip (`ziglang`) is neither, so its path is set here."""
    if environ.get("CARGO_ZIGBUILD_ZIG_PATH") or shutil.which("zig", path=environ.get("PATH")):
        return environ
    try:
        import ziglang  # type: ignore[import-not-found]
    except ImportError as error:
        raise RuntimeError("zig not found: python -m pip install --user ziglang==0.17.1") from error
    directory = Path(ziglang.__file__).parent
    zig = directory / ("zig.exe" if os.name == "nt" else "zig")
    if not zig.is_file():
        raise RuntimeError(f"the ziglang package has no {zig.name} in {directory}")
    return {**environ, "CARGO_ZIGBUILD_ZIG_PATH": str(zig)}


def cmake_environment(environ: dict[str, str]) -> dict[str, str]:
    """libopus (opusic-sys, D37) is built with CMake. Across to Linux it needs
    a generator other than Visual Studio's, whose MSVC objects would land in
    the Linux archive (lld: "neither ET_REL nor LLVM bitcode"): Ninja, from the
    PATH or from pip (`ninja`), with zig as its C compiler. A generator the
    caller named is kept."""
    if environ.get("CMAKE_GENERATOR"):
        return environ
    if not shutil.which("ninja", path=environ.get("PATH")):
        try:
            import ninja  # type: ignore[import-not-found]
        except ImportError as error:
            raise RuntimeError("ninja not found: python -m pip install --user ninja==1.13.0") from error
        environ = {**environ, "PATH": os.pathsep.join(filter(None, (str(ninja.BIN_DIR), environ.get("PATH"))))}
    return {**environ, "CMAKE_GENERATOR": "Ninja"}


def variable_for(prefix: str, target: str) -> str:
    """`CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU` (upper case) or `CFLAGS_x86_64_unknown_linux_gnu`."""
    name = target.replace("-", "_")
    return prefix + (name.upper() if prefix == "CARGO_TARGET_" else name)


def short_form(path: str) -> str | None:
    """The 8.3 form of an existing Windows path (`C:\\Users\\RUNNER~1\\CARGO~1`
    for `C:\\Users\\runneradmin\\.cargo`), or None: off Windows, no such path, or
    a path that is its own short form. cmake hands a C compiler short paths, and
    `__FILE__` then names the builder in a form `/d1trimfile:<long path>` does not
    match (found in the Windows binaries of the first workflow run)."""
    if sys.platform != "win32":
        return None
    import ctypes

    buffer = ctypes.create_unicode_buffer(1024)
    length = ctypes.windll.kernel32.GetShortPathNameW(path, buffer, 1024)  # type: ignore[attr-defined]
    if length == 0 or length >= 1024 or buffer.value == path:
        return None
    return buffer.value


def path_prefix_maps(environ: dict[str, str]) -> list[tuple[str, str]]:
    """What the builder's paths become in what it writes: the checkout `/oxrtc`,
    cargo's directory `/cargo`, rustup's `/rustup`. Both separators of each, since
    rustc and the C compilers see whichever the tool that ran them wrote."""
    home = Path(environ.get("HOME") or environ.get("USERPROFILE") or Path.home())
    sources = [
        (str(ROOT), "/oxrtc"),
        (environ.get("CARGO_HOME") or str(home / ".cargo"), "/cargo"),
        (environ.get("RUSTUP_HOME") or str(home / ".rustup"), "/rustup"),
    ]
    maps: list[tuple[str, str]] = []
    for source, replacement in sources:
        # A flag with a space in it would be split in two by RUSTFLAGS and by
        # CFLAGS: the path is left out, and release_paths.py then refuses the
        # binary that names it (a checkout under "C:\Users\Some One" has to be
        # built elsewhere).
        if any(character.isspace() for character in source):
            continue
        short = short_form(source)
        for base in (source, short) if short else (source,):
            for variant in (base, base.replace("\\", "/"), base.replace("/", "\\")):
                if (variant, replacement) not in maps:
                    maps.append((variant, replacement))
    return maps


def build_environment(platform: Platform, environ: dict[str, str]) -> dict[str, str]:
    """No path of the builder in the binary, and on Windows the C runtime linked
    in. `--remap-path-prefix` for rustc (panic locations, debug information) and
    the C compiler's own for the C code (aws-lc, libopus): `-ffile-prefix-map`
    for clang and zig, `/d1trimfile:` for MSVC's cl, `/clang:-ffile-prefix-map` for
    clang-cl (Windows on ARM). `+crt-static` because the
    archive is unzipped and run, and a fresh Windows has no VCRUNTIME140.dll.
    Set for the target only, so build scripts and `cargo test` are untouched; a
    RUSTFLAGS of the caller's would override it, and check_binary would then
    refuse (and so would the paths' check)."""
    maps = path_prefix_maps(environ)
    rustflags = [f"--remap-path-prefix={source}={replacement}" for source, replacement in maps]
    if platform.windows:
        rustflags.append("-C target-feature=+crt-static")
        trims = [f"/d1trimfile:{source}" for source, _ in maps]
        if platform.target.startswith("aarch64"):
            # Windows on ARM compiles aws-lc with clang-cl, which has no
            # /d1trimfile (its own option goes through /clang:), and libopus
            # with MSVC's cl, which has no /clang: (a warning, ignored): both
            # are given, each compiler takes its own (measured on the
            # windows-11-arm runner: with /d1trimfile alone aws-lc-sys's objects
            # name the short cargo directory, with /clang: alone opusic-sys's
            # name the long one).
            trims += [f"/clang:-ffile-prefix-map={source}={replacement}" for source, replacement in maps]
        cflags = " ".join(filter(None, (environ.get(variable_for("CFLAGS_", platform.target)), *trims)))
    else:
        flags = [f"-ffile-prefix-map={source}={replacement}" for source, replacement in maps]
        cflags = " ".join(filter(None, (environ.get(variable_for("CFLAGS_", platform.target)), platform.cflags, *flags)))
    variable = variable_for("CARGO_TARGET_", platform.target) + "_RUSTFLAGS"
    floor = {"MACOSX_DEPLOYMENT_TARGET": MACOS_FLOOR} if platform.macos else {}
    return {
        **environ,
        **floor,
        variable: " ".join(filter(None, (environ.get(variable), *rustflags))),
        variable_for("CFLAGS_", platform.target): cflags,
    }


def build(platform: Platform, builder: str) -> Path:
    packages = [arg for binary in platform.binaries for arg in ("-p", binary)]
    environment = build_environment(platform, dict(os.environ))
    if builder == "zigbuild":
        target = f"{platform.target}.{GLIBC_FLOOR[0]}.{GLIBC_FLOOR[1]}"
        run(["cargo", "zigbuild", "--release", "--locked", *packages, "--target", target],
            env=cmake_environment(zig_environment(environment)))
    else:
        run(["cargo", "build", "--release", "--locked", *packages, "--target", platform.target], env=environment)
    # CARGO_TARGET_DIR moves cargo's output (a build beside others on one machine).
    return Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target").resolve() / platform.target / "release"


def check_windows(path: Path, host: str, platform: Platform) -> str:
    info = release_pe.read(path)
    if info.machine != platform.pe_machine:
        raise RuntimeError(f"{path}: PE machine {info.machine:#x}, expected {platform.pe_machine:#x}")
    runtime = info.c_runtime()
    if runtime:
        raise RuntimeError(f"{path}: needs the C runtime from the system ({', '.join(runtime)}): build with +crt-static")
    checked = f"PE machine {info.machine:#x}, imports {' '.join(sorted(info.imports, key=str.lower))}"
    return runs_or_not(path, host, platform, checked)


def runs_or_not(path: Path, host: str, platform: Platform, checked: str) -> str:
    """`--version` of a binary the host can run (its own target, and a 32-bit
    Windows binary on 64-bit Windows), the headers read otherwise."""
    if host != platform.target and not (platform.target == "i686-pc-windows-msvc" and host == "x86_64-pc-windows-msvc"):
        return f"{checked}, not run (another host)"
    printed = output([str(path), "--version"])
    if not printed.startswith("oxrtc "):
        raise RuntimeError(f"{path.name} --version printed {printed!r}")
    return f"{checked}, runs: {printed}"


def check_macos(path: Path, host: str, platform: Platform) -> str:
    info = release_macho.read(path)
    if info.cpu != platform.macho_cpu:
        raise RuntimeError(f"{path}: Mach-O CPU {info.cpu:#x}, expected {platform.macho_cpu:#x}")
    foreign = info.foreign_libraries()
    if foreign:
        raise RuntimeError(f"{path}: loads libraries that are not the system's: {foreign}")
    floor = tuple(int(part) for part in MACOS_FLOOR.split("."))
    if info.minimum_os is None or info.minimum_os > floor:
        raise RuntimeError(f"{path}: needs macOS {info.minimum_os}, the floor is {MACOS_FLOOR}")
    checked = f"Mach-O CPU {info.cpu:#x}, macOS {info.minimum_os[0]}.{info.minimum_os[1]} and later, loads {' '.join(sorted(info.libraries))}"
    return runs_or_not(path, host, platform, checked)


def check_binary(platform: Platform, path: Path, host: str) -> str:
    """What the binary was checked for, in one line; raises on a mismatch."""
    if platform.windows:
        return check_windows(path, host, platform)
    if platform.macos:
        return check_macos(path, host, platform)
    info = release_elf.read(path)
    if info.machine != platform.elf_machine:
        raise RuntimeError(f"{path}: ELF machine {info.machine}, expected {platform.elf_machine}")
    if info.interpreter != platform.interpreter:
        raise RuntimeError(f"{path}: interpreter {info.interpreter}, expected {platform.interpreter}")
    misaligned = info.misaligned(platform.page)
    if misaligned:
        raise RuntimeError(f"{path}: segments not aligned to {platform.page}-byte pages (offset, address, align): {misaligned}")
    extra = set(info.needed) - ALLOWED_LIBRARIES - {Path(platform.interpreter or "").name}
    if extra:
        raise RuntimeError(f"{path}: needs {sorted(extra)}")
    newest = info.max_glibc()
    if newest is not None and newest > GLIBC_FLOOR:
        raise RuntimeError(f"{path}: needs glibc {newest}, above the floor {GLIBC_FLOOR}")
    if platform.arm_arch is not None:
        lowest, highest = platform.arm_arch
        architecture = info.arm_cpu_arch()
        if architecture is None or not lowest <= architecture <= highest:
            raise RuntimeError(f"{path}: ARM architecture {architecture} (Tag_CPU_arch), expected {lowest}"
                               + (f" to {highest}" if highest != lowest else "") + ": an object of another ARM level was linked in")
    shown = ".".join(map(str, newest)) if newest else "none"
    return (f"ELF machine {info.machine}, {info.interpreter}, segments aligned to {platform.page}, "
            f"needs {' '.join(info.needed)}, glibc symbols up to {shown}"
            + (f", ARM architecture {info.arm_cpu_arch()}" if platform.arm_arch is not None else ""))


def sboms(platform: Platform, epoch: int) -> dict[str, str]:
    """One CycloneDX SBOM per shipped binary (cargo-cyclonedx writes one per
    workspace binary beside its manifest; they are read, then removed)."""
    written = {binary: ROOT / "apps" / binary / f"{binary}_bin.cdx.json" for binary in PLATFORMS["linux-amd64"].binaries}
    env = {**os.environ, "SOURCE_DATE_EPOCH": str(epoch)}
    try:
        run(
            ["cargo", "cyclonedx", "--manifest-path", "apps/oxrtc/Cargo.toml", "--format", "json", "--spec-version", "1.5",
             "--describe", "binaries", "--target", platform.target, "-q"],
            env=env,
        )
        return {binary: release_package.normalize_sbom(written[binary].read_text(encoding="utf-8"), ROOT) for binary in platform.binaries}
    finally:
        for path in written.values():
            path.unlink(missing_ok=True)


def fetch() -> None:
    """Downloads every crate of Cargo.lock, for every platform. The notices
    are made offline (what they say must not depend on what a service answers
    that day), and cargo-about resolves the whole lock file to make them: the
    crates of the other platforms too, which a build for one target never
    downloads. On a machine that has built everything it does nothing; on a
    fresh runner the notices failed without it ("failed to download")."""
    run(["cargo", "fetch", "--locked"])


def workspace_members() -> set[str]:
    """The workspace's own crates by name: what the notices leave out. A path
    crate outside them (third_party/, patched in) is third-party."""
    metadata = json.loads(output(["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked", "--offline"]))
    members = set(metadata["workspace_members"])
    return {package["name"] for package in metadata["packages"] if package["id"] in members}


def notices(platform: Platform, title: str, scratch: Path) -> str:
    reports = []
    for binary in platform.binaries:
        report = scratch / f"about-{binary}.json"
        run(["cargo", "about", "generate", "--format", "json", "-c", "scripts/about.toml", "--offline", "--locked", "--fail",
             "-m", f"apps/{binary}/Cargo.toml", "--target", platform.target, "-o", str(report)])
        reports.append(report)
    return release_notices.render_files(reports, title, workspace_members())


def assemble(platform: Platform, version: str, binaries: Path, out: Path, epoch: int, host: str) -> list[str]:
    """The archive and its SBOMs for one platform; returns the files written."""
    top = f"oxrtc-{version}-{platform.name}"
    needles = release_paths.candidates()
    for binary in platform.binaries:
        built = binaries / platform.executable(binary)
        print(f"  {platform.executable(binary)}: {check_binary(platform, built, host)}", flush=True)
        leaked = release_paths.scan(built, needles)
        if leaked:
            raise RuntimeError(f"{built} names a path of this machine: {leaked}")
    with tempfile.TemporaryDirectory(prefix="oxrtc-release-") as scratch_name:
        scratch = Path(scratch_name)
        notice_file = scratch / "THIRD_PARTY_NOTICES.txt"
        notice_file.write_text(notices(platform, f"Third-party notices: oxrtc {version}, {platform.name}", scratch), encoding="utf-8", newline="\n")
        entries = [release_package.Entry(platform.executable(binary), binaries / platform.executable(binary), executable=True)
                   for binary in platform.binaries]
        entries += [release_package.Entry(name, data=committed(name)) for name in ("LICENSE-MIT", "LICENSE-APACHE", "README.md")]
        entries.append(release_package.Entry("THIRD_PARTY_NOTICES.txt", notice_file))
        if platform.linux:
            # The hardened unit (docs/PACKAGING.md), as committed.
            entries.append(release_package.Entry("packaging/systemd/oxrtc.service", data=committed("packaging/systemd/oxrtc.service")))
        written = []
        for binary, sbom in sboms(platform, epoch).items():
            name = f"{binary}-{version}-{platform.name}.cdx.json"
            (out / name).write_text(sbom, encoding="utf-8", newline="\n")
            entries.append(release_package.Entry(f"sbom/{binary}.cdx.json", out / name))
            written.append(name)
        archive = f"{top}.zip" if platform.windows else f"{top}.tar.gz"
        writer = release_package.write_zip if platform.windows else release_package.write_tar_gz
        writer(out / archive, top, entries, epoch)
        written.append(archive)
    return written


def default_version(dirty: bool) -> str:
    version = next(line.split('"')[1] for line in (ROOT / "Cargo.toml").read_text(encoding="utf-8").splitlines()
                   if line.startswith("version = "))
    commit = output(["git", "rev-parse", "--short=7", "HEAD"])
    return f"v{version}-{commit}{'-dirty' if dirty else ''}"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--out", type=Path, help="directory for the assets (created)")
    parser.add_argument("--print-env", action="store_true",
                        help="print NAME=value for what the build of --platform adds to the environment (path remapping, "
                             "C flags), then stop: CI builds with it to check the binary (ci.yml, release-paths)")
    parser.add_argument("--platform", action="append", choices=sorted(PLATFORMS), help="repeatable; default: all three")
    parser.add_argument("--version", help="the assets' version, e.g. v0.1.0 (default: v<workspace version>-<commit>)")
    parser.add_argument("--builder", choices=("auto", "cargo", "zigbuild"), default="auto",
                        help="cargo for a native or a configured cross build, zigbuild for Linux from elsewhere")
    parser.add_argument("--no-sums", action="store_true", help="leave SHA256SUMS to the caller (release.yml's publish job)")
    parser.add_argument("--allow-dirty", action="store_true", help="build from a tree with uncommitted changes")
    args = parser.parse_args(argv)
    if args.print_env:
        for name in args.platform or list(PLATFORMS):
            before = dict(os.environ)
            for key, value in build_environment(PLATFORMS[name], before).items():
                if before.get(key) != value:
                    print(f"{key}={value}")
        return 0
    if args.out is None:
        parser.error("--out is required")

    dirty = bool(output(["git", "status", "--porcelain", "--untracked-files=no"]))
    if dirty and not args.allow_dirty:
        print("the tree has uncommitted changes; commit them or pass --allow-dirty", file=sys.stderr)
        return 1
    version = args.version or default_version(dirty)
    epoch = int(output(["git", "log", "-1", "--format=%ct"]))
    host = host_target()
    args.out.mkdir(parents=True, exist_ok=True)
    out = args.out.resolve()

    fetch()
    written: list[str] = []
    for name in args.platform or list(PLATFORMS):
        platform = PLATFORMS[name]
        builder = builder_for(platform, host, args.builder)
        print(f"== {platform.name} ({platform.target}, {builder})", flush=True)
        written += assemble(platform, version, build(platform, builder), out, epoch, host)
    if not args.no_sums:
        release_package.write_sums(out, written)
        release_package.verify_sums(out)
    for name in written + ([] if args.no_sums else [release_package.SUMS]):
        print(f"  {out / name}  {(out / name).stat().st_size} bytes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
