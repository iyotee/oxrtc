"""The hooks choreography: one script of readers and a publisher, run against a server, traced.

    python bench/hooks/matrix.py --server mediamtx [--out FILE]
    python bench/hooks/matrix.py --server compare --reference FILE --other FILE

The choreography (HKD2): server start, a publisher (with a query), an RTSP reader, an RTMP
reader when the server has one, two HLS reads (no cookie kept: a session each), a reader of an
on-demand path whose command publishes after a delay, a reader of one whose command never does
(the start timeout), the publisher ending. Every hook launch is recorded (recorder.py) and
normalised (timeline.py) into rows (event, stream, type, order, gap), so that two servers' traces
compare: the same events in the same order within 50 ms, and a written list of the rest.

MediaMTX is the reference (its documented command hooks, run through recorder.py). oxrtc's side
sends web hooks to a sink and waits for the hooks engine (HKA4): until it is on origin/main the
oxrtc target says so and exits 3 - an adapter written against a plan would measure the plan.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

import yaml  # noqa: E402

from hooks import timeline as trace  # noqa: E402  (not named trace: the standard library has one)
from common import Child, binary, free_port, wait_until  # noqa: E402

#: On-demand paths: a command that publishes after DEMAND_DELAY, one that never does.
DEMAND_DELAY_S = 1.5
START_TIMEOUT_S = 3
CLOSE_AFTER_S = 2

#: Why two traces differ where they must: a written reason per event, shown with the comparison.
KNOWN_DIFFERENCES = {
    "stream.available": "MediaMTX fires it at RECORD, before the first frame; oxrtc fires it with the first frame (tracks known)",
    "stream.online": "launched next to stream.available in MediaMTX, either order 0 to 20 ms apart; oxrtc fixes the order",
    "reader.started": "one per HLS session in both servers; MediaMTX keeps no cookie-less client in one session, oxrtc does the same",
    "connection.opened": "no connection events for HLS or WebRTC in either server",
}

HOOKS_ON_PATH = (
    "runOnAvailable", "runOnUnavailable", "runOnOnline", "runOnOffline", "runOnRead", "runOnUnread",
)


def fwd(path: str | Path) -> str:
    """A path with forward slashes: go-shellquote reads a backslash in an unquoted word as an escape."""
    return str(path).replace("\\", "/")


def command(directory: Path, hook: str) -> str:
    """The recording command of one hook. Windows: cmd.exe writes its own line (a Python process per
    hook started 100 to 600 ms late and unevenly, measured: too coarse for a 50 ms comparison);
    elsewhere the Python recorder."""
    if os.name == "nt":
        line = ";".join([hook, "%MTX_PATH%", "%MTX_READER_TYPE%", "%MTX_SOURCE_TYPE%", "%MTX_CONN_TYPE%", "%MTX_QUERY%", "%TIME%"])
        return f'cmd /c echo {line}>"{directory}\\{hook}-%RANDOM%%RANDOM%.txt"'
    return f'"{fwd(sys.executable)}" "{fwd(HERE / "recorder.py")}" "{fwd(directory)}" {hook}'


def demand_command(directory: Path, ffmpeg: str, delay: float) -> str:
    """The on-demand command: records runOnDemand, waits, then publishes (never, when *delay* is 0)."""
    publish = f'"{fwd(sys.executable)}" "{fwd(HERE / "demand.py")}" {{}} "{fwd(ffmpeg)}" {delay}'
    if os.name == "nt":
        return command(directory, "runOnDemand") + "&" + publish.format("-")
    return publish.format(f'"{fwd(directory)}"')


class MediaMtx:
    """MediaMTX 1.21.3 with the thirteen hooks as commands that record themselves."""

    name = "mediamtx"
    has_rtmp = True

    def __init__(self, work: Path, records: Path, ffmpeg: str):
        self.work, self.records, self.ffmpeg = work, records, ffmpeg
        self.rtsp, self.rtmp, self.hls, self.api = free_port(), free_port(), free_port(), free_port()
        self.child: Child | None = None

    def config(self) -> dict:
        defaults = {hook: command(self.records, hook) for hook in HOOKS_ON_PATH}
        return {
            "logLevel": "info", "logDestinations": ["stdout"],
            "authMethod": "internal",
            "authInternalUsers": [{"user": "any", "pass": "", "ips": ["127.0.0.1/32"],
                                   "permissions": [{"action": "publish"}, {"action": "read"}, {"action": "api"}]}],
            "api": True, "apiAddress": f"127.0.0.1:{self.api}", "metrics": False, "pprof": False, "playback": False,
            "rtsp": True, "rtspTransports": ["tcp"], "rtspEncryption": "no", "rtspAddress": f"127.0.0.1:{self.rtsp}",
            "rtpAddress": f"127.0.0.1:{free_port()}", "rtcpAddress": f"127.0.0.1:{free_port()}",
            "rtmp": True, "rtmpAddress": f"127.0.0.1:{self.rtmp}", "rtmpEncryption": "no",
            "hls": True, "hlsAddress": f"127.0.0.1:{self.hls}",
            "srt": False, "webrtc": False, "moq": False,
            "runOnConnect": command(self.records, "runOnConnect"),
            "runOnDisconnect": command(self.records, "runOnDisconnect"),
            "pathDefaults": defaults,
            "paths": {
                "cam": {"source": "publisher", "runOnInit": command(self.records, "runOnInit")},
                "~^re(\\d+)$": {
                    "runOnDemand": demand_command(self.records, self.ffmpeg, DEMAND_DELAY_S),
                    "runOnDemandStartTimeout": "15s",
                    "runOnDemandCloseAfter": f"{CLOSE_AFTER_S}s",
                    "runOnUnDemand": command(self.records, "runOnUnDemand"),
                },
                "~^to(\\d+)$": {
                    "runOnDemand": demand_command(self.records, self.ffmpeg, 0),
                    "runOnDemandStartTimeout": f"{START_TIMEOUT_S}s",
                    "runOnDemandCloseAfter": f"{CLOSE_AFTER_S}s",
                    "runOnUnDemand": command(self.records, "runOnUnDemand"),
                },
            },
        }

    def start(self) -> None:
        path = self.work / "mediamtx.yml"
        path.write_text(yaml.safe_dump(self.config(), sort_keys=False), encoding="utf-8")
        exe = binary("mediamtx")
        if exe is None:
            raise SystemExit("mediamtx is not installed: set OXRTC_MEDIAMTX")
        self.child = Child("mediamtx", [exe, str(path)], self.work / "mediamtx.log").start()
        if not wait_until(lambda: "[API] started" in self.child.tail(60), 15):
            tail = self.child.tail(20)
            self.stop()
            raise SystemExit("mediamtx did not start:\n" + tail)

    def stop(self) -> None:
        if self.child:
            self.child.stop()

    def rtsp_url(self, name: str) -> str:
        return f"rtsp://127.0.0.1:{self.rtsp}/{name}"

    def rtmp_url(self, name: str) -> str:
        return f"rtmp://127.0.0.1:{self.rtmp}/{name}"

    def hls_url(self, name: str) -> str:
        return f"http://127.0.0.1:{self.hls}/{name}/index.m3u8"


class Oxrtc:
    """oxrtc with web hooks to the sink: waits for the hooks engine (HKA4)."""

    name = "oxrtc"
    has_rtmp = False

    def __init__(self, *_):
        raise SystemExit(
            "oxrtc's side of the matrix needs the hooks engine (HKA4: apps/oxrtc/src/hooks.rs) on origin/main; "
            "it is not there yet, and an adapter written against a plan would measure the plan"
        )


def ffmpeg_publisher(ffmpeg: str, url: str, work: Path) -> Child:
    argv = [
        ffmpeg, "-hide_banner", "-loglevel", "error", "-re",
        "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=15", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
        "-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "15", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-b:a", "64k", "-f", "rtsp", "-rtsp_transport", "tcp", url,
    ]
    return Child("publisher", argv, work / "publisher.log").start()


def read(ffmpeg: str, url: str, seconds: float, work: Path, name: str, timeout: float = 20.0) -> int:
    """FFmpeg reads *url* for *seconds* and goes (a TEARDOWN / close); returns its exit code."""
    argv = [ffmpeg, "-hide_banner", "-loglevel", "error", "-i", url, "-t", str(seconds), "-f", "null", "-"]
    if url.startswith("rtsp"):
        argv[4:4] = ["-rtsp_transport", "tcp"]
    log = work / f"{name}.log"
    with open(log, "wb") as handle:
        try:
            return subprocess.run(argv, stdin=subprocess.DEVNULL, stdout=handle, stderr=subprocess.STDOUT, timeout=timeout).returncode  # noqa: S603
        except subprocess.TimeoutExpired:
            return -1


def curl(url: str, work: Path, name: str) -> int:
    exe = "curl.exe" if os.name == "nt" else "curl"
    argv = [exe, "-s", "-L", "-m", "15", "-o", os.devnull, "-w", "%{http_code}", url]
    result = subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30)  # noqa: S603
    (work / f"{name}.txt").write_text(result.stdout, encoding="utf-8")
    return result.returncode


def load(records: Path) -> list[dict]:
    return trace.load_cmd_records(records) if os.name == "nt" else trace.load_records(records)


def count(records: Path, hook: str) -> int:
    return sum(1 for r in load(records) if r.get("hook") == hook)


def settled(target, hook: str, total: int, limit: float = 12.0) -> None:
    """Wait until *total* launches of *hook* were recorded (a step's closing events), then 0.5 s more.

    A fixed sleep put a slow RTMP close into the next step on a loaded machine; the choreography
    waits for what it expects, and goes on after *limit* seconds whatever happens.
    """
    wait_until(lambda: count(target.records, hook) >= total, limit)
    time.sleep(0.5)


def run(target, ffmpeg: str, work: Path) -> dict:
    """The choreography; returns the steps (with their clock) and the normalised rows."""
    steps: list[dict] = []

    def mark(step: str) -> dict:
        """Begin a step: its clock is read BEFORE its action runs, so events belong to the step that caused them."""
        steps.append({"step": step, "t": time.time()})
        return steps[-1]

    mark("server-start")
    target.start()
    time.sleep(1.5)  # runOnInit's command lands in this step, not at the edge of the next
    pub = ffmpeg_publisher(ffmpeg, target.rtsp_url("cam") + "?pq=1", work)
    mark("publisher-started")
    wait_until(lambda: count(target.records, "runOnOnline") >= 1, 15)
    time.sleep(1.5)
    step = mark("rtsp-read")
    step["code"] = read(ffmpeg, target.rtsp_url("cam"), 2, work, "rtsp-reader")
    settled(target, "runOnDisconnect", 1)
    if target.has_rtmp:
        step = mark("rtmp-read")
        step["code"] = read(ffmpeg, target.rtmp_url("cam"), 2, work, "rtmp-reader")
        settled(target, "runOnDisconnect", 2)
    for n in (1, 2):
        step = mark(f"hls-read-{n}")
        step["code"] = curl(target.hls_url("cam"), work, f"hls-{n}")
        time.sleep(1.5)
    step = mark("demand-read")
    step["code"] = read(ffmpeg, target.rtsp_url("re7") + "?od=5", 2, work, "demand-reader", timeout=30)
    settled(target, "runOnUnDemand", 1, CLOSE_AFTER_S + 12.0)
    settled(target, "runOnDisconnect", 4)
    step = mark("timeout-read")
    step["code"] = read(ffmpeg, target.rtsp_url("to9"), 2, work, "timeout-reader", timeout=30)
    settled(target, "runOnUnDemand", 2, START_TIMEOUT_S + 12.0)
    settled(target, "runOnDisconnect", 5)
    mark("publisher-stop")
    pub.stop()
    settled(target, "runOnDisconnect", 6)
    mark("done")
    target.stop()
    events = trace.from_command_records(load(target.records))
    rows = trace.normalise([{**e, "t": e["t"] - steps[0]["t"]} for e in events])
    return {
        "server": target.name,
        "steps": [{**s, "t": round(s["t"] - steps[0]["t"], 3)} for s in steps],
        "events": [{**e, "t": round(e["t"] - steps[0]["t"], 4)} for e in events],
        "rows": [r.__dict__ for r in rows],
    }


def compare_files(reference: Path, other: Path) -> int:
    ref, got = (json.loads(p.read_text(encoding="utf-8")) for p in (reference, other))
    names = {e["event"] for e in ref["events"]}
    extra = sorted({e["event"] for e in got["events"]} - names)
    print("reference:\n" + trace.table(trace.normalise(ref["events"])))
    print("\nother (only the reference's events):\n" + trace.table(trace.normalise(trace.keep(got["events"], names))))
    for name, start, end in trace.INTERVALS:
        print(f"interval {name}: reference {trace.interval_ms(ref['events'], start, end)} ms, other {trace.interval_ms(got['events'], start, end)} ms")
    if extra:
        print("\nevents only the other fires: " + ", ".join(extra))
    differences = trace.compare(ref, got)
    for line in differences:
        print("DIFFERENCE " + line)
        for event, reason in KNOWN_DIFFERENCES.items():
            if event in line:
                print(f"  reason: {reason}")
    return 1 if differences else 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--server", choices=["mediamtx", "oxrtc", "compare"], required=True)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--reference", type=Path)
    parser.add_argument("--other", type=Path)
    args = parser.parse_args(argv)
    if args.server == "compare":
        if not (args.reference and args.other):
            parser.error("--reference and --other are needed")
        return compare_files(args.reference, args.other)
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        raise SystemExit("ffmpeg is not installed: set OXRTC_FFMPEG")
    work = Path(tempfile.mkdtemp(prefix=f"hooks-{args.server}-"))
    records = work / "records"
    records.mkdir()
    target = {"mediamtx": MediaMtx, "oxrtc": Oxrtc}[args.server](work, records, ffmpeg)
    try:
        result = run(target, ffmpeg, work)
    finally:
        target.stop()
    rows = [trace.Row(**r) for r in result["rows"]]
    print(trace.table(rows))
    out = args.out or (work / "trace.json")
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(result, indent=1), encoding="utf-8")
    print(f"\nwritten: {out}  (work: {work})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
