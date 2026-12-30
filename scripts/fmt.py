#!/usr/bin/env python3
"""`cargo fmt` over every crate, one at a time, and over fuzz/.

`cargo fmt --all` hands every file of the workspace to one rustfmt, and on
Windows that command line is too long (os error 206): lanes on Windows pushed
unformatted code because the check could not run. Usage:

    python3 scripts/fmt.py            writes
    python3 scripts/fmt.py --check    exits 1 and names the crates that differ
"""

import json
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def crates() -> list[str]:
    """The packages of the workspace, as cargo names them."""
    said = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        cwd=ROOT, check=True, capture_output=True, encoding="utf-8",
    ).stdout
    return sorted(package["name"] for package in json.loads(said)["packages"])


def commands(names: list[str], check: bool) -> dict[str, list[str]]:
    """One rustfmt run for each crate, and one for the fuzz crate."""
    tail = ["--", "--check"] if check else []
    runs = {name: ["cargo", "fmt", "-p", name, *tail] for name in names}
    runs["fuzz"] = ["cargo", "fmt", "--manifest-path", "fuzz/Cargo.toml", *tail]
    return runs


def main(args: list[str]) -> int:
    if args not in ([], ["--check"]):
        print(__doc__, file=sys.stderr)
        return 2
    runs = commands(crates(), check=bool(args))
    with ThreadPoolExecutor(4) as pool:
        done = dict(zip(runs, pool.map(
            lambda run: subprocess.run(run, cwd=ROOT, capture_output=True, encoding="utf-8", errors="replace"),
            runs.values(),
        )))
    bad = [name for name, run in done.items() if run.returncode != 0]
    for name in bad:
        print(done[name].stdout + done[name].stderr)
    print(f"{len(done)} crates, not formatted: {', '.join(bad) or 'none'}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
