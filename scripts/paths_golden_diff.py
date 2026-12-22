"""MediaMTX 1.21.3's runtime paths API as the oracle of oxrtc's `GET /api/paths` (plan N-PATHS-REGEX, step PA1).

    python -I scripts/paths_golden_diff.py record [--mediamtx EXE] [--out DIR]
    python -I scripts/paths_golden_diff.py diff --oxrtc EXE [--mediamtx EXE]

`record` starts MediaMTX alone on probed loopback ports, publishes five FFmpeg streams that between them carry every
codec MediaMTX describes in `tracks2` (H.264 at two profiles, H.265, MJPEG, VP9, AV1, AAC, G.711 both laws, Opus, PCM),
reads one of them with an FFmpeg reader, and writes what `GET /v3/paths/list`, `/v3/paths/get/<name>` and the refused
queries answered to `crates/api/tests/data/paths_api/` (`list.json`, `get_<name>.json`, `errors.json`). The goldens are
committed: CI never needs MediaMTX, and `crates/api/tests/paths_api.rs` holds oxrtc's model to them (every golden reads
into the model and writes back to the same JSON, so a key, a type or a null that differs fails there).

`diff` is the proof on the real path: the same cameras in front of both servers (MediaMTX publishes them, oxrtc reads
each from MediaMTX over RTSP), an FFmpeg reader on each, and `GET /v3/paths/list` against `GET /api/paths` compared by
structure - the same keys, the same JSON types, the same enum words where both servers have the thing, values ignored.
What differs on purpose is listed (oxrtc reads a camera, MediaMTX's publisher is a session: `source.type`), anything
else fails the run. Run it through `bash K:/LABS/CascadeProjects/oxrtc-lanes/lane-run.sh <lane> python -I ...`: FFmpeg
encoders and two servers are heavy next to a measured bench run. Needs PyYAML and psutil (the rig's own).
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / "bench"))
sys.path.insert(0, str(REPO / "scripts" / "paths_diff"))

from common import Child, binary, free_udp_port, wait_until  # noqa: E402
from gateway import DEFAULT_EXE, Gateway, probe_port, version  # noqa: E402

GOLDEN = REPO / "crates" / "api" / "tests" / "data" / "paths_api"

#: A frame source every encoder reads: 10 pictures a second, small, so five encoders stay cheap.
VIDEO_IN = ["-f", "lavfi", "-re", "-i", "testsrc2=size=640x360:rate=10"]
AUDIO_IN = ["-f", "lavfi", "-re", "-i", "sine=frequency=440:sample_rate={rate}"]
X264 = ["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "10", "-pix_fmt", "yuv420p"]
# ultrafast turns CABAC off, which makes x264 write Baseline whatever the request; these two ask for the tools of the profile.
X264_RICH = ["-c:v", "libx264", "-preset", "veryfast", "-g", "10", "-pix_fmt", "yuv420p", "-x264-params", "cabac=1:8x8dct=1:bframes=2"]

#: name -> encoder arguments after the inputs. One path each, so a path's tracks are one video and one sound.
CAMERAS: dict[str, dict] = {
    "h264_aac": {"rate": 44100, "args": [*X264, "-profile:v", "baseline", "-level", "3.0", "-c:a", "aac", "-ac", "2"]},
    "h264_alaw": {"rate": 8000, "args": [*X264_RICH, "-profile:v", "high", "-level", "4.1", "-c:a", "pcm_alaw", "-ac", "1"]},
    "h264_mulaw": {"rate": 8000, "args": [*X264_RICH, "-profile:v", "main", "-level", "3.1", "-c:a", "pcm_mulaw", "-ac", "1"]},
    "h265_opus": {"rate": 48000, "args": ["-c:v", "libx265", "-preset", "ultrafast", "-g", "10", "-pix_fmt", "yuv420p",
                                         "-x265-params", "log-level=none", "-c:a", "libopus", "-ac", "2"]},
    "mjpeg_l16": {"rate": 44100, "args": ["-c:v", "mjpeg", "-q:v", "8", "-pix_fmt", "yuvj420p", "-c:a", "pcm_s16be", "-ac", "2"]},
    "vp9": {"rate": 0, "args": ["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-g", "10", "-strict", "experimental"]},
    "av1": {"rate": 0, "args": ["-c:v", "libaom-av1", "-cpu-used", "8", "-g", "10", "-strict", "experimental"]},
}
#: The path every reader reads, and the entry that is configured but never asked for.
READ = "h264_aac"
IDLE = "idle"
BAD_QUERIES = [
    "itemsPerPage=abc", "itemsPerPage=0", "itemsPerPage=-1", "itemsPerPage=4294967296", "itemsPerPage=2147483648",
    "page=abc", "page=-1", "page=2147483648", "itemsPerPage=1&page=99", "itemsPerPage=%2B5", "itemsPerPage=",
]


def ffmpeg_exe() -> str:
    exe = binary("ffmpeg")
    if exe is None:
        raise SystemExit("ffmpeg not found (OXRTC_FFMPEG)")
    return exe


def publisher(work: Path, name: str, spec: dict, rtsp_port: int) -> Child:
    inputs = list(VIDEO_IN)
    if spec["rate"]:
        inputs += [a.format(rate=spec["rate"]) for a in AUDIO_IN]
    argv = [ffmpeg_exe(), "-hide_banner", "-loglevel", "error", *inputs, *spec["args"], "-f", "rtsp",
            "-rtsp_transport", "tcp", f"rtsp://127.0.0.1:{rtsp_port}/{name}"]
    return Child(f"pub-{name}", argv, work / f"pub-{name}.log").start()


def reader(work: Path, name: str, url: str) -> Child:
    argv = [ffmpeg_exe(), "-hide_banner", "-loglevel", "error", "-rtsp_transport", "tcp", "-i", url, "-map", "0",
            "-c", "copy", "-f", "null", "-"]
    return Child(f"reader-{name}", argv, work / f"reader-{name}.log").start()


def get_json(port: int, path: str) -> tuple[int, object]:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=10) as r:
            return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e:
        raw = e.read()
        try:
            return e.code, json.loads(raw)
        except ValueError:
            return e.code, raw.decode("utf-8", "replace")


def start_cameras(work: Path, gateway: Gateway, names: list[str]) -> list[Child]:
    children = [publisher(work, n, CAMERAS[n], gateway.rtsp_port) for n in names]

    def up() -> bool:
        return all((gateway.api("GET", f"/v3/paths/get/{n}")[1] or {}).get("available") for n in names)

    if not wait_until(up, 60.0):
        for child in children:
            child.stop()
        raise SystemExit("the publications did not come up: " + "; ".join(c.tail(3) for c in children))
    return children


def record(args: argparse.Namespace) -> int:
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pathsapi-", ignore_cleanup_errors=True) as tmp:
        work = Path(tmp)
        extra = {"paths": {IDLE: {"source": "rtsp://127.0.0.1:9/never", "sourceOnDemand": True}, "all_others": None}}
        gateway = Gateway(args.mediamtx, work, "mediamtx", extra).start()
        children: list[Child] = []
        try:
            children = start_cameras(work, gateway, list(CAMERAS))
            children.append(reader(work, READ, f"rtsp://127.0.0.1:{gateway.rtsp_port}/{READ}"))
            if not wait_until(lambda: len((gateway.api("GET", f"/v3/paths/get/{READ}")[1] or {}).get("readers", [])) > 0, 30.0):
                raise SystemExit("the reader never showed in readers: " + children[-1].tail(5))
            time.sleep(2.0)  # bytes and frames to count
            status, listing = gateway.api("GET", "/v3/paths/list")
            assert status == 200, status
            (out / "list.json").write_text(json.dumps({"server": version(args.mediamtx), "response": listing}, indent=1) + "\n", newline="\n")
            for name in [*CAMERAS, IDLE]:
                status, item = gateway.api("GET", f"/v3/paths/get/{name}")
                (out / f"get_{name}.json").write_text(json.dumps({"status": status, "response": item}, indent=1) + "\n", newline="\n")
            errors = {"missing": gateway.api("GET", "/v3/paths/get/nope")}
            for query in BAD_QUERIES:
                errors[query] = gateway.api("GET", f"/v3/paths/list?{query}")
            errors["page_1_of_2"] = gateway.api("GET", "/v3/paths/list?itemsPerPage=2&page=1")
            errors["page_past_end"] = gateway.api("GET", "/v3/paths/list?itemsPerPage=2&page=99")
            (out / "errors.json").write_text(json.dumps({k: {"status": s, "response": b} for k, (s, b) in errors.items()}, indent=1) + "\n", newline="\n")
            print(f"recorded {len(listing['items'])} paths into {out}")
        finally:
            for child in children:
                child.stop()
            gateway.stop()
    return 0


def shape(value: object) -> object:
    """Keys and JSON types, values dropped: what a client written against the schema depends on."""
    if isinstance(value, dict):
        return {k: shape(v) for k, v in sorted(value.items())}
    if isinstance(value, list):
        return [shape(v) for v in value[:1]]
    return type(value).__name__ if value is not None else "null"


#: Where oxrtc differs on purpose, `item key -> why`; anything else is a failure.
EXPECTED = {
    "source.type": "oxrtc reads the camera over RTSP (rtspSource); MediaMTX's publisher is a session (rtspSession)",
}


def compare(mtx: dict, ox: dict, where: str, notes: list[str], failures: list[str]) -> None:
    """Both objects are one path item or one list: same keys, same types, same words for the enums both have."""
    for key in sorted(set(mtx) | set(ox)):
        here = f"{where}.{key}" if where else key
        if key not in ox:
            failures.append(f"{here}: missing in oxrtc")
        elif key not in mtx:
            failures.append(f"{here}: only in oxrtc")
        else:
            a, b = mtx[key], ox[key]
            if isinstance(a, dict) and isinstance(b, dict):
                compare(a, b, here, notes, failures)
            elif isinstance(a, list) and isinstance(b, list):
                for x, y in zip(a, b):
                    if isinstance(x, dict) and isinstance(y, dict):
                        compare(x, y, here + "[]", notes, failures)
            elif type(a) is not type(b) and not (a is None or b is None):
                failures.append(f"{here}: {type(a).__name__} on MediaMTX, {type(b).__name__} on oxrtc")
            elif key == "type" and a != b:
                shown = here.split(".", 1)[-1]  # the path's name is not part of where the key is
                notes.append(f"{here}: {a!r} on MediaMTX, {b!r} on oxrtc ({EXPECTED.get(shown, 'no excuse written')})")
                if shown not in EXPECTED:
                    failures.append(f"{here}: {a!r} against {b!r}")


def diff(args: argparse.Namespace) -> int:
    notes: list[str] = []
    failures: list[str] = []
    names = ["h264_aac", "h264_alaw", "h265_opus", "mjpeg_l16"]
    with tempfile.TemporaryDirectory(prefix="pathsapi-", ignore_cleanup_errors=True) as tmp:
        work = Path(tmp)
        gateway = Gateway(args.mediamtx, work, "mediamtx", {"paths": {"all_others": None}}).start()
        ox_http, ox_rtsp = probe_port(), probe_port()
        streams = {n: f"rtsp://127.0.0.1:{gateway.rtsp_port}/{n}" for n in names}
        conf = work / "oxrtc.yaml"
        # Probed free for TCP and UDP both: WebRTC's default port is the owner's NVR's.
        ox_webrtc = free_udp_port()
        conf.write_text(
            "api:\n  listen: 127.0.0.1:%d\n  allow_unauthenticated: true\nrtsp:\n  listen: 127.0.0.1:%d\n"
            "webrtc:\n  listen: 127.0.0.1:%d\nstreams:\n%s"
            % (ox_http, ox_rtsp, ox_webrtc, "".join(f"  {n}: {u}\n" for n, u in streams.items())),
            encoding="utf-8",
        )
        children: list[Child] = []
        oxrtc = None
        try:
            children = start_cameras(work, gateway, names)
            oxrtc = Child("oxrtc", [args.oxrtc, "-c", str(conf)], work / "oxrtc.log", cwd=work).start()
            if not wait_until(lambda: get_json(ox_http, "/api/paths")[0] == 200, 30.0):
                raise SystemExit("oxrtc did not answer /api/paths: " + oxrtc.tail(8))
            children.append(reader(work, "mtx", streams[READ]))
            children.append(reader(work, "ox", f"rtsp://127.0.0.1:{ox_rtsp}/{READ}"))
            both = lambda: (  # noqa: E731
                len((gateway.api("GET", f"/v3/paths/get/{READ}")[1] or {}).get("readers", [])) >= 2
                and len((get_json(ox_http, f"/api/paths?name={READ}")[1] or {}).get("readers", [])) >= 1
            )
            if not wait_until(both, 40.0):
                raise SystemExit("the readers never showed: " + "; ".join(c.tail(3) for c in children[-2:]))
            time.sleep(2.0)
            m_status, m_list = gateway.api("GET", "/v3/paths/list")
            o_status, o_list = get_json(ox_http, "/api/paths")
            if (m_status, o_status) != (200, 200):
                failures.append(f"list status: {m_status} on MediaMTX, {o_status} on oxrtc")
            else:
                m_items = {i["name"]: i for i in m_list["items"]}
                o_items = {i["name"]: i for i in o_list["items"]}
                compare({k: v for k, v in m_list.items() if k != "items"}, {k: v for k, v in o_list.items() if k != "items"}, "list", notes, failures)
                for name in names:
                    if name not in o_items:
                        failures.append(f"{name}: not in oxrtc's list")
                    else:
                        compare(m_items[name], o_items[name], name, notes, failures)
            for query in BAD_QUERIES:
                m = gateway.api("GET", f"/v3/paths/list?{query}")
                o = get_json(ox_http, f"/api/paths?{query}")
                same_shape = shape(m[1]) == shape(o[1]) if m[0] != 200 else sorted(m[1]) == sorted(o[1])
                if m[0] != o[0] or not same_shape:
                    failures.append(f"?{query}: {m[0]} {m[1]} on MediaMTX, {o[0]} {o[1]} on oxrtc")
            m_missing, o_missing = gateway.api("GET", "/v3/paths/get/nope"), get_json(ox_http, "/api/paths?name=nope")
            if m_missing != tuple(o_missing):
                failures.append(f"a missing path: {m_missing} on MediaMTX, {o_missing} on oxrtc")
        finally:
            for child in children:
                child.stop()
            if oxrtc is not None:
                oxrtc.stop()
            gateway.stop()
    for note in notes:
        print("difference listed:", note)
    for failure in failures:
        print("FAIL:", failure)
    print("paths_golden_diff:", "no unexplained difference" if not failures else f"{len(failures)} failure(s)")
    return 1 if failures else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("mode", choices=["record", "diff"])
    parser.add_argument("--mediamtx", default=DEFAULT_EXE)
    parser.add_argument("--oxrtc")
    parser.add_argument("--out", default=str(GOLDEN))
    args = parser.parse_args()
    if args.mode == "diff" and not args.oxrtc:
        parser.error("diff needs --oxrtc")
    return record(args) if args.mode == "record" else diff(args)


if __name__ == "__main__":
    sys.exit(main())
