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


def scan(root: Path, *, max_files: int = 100_000) -> dict[str, tuple[float, int]]:
    """Every regular file under `root` as `relative path -> (st_mtime, size)`: a bounded walk (as the
    recording store's own walker is bounded, 3.1 of PLAN-F19-REC.md), symlinks never followed - a sampler
    that followed one out of the tree would time a file that is not the recording's own. Empty when `root`
    does not exist yet."""
    found: dict[str, tuple[float, int]] = {}
    if not root.is_dir():
        return found
    for dirpath, _dirnames, filenames in os.walk(root, followlinks=False):
        for name in filenames:
            if len(found) >= max_files:
                return found
            full = os.path.join(dirpath, name)
            try:
                stat = os.lstat(full)
            except OSError:
                continue  # gone between the listing and the stat: a retention pass or a rename
            found[os.path.relpath(full, root)] = (stat.st_mtime, stat.st_size)
    return found


def newest_mtime(root: Path, *, max_files: int = 100_000) -> float | None:
    """The latest `st_mtime` of any regular file under `root` (`scan`'s bounded walk); None when `root`
    does not exist yet or holds nothing (a run whose first segment has not closed)."""
    mtimes = [m for m, _ in scan(root, max_files=max_files).values()]
    return max(mtimes) if mtimes else None


def tree_summary(root: Path, began_at: float, born: dict[str, float] | None = None) -> dict:
    """What a recording run left on disk, read once at the end (run.py's `record_summary`):
    every regular file's size and mtime under `root` (one directory per stream, as every
    contender's `record_dir()` lays it out) - files and bytes written, how long after the run
    began (`began_at`, a `time.time()`) the first file appeared, and the gaps between
    consecutive files' own mtimes as a proxy for segment length (real for MediaMTX, oxrtc and
    the FFmpeg-copy contender alike: none of them needs a `mtxi` box read to get it, unlike
    `rec_tree.py`'s synthetic trees, which have no run of their own to measure against).
    The newest file may still be open at the moment of this scan (its last part not written
    yet): counted in `files`/`bytes`, left out of `segment_lengths_s`, whose last entry would
    otherwise be "how long it has been open so far", not a segment length. Each stream is read on its own (a
    camera's files are consecutive in time, the next camera's are not between them).
    `born` (the sampler's first sight of each file, DurabilitySampler.born) dates `first_seen_delay_s`: a file's mtime
    is the last write, which for a recorder that appends is the end of the segment, not its beginning."""
    found = scan(root)
    by_stream: dict[str, list[float]] = {}
    for name, (mtime, _size) in found.items():
        by_stream.setdefault(os.path.dirname(name), []).append(mtime)
    lengths: list[float] = []
    for mtimes in by_stream.values():
        mtimes.sort()
        closed = mtimes[:-1]
        lengths += [b - a for a, b in zip(closed, closed[1:])]
    all_mtimes = sorted(m for m, _ in found.values())
    seen = [born[n] for n in found if born and n in born]
    return {
        "files": len(found),
        "bytes": sum(size for _, size in found.values()),
        "first_file_delay_s": (all_mtimes[0] - began_at) if all_mtimes else None,
        "first_seen_delay_s": (min(seen) - began_at) if seen else None,
        "segment_lengths_s": lengths,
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
    #: Files that disappeared while sampling (F19B2, REC4's retention): `{"name", "deleted_at", "mtime", "size"}`,
    #: `deleted_at` being the first poll that no longer saw it (a `time.time()`), so a deletion is dated to
    #: within `interval`.
    deleted: list[dict] = field(default_factory=list)
    #: When each file was first seen (a `time.time()`, within `interval` of its creation): REC3 dates a segment's
    #: start by it.
    born: dict[str, float] = field(default_factory=dict)
    _seen: dict[str, tuple[float, int]] = field(default_factory=dict, repr=False)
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
        found = scan(self.root)
        for name, (mtime, size) in self._seen.items():
            if name not in found:
                self.deleted.append({"name": name, "deleted_at": now, "mtime": mtime, "size": size})
        for name in found:
            self.born.setdefault(name, now)
        self._seen = found
        mtime = max((m for m, _ in found.values()), default=None)
        return {"t": now, "lag_s": (now - mtime) if mtime is not None else None, "files": len(found),
                "bytes": sum(size for _, size in found.values())}

    def _loop(self) -> None:
        while not self._stop.is_set() and len(self.samples) < self.max_samples:
            self.samples.append(self.sample_once())
            self._stop.wait(self.interval)
