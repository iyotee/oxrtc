#!/usr/bin/env python3
"""Records the goldens: what MediaMTX 1.21.3 does for every case of `cases/*.yaml`.

    python -I scripts/paths_diff/record.py --mediamtx <exe> [--only ID ...] [--check]

Plan N-PATHS-REGEX, PE1. For each case it starts one MediaMTX gateway (ports probed free, loopback only) in front of a
camera server (a second MediaMTX publishing `scripts/smoke_camera.h264` by FFmpeg, copied), asks the case's names,
runs its actions and writes `apps/oxrtc/tests/data/paths_golden/<id>.json`. CI never needs MediaMTX: the goldens are
committed. `--check` records into a temporary folder and fails when a golden on disk differs (run it after a MediaMTX
upgrade or when a case changes); the rig stops only the processes it started.

Run it through `bash K:/LABS/CascadeProjects/oxrtc-lanes/lane-run.sh <lane> python -I scripts/paths_diff/record.py`:
FFmpeg and a dozen servers are heavy next to a measured bench run.
"""

from __future__ import annotations

import argparse
import shutil
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import gateway  # noqa: E402
import model  # noqa: E402
from camera import CameraServer  # noqa: E402
from runner import run_case  # noqa: E402
from targets import MediamtxTarget  # noqa: E402


def record(exe: str, cases: list[model.Case], out: Path, workdir: Path) -> list[Path]:
    camera = CameraServer(exe, workdir / "camera").start()
    target = MediamtxTarget(exe, workdir)
    written = []
    try:
        for case in cases:
            started = time.monotonic()
            golden = run_case(case, target, camera, target.version)
            written.append(model.write_golden(golden, out))
            print(f"{case.id}: {time.monotonic() - started:.1f}s", flush=True)
    finally:
        target.stop()
        camera.stop()
    return written


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--mediamtx", default=gateway.DEFAULT_EXE)
    ap.add_argument("--only", nargs="*", default=[], help="case ids (default: every case)")
    ap.add_argument("--cases", default=str(model.CASES_DIR))
    ap.add_argument("--out", default=str(model.GOLDEN_DIR))
    ap.add_argument("--check", action="store_true", help="record to a temporary folder and compare with --out")
    args = ap.parse_args(argv)
    cases = model.load_cases(Path(args.cases))
    if args.only:
        missing = set(args.only) - {c.id for c in cases}
        if missing:
            print("unknown case ids:", ", ".join(sorted(missing)), file=sys.stderr)
            return 2
        cases = [c for c in cases if c.id in args.only]
    work = Path(tempfile.mkdtemp(prefix="paths-diff-"))
    try:
        out = work / "golden" if args.check else Path(args.out)
        record(args.mediamtx, cases, out, work)
        if not args.check:
            return 0
        stale = [c.id for c in cases if (out / f"{c.id}.json").read_text(encoding="utf-8")
                 != (Path(args.out) / f"{c.id}.json").read_text(encoding="utf-8") if (Path(args.out) / f"{c.id}.json").exists()]
        missing = [c.id for c in cases if not (Path(args.out) / f"{c.id}.json").exists()]
        for cid in stale:
            print("DIFFERS:", cid)
        for cid in missing:
            print("MISSING:", cid)
        return 1 if stale or missing else 0
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
