"""MediaMTX 1.21.3 and oxrtc in front of the same authentication backend (F20X4).

Run by hand, with the openIVR venv (never a build step):

    K:/LABS/CascadeProjects/openIVR/venv/Scripts/python.exe -I scripts/auth_backend_mtx.py OXRTC_EXE

A Python backend on 127.0.0.1 (port 0) records every payload and answers what the
case asks. MediaMTX is started with authMethod http on it and asked by real
clients (FFmpeg and ffprobe over RTSP, HTTP with Basic, a Bearer and a query
token on the HLS and API ports). Each question MediaMTX posted is then put to
oxrtc (`auth check` with `method: http`: the same address, credential, action,
stream, protocol, query and user agent) and the two payloads are compared field
for field (`id` aside: oxrtc's dry run has no session). A second table compares
the verdicts for one request and each shape of answer, and a third pins the
certificate of an https backend. Printed as JSON and recorded in
docs/DECISIONS.md. The MediaMTX process is the one this script started, and the
only one it stops.
"""

import base64
import datetime
import hashlib
import http.server
import json
import pathlib
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import NameOID

MTX = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe"
FFMPEG = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/"
ANSWERS = [
    ("200 empty", 200, ""),
    ("204", 204, ""),
    ("200 {\"x\":1}", 200, '{"x":1}'),
    ("200 null", 200, "null"),
    ("200 OK as text", 200, "OK"),
    ("200 expireAt nope", 200, '{"expireAt":"nope"}'),
    ("200 expireAt past", 200, '{"expireAt":"2020-01-01T00:00:00Z"}'),
    ("200 expireat past (lower case)", 200, '{"expireat":"2020-01-01T00:00:00Z"}'),
    ("200 expireAt future", 200, '{"expireAt":"2100-01-01T00:00:00Z"}'),
    ("302", 302, ""),
    ("401", 401, ""),
    ("500", 500, ""),
]


def free_ports(count):
    sockets = [socket.socket() for _ in range(count)]
    for s in sockets:
        s.bind(("127.0.0.1", 0))
    ports = [s.getsockname()[1] for s in sockets]
    for s in sockets:
        s.close()
    return ports


class Backend:
    """Records what it is asked and answers `state`."""

    def __init__(self, tls=None):
        self.seen = []
        self.state = (200, "")
        # refuse a question that carries nothing, so that a client that waits
        # for a 401 before it sends its credential sends it
        self.challenge = False
        backend = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                asked = json.loads(body)
                backend.seen.append(asked)
                status, text = backend.state
                if backend.challenge and not (asked["user"] or asked["password"] or asked["token"]):
                    status, text = 401, ""
                self.send_response(status)
                if status == 302:
                    self.send_header("Location", "/elsewhere")
                if status != 204:
                    self.send_header("Content-Length", str(len(text)))
                self.end_headers()
                if status != 204:
                    self.wfile.write(text.encode())

            def do_GET(self):
                self.send_response(200)
                self.send_header("Content-Length", "0")
                self.end_headers()

            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.handle_error = lambda *args: None
        if tls:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(*tls)
            self.server.socket = context.wrap_socket(self.server.socket, server_side=True)
        scheme = "https" if tls else "http"
        self.url = f"{scheme}://127.0.0.1:{self.server.server_address[1]}/auth"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()


def listening(port):
    deadline = time.monotonic() + 30
    while True:
        try:
            socket.create_connection(("127.0.0.1", port), 1).close()
            return
        except OSError:
            if time.monotonic() > deadline:
                raise
            time.sleep(0.2)


