"""Process-TREE CPU and memory, sampled every second (psutil).

The tree is the root process and every descendant found at each sample: the
server under test and its FFmpeg children (go2rtc's transcodes, MediaMTX's
runOnDemand, oxrtc's sandboxed FFmpeg). CPU is cumulative user+system time,
kept per process (pid + creation time) at its last seen value, so a child that
exits between two samples still counts what it had used when last seen; a child
that lives less than one interval is missed - a known limit, documented in the
README. The machine-wide CPU is recorded beside it, so background load during
the run shows in the data.
"""

from __future__ import annotations

import re
import threading
import time
from collections.abc import Callable
from dataclasses import dataclass, field

import psutil


@dataclass
class TreeSampler:
    root_pid: int
    #: Extra process ids to fold into the tree beside the root's own descendants (F19B1): a
    #: contender that records with a process of its own, not spawned by the server under test
    #: (servers/ffmpeg_seg.py's segment-writing FFmpegs, siblings of go2rtc, not its children).
    #: Called once a sample, so a short-lived helper that has already exited is just not counted.
    extra_pids: Callable[[], list[int]] | None = None
    interval: float = 1.0
    max_samples: int = 7 * 24 * 3600  # bounded: a week at 1 Hz
    samples: list[dict] = field(default_factory=list)
    _stop: threading.Event = field(default_factory=threading.Event, repr=False)
    _thread: threading.Thread | None = field(default=None, repr=False)
    _cpu: dict[tuple[int, float], float] = field(default_factory=dict, repr=False)
    _procs: dict[tuple[int, float], psutil.Process] = field(default_factory=dict, repr=False)
    #: Creation time of the root when first seen: a reused pid is not our server.
    _root_created: float | None = field(default=None, repr=False)
    #: Which camera (`camera_<n>` in its command line) each child works for, by process key.
    _camera: dict[tuple[int, float], str | None] = field(default_factory=dict, repr=False)
    #: Which keys are the server itself (the root), not an FFmpeg child.
    _is_root: dict[tuple[int, float], bool] = field(default_factory=dict, repr=False)
    #: CPU already used when a process was first seen in the FIRST sample (the server's start-up).
    _base: dict[tuple[int, float], float] = field(default_factory=dict, repr=False)
    _first_done: bool = field(default=False, repr=False)
    #: Cumulative (bytes written, write operations) of every process seen, by key: a process that exits keeps
    #: what it wrote in the sum (F19B2: REC1's write bytes/s and ops/s).
    _io: dict[tuple[int, float], tuple[int, int]] = field(default_factory=dict, repr=False)
    #: time.monotonic() when sampling began (every sample's `t` counts from it), None before.
    t0: float | None = field(default=None, repr=False)

    def start(self) -> "TreeSampler":
        psutil.cpu_percent(None)  # prime the machine-wide counter
        self._thread = threading.Thread(target=self._loop, name="tree-sampler", daemon=True)
        self._thread.start()
        return self

    def stop(self) -> list[dict]:
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=5)
        return self.samples

    def camera_cpu_s(self) -> dict[str, float]:
        """CPU seconds the children spent for each camera since sampling began (by command line).

        Only children whose command line names a `camera_<n>` stream are
        counted: go2rtc's and oxrtc's FFmpeg transcodes and MediaMTX's
        runOnDemand ones. The server itself serves every camera at once and
        cannot be split.
        """
        out: dict[str, float] = {}
        for key, cpu in self._cpu.items():
            cam = self._camera.get(key)
            if cam:
                out[cam] = out.get(cam, 0.0) + cpu - self._base.get(key, 0.0)
        return {k: round(v, 3) for k, v in sorted(out.items())}

    def _tree(self) -> list[psutil.Process]:
        try:
            root = psutil.Process(self.root_pid)
            created = root.create_time()
        except psutil.Error:
            return []
        if self._root_created is None:
            self._root_created = created
        elif created != self._root_created:
            return []  # the server exited and its pid now belongs to another process
        try:
            tree = [root, *root.children(recursive=True)]
        except psutil.NoSuchProcess:
            tree = [root]
        seen = {p.pid for p in tree}
        for pid in (self.extra_pids() if self.extra_pids else []):
            if pid in seen:
                continue
            try:
                extra = psutil.Process(pid)
                tree += [extra, *extra.children(recursive=True)]
                seen.add(pid)
            except psutil.NoSuchProcess:
                continue
        return tree

    def sample_once(self, t0: float, previous: dict | None) -> dict:
        now = time.monotonic()
        rss = private = 0
        rss_server = rss_children = 0
        threads = handles = 0
        live = ffmpegs = 0
        for proc in self._tree():
            try:
                key = (proc.pid, proc.create_time())
                proc = self._procs.setdefault(key, proc)
                with proc.oneshot():
                    times = proc.cpu_times()
                    mem = proc.memory_info()
                    if key not in self._is_root:
                        self._is_root[key] = proc.pid == self.root_pid
                        self._camera[key] = None if self._is_root[key] else _camera_of(proc)
                    threads += proc.num_threads()
                    handles += proc.num_handles() if hasattr(proc, "num_handles") else proc.num_fds()
                    try:
                        io = proc.io_counters()
                        self._io[key] = (io.write_bytes, io.write_count)
                    except (psutil.AccessDenied, AttributeError):
                        pass  # a platform or a process with no counters: the series just stays flat
            except (psutil.NoSuchProcess, psutil.AccessDenied, psutil.ZombieProcess):
                continue
            self._cpu[key] = times.user + times.system
            if not self._first_done:
                self._base[key] = self._cpu[key]
            rss += mem.rss
            if self._is_root.get(key):
                rss_server += mem.rss
            else:
                rss_children += mem.rss
                if proc.name().lower().startswith("ffmpeg"):
                    ffmpegs += 1
            private += getattr(mem, "private", 0) or getattr(mem, "uss", 0)
            live += 1
        self._first_done = True
        cpu_total = sum(self._cpu.values())
        cpu_server = sum(v for k, v in self._cpu.items() if self._is_root.get(k))
        sample = {
            "t": round(now - t0, 3),
            "cpu_s": round(cpu_total, 4),
            "cpu_server_s": round(cpu_server, 4),
            "cpu_children_s": round(cpu_total - cpu_server, 4),
            "rss_mb": round(rss / 2**20, 2),
            "rss_server_mb": round(rss_server / 2**20, 2),
            "rss_children_mb": round(rss_children / 2**20, 2),
            "ffmpeg_procs": ffmpegs,
            "private_mb": round(private / 2**20, 2) if private else None,
            "procs": live,
            "threads": threads,
            "handles": handles,
            "machine_cpu_pct": psutil.cpu_percent(None),
            "write_bytes": sum(v[0] for v in self._io.values()),
            "write_ops": sum(v[1] for v in self._io.values()),
        }
        if previous is not None:
            dt = sample["t"] - previous["t"]
            if dt > 0:
                core_pct = 100.0 * (cpu_total - previous["cpu_s"]) / dt
                sample["cpu_pct_core"] = round(core_pct, 2)
                sample["cpu_pct_machine"] = round(core_pct / (psutil.cpu_count() or 1), 3)
        return sample

    def _loop(self) -> None:
        t0 = self.t0 = time.monotonic()
        previous = None
        while not self._stop.is_set() and len(self.samples) < self.max_samples:
            previous = self.sample_once(t0, previous)
            self.samples.append(previous)
            self._stop.wait(self.interval)


