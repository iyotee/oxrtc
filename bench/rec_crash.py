"""REC3: kill the server in the middle of a recording, read what it left, restart it, time how it comes back (F19B2).

One iteration:
    1. wait for a file of this iteration, and `after_s` seconds after it appeared, kill -9 the server tree and the
       recording helpers beside it (the go2rtc contender's FFmpeg writer): `kill_tree`;
    2. read the newest file as FFmpeg does (`file_state`): does it open, how many seconds of picture does it hold;
       the data lost is the moment of the kill minus the end of that picture (the file's start is the first poll that
       saw it, so within the sampler's interval of the real one: a lower bound of the loss when the file was created
       after its first sample, as every recorder does);
    3. start the server again and time (from the start of the process) how long until a byte is written again
       (`resume_s`) and until `/list` answers over the store, which holds the tree of `record_tree` and every
       segment of the iterations before (`list_s`, and the time that call itself took, `list_call_s`).
"""

from __future__ import annotations

import subprocess
import time
from collections.abc import Callable
from pathlib import Path

import psutil

import durability
import rec_client
from common import binary


def kill_tree(pids: list[int]) -> list[int]:
    """kill -9 (TerminateProcess) of every process in `pids` and every descendant of each; the pids killed."""
    victims: list[psutil.Process] = []
    for pid in pids:
        try:
            root = psutil.Process(pid)
            victims += [*root.children(recursive=True), root]
        except psutil.Error:
            continue
    for proc in victims:
        try:
            proc.kill()
        except psutil.Error:
            pass
    psutil.wait_procs(victims, timeout=10)
    return [p.pid for p in victims]


def file_state(path: Path, *, timeout: float = 60.0) -> dict:
    """What FFmpeg makes of one recorded file: `packets`, `playable_s` (first picture to the end of the last one),
    `clean` (it said nothing on its error stream), `valid` (it read at least one picture)."""
    ffprobe = binary("ffprobe")
    out: dict = {"name": path.name, "bytes": None, "packets": 0, "playable_s": None, "clean": False, "valid": False}
    try:
        out["bytes"] = path.stat().st_size
    except OSError as err:
        out["error"] = f"{type(err).__name__}: {err}"
        return out
    if ffprobe is None:
        out["error"] = "ffprobe not found (OXRTC_FFPROBE)"
        return out
    try:
        done = subprocess.run([ffprobe, "-v", "error", "-select_streams", "v:0", "-show_entries",
                               "packet=pts_time,duration_time", "-of", "csv=p=0", str(path)],
                              capture_output=True, text=True, timeout=timeout, check=False)
    except (OSError, subprocess.TimeoutExpired) as err:
        out["error"] = f"{type(err).__name__}: {err}"
        return out
    rows = [line.split(",") for line in done.stdout.splitlines() if line.strip()]
    ends = []
    firsts = []
    for row in rows:
        try:
            pts = float(row[0])
            dur = float(row[1]) if len(row) > 1 and row[1] not in ("", "N/A") else 0.0
        except (ValueError, IndexError):
            continue
        firsts.append(pts)
        ends.append(pts + dur)
    out["packets"] = len(ends)
    out["valid"] = bool(ends)
    out["clean"] = not done.stderr.strip() and done.returncode == 0
    if ends:
        out["playable_s"] = max(ends) - min(firsts)
    if done.stderr.strip():
        out["ffprobe_says"] = done.stderr.strip().splitlines()[0][:160]
    return out


def _changed(now: dict, before: dict) -> bool:
    """Whether a file was added or written to since `before` (a clock's granularity cannot fool a size or a name)."""
    return any(name not in before or before[name] != value for name, value in now.items())


def newest_file(root: Path) -> tuple[str, float, int] | None:
    """(relative name, mtime, size) of the file under `root` written last."""
    found = durability.scan(root)
    if not found:
        return None
    name = max(found, key=lambda n: found[n][0])
    return name, found[name][0], found[name][1]


