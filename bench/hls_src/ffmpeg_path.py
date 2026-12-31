"""HLS through FFmpeg: the input templates measured against one live origin (HSPR2).

    python bench/hls_src/ffmpeg_path.py [--seconds 30] [--reps 3] [--segment 2] [--packaging ts|fmp4] [--out FILE]

One FFmpeg packages a live 640x360 H.264 and AAC signal into a folder (`-re`, segments of `--segment` seconds, a
window of 6), `origin.py` serves it, and for every template the reader FFmpeg is started cold against that live
origin, as oxrtc starts one for the first viewer, and its packets are timed as they leave it (`-c copy -f framecrc`,
flushed per packet). What is measured, per run:

  first      seconds from the process's start to its first video packet
  age_first  the age of that picture when it left the reader (wall time since the packager began, minus the
             picture's own timestamp): the same constant (the packager's start delay, about a second) sits in
             every figure of every row, so the rows are comparable and the figures are not absolute
  age        the mean age of the pictures after the first 10 s: what a viewer is behind the camera
  pts_hole   the largest jump between two pictures' own timestamps (0.04 s at 25 fps; a segment lost to a fault is a
             jump of a segment's length or more)
  max_gap    the longest silence between two pictures after the first 10 s (a fault of `--fault` is in force from
             the 14th second); last = when the last picture came: below `--seconds`, the reader had ended
  requests   requests the origin saw, and connections (one client port = one connection)

Rows are run A B B A over the templates, `--reps` times, and the table gives the mean of each row. A run that ends
before `--seconds` (FFmpeg exited) is kept and said.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from hls_src.origin import Origin, Rule  # noqa: E402

FFMPEG = os.environ.get("OXRTC_FFMPEG", "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe")
TIMEBASE = 90000.0

# The input options before `-i`, as each row would give them (`{timeout}` is the 5 s of the `timeout` template).
LOW = "-fflags nobuffer -flags low_delay"
RECONNECT = "-reconnect 1 -reconnect_streamed 1 -reconnect_delay_max 5"
ROWS: dict[str, str] = {
    "bare": "",
    "go2rtc": LOW,  # go2rtc 1.9.15's `http` template, which oxrtc has carried since M5
    "plan": f"-live_start_index -3 -http_persistent 1 -http_multiple 1 {RECONNECT} -rw_timeout 5000000 {LOW}",
    "rw": f"-rw_timeout 5000000 {LOW}",
    "retry": f"-seg_max_retry 3 {LOW}",
    "recon": f"{RECONNECT} {LOW}",
    "hls": f"-extension_picky 0 -rw_timeout 5000000 {LOW}",  # oxrtc's `hls` template (crates/ffmpeg/src/templates.rs)
    "hls-1": f"-live_start_index -1 -extension_picky 0 -rw_timeout 5000000 {LOW}",
    "hls-2": f"-live_start_index -2 -extension_picky 0 -rw_timeout 5000000 {LOW}",
    # Paced (HSPR3): the bursts of a live HLS input (a whole segment at once, then nothing) lose most pictures at a
    # WebRTC viewer (HS01's smoke: 9 to 14 of 25 a second), which `-re` reads at the media's own rate instead.
    "re": f"-re -extension_picky 0 -rw_timeout 5000000 {LOW}",
    "re-1": f"-re -live_start_index -1 -extension_picky 0 -rw_timeout 5000000 {LOW}",
    "re-2": f"-re -live_start_index -2 -extension_picky 0 -rw_timeout 5000000 {LOW}",
}


# Faults of the origin, each in force from the 14th second of a reader's life: what a camera's HLS origin does on a
# bad day. A reader that rides a fault out is one that goes on producing pictures after it.
FAULTS: dict[str, list[Rule]] = {
    "none": [],
    "segment500": [Rule("/seg*", status=500, start=14, times=1)],
    "stall": [Rule("/seg*", delay=60, start=14, times=1)],
    "playlist503": [Rule("/index.m3u8", status=503, start=14, end=24)],
    "drop": [Rule("/seg*", drop=True, start=14, times=1)],
}


def packager(work: Path, segment: int, packaging: str) -> subprocess.Popen:
    gop = 25 * segment
    args = [FFMPEG, "-hide_banner", "-v", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25",
            "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-c:v", "libx264", "-preset", "ultrafast",
            "-tune", "zerolatency", "-g", str(gop), "-keyint_min", str(gop), "-sc_threshold", "0", "-pix_fmt",
            "yuv420p", "-c:a", "aac", "-b:a", "64k", "-ac", "1", "-muxdelay", "0", "-muxpreload", "0", "-f", "hls",
            "-hls_time", str(segment), "-hls_list_size", "6", "-hls_flags", "delete_segments+independent_segments"]
    if packaging == "fmp4":
        args += ["-hls_segment_type", "fmp4", "-hls_segment_filename", "seg%d.m4s"]
    else:
        args += ["-hls_segment_filename", "seg%d.ts"]
    args.append("index.m3u8")
    return subprocess.Popen(args, cwd=work, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)


def run_one(origin: Origin, options: str, started: float, seconds: float, fault: str = "none") -> dict:
    """One cold reader against the live origin for `seconds`."""
    command = [FFMPEG, "-hide_banner", "-v", "error", *options.split(), "-copyts", "-i", origin.url + "/index.m3u8",
               "-map", "0:v:0", "-c", "copy", "-flush_packets", "1", "-f", "framecrc", "-"]
    origin.rules = [Rule(**vars(rule) | {"hits": 0}) for rule in FAULTS[fault]]
    origin.restart_clock()
    spawned = time.time()
    proc = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL, text=True)
    arrivals: list[tuple[float, float]] = []  # (wall time, picture timestamp in seconds)

    def read() -> None:
        for line in proc.stdout:
            if line.startswith("#"):
                continue
            fields = [part.strip() for part in line.split(",")]
            if len(fields) >= 3 and fields[0] == "0":
                try:
                    arrivals.append((time.time(), int(fields[2]) / TIMEBASE))
                except ValueError:
                    pass

    reader = threading.Thread(target=read, daemon=True)
    reader.start()
    end = spawned + seconds
    while time.time() < end and proc.poll() is None:
        time.sleep(0.2)
    exited = proc.poll() is not None
    if not exited:
        proc.kill()
    proc.wait()
    reader.join(timeout=2)
    error = (proc.stderr.read() or "").strip().splitlines()
    log = list(origin.log)
    ages = [(wall - started) - pts for wall, pts in arrivals]
    walls = [wall for wall, _ in arrivals]
    gap = max((b - a for a, b in zip(walls, walls[1:]) if a - spawned >= 10), default=None)
    last = walls[-1] - spawned if walls else None
    stamps = [pts for _, pts in arrivals]
    # A hole in the picture's own timestamps (a segment lost: a whole segment is 2 s or more) is not a gap in time.
    lost = max((b - a for a, b in zip(stamps, stamps[1:])), default=0.0)
    steady = [age for (wall, _), age in zip(arrivals, ages) if wall - spawned >= 10]
    return {
        "first": round(arrivals[0][0] - spawned, 2) if arrivals else None,
        "age_first": round(ages[0], 2) if ages else None,
        "age": round(statistics.fmean(steady), 2) if steady else None,
        "pictures": len(arrivals),
        "max_gap": round(gap, 1) if gap is not None else None,
        "pts_hole": round(lost, 2),
        "last": round(last, 1) if last is not None else None,
        "requests": len(log),
        "refused": sum(1 for entry in log if entry.get("status", 200) >= 400),
        "connections": len({entry.get("client") or entry.get("port") for entry in log}),
        "exited_early": exited,
        "error": error[-1] if error else "",
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--seconds", type=float, default=30)
    parser.add_argument("--reps", type=int, default=3)
    parser.add_argument("--segment", type=int, default=2)
    parser.add_argument("--packaging", choices=["ts", "fmp4"], default="ts")
    parser.add_argument("--fault", choices=list(FAULTS), default="none")
    parser.add_argument("--rows", default=",".join(ROWS))
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    rows = args.rows.split(",")
    work = Path(tempfile.mkdtemp(prefix="hspr2-", dir=os.environ.get("OXRTC_HLS_WORK")))
    origin = Origin(root=work, gzip_playlists=False).start()
    results: dict[str, list[dict]] = {name: [] for name in rows}
    pack = packager(work, args.segment, args.packaging)
    started = time.time()
    try:
        while not (work / "index.m3u8").exists() or (work / "index.m3u8").read_text().count("#EXTINF") < 4:
            time.sleep(0.5)
            if pack.poll() is not None:
                raise SystemExit("the packager exited")
        time.sleep(args.segment * 6)  # a full window: the readers meet the origin in its steady state
        order: list[str] = []
        for rep in range(args.reps):
            order += rows if rep % 2 == 0 else rows[::-1]  # A B ... then ... B A
        for name in order:
            result = run_one(origin, ROWS[name], started, args.seconds, args.fault)
            results[name].append(result)
            print(name, result, flush=True)
    finally:
        pack.kill()
        origin.stop()
        shutil.rmtree(work, ignore_errors=True)
    print(f"\n{'row':8} {'first':>6} {'age_first':>10} {'age':>6} {'gap':>5} {'last':>5} {'requests':>9} {'conns':>6}  runs  early")
    for name, runs in results.items():
        def mean(key: str) -> str:
            values = [run[key] for run in runs if run[key] is not None]
            return f"{statistics.fmean(values):.2f}" if values else "-"

        print(f"{name:8} {mean('first'):>6} {mean('age_first'):>10} {mean('age'):>6} {mean('max_gap'):>5} {mean('last'):>5} {mean('requests'):>9} "
              f"{mean('connections'):>6}  {len(runs):4}  {sum(run['exited_early'] for run in runs)}")
    if args.out:
        args.out.write_text(json.dumps({"packaging": args.packaging, "segment": args.segment, "runs": results}, indent=1))


if __name__ == "__main__":
    main()