class MediaMtx:
    def __init__(self, work, url, extra=""):
        self.api, self.rtsp, self.hls = free_ports(3)
        config = work / f"mediamtx-{self.api}.yml"
        config.write_text(f"""
logLevel: warn
api: yes
apiAddress: 127.0.0.1:{self.api}
rtsp: yes
rtspAddress: 127.0.0.1:{self.rtsp}
rtspTransports: [tcp]
rtmp: no
srt: no
moq: no
webrtc: no
hls: yes
hlsAddress: 127.0.0.1:{self.hls}
metrics: no
playback: no
authMethod: http
authHTTPAddress: {url}
{extra}
paths:
  all_others:
""")
        self.log = open(work / f"mediamtx-{self.api}.log", "wb")
        self.process = subprocess.Popen([MTX, str(config)], stdout=self.log, stderr=subprocess.STDOUT, cwd=work)
        for port in (self.api, self.rtsp, self.hls):
            listening(port)

    def stop(self):
        self.process.terminate()
        try:
            self.process.wait(5)
        except subprocess.TimeoutExpired:
            self.process.kill()
        self.log.close()


def http_status(url, headers=None):
    request = urllib.request.Request(url, headers=headers or {})
    try:
        with urllib.request.urlopen(request, timeout=20) as reply:
            return reply.status
    except urllib.error.HTTPError as error:
        return error.code


def basic(user, password):
    return {"Authorization": "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()}


def run_tool(args):
    done = subprocess.run(args, capture_output=True, timeout=40)
    return done.returncode


def oxrtc_check(oxrtc, config, sent):
    """Puts to oxrtc what the client of MediaMTX's payload `sent` had sent."""
    action, protocol = sent["action"], sent["protocol"] or "http"
    args = [oxrtc, "auth", "check", "-c", str(config), "--action", action, "--ip", sent["ip"],
            "--protocol", protocol, "--path", sent["path"], "--query", sent["query"],
            "--user-agent", sent["userAgent"]]
    stdin = b""
    if sent["user"]:
        args += ["--user", sent["user"], "--password-stdin"]
        stdin = sent["password"].encode() + b"\n"
    elif sent["token"] and f"token={sent['token']}" not in sent["query"]:
        args += ["--password-stdin"]
        stdin = sent["token"].encode() + b"\n"
    done = subprocess.run(args, input=stdin, capture_output=True, timeout=60)
    return done.returncode, done.stdout.decode(errors="replace").strip()


def config_for(work, name, url, extra=""):
    path = work / f"{name}.yaml"
    path.write_text(f"auth:\n  method: http\n  http:\n    url: {url}\n{extra}", encoding="utf-8")
    return path


def certificate(work):
    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "backend.invalid")])
    now = datetime.datetime.now(datetime.timezone.utc)
    cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
            .serial_number(x509.random_serial_number()).not_valid_before(now - datetime.timedelta(days=1))
            .not_valid_after(now + datetime.timedelta(days=1)).sign(key, hashes.SHA256()))
    cert_file, key_file = work / "backend.crt", work / "backend.key"
    cert_file.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    key_file.write_bytes(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                           serialization.NoEncryption()))
    return (cert_file, key_file), hashlib.sha256(cert.public_bytes(serialization.Encoding.DER)).hexdigest()


