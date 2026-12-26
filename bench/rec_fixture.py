"""The recorded tree of REC2 and REC3, built from one segment MediaMTX wrote (F19B2).

`rec_tree.build` repeats a fixture into N consecutive segments; the fixture is a real recording, so that every
contender reads the same believable bytes (an `mtxi` box, a moov, parts) and none of them is fed a file one server
wrote only for itself. The fixture is made once, by a short run of MediaMTX recording the scenario's own camera
profile, and kept under `bench/results/_fixtures/` (git-ignored with the rest of results/) keyed by what it holds.

    path, seconds = fixture(profile, segment_s)           # makes it the first time
    facts = build_tree(workdir, section, profile)         # N segments ending now, under workdir/<stream>/
"""

from __future__ import annotations

import hashlib
import json
import subprocess
import tempfile
from datetime import datetime, timedelta
from pathlib import Path

import rec_tree
from common import BENCH, binary

FIXTURES = BENCH / "results" / "_fixtures"


def probe_duration(path: Path) -> float | None:
    """The length FFmpeg reads from a closed segment, seconds; None when it cannot say."""
    ffprobe = binary("ffprobe")
    if ffprobe is None:
        return None
    try:
        out = subprocess.run([ffprobe, "-v", "error", "-show_entries", "format=duration", "-of", "json", str(path)],
                             capture_output=True, text=True, timeout=60, check=False).stdout
        value = json.loads(out)["format"]["duration"]
        return float(value)
    except (OSError, subprocess.TimeoutExpired, KeyError, ValueError, TypeError):
        return None


def fixture_key(profile: dict, segment_s: int) -> str:
    """A name that changes when what the fixture holds does (the picture, the sound, the segment length)."""
    text = json.dumps({"profile": profile, "segment_s": segment_s, "format": 1}, sort_keys=True)
    return hashlib.sha256(text.encode()).hexdigest()[:12]


def make_fixture(data: dict, segment_s: int, dest: Path) -> Path:
    """Run MediaMTX for two segments and a few seconds, recording `data`'s camera, and keep the first closed segment."""
    import run as runner  # imported here: run.py imports this module's neighbours

    scenario = {"id": "RECFIX", "title": "fixture", "measures": ["record"], "status": "ready",
                "duration_s": segment_s * 2 + 8, "cameras": {"count": 1, "profile": data["cameras"]["profile"]},
                "record": {"format": "fmp4", "segment_s": segment_s, "part_ms": 500}}
    with tempfile.TemporaryDirectory(prefix="rec-fixture-") as tmp:
        session = Path(tmp)
        result = runner.Run(scenario, runner.adapter("mediamtx"), 0, session, None).execute()
        if result.get("status") != "ok":
            raise RuntimeError(f"the fixture run failed: {result.get('error')}")
        files = sorted(session.rglob("*.mp4"), key=lambda p: (p.stat().st_mtime, p.name))
        if len(files) < 2:
            raise RuntimeError(f"the fixture run left {len(files)} segment(s); it needs one closed segment")
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(files[0].read_bytes())  # the first one: the last is the one still open at the stop
    return dest


def fixture(data: dict, segment_s: int) -> tuple[Path, float]:
    """The fixture file for this scenario's camera profile, and its real length in seconds."""
    path = FIXTURES / f"rec_{fixture_key(data['cameras']['profile'], segment_s)}.mp4"
    if not path.is_file() or path.stat().st_size == 0:
        make_fixture(data, segment_s, path)
    seconds = probe_duration(path)
    if not seconds or seconds <= 0:
        raise RuntimeError(f"FFmpeg cannot read the length of the fixture {path.name}")
    return path, seconds


def build_tree(dest: Path, section: dict, data: dict, *, now: datetime | None = None) -> dict:
    """`section['segments']` consecutive segments of the fixture under `dest/<stream>/`, the last one ending `now`;
    the facts the run records about it (what is in it, so that a row can say which tree it read)."""
    path, seconds = fixture(data, section["segment_s"])
    end = now or datetime.now().astimezone()
    start = end - timedelta(seconds=section["segments"] * seconds)
    written = rec_tree.build(path, dest, count=section["segments"], segment_s=seconds, stream=section["stream"],
                             start=start)
    total = sum(p.stat().st_size for p in written)
    return {"segments": len(written), "segment_s": seconds, "stream": section["stream"], "bytes": total,
            "start": start.isoformat(), "end": end.isoformat(), "fixture": path.name}
