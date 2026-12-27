#!/usr/bin/env python3
"""Writes crates/core/tests/data/find_golden.tsv: which entry of a MediaMTX
gateway serves each of about a hundred names (M1 of the paths plan,
`conf/path.go` FindPathConf).

    python scripts/paths_find_golden.py --mediamtx <mediamtx.exe> [--out FILE]

Two real gateways (MediaMTX 1.21.3, RTSP over TCP and its control API on
loopback ports it is given by the operating system) are started in turn: `A`
holds eleven entries (a plain name, a nested one, three overlapping
patterns and the rest) and `B` the same plus `all_others`. A name is put to
each the way a publisher does, `ANNOUNCE rtsp://.../<name>`; the path that
exists then is read back from `GET /v3/paths/get/<name>` (`confName`), so what
the file records is what MediaMTX answered, not what this script believes.
A name no entry serves is refused by the gateway (`-`). The configuration is
written to a temporary file and renamed (a watched file rewritten in place
makes MediaMTX reload defaults, plan section 2).

The test crates/core/tests/find_golden.rs builds the same tables from the
`#entry` lines and asserts `PathTable::find` gives the same answer for every
`name` line. Columns: config (`A`/`B`), name, confName (`-` when refused).
"""

import argparse
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT = ROOT / "crates" / "core" / "tests" / "data" / "find_golden.tsv"

# Entries in the order a person would write them; MediaMTX sorts them itself.
ENTRIES = [
    "cam1",
    "a/b/c",
    "live/main",
    "~^cam(\\d+)$",
    "~^cam.*$",
    "~cam",
    "~^live/(.+)$",
    "~^(a|b)/x$",
    "~^Z",
    "~(?i)^up",
    "~\\.m3u8$",
]
ALIAS = "all_others"

NAMES = [
    "cam1", "cam2", "cam12", "cam", "camera", "xcamx", "Cam1", "CAM1", "cam_1", "cam-1", "cam.1", "cam1x",
    "cam1/x", "scam", "ycam1", "cam/live/x", "a/b/c", "a/b", "a/b/c/d", "a/x", "b/x", "c/x", "a/x/y", "A/x",
    "Z", "Zed", "zed", "ZZ", "xZ", "upstairs", "UP", "Up1", "xup", "UPPER", "live/main", "live/main2",
    "live/x", "live/a/b", "live", "Live/x", "livelive/x", "foo.m3u8", "a/b.m3u8", "x/y/z.m3u8",
    "m3u8", "foo.m3u8x", ".m3u8", "other", "nothing", "mixed/Case", "0", "00", "9", "a", "b", "ab", "a-b",
    "a_b", "a.b", "x/y", "x/y/z", "q/2", "q", "dyn/abc", "dyn2/abc", "door", "front/door", "back.door",
    "FRONT", "garage1", "garage/1", "ptz/1", "main", "sub", "cam11/x", "cam99", "cam100", "cam001", "cam-",
    "ccam", "camcam", "cam.cam", "a/b/cc", "a/bb/c", "aa/b/c", "x/a/b/c", "live/main/x",
    "live/mai", "live/m", "Zlive/x", "zlive/x", "upcam", "UPcam", "cam/up", "a/up", "up/a", "up",
]


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def yaml_key(key):
    return '"' + key.replace("\\", "\\\\").replace('"', '\\"') + '"'


def write_conf(path, rtsp, api, entries):
    lines = [
        "logLevel: error", "api: yes", f"apiAddress: 127.0.0.1:{api}", "metrics: no", "pprof: no",
        "playback: no", "rtsp: yes", f"rtspAddress: 127.0.0.1:{rtsp}", "rtspTransports: [tcp]",
        "rtmp: no", "hls: no", "webrtc: no", "srt: no", "moq: no", "paths:",
    ]
    lines += [f"  {yaml_key(entry)}:" for entry in entries]
    tmp = path.with_suffix(".tmp")
    tmp.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    os.replace(tmp, path)


