"""The command a MediaMTX hook runs: one JSON file per launch, with the time it started.

    python recorder.py <directory> <hook key>

One file per launch (never a shared appended log: concurrent appends from many
short-lived processes lose lines on Windows, measured on 2026-12-14 - a property
of a process per event, not of the server). The time is read first, before any
import beyond the standard ones, so the gap between two hooks is the server's.
"""

import json
import os
import sys
import time

started = time.time()


def record(directory: str, hook: str, at: float | None = None) -> None:
    """Write one launch's record: *hook* started at *at* (default: when this process began)."""
    env = {k: v for k, v in os.environ.items() if k.startswith("MTX_") or (k[:1] == "G" and k[1:].isdigit()) or k == "RTSP_PORT"}
    entry = {"t": started if at is None else at, "hook": hook, "pid": os.getpid(), "env": env}
    name = f"{time.time_ns()}-{os.getpid()}.json"
    tmp = os.path.join(directory, name + ".tmp")
    with open(tmp, "w", encoding="utf-8") as handle:
        json.dump(entry, handle)
    os.replace(tmp, os.path.join(directory, name))


def main() -> int:
    if len(sys.argv) < 3:
        return 2
    record(sys.argv[1], sys.argv[2])
    return 0


if __name__ == "__main__":
    sys.exit(main())
