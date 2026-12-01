"""What every family driver needs: the browser probes as Children, the credential, the tree's window."""

from __future__ import annotations

import json
import os
import time
from pathlib import Path

from common import Child, binary

CLIENTS = Path(__file__).resolve().parent.parent / "clients"
HLS_PROBE = CLIENTS / "hls_probe.mjs"
JPEG_PROBE = CLIENTS / "jpeg_probe.mjs"
#: A probe that has not written its answer this long after it should have is stopped.
GRACE_S = 90.0


def go2rtc_www() -> str | None:
    """go2rtc's own web pages (a reference project's client, read from its clone at run time, never copied):
    OXRTC_GO2RTC_WWW, else refs/go2rtc/www beside the folder bench-bin/ the reference binary lives in."""
    given = os.environ.get("OXRTC_GO2RTC_WWW")
    if given:
        return given
    exe = binary("go2rtc")
    if not exe:
        return None
    guess = Path(exe).resolve().parents[2] / "refs" / "go2rtc" / "www"
    return str(guess) if guess.is_dir() else None


def auth(server) -> str | None:
    """The Authorization header value the server's API wants (the proxy adds it), or None."""
    return server.auth_header().get("Authorization")


def run_node(run, script: Path, job: dict, name: str, seconds: float) -> dict:
    """Run a Node probe on `job` for about `seconds` and return its JSON answer ({} with "error" on failure)."""
    node = binary("node")
    if node is None:
        raise FileNotFoundError("node not found (set OXRTC_NODE)")
    workdir = run.dir / "clients"
    workdir.mkdir(parents=True, exist_ok=True)
    job_path, out_path = workdir / f"{name}-job.json", workdir / f"{name}-out.json"
    job = {**job, "www": go2rtc_www()} if script == HLS_PROBE and "www" not in job else job
    job_path.write_text(json.dumps(job), encoding="utf-8")
    out_path.unlink(missing_ok=True)
    child = Child(name, [node, str(script), str(job_path), str(out_path)], workdir / f"{name}.log").start()
    deadline = time.monotonic() + seconds + GRACE_S
    try:
        while child.alive() and time.monotonic() < deadline:
            time.sleep(0.3)
    finally:
        child.stop()
    try:
        return json.loads(out_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {"error": "the probe wrote no answer: " + child.tail(5)}


def play_spec(run, server, kind: str, play_kind: str, name: str, stream: str, wave: int, camera: int = 1,
              seconds: float = 30.0, variant: str = "", **extra) -> dict | None:
    """One play of hls_probe.mjs for `stream` of `kind` (hls, mse, mp4), or None when the server has no such output."""
    path = server.output_path(kind, stream, variant)
    if path is None:
        return None
    spec = {"name": name, "kind": play_kind, "wave": wave, "seconds": seconds, "upstream": server.output_origin(kind),
            "auth": auth(server), **run.clock(camera), **extra}
    spec["page" if play_kind == "player" else "url"] = path
    return spec


def play_total_seconds(plays: list[dict]) -> float:
    """How long a list of plays takes at most: its waves one after the other, a wave as long as its longest play."""
    waves: dict[int, float] = {}
    for p in plays:
        waves[p.get("wave", 0)] = max(waves.get(p.get("wave", 0), 0.0), p.get("pre_ms", 0) / 1000 + p["seconds"] + 5)
    return sum(waves.values())


def cpu_of(run, play: dict, skip_s: float = 0.0) -> dict:
    """The tree's window over a play the probe timed (started_ms, ended_ms)."""
    if not play.get("started_ms") or not play.get("ended_ms"):
        return {}
    return run.window(play["started_ms"], play["ended_ms"], skip_s)


def keep(play: dict) -> dict:
    """A play's figures for the record: everything but the bulky samples."""
    return {k: v for k, v in play.items() if k != "samples"}