def exchange(sock, request):
    sock.sendall(request.encode())
    data = b""
    while b"\r\n\r\n" not in data:
        chunk = sock.recv(4096)
        if not chunk:
            break
        data += chunk
    head = data.split(b"\r\n\r\n", 1)[0].decode("latin-1")
    return head.split("\r\n", 1)[0], head


def announce(port, name):
    """ANNOUNCE, SETUP and RECORD of one audio track, over TCP: the path
    then exists on the gateway (an ANNOUNCE alone does not keep a dynamic one).
    Returns the open socket and `200` or the status line that refused it."""
    sdp = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=x\r\nt=0 0\r\nm=audio 0 RTP/AVP 0\r\na=control:streamid=0\r\n"
    base = f"rtsp://127.0.0.1:{port}/{name}"
    sock = socket.create_connection(("127.0.0.1", port), timeout=10)
    status, _ = exchange(sock, f"ANNOUNCE {base} RTSP/1.0\r\nCSeq: 1\r\nContent-Type: application/sdp\r\n"
                         f"Content-Length: {len(sdp.encode())}\r\n\r\n{sdp}")
    if " 200 " not in status:
        return sock, status
    status, head = exchange(sock, f"SETUP {base}/streamid=0 RTSP/1.0\r\nCSeq: 2\r\n"
                            "Transport: RTP/AVP/TCP;unicast;interleaved=0-1;mode=record\r\n\r\n")
    if " 200 " not in status:
        return sock, status
    session = next((ln.split(":", 1)[1].strip().split(";")[0] for ln in head.split("\r\n")
                    if ln.lower().startswith("session:")), "")
    status, _ = exchange(sock, f"RECORD {base} RTSP/1.0\r\nCSeq: 3\r\nSession: {session}\r\nRange: npt=0.000-\r\n\r\n")
    return sock, status


def conf_name(api, name):
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{api}/v3/paths/get/{name}", timeout=10) as r:
            return json.load(r).get("confName", "?")
    except urllib.error.HTTPError as error:
        return f"?http{error.code}"


def wait_api(api, proc):
    for _ in range(100):
        if proc.poll() is not None:
            raise SystemExit("mediamtx exited: " + (proc.stderr.read() or b"").decode(errors="replace")[:400])
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{api}/v3/paths/list", timeout=2).read()
            return
        except OSError:
            time.sleep(0.1)
    raise SystemExit("mediamtx API did not come up")


def run(exe, work, label, entries):
    rtsp, api = free_port(), free_port()
    conf = work / f"{label}.yml"
    write_conf(conf, rtsp, api, entries)
    proc = subprocess.Popen([exe, str(conf)], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    rows = []
    try:
        wait_api(api, proc)
        for name in NAMES:
            sock, status = announce(rtsp, name)
            if " 200 " in status:
                found = conf_name(api, name)
                if found in ("~^.*$", "all", "all_others"):
                    found = ALIAS
                rows.append(f"{label}\t{name}\t{found}")
            else:
                rows.append(f"{label}\t{name}\t-")
            sock.close()
            # The path goes with its publisher; wait so the next name starts clean.
            for _ in range(50):
                if conf_name(api, name).startswith("?http"):
                    break
                time.sleep(0.02)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
    return rows


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mediamtx", required=True)
    ap.add_argument("--out", default=str(DEFAULT_OUT))
    args = ap.parse_args()
    lines = [f"#entry\tA\t{e}" for e in ENTRIES] + [f"#entry\tB\t{e}" for e in ENTRIES + [ALIAS]]
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        rows = run(args.mediamtx, work, "A", ENTRIES) + run(args.mediamtx, work, "B", ENTRIES + [ALIAS])
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    scratch = out.with_suffix(".tmp")
    scratch.write_text("\n".join(lines + rows) + "\n", encoding="utf-8", newline="\n")
    os.replace(scratch, out)
    refused = sum(1 for r in rows if r.endswith("\t-"))
    print(f"{len(rows)} answers ({refused} refused) from {len(ENTRIES)} and {len(ENTRIES) + 1} entries -> {out}")


if __name__ == "__main__":
    sys.exit(main())
