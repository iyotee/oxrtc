"""The reference matrix of HLS as a source: what go2rtc 1.9.15 and MediaMTX 1.21.3 do with each origin, measured.

    python bench/hls_src/matrix.py [--only ts_aac,aes_iv] [--servers go2rtc,mediamtx] [--session NAME]
    python bench/hls_src/matrix.py --list

For each run of cells.py and each server: an origin (origin.py) on a free port presents a fixture (fixtures.py) as
the run says, the server is started with that URL as a stream source and read back over RTSP (stack.py), and one JSON
file per pair keeps the read-back, the server's own account, its log's complaints and the origin's request log
summarised (summary.py). `docs.py` turns a session into docs/COMPATIBILITY.md's table and bench/hls_src/matrix.json.
oxrtc joins as a third column in HSPR3 (a `Server` of stack.py).
"""

from __future__ import annotations

import argparse
import json
import sys
import time
import traceback
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from clients.first_keyframe import first_keyframe  # noqa: E402
from hls_src import cells, fixtures, summary  # noqa: E402
from hls_src.origin import Origin  # noqa: E402
from hls_src.replay import Replay  # noqa: E402
from hls_src.stack import STREAM, VERSIONS, Sampler, Server, now_ms, read_back  # noqa: E402

RESULTS = fixtures.WORK / "results"


def build_origin(run: cells.Run, canary: Origin | None) -> tuple[Origin, str]:
    """The origin of a run, started, and the playlist URL a server is given."""
    root = fixtures.ensure(run.fixture)
    entry = fixtures.FIXTURES[run.fixture].entry
    ctx = {"canary": canary.url if canary else "", "canary_file": (fixtures.WORK / "canary.ts").as_uri()}
    origin = Origin(root=root, rules=run.rules(ctx) if run.rules else [], **run.origin)
    prefix = "/live/" if run.live else "/"
    if run.live:
        names = sorted(p.relative_to(root).as_posix() for p in root.rglob("index.m3u8"))
        origin.replays[prefix] = Replay(root, names, **run.replay)
    origin.start()
    scheme, rest = origin.url.split("://", 1)
    path = run.path or (prefix + entry)
    return origin, f"{scheme}://{run.userinfo}{rest}{path}{run.query}"


def canary_file() -> None:
    """A real TS segment at a fixed place: a server that reads a `file:` URI of a playlist ends up with media."""
    target = fixtures.WORK / "canary.ts"
    if not target.is_file():
        target.write_bytes((fixtures.ensure("ts2_aac") / "seg_001.ts").read_bytes())


def execute(run: cells.Run, name: str, work: Path) -> dict:
    """One run read by one server: everything the cell's rows quote."""
    canary = Origin().start() if run.canary else None
    origin, url = build_origin(run, canary)
    server = Server(name, work / f"{run.id}.{name}")
    result: dict = {"run": run.id, "server": name, "binary": VERSIONS[name], "fixture": run.fixture, "seconds": run.seconds}
    try:
        server.start(url)
        origin.restart_clock()
        t0 = now_ms()
        with Sampler(server.pid) as sampler:
            if run.picture and name != "ffmpeg":
                described, got = first_keyframe(server.rtsp_port, STREAM, run.codec, run.timeout)
                result["first_picture_ms"] = round(got - t0) if got else None
                result["described_ms"] = round(described - t0) if described else None
            # a stream that never came is read for a few seconds only: its cell is the origin's log and the server's own words
            seconds = run.seconds if not run.picture or result.get("first_picture_ms") is not None else min(run.seconds, 6.0)
            result["readback"] = read_back(server.source if name == "ffmpeg" else server.rtsp_port, seconds, server.work)
        result["resources"] = sampler.summary()
        result["state"] = server.state() if name != "ffmpeg" else {}
        result["log_notes"] = server.log_notes()
        result["origin"] = summary.summarize(origin.log)
        result["origin_log_tail"] = [{k: v for k, v in e.items() if k != "headers"} for e in origin.log[-6:]]
        if canary:
            result["canary_hits"] = len(canary.log)
        result["origin_age_s"] = round(origin.age(), 1)
        (work / f"{run.id}.{name}.requests.jsonl").write_text("\n".join(json.dumps(e) for e in origin.log), encoding="utf-8")
    except Exception as err:  # noqa: BLE001 - a run that fails is a result
        result["error"] = f"{type(err).__name__}: {err}"[:400]
        result["trace"] = traceback.format_exc()[-800:]
    finally:
        server.stop()
        origin.stop()
        if canary:
            canary.stop()
    return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--only", help="comma list of run ids")
    parser.add_argument("--servers", help="comma list of servers (ffmpeg is the control: FFmpeg reads the origin itself)", default=",".join(cells.SERVERS))
    parser.add_argument("--session", default=time.strftime("%Y%m%d-%H%M%S"))
    parser.add_argument("--list", action="store_true")
    args = parser.parse_args()
    runs = cells.define()
    if args.list:
        for r in runs.values():
            print(f"{r.id:16} {r.fixture:20} {r.seconds:>4.0f} s  {'live' if r.live else 'vod'}")
        return
    wanted = args.only.split(",") if args.only else list(runs)
    session = RESULTS / args.session
    session.mkdir(parents=True, exist_ok=True)
    canary_file()
    for run_id in wanted:
        run = runs[run_id]
        for name in [s for s in args.servers.split(",") if s in run.servers]:
            started = time.monotonic()
            result = execute(run, name, session)
            (session / f"{run_id}.{name}.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
            streams = [s.get("codec_name") for s in result.get("readback", {}).get("streams", [])]
            print(f"{run_id:16} {name:14} {time.monotonic() - started:5.1f} s  first={result.get('first_picture_ms')} ms  tracks={streams}"
                  f"{'  ERROR ' + result['error'] if 'error' in result else ''}", flush=True)


if __name__ == "__main__":
    main()
