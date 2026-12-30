"""A quiet machine for every measured run, when other work shares the machine.

A compiler or a test suite running beside a measured run makes its CPU, memory and
latency figures worthless. When a hook command is configured, every run is wrapped:

    <hook> acquire <who>    before the run; it returns once the machine is quiet
    <hook> release <who>    after the run, whatever its outcome

The hook is ``OXRTC_BENCH_HOOK``, else the first line of ``bench/.bench-hook`` that is
neither empty nor a ``#`` comment (a local, git-ignored file), else nothing: with no
hook every run starts at once, as before. A hook that fails or cannot be started is
printed and the run goes on, unlocked.

A lock older than 90 minutes is taken for stale by `bench-lock.sh` and `lane-run.sh`, which delete it. A run that
lasts longer (S01, a day) stamps its own lock again every ten minutes while it runs: the lock file is
``OXRTC_BENCH_LOCK_FILE``, else `bench.lock` beside a hook script named `bench-lock.sh`. It stops doing so two
hours past the run's own duration, so that a hung run's lock still goes stale.
"""

from __future__ import annotations

import os
import shlex
import subprocess
import threading
import time
from collections.abc import Callable, Iterator, Mapping
from contextlib import contextmanager
from pathlib import Path

HOOK_FILE = Path(__file__).resolve().parent / ".bench-hook"
#: The longest an acquire may take: the hook's own wait (20 minutes) and a margin.
ACQUIRE_TIMEOUT_S = 30 * 60
RELEASE_TIMEOUT_S = 60
#: How often a run stamps its lock again (the stale rule is 5400 s; the wait for a quiet machine takes up to 1200).
RENEW_EVERY_S = 600.0
#: How long past its own duration (start-up, tear-down) a run goes on renewing.
KEEP_MARGIN_S = 2 * 3600.0


def hook_command(env: Mapping[str, str] | None = None, hook_file: Path = HOOK_FILE) -> list[str]:
    """The hook as an argument list, or [] when none is configured."""
    env = os.environ if env is None else env
    text = env.get("OXRTC_BENCH_HOOK", "").strip()
    if not text and hook_file.is_file():
        lines = (line.strip() for line in hook_file.read_text(encoding="utf-8").splitlines())
        text = next((line for line in lines if line and not line.startswith("#")), "")
    return shlex.split(text) if text else []


def _call(cmd: list[str], verb: str, who: str, timeout: float) -> str | None:
    """One hook call: None when it succeeded, else what went wrong."""
    try:
        done = subprocess.run([*cmd, verb, who], capture_output=True, text=True, timeout=timeout, check=False)
    except (OSError, subprocess.SubprocessError) as err:
        return f"{verb} could not run: {err}"
    if done.returncode != 0:
        said = (done.stdout + done.stderr).strip()[-200:]
        return f"{verb} exited {done.returncode}: {said}"
    return None


def lock_file(cmd: list[str], env: Mapping[str, str] | None = None) -> Path | None:
    """The file the hook's lock is, when it is known."""
    env = os.environ if env is None else env
    named = env.get("OXRTC_BENCH_LOCK_FILE", "").strip()
    if named:
        return Path(named)
    return next((Path(a).with_name("bench.lock") for a in cmd if Path(a).name == "bench-lock.sh"), None)


def renew(lock: Path, who: str, now: float) -> str | None:
    """Stamps the lock `who` holds with `now`, as `<who> <epoch seconds>`; else what was found instead."""
    stamp = f"{who} {int(now)}\n".encode()
    try:
        holder = lock.read_bytes().split()
    except FileNotFoundError:
        try:
            with open(lock, "xb") as file:
                file.write(stamp)
        except OSError as err:
            return f"the lock was removed and could not be taken again: {err}"
        return "the lock had been removed: taken again (something may have run beside this run)"
    except OSError as err:
        return f"the lock could not be read: {err}"
    if not holder or holder[0] != who.encode():
        return f"the lock is held by {holder[0].decode(errors='replace') if holder else 'nobody'}: not renewed"
    fresh = lock.with_name(f"{lock.name}.{os.getpid()}.new")
    try:
        fresh.write_bytes(stamp)
        os.replace(fresh, lock)  # whole or not at all: a lane reads it meanwhile
    except OSError as err:
        fresh.unlink(missing_ok=True)
        return f"the lock could not be renewed: {err}"
    return None


def _keep(lock: Path, who: str, keep_s: float, done: threading.Event, out: Callable[..., None]) -> None:
    """Renews the lock until `done`, for `keep_s` seconds at most."""
    end = time.monotonic() + keep_s
    while not done.wait(RENEW_EVERY_S):
        if time.monotonic() > end:
            out(f"  quiet machine: {who} has outlasted its time: the lock is no longer renewed", flush=True)
            return
        problem = renew(lock, who, time.time())
        if problem:
            out(f"  quiet machine: {problem}", flush=True)


@contextmanager
def quiet_machine(who: str, cmd: list[str] | None = None, out: Callable[..., None] = print,
                  keep_s: float = 0.0) -> Iterator[float]:
    """Holds the hook's lock around the body; yields how long the acquire waited, in seconds.

    `keep_s`: how long the lock is renewed for (the run's duration and `KEEP_MARGIN_S`); 0 never renews.
    """
    cmd = hook_command() if cmd is None else cmd
    if not cmd:
        yield 0.0
        return
    start = time.monotonic()
    problem = _call(cmd, "acquire", who, ACQUIRE_TIMEOUT_S)
    waited = time.monotonic() - start
    out(f"  quiet machine: {problem or f'held after {waited:.0f} s'}", flush=True)
    lock = lock_file(cmd) if keep_s > 0 and problem is None else None
    done = threading.Event()
    keeper = None
    if lock is not None:
        keeper = threading.Thread(target=_keep, args=(lock, who, keep_s, done, out), daemon=True)
        keeper.start()
    try:
        yield waited
    finally:
        done.set()
        if keeper is not None:
            keeper.join()  # before the release: a renewal after it would leave the lock behind
        problem = _call(cmd, "release", who, RELEASE_TIMEOUT_S)
        if problem:
            out(f"  quiet machine: {problem}", flush=True)
