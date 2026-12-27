#!/usr/bin/env python3
"""Runs the cases against oxrtc and diffs them with the goldens.

    python -I scripts/paths_diff/diff.py --oxrtc <exe> [--only ID ...] [--live]

Without `--live` only the file's verdict is compared (`oxrtc --validate-conf`): accepted or refused, and the words.
`--live` also starts oxrtc and replays names and actions; it needs the paths engine (PC3) and the paths API (PA1) and
says so until they exist. A difference a case explains (`differs:` with a decision number) is listed, never hidden; an
entry that explains nothing is reported too (a stale excuse is a lie). Exit 1 on any unexplained difference.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import compare  # noqa: E402
import model  # noqa: E402
from gateway import write_atomic  # noqa: E402


def oxrtc_validate(exe: str, file_text: str, workdir: Path) -> dict:
    """oxrtc's own dry run on the case's sections: accepted, or refused with its last message line."""
    path = workdir / "oxrtc-validate.yml"
    write_atomic(path, file_text)
    run = subprocess.run([exe, "--validate-conf", str(path)], capture_output=True, text=True, timeout=60, cwd=workdir)
    if run.returncode == 0:
        return {"accepted": True}
    lines = [line for line in (run.stdout + run.stderr).strip().splitlines() if line.strip()]
    return {"accepted": False, "message": lines[-1].strip() if lines else ""}


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--oxrtc", required=True)
    ap.add_argument("--only", nargs="*", default=[])
    ap.add_argument("--live", action="store_true")
    ap.add_argument("--camera", default="127.0.0.1:9", help="what {camera} stands for in a validate-only run")
    args = ap.parse_args(argv)
    if args.live:
        print("--live needs Hub::resolve (PC3) and the paths API (PA1): not on origin/main yet", file=sys.stderr)
        return 2
    cases = [c for c in model.load_cases() if not args.only or c.id in args.only]
    work = Path(tempfile.mkdtemp(prefix="paths-diff-oxrtc-"))
    failed = 0
    for case in cases:
        golden = model.load_golden(case.id)
        if golden is None:
            print(f"{case.id}: NO GOLDEN (run record.py)")
            failed += 1
            continue
        actual = {"validate": oxrtc_validate(args.oxrtc, model.substitute(golden["file"], args.camera), work)}
        differences = compare.diff({"validate": golden["validate"]}, actual)
        explained, unexplained, unused = compare.classify(differences, case.differs)
        status = "same" if not differences else "explained" if not unexplained else "UNEXPLAINED"
        print(f"{case.id}: {status}")
        for (where, want, got), entry in explained:
            print(f"    {where}: {entry['decision']} - {entry['why']}")
        for where, want, got in unexplained:
            print(f"    {where}: MediaMTX {want!r} / oxrtc {got!r}")
        for entry in unused:
            print(f"    stale excuse: {entry['where']} ({entry['decision']})")
        failed += bool(unexplained or unused)
    print(f"{len(cases)} cases, {failed} failing")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
