"""Runs the listener kit's principals (F20P3) through MediaMTX 1.21.3 and records
its verdicts, protocol by protocol.

Run by hand, with the openIVR venv or any Python 3 (never a build step):

    python -I scripts/auth_matrix_mtx.py

MediaMTX is started with authMethod internal and the users of
`oxrtc_auth::testkit::FIXTURE` written as `authInternalUsers` (its `cam*` glob is
MediaMTX's regular expression `~^cam`; it has no `streams` or `talk` action).
Each principal then attempts, from 127.0.0.1: DESCRIBE and ANNOUNCE on RTSP, the
HLS playlist, WHEP and WHIP, the path list of its API and the recording list of
its playback server. No stream is published: 401 means the credential was not
accepted, anything else that it was. The verdicts go to
crates/auth/tests/golden/mediamtx_matrix.json, which the Rust test `golden`
holds the kit's table to.

Ports come from a bind to port 0 just before the start. The MediaMTX process is
the one this script started, and it is the only one it stops.
"""

import base64
import concurrent.futures
import http.client
import json
import pathlib
import socket
import subprocess
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
GOLDEN = ROOT / "crates/auth/tests/golden/mediamtx_matrix.json"
MTX = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe"

# Who sends what: the names are the variants of `testkit::Who`.
CREDENTIALS = {
    "Nobody": None,
    "Viewer": ("viewer", "viewer-pw"),
    "Operator": ("operator", "operator-pw"),
    "Publisher": ("publisher", "publisher-pw"),
    "Admin": ("admin", "admin-pw"),
    "Elsewhere": ("elsewhere", "elsewhere-pw"),
    "WrongPassword": ("viewer", "not-the-password"),
    "UnknownUser": ("ghost", "viewer-pw"),
}

USERS = """
  - user: viewer
    pass: viewer-pw
    permissions: [{action: read, path: cam1}]
  - user: operator
    pass: operator-pw
    permissions: [{action: read, path: '~^cam'}]
  - user: publisher
    pass: publisher-pw
    permissions: [{action: publish, path: cam1}]
  - user: admin
    pass: admin-pw
    permissions: [{action: api}, {action: read}, {action: playback}, {action: publish, path: cam2}]
  - user: elsewhere
    pass: elsewhere-pw
    ips: ['192.0.2.0/24']
    permissions: [{action: api}, {action: read}, {action: publish}, {action: playback}]
"""

SDP = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\nm=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n"


def free_ports(count):
    sockets = [socket.socket() for _ in range(count)]
    for s in sockets:
        s.bind(("127.0.0.1", 0))
    ports = [s.getsockname()[1] for s in sockets]
    for s in sockets:
        s.close()
    return ports


def basic(credential):
    if credential is None:
        return {}
    token = base64.b64encode(":".join(credential).encode()).decode()
    return {"Authorization": f"Basic {token}"}


def rtsp(port, method, name, credential):
    lines = [f"{method} rtsp://127.0.0.1:{port}/{name} RTSP/1.0", "CSeq: 1"]
    lines += [f"{key}: {value}" for key, value in basic(credential).items()]
    body = ""
    if method == "ANNOUNCE":
        body = SDP
        lines += ["Content-Type: application/sdp", f"Content-Length: {len(body)}"]
    with socket.create_connection(("127.0.0.1", port), timeout=15) as sock:
        sock.sendall(("\r\n".join(lines) + "\r\n\r\n" + body).encode())
        answer = b""
        while b"\r\n" not in answer:
            chunk = sock.recv(4096)
            if not chunk:
                break
            answer += chunk
    return int(answer.split()[1])


def http_status(port, method, path, credential, body=None):
    headers = basic(credential)
    if body is not None:
        headers["Content-Type"] = "application/sdp"
    for _ in range(4):
        connection = http.client.HTTPConnection("127.0.0.1", port, timeout=20)
        connection.request(method, path, body=body, headers=headers)
        response = connection.getresponse()
        status = response.status
        location = response.getheader("Location")
        cookie = response.getheader("Set-Cookie")
        connection.close()
        # MediaMTX's HLS server first redirects to check that cookies work.
        if status not in (301, 302, 307) or not location:
            return status
        if cookie:
            headers["Cookie"] = cookie.split(";")[0]
        path = location if location.startswith("/") else path.rsplit("/", 1)[0] + "/" + location
    return status


