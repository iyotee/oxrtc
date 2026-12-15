"""How fresh the newest byte on disk is while a server records (F19B1, PLAN-F19-REC.md item 5).

Sampled independently of TreeSampler's per-process CPU/RSS samples (sample.py): a recorder's
newest durable byte lives in a directory tree, not a process counter. DurabilitySampler polls
`root` every `interval` (default 0.1 s, the plan's "sampled by file size/mtime every 100 ms")
for the latest `st_mtime` of any regular file under it, and records how far that lags behind
the poll's own wall clock: a recorder that falls behind its camera shows a growing lag, one
that never wrote anything yet shows no figure at all (`lag_s: None`) rather than a false zero.
"""

from __future__ import annotations

import os
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path


def newest_mtime(root: Path, *, max_files: int = 100_000) -> float | None:
    """The latest `st_mtime` of any regular file under `root` (a bounded walk, as the recording
    store's own walker is bounded, 3.1 of PLAN-F19-REC.md; symlinks never followed - a sampler
    that followed one out of the tree would time a file that is not the recording's own); None
    when `root` does not exist yet or holds nothing (a run whose first segment has not closed)."""
    if not root.is_dir():
        return None
    newest = None
    seen = 0
    for dirpath, _dirnames, filenames in os.walk(root, followlinks=False):
        for name in filenames:
            seen += 1
            if seen > max_files:
                return newest
            try:
                mtime = os.lstat(os.path.join(dirpath, name)).st_mtime
            except OSError:
                continue
            if newest is None or mtime > newest:
                newest = mtime
    return newest


def tree_summary(root: Path, began_at: float) -> dict:
    """What a recording run left on disk, read once at the end (run.py's `record_summary`):
    every regular file's size and mtime under `root` (one directory per stream, as every
    contender's `record_dir()` lays it out) - files and bytes written, how long after the run
    began (`began_at`, a `time.time()`) the first file appeared, and the gaps between
    consecutive files' own mtimes as a proxy for segment length (real for MediaMTX, oxrtc and
    the FFmpeg-copy contender alike: none of them needs a `mtxi` box read to get it, unlike
    `rec_tree.py`'s synthetic trees, which have no run of their own to measure against).
    The newest file may still be open at the moment of this scan (its last part not written
    yet): counted in `files`/`bytes`, left out of `segment_lengths_s`, whose last entry would
    otherwise be "how long it has been open so far", not a segment length."""
    files: list[tuple[float, int]] = []
    if root.is_dir():
        for dirpath, _dirnames, filenames in os.walk(root, followlinks=False):
            for name in filenames:
                try:
                    stat = os.lstat(os.path.join(dirpath, name))
                except OSError:
                    continue
                files.append((stat.st_mtime, stat.st_size))
    files.sort()
    mtimes = [m for m, _ in files]
    closed = mtimes[:-1]
    return {
        "files": len(files),
        "bytes": sum(size for _, size in files),
        "first_file_delay_s": (mtimes[0] - began_at) if mtimes else None,
        "segment_lengths_s": [b - a for a, b in zip(closed, closed[1:])],
    }


@dataclass
class DurabilitySampler:
    """Polls `root` every `interval` seconds on a thread of its own, from `start()` to `stop()`;
    `samples` afterwards is the durability-lag series (`work.py`'s `durability_lag` summarizes
    it). Mirrors `sample.TreeSampler`'s start/stop shape so a run (run.py) manages both alike."""

    root: Path
    interval: float = 0.1
    max_samples: int = 24 * 3600 * 10  # bounded: a day at 10 Hz
    samples: list[dict] = field(default_factory=list)
    _stop: threading.Event = field(default_factory=threading.Event, repr=False)
    _thread: threading.Thread | None = field(default=None, repr=False)

    def start(self) -> "DurabilitySampler":
        self._thread = threading.Thread(target=self._loop, name="durability-sampler", daemon=True)
        self._thread.start()
        return self

    def stop(self) -> list[dict]:
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=5)
        return self.samples

    def sample_once(self) -> dict:
        now = time.time()
        mtime = newest_mtime(self.root)
        return {"t": now, "lag_s": (now - mtime) if mtime is not None else None}

    def _loop(self) -> None:
        while not self._stop.is_set() and len(self.samples) < self.max_samples:
            self.samples.append(self.sample_once())
            self._stop.wait(self.interval)
