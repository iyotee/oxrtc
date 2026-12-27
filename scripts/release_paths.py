"""A release names no path of the machine that built it.

A Rust binary carries the paths of its sources (panic locations, debug
information, the paths a C compiler records), and a build that is not told
otherwise writes the builder's home directory, user name and checkout into it:
into a file that is then published. release_local.py builds with
`--remap-path-prefix` (and the C compilers' `-ffile-prefix-map`) so that none
does, and this module is what checks it: it looks for the machine's own paths in
every binary (and in every file of an archive) and fails when it finds one.

    python scripts/release_paths.py dist/oxrtc-v0.3.0-linux-amd64.tar.gz target/release/oxrtc

Run by release_local.py on each binary it built, and by release.yml, on the
runner, on the archives it is about to publish.
"""

from __future__ import annotations

import os
import re
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# A needle shorter than this (a bare drive, "/", "/root") names nothing of the
# machine in particular and would match any binary.
_MIN_LENGTH = 6
# What a file may legitimately say that a needle could be a prefix of.
_SKIP = {"/tmp", "/usr", "/usr/local", "/home", "/var", "/opt", "/root"}


def candidates(environ: dict[str, str] | None = None) -> list[str]:
    """The paths of this machine a build could leak: the checkout, the home
    directory, cargo's and rustup's, the runner's workspace and the target
    directory. Each is given in both separators, since a Windows build writes
    either."""
    environ = dict(os.environ) if environ is None else environ
    home = Path(environ.get("HOME") or environ.get("USERPROFILE") or Path.home())
    raw = [
        str(ROOT),
        str(home),
        environ.get("CARGO_HOME") or str(home / ".cargo"),
        environ.get("RUSTUP_HOME") or str(home / ".rustup"),
        environ.get("CARGO_TARGET_DIR", ""),
        environ.get("GITHUB_WORKSPACE", ""),
        environ.get("RUNNER_WORKSPACE", ""),
        environ.get("RUNNER_TEMP", ""),
    ]
    found: list[str] = []
    for path in raw:
        for variant in (path, path.replace("\\", "/"), path.replace("/", "\\")):
            variant = variant.rstrip("/\\")
            if len(variant) >= _MIN_LENGTH and variant not in _SKIP and variant not in found:
                found.append(variant)
    return found


# A Windows path in its 8.3 form (`C:\\Users\\RUNNER~1\\CARGO~1\\registry`). A C
# compiler that is handed a short path writes it into `__FILE__`, and no needle
# made from the long name finds it: the Windows binaries of the first release
# workflow run carried `C:\\Users\\RUNNER~1\\CARGO~1\\registry\\src\\INDEXC~1.IO-\\AWS-LC~2.0\\...`
# past a check that knew only `C:\\Users\\runneradmin`. A name is at most eight
# characters before `~N`, a segment has no space, and no part of a legitimate path
# of ours (`C:\\ProgramData\\oxrtc`) holds a tilde and a digit.
SHORT_NAME = re.compile(rb"[A-Za-z]:[\\/](?:[^\\/\s\"<>|*?:\x00-\x1f\x7f-\xff]+[\\/]){0,12}[^\\/\s\"<>|*?:\x00-\x1f\x7f-\xff]{1,6}~[0-9]")


def short_names(data: bytes) -> list[str]:
    """The 8.3 Windows paths `data` contains, each up to its short segment."""
    found: list[str] = []
    for match in SHORT_NAME.finditer(data):
        text = match.group().decode("ascii", "replace")
        if text not in found:
            found.append(text)
    return found


def find(data: bytes, needles: list[str]) -> list[str]:
    """The needles `data` contains, whatever their case (a drive letter, a
    user name: Windows writes either), and the 8.3 paths it names."""
    lowered = data.lower()
    return [needle for needle in needles if needle.lower().encode("utf-8") in lowered] + short_names(data)


def scan_file(path: Path, needles: list[str]) -> list[str]:
    return find(path.read_bytes(), needles)


def scan_archive(path: Path, needles: list[str]) -> dict[str, list[str]]:
    """Every file of a .tar.gz or .zip that holds a needle, with the needles."""
    found: dict[str, list[str]] = {}
    if path.name.endswith(".zip"):
        with zipfile.ZipFile(path) as archive:
            for info in archive.infolist():
                if not info.is_dir() and (hits := find(archive.read(info), needles)):
                    found[info.filename] = hits
    else:
        with tarfile.open(path, "r:gz") as archive:
            for member in archive:
                handle = archive.extractfile(member) if member.isfile() else None
                if handle is not None and (hits := find(handle.read(), needles)):
                    found[member.name] = hits
    return found


def scan(path: Path, needles: list[str]) -> dict[str, list[str]]:
    if path.name.endswith((".zip", ".tar.gz")):
        return scan_archive(path, needles)
    hits = scan_file(path, needles)
    return {path.name: hits} if hits else {}


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    needles = candidates()
    extra = [args[i + 1] for i, arg in enumerate(args[:-1]) if arg == "--needle"]
    paths = [Path(arg) for i, arg in enumerate(args) if arg != "--needle" and (i == 0 or args[i - 1] != "--needle")]
    if not paths:
        print("usage: release_paths.py [--needle <path>]... <binary or archive>...", file=sys.stderr)
        return 2
    needles += extra
    failed = False
    for path in paths:
        found = scan(path, needles)
        for name, hits in found.items():
            print(f"{path}: {name} names {', '.join(sorted(set(hits)))}", file=sys.stderr)
        if found:
            failed = True
        else:
            print(f"{path}: no path of this machine ({len(needles)} looked for)")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