_CAMERA = re.compile(r"camera_(\d+)")


def _camera_of(proc: psutil.Process) -> str | None:
    """`camera_<n>` named in a child's command line (its FFmpeg input), or None."""
    try:
        found = _CAMERA.search(" ".join(proc.cmdline()))
    except (psutil.Error, OSError):
        return None
    return found.group(0) if found else None


def background_load(seconds: float = 3.0, top: int = 5) -> dict:
    """Machine load just before a run: overall CPU, memory, and the busiest processes."""
    procs = []
    for proc in psutil.process_iter(["name"]):
        try:
            proc.cpu_percent(None)
            procs.append(proc)
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            continue
    overall = psutil.cpu_percent(interval=seconds)
    busy = []
    for proc in procs:
        try:
            busy.append((proc.cpu_percent(None), proc.info["name"]))
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            continue
    busy.sort(reverse=True)
    cores = psutil.cpu_count() or 1
    return {
        "window_s": seconds,
        "machine_cpu_pct": overall,
        "memory_available_mb": round(psutil.virtual_memory().available / 2**20),
        "top": [{"name": name, "cpu_pct_machine": round(pct / cores, 2)} for pct, name in busy[:top]],
    }


def _rate(first: dict, last: dict, key: str) -> float | None:
    """How fast a cumulative counter grew between two samples; None when a sample lacks it or no time passed."""
    span = last["t"] - first["t"]
    if span <= 0 or first.get(key) is None or last.get(key) is None:
        return None
    return (last[key] - first[key]) / span


def summarize(samples: list[dict], skip_s: float = 2.0) -> dict:
    """Per-run figures from the samples: means over the steady part (after `skip_s`)."""
    steady = [s for s in samples if s.get("t", 0) >= skip_s and "cpu_pct_core" in s]
    if not steady:
        return {}

    def mean(key: str) -> float | None:
        values = [s[key] for s in steady if s.get(key) is not None]
        return sum(values) / len(values) if values else None

    first, last = steady[0], steady[-1]
    span = last["t"] - first["t"]
    split = {}
    if span > 0 and "cpu_server_s" in last:
        split = {
            "cpu_server_pct_core_mean": 100.0 * (last["cpu_server_s"] - first["cpu_server_s"]) / span,
            "cpu_children_pct_core_mean": 100.0 * (last["cpu_children_s"] - first["cpu_children_s"]) / span,
            "rss_server_mb_mean": mean("rss_server_mb"),
            "rss_children_mb_mean": mean("rss_children_mb"),
            "ffmpeg_procs_mean": mean("ffmpeg_procs"),
            "ffmpeg_procs_max": max(s["ffmpeg_procs"] for s in steady),
        }
    return {
        **split,
        "cpu_pct_core_mean": mean("cpu_pct_core"),
        "cpu_pct_machine_mean": mean("cpu_pct_machine"),
        "cpu_s_per_s": (last["cpu_s"] - first["cpu_s"]) / span if span > 0 else None,
        "rss_mb_mean": mean("rss_mb"),
        "rss_mb_max": max(s["rss_mb"] for s in steady),
        "private_mb_mean": mean("private_mb"),
        "machine_cpu_pct_mean": mean("machine_cpu_pct"),
        "write_bytes_per_s": _rate(first, last, "write_bytes"),
        "write_ops_per_s": _rate(first, last, "write_ops"),
        "handles_max": max(s["handles"] for s in steady),
        "threads_max": max(s["threads"] for s in steady),
    }