def main():
    oxrtc = sys.argv[1]
    work = pathlib.Path(tempfile.mkdtemp(prefix="mtx-backend-"))
    result = {"mediamtx": "1.21.3"}
    backend = Backend()
    mtx = MediaMtx(work, backend.url)
    try:
        hls = f"http://127.0.0.1:{mtx.hls}/cam1/index.m3u8"
        rtsp = f"127.0.0.1:{mtx.rtsp}/cam1"
        probe = [FFMPEG + "ffprobe.exe", "-v", "error", "-rtsp_transport", "tcp"]
        requests = [
            ("rtsp ffprobe, user and password", lambda: run_tool(probe + [f"rtsp://alice:pw%201@{rtsp}"])),
            ("rtsp ffprobe, query token", lambda: run_tool(probe + [f"rtsp://{rtsp}?token=tok-q"])),
            ("rtsp ffmpeg publish", lambda: run_tool(
                [FFMPEG + "ffmpeg.exe", "-v", "error", "-re", "-f", "lavfi", "-i", "testsrc=size=160x120:rate=10",
                 "-t", "1", "-c:v", "libx264", "-preset", "ultrafast", "-f", "rtsp", "-rtsp_transport", "tcp",
                 f"rtsp://bob:pw2@{rtsp}"])),
            ("hls Basic", lambda: http_status(hls, basic("alice", "pw"))),
            ("hls Bearer token", lambda: http_status(hls, {"Authorization": "Bearer tok-b"})),
            ("hls Bearer user:password", lambda: http_status(hls, {"Authorization": "Bearer obs:pw3"})),
            ("hls query token", lambda: http_status(hls + "?token=tok-h")),
            ("api Basic", lambda: http_status(f"http://127.0.0.1:{mtx.api}/v3/paths/list", basic("admin", "pw4"))),
            ("api nothing", lambda: http_status(f"http://127.0.0.1:{mtx.api}/v3/paths/list")),
        ]
        payloads = []
        differences = []
        config = config_for(work, "plain", backend.url)
        backend.challenge = True
        for name, send in requests:
            backend.seen.clear()
            send()
            theirs = list(backend.seen)
            # the last question of a client is the one that carries what it has
            asked = theirs[-1] if theirs else None
            if asked is None:
                differences.append({"request": name, "problem": "MediaMTX asked nothing"})
                continue
            backend.seen.clear()
            code, text = oxrtc_check(oxrtc, config, asked)
            ours = backend.seen[-1] if backend.seen else None
            payloads.append({"request": name, "mediamtx_questions": len(theirs), "mediamtx": asked, "oxrtc": ours,
                             "oxrtc_verdict": [code, text]})
            strip = lambda p: {k: v for k, v in (p or {}).items() if k != "id"}
            if strip(asked) != strip(ours):
                differences.append({"request": name, "mediamtx": asked, "oxrtc": ours})
        result["payloads"] = {"requests": len(requests), "compared": len(payloads), "differences": differences,
                              "questions_per_request": {p["request"]: p["mediamtx_questions"] for p in payloads},
                              "sent": {p["request"]: {k: p["mediamtx"][k] for k in ("user", "password", "token", "action", "protocol", "query")}
                                       for p in payloads}}
        backend.challenge = False

        verdicts = []
        for name, status, body in ANSWERS:
            backend.state = (status, body)
            backend.seen.clear()
            seen_status = http_status(hls, basic("alice", "pw"))
            sent = backend.seen[-1]
            backend.seen.clear()
            code, text = oxrtc_check(oxrtc, config, sent)
            # 404: authenticated, and the stream does not exist
            verdicts.append({"answer": name, "mediamtx": "allow" if seen_status in (200, 404) else "deny",
                             "mediamtx_status": seen_status, "oxrtc": "allow" if code == 0 else "deny",
                             "oxrtc_says": text})
        result["verdicts"] = verdicts
        backend.state = (200, "")
    finally:
        mtx.stop()
        backend.server.shutdown()

    files, digest = certificate(work)
    secure = Backend(tls=files)
    pins = []
    colons = ":".join(digest[i:i + 2] for i in range(0, 64, 2)).upper()
    for name, pin in [("no pin", ""), ("the pin", digest), ("the pin with colons, upper case", colons),
                      ("another pin", "00" * 32)]:
        row = {"pin": name}
        mtx = MediaMtx(work, secure.url, f"authHTTPFingerprint: '{pin}'" if pin else "")
        try:
            status = http_status(f"http://127.0.0.1:{mtx.hls}/cam1/index.m3u8", basic("alice", "pw"))
            row["mediamtx"] = "allow" if status in (200, 404) else "deny"
        finally:
            mtx.stop()
        config = config_for(work, "tls", secure.url, f"    fingerprint: '{pin}'\n" if pin else "")
        code, text = oxrtc_check(oxrtc, config, {"action": "read", "protocol": "hls", "ip": "127.0.0.1",
                                                 "path": "cam1", "query": "", "userAgent": "", "user": "alice",
                                                 "password": "pw", "token": "pw"})
        row["oxrtc"] = "allow" if code == 0 else "deny"
        row["oxrtc_says"] = text
        pins.append(row)
    secure.server.shutdown()
    result["pins"] = pins
    print(json.dumps(result, indent=1))


if __name__ == "__main__":
    main()
