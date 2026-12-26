"""What the recording scenarios (REC1 to REC5, S02) do beside a plain run, and read back afterwards (F19B2).

run.py calls four things, each a no-op for a scenario without the key it reads:

    facts = rec_run.prepare(run, server)         before the server starts: the tree of `record_tree`, the volume of `disk`
    driver = rec_run.make(run, server, sampler, durability, t0, wants)
    driver.go()                                  in place of the idle wait: playback load, kill loop, probes
    record["rec"] = driver.result()              what the driver measured
    rec_run.after_stop(record, run, server)      with the server stopped: the frame-code audit, the tree removed

The playback client (rec_client.py) and the kill loop (rec_crash.py) hold the measuring; this file orders it.
"""

from __future__ import annotations

import shutil
import subprocess
import threading
import time
from pathlib import Path

import rec_audit
import rec_client
import rec_crash
import rec_fixture
import record_keys


def active(data: dict) -> bool:
    """Whether the scenario asks for anything beyond a plain recording run."""
    return any(data.get(k) is not None for k in ("record_tree", "playback_load", "crash", "probe", "disk"))


def base_url(server) -> str | None:
    """The playback listener of the run's contender, or None when it serves none."""
    if not (server.record or server.playback) or server.lacks("playback"):
        return None
    return f"http://127.0.0.1:{server.playback_port}"


def prepare(run, server) -> dict | None:
    """Before the server starts: the tree and the volume a scenario asks for. The facts go in the run's record."""
    data = run.data
    facts: dict = {}
    if tree := record_keys.section(data, "record_tree"):
        facts["tree"] = rec_fixture.build_tree(server.record_dir(), tree, data)
    if disk := record_keys.section(data, "disk"):
        facts["disk"] = mount_tmpfs(server.record_dir(), disk["size_mib"])
    return facts or None


def mount_tmpfs(path: Path, size_mib: int) -> dict:
    """A tmpfs of `size_mib` MiB over `path` (Linux, as root): REC5's volume. Raises when it cannot, so that the run
    is an error with the reason and never a recording on the system disk that happened to fit."""
    path.mkdir(parents=True, exist_ok=True)
    argv = ["mount", "-t", "tmpfs", "-o", f"size={size_mib}m", "tmpfs", str(path)]
    done = subprocess.run(argv, capture_output=True, text=True, timeout=30, check=False)
    if done.returncode != 0:
        raise RuntimeError(f"cannot mount a {size_mib} MiB tmpfs on {path}: {(done.stderr or done.stdout).strip()}")
    return {"size_mib": size_mib, "mount": str(path)}


def unmount(path: Path) -> None:
    subprocess.run(["umount", str(path)], capture_output=True, timeout=30, check=False)


def make(run, server, sampler, durability_sampler, t0: float, wants: set[str]):
    """The driver of this run, or None for a scenario with nothing extra to do."""
    if not active(run.data):
        return None
    return Driver(run, server, sampler, durability_sampler, t0, wants)