def attempts(ports):
    """(protocol, action, name, function of a credential giving a status)."""
    rows = []
    for name in ("cam1", "cam2", "lobby"):
        rows.append(("rtsp", "read", name, lambda c, n=name: rtsp(ports["rtsp"], "DESCRIBE", n, c)))
        rows.append(("hls", "read", name, lambda c, n=name: http_status(ports["hls"], "GET", f"/{n}/index.m3u8", c)))
        rows.append(("webrtc", "read", name, lambda c, n=name: http_status(ports["webrtc"], "POST", f"/{n}/whep", c, SDP)))
    for name in ("cam1", "cam2"):
        rows.append(("rtsp", "publish", name, lambda c, n=name: rtsp(ports["rtsp"], "ANNOUNCE", n, c)))
        rows.append(("webrtc", "publish", name, lambda c, n=name: http_status(ports["webrtc"], "POST", f"/{n}/whip", c, SDP)))
    rows.append(("http", "api", "", lambda c: http_status(ports["api"], "GET", "/v3/paths/list", c)))
    rows.append(("http", "playback", "cam1", lambda c: http_status(ports["playback"], "GET", "/list?path=cam1", c)))
    return rows


def main():
    names = ("api", "rtsp", "hls", "webrtc", "ice", "playback")
    ports = dict(zip(names, free_ports(len(names))))
    work = pathlib.Path(tempfile.mkdtemp(prefix="mtx-matrix-"))
    config = f"""
logLevel: info
api: yes
apiAddress: 127.0.0.1:{ports['api']}
playback: yes
playbackAddress: 127.0.0.1:{ports['playback']}
rtsp: yes
rtspAddress: 127.0.0.1:{ports['rtsp']}
rtspTransports: [tcp]
rtmp: no
srt: no
moq: no
hls: yes
hlsAddress: 127.0.0.1:{ports['hls']}
webrtc: yes
webrtcAddress: 127.0.0.1:{ports['webrtc']}
webrtcLocalUDPAddress: 127.0.0.1:{ports['ice']}
authMethod: internal
authInternalUsers:{USERS}
paths:
  all_others:
"""
    (work / "mtx.yml").write_text(config, encoding="utf-8")
    log = (work / "mtx.log").open("wb")
    process = subprocess.Popen([MTX, str(work / "mtx.yml")], cwd=work, stdout=log, stderr=log)
    try:
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            try:
                socket.create_connection(("127.0.0.1", ports["api"]), timeout=1).close()
                break
            except OSError:
                if process.poll() is not None:
                    raise SystemExit((work / "mtx.log").read_text(errors="replace"))
                time.sleep(0.2)
        jobs = [(who, credential, row) for who, credential in CREDENTIALS.items() for row in attempts(ports)]

        def one(job):
            who, credential, (protocol, action, name, send) = job
            try:
                status = send(credential)
            except TimeoutError:
                status = 0
            if status == 401:
                outcome = "Challenged" if credential is None else "Refused"
            else:
                outcome = "Allowed" if status else "NoAnswer"
            return {"protocol": protocol, "who": who, "action": action, "name": name, "outcome": outcome, "status": status}

        # MediaMTX holds a refused request up to 4 s: ask in parallel.
        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            rows = list(pool.map(one, jobs))
    finally:
        process.terminate()
        process.wait(timeout=10)
        log.close()
    GOLDEN.parent.mkdir(parents=True, exist_ok=True)
    lines = ",\n".join("    " + json.dumps(row) for row in rows)
    GOLDEN.write_text('{\n  "mediamtx": "1.21.3",\n  "rows": [\n' + lines + "\n  ]\n}\n", encoding="utf-8", newline="\n")
    print(f"{len(rows)} rows written to {GOLDEN}")
    for row in rows:
        if row["outcome"] == "NoAnswer":
            print("no answer:", row)


if __name__ == "__main__":
    main()