def wait_for(predicate: Callable[[], object], timeout: float, interval: float = 0.05) -> object:
    """The first truthy answer of `predicate()`, polled until `timeout` seconds; None when none came."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        got = predicate()
        if got:
            return got
        time.sleep(interval)
    return None


def one_kill(ctx: "Context", index: int) -> dict:
    """One iteration of the loop above; every figure it could not read is None with its reason in `error`."""
    root = ctx.server.record_dir()
    before = set(durability.scan(root))
    began = time.time()
    fresh = wait_for(lambda: next((n for n in durability.scan(root) if n not in before), None), ctx.wait_s)
    result: dict = {"index": index, "error": None}
    if not fresh:
        result["error"] = f"no new file within {ctx.wait_s:g} s of the start"
        return result
    born = ctx.born(fresh) or time.time()
    time.sleep(max(0.0, born + ctx.after_s - time.time()))
    pids = [ctx.server.pid, *ctx.server.record_pids()]
    killed_at = time.time()
    result["killed"] = len(kill_tree(pids))
    newest = newest_file(root)
    state = file_state(root / newest[0]) if newest else {"valid": False, "error": "no file"}
    result["file"] = state
    result["file_age_at_kill_s"] = killed_at - born
    playable = state.get("playable_s")
    result["lost_s"] = max(0.0, (killed_at - born) - playable) if playable is not None else None
    result["part_ms"] = ctx.part_ms
    after_kill = durability.scan(root)  # what the dead recorder left: any file that differs from it is written again
    restart = time.time()
    mark = time.monotonic()
    ctx.restart()
    result["healthy_s"] = time.monotonic() - mark
    resumed = wait_for(lambda: _changed(durability.scan(root), after_kill), ctx.resume_wait_s)
    result["resume_s"] = (time.time() - restart) if resumed else None
    listed = _list_until(ctx, restart)
    result.update(listed)
    result["wall_s"] = time.time() - began
    return result


def _list_until(ctx: "Context", restart: float) -> dict:
    """Time `/list` over the store until it answers with spans (None for a contender with no route)."""
    if not ctx.base:
        return {"list_s": None, "list_call_s": None, "list_spans": None, "list_error": "no playback route"}
    deadline = time.monotonic() + ctx.resume_wait_s
    last: dict = {}
    while time.monotonic() < deadline:
        last = rec_client.list_spans(ctx.base, ctx.stream, ctx.headers)
        if last["ok"] and last["spans"]:
            return {"list_s": time.time() - restart, "list_call_s": last["seconds"], "list_spans": len(last["spans"]),
                    "list_error": None}
        time.sleep(0.2)
    return {"list_s": None, "list_call_s": last.get("seconds"), "list_spans": len(last.get("spans") or []),
            "list_error": last.get("error") or "no span"}


class Context:
    """What the loop needs of the run, so that the loop itself is a function of its parts (and testable)."""

    def __init__(self, server, sampler, section: dict, record: dict, *, stream: str, base: str | None,
                 headers: dict | None, restart: Callable[[], None]):
        self.server, self.sampler, self.restart = server, sampler, restart
        self.after_s, self.resume_wait_s = float(section["after_s"]), float(section["resume_wait_s"])
        self.wait_s = self.resume_wait_s
        self.part_ms = record["part_ms"]
        self.stream, self.base, self.headers = stream, base, headers

    def born(self, name: str) -> float | None:
        """When the sampler first saw `name` (a `time.time()`), within its interval."""
        return self.sampler.born.get(name)


def crash_loop(ctx: Context, kills: int, halt: Callable[[], bool] = lambda: False) -> list[dict]:
    """`kills` iterations, stopping early when `halt()` says the run is over."""
    out = []
    for i in range(kills):
        if halt():
            break
        out.append(one_kill(ctx, i + 1))
    return out


def summary(kills: list[dict]) -> dict:
    """The figures the rows read: how many files opened, the worst loss, the slowest resume and list."""
    lost = [k["lost_s"] for k in kills if k.get("lost_s") is not None]
    resume = [k["resume_s"] for k in kills if k.get("resume_s") is not None]
    listed = [k["list_s"] for k in kills if k.get("list_s") is not None]
    return {
        "kills": len(kills),
        "files_valid": sum(1 for k in kills if (k.get("file") or {}).get("valid")),
        "files_clean": sum(1 for k in kills if (k.get("file") or {}).get("clean")),
        "lost_s_mean": sum(lost) / len(lost) if lost else None,
        "lost_s_max": max(lost) if lost else None,
        "resume_s_mean": sum(resume) / len(resume) if resume else None,
        "resume_s_max": max(resume) if resume else None,
        "resumed": len(resume),
        "list_s_mean": sum(listed) / len(listed) if listed else None,
        "list_s_max": max(listed) if listed else None,
        "listed": len(listed),
        "errors": [k["error"] for k in kills if k.get("error")],
    }