class Driver:
    def __init__(self, run, server, sampler, durability_sampler, t0: float, wants: set[str]):
        self.run, self.server, self.sampler, self.dur, self.t0, self.wants = run, server, sampler, durability_sampler, t0, wants
        self.data = run.data
        self.base = base_url(server)
        self.stream = (record_keys.section(self.data, "record_tree") or {}).get("stream") or server.stream(1)
        self.out: dict = {"base": bool(self.base)}
        self._stop = threading.Event()
        self._threads: list[threading.Thread] = []

    def _rel(self) -> float:
        """Seconds on the sampler's clock (its samples' `t`), so that a window can be read against them."""
        return time.monotonic() - (self.sampler.t0 or time.monotonic())

    def go(self) -> None:
        """Start the background watchers, run the foreground work (it blocks as long as it needs), leave the rest of
        the run's length to the caller."""
        if record_keys.section(self.data, "probe") and self.base:
            self._spawn(self._probe_loop)
        if record_keys.section(self.data, "disk"):
            self._spawn(self._disk_watch)
        if self.data.get("playback_load") is not None:
            self.out["playback"] = self._playback_load()
        if crash := record_keys.section(self.data, "crash"):
            self.out["crash"] = self._crash(crash)

    def _spawn(self, target) -> None:
        thread = threading.Thread(target=target, daemon=True, name=f"rec-{target.__name__}")
        thread.start()
        self._threads.append(thread)

    def stop(self) -> None:
        self._stop.set()
        for thread in self._threads:
            thread.join(timeout=10)

    def result(self) -> dict:
        self.stop()
        return self.out

    # -- REC2 ---------------------------------------------------------------------------------------------------
    def _playback_load(self) -> dict:
        load = record_keys.section(self.data, "playback_load")
        out: dict = {"stream": self.stream, "get_s": load["get_s"], "concurrent": load["concurrent"]}
        if not self.base:
            out["error"] = "no playback route"
            return out
        out["cold_list"] = {k: v for k, v in rec_client.list_spans(self.base, self.stream).items() if k != "spans"}
        warm = [rec_client.list_spans(self.base, self.stream) for _ in range(load["warm_lists"])]
        out["warm_list_s"] = [w["seconds"] for w in warm if w["ok"]]
        spans = warm[-1]["spans"] if warm and warm[-1]["ok"] else []
        out["spans"] = len(spans)
        bounds = rec_client.span_bounds(spans)
        if bounds is None:
            out["error"] = "the list holds no span"
            return out
        first, total = bounds
        out["covered_s"] = total
        want = min(float(load["get_s"]), total)
        middle = first + _seconds((total - want) / 2)
        out.update(ttfb_start_s=[], ttfb_middle_s=[], batches=[], windows=[])
        for _ in range(load["repeats"]):
            for key, at in (("ttfb_start_s", first), ("ttfb_middle_s", middle)):
                got = rec_client.get_range(self.base, self.stream, at, want, read=False)
                out[key].append(got["ttfb_s"] if got["ok"] else None)
            begin = self._rel()
            batch = rec_client.concurrent_gets(self.base, self.stream, middle, want, None, load["concurrent"],
                                               stop=self._stop)
            out["windows"].append([begin, self._rel()])
            out["batches"].append({k: v for k, v in batch.items() if k != "gets"}
                                  | {"errors": sorted({g["error"] for g in batch["gets"] if g.get("error")})})
        return out

    # -- REC3 ---------------------------------------------------------------------------------------------------
    def _crash(self, section: dict) -> dict:
        record = record_keys.record(self.data) or {}

        def restart() -> None:
            self.server.start(self.wants)

        ctx = rec_crash.Context(self.server, self.dur, section, record, stream=self.stream, base=self.base,
                                headers=None, restart=restart)
        kills = rec_crash.crash_loop(ctx, section["kills"], self._stop.is_set)
        return {"kills": kills, "summary": rec_crash.summary(kills), "part_ms": record.get("part_ms")}

    # -- S02 (and any scenario with `probe:`) --------------------------------------------------------------------
    def _probe_loop(self) -> None:
        section = record_keys.section(self.data, "probe")
        probes: list[dict] = []
        self.out["probes"] = probes
        while not self._stop.wait(section["every_s"]):
            probes.append(self._probe_once(section["get_s"]))

    def _probe_once(self, get_s: int) -> dict:
        """A list, then a read of the newest `get_s` seconds the list shows: both timed, neither raising."""
        listed = rec_client.list_spans(self.base, self.stream)
        probe: dict = {"t": self._rel(), "list_ok": listed["ok"], "list_s": listed["seconds"],
                       "spans": len(listed["spans"]), "error": listed["error"], "get_ok": None}
        bounds = rec_client.span_bounds(listed["spans"])
        if bounds is None:
            return probe
        first, total = bounds
        take = min(float(get_s), total)
        got = rec_client.get_range(self.base, self.stream, first + _seconds(total - take), take, stop=self._stop)
        probe.update(get_ok=got["ok"], ttfb_s=got["ttfb_s"], get_s=got["seconds"], bytes=got["bytes"])
        probe["error"] = probe["error"] or got["error"]
        return probe

    # -- REC5 ---------------------------------------------------------------------------------------------------
    def _disk_watch(self) -> None:
        """Free space of the volume twice a second: when it filled, and how little the server left."""
        root = self.server.record_dir()
        disk: dict = {"size_mib": record_keys.section(self.data, "disk")["size_mib"], "full_at_s": None,
                      "min_free_mib": None, "log_lines_at_full": None}
        self.out["disk"] = disk
        while not self._stop.wait(0.5):
            try:
                free = shutil.disk_usage(root).free / 2**20
            except OSError:
                continue
            disk["min_free_mib"] = free if disk["min_free_mib"] is None else min(disk["min_free_mib"], free)
            if disk["full_at_s"] is None and free < 1.0:
                disk["full_at_s"] = self._rel()
                disk["log_lines_at_full"] = log_lines(self.server)
        disk["free_end_mib"] = disk["min_free_mib"]


def _seconds(value: float):
    from datetime import timedelta

    return timedelta(seconds=value)


def log_lines(server) -> int | None:
    """Lines in the server's own log so far (a server that logs a line a write that fails shows it here)."""
    try:
        log = server.workdir / f"{server.name}.log"
        with open(log, "rb") as handle:
            return sum(1 for _ in handle)
    except OSError:
        return None


def after_stop(record: dict, run, server) -> None:
    """With the server stopped: the frame-code audit of what it recorded, REC5's closing figures, the tree removed
    (a gigabyte a run that nothing reads again), the volume released."""
    data = run.data
    rec = record.get("record")
    if rec is not None and data.get("record") is not None and not (data.get("disk") or data.get("record_tree")):
        try:
            rec["audit"] = rec_audit.audit_tree(server.record_dir(), run.profile.width)
        except Exception as err:  # noqa: BLE001 - an audit that fails is a missing figure, not a lost run
            rec["audit"] = {"error": f"{type(err).__name__}: {err}"}
    disk = (record.get("rec") or {}).get("disk")
    if disk is not None:
        disk["alive_at_end"] = record.get("server_alive_at_end")
        disk["log_lines_end"] = log_lines(server)
        samples = record.get("samples") or []
        if disk.get("full_at_s") is not None:
            after = [s for s in samples if s.get("t", 0) >= disk["full_at_s"] and "cpu_pct_core" in s]
            disk["cpu_pct_core_after_full"] = sum(s["cpu_pct_core"] for s in after) / len(after) if after else None
            lines, at_full = disk.get("log_lines_end"), disk.get("log_lines_at_full")
            span = max((samples[-1]["t"] - disk["full_at_s"]) if samples else 0.0, 0.0)
            if lines is not None and at_full is not None and span > 0:
                disk["log_lines_per_s_after_full"] = (lines - at_full) / span
    if data.get("disk"):
        unmount(server.record_dir())
    elif data.get("record_tree"):
        shutil.rmtree(server.record_dir(), ignore_errors=True)
