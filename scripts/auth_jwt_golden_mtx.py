"""Runs the JWT corpus of F20X2 through MediaMTX 1.21.3 and records its verdicts.

Run by hand, with the openIVR venv (never a build step):

    K:/LABS/CascadeProjects/openIVR/venv/Scripts/python.exe -I scripts/auth_jwt_golden_mtx.py

MediaMTX is started with authMethod jwt on a JWKS this script serves from
127.0.0.1 (port 0), the claim key oxrtc_permissions and the issuer and audience
of the corpus; every token of crates/auth/tests/fixtures/jwt/tokens.json is sent
as `Authorization: Bearer` to the HLS port for a stream that does not exist:
404 means the token authenticated and may read cam1, 401 means it was refused.
The verdicts go to crates/auth/tests/golden/mediamtx_jwt.json, which the Rust
test `golden` holds the verifier to (equal verdicts, except the cases marked
"better" in the fixtures, where oxrtc is stricter on purpose).

Ports come from a bind to port 0 just before the start. The MediaMTX process is
the one this script started, and it is the only one it stops.
"""

import http.server
import json
import pathlib
import socket
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "crates/auth/tests/fixtures/jwt"
GOLDEN = ROOT / "crates/auth/tests/golden/mediamtx_jwt.json"
MTX = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe"


def free_ports(count):
    sockets = [socket.socket() for _ in range(count)]
    for s in sockets:
        s.bind(("127.0.0.1", 0))
    ports = [s.getsockname()[1] for s in sockets]
    for s in sockets:
        s.close()
    return ports


def main():
    corpus = json.loads((FIXTURES / "tokens.json").read_text())
    jwks = (FIXTURES / "jwks.json").read_bytes()
    hits = {"n": 0}

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            hits["n"] += 1
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(jwks)))
            self.end_headers()
            self.wfile.write(jwks)

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    jwks_port = server.server_address[1]
    api, rtsp, hls = free_ports(3)
    work = pathlib.Path(tempfile.mkdtemp(prefix="mtx-jwt-golden-"))
    config = f"""
logLevel: debug
api: yes
apiAddress: 127.0.0.1:{api}
rtsp: yes
rtspAddress: 127.0.0.1:{rtsp}
rtspTransports: [tcp]
rtmp: no
srt: no
moq: no
webrtc: no
hls: yes
hlsAddress: 127.0.0.1:{hls}
metrics: no
playback: no
authMethod: jwt
authJWTJWKS: http://127.0.0.1:{jwks_port}/jwks
authJWTClaimKey: {corpus['claim']}
authJWTIssuer: {corpus['issuer']}
authJWTAudience: {corpus['audience']}
authJWTExclude:
  - action: api
paths:
  all_others:
"""
    (work / "mediamtx.yml").write_text(config)
    log = open(work / "mediamtx.log", "wb")
    process = subprocess.Popen([MTX, str(work / "mediamtx.yml")], stdout=log, stderr=subprocess.STDOUT, cwd=work)
    results = {}
    try:
        time.sleep(2)
        url = f"http://127.0.0.1:{hls}/cam1/index.m3u8"
        for case in corpus["cases"]:
            before = (work / "mediamtx.log").read_text(errors="replace").count("\n")
            request = urllib.request.Request(url, headers={"Authorization": "Bearer " + case["token"]})
            try:
                with urllib.request.urlopen(request, timeout=15) as reply:
                    status = reply.status
            except urllib.error.HTTPError as error:
                status = error.code
            time.sleep(0.05)
            lines = (work / "mediamtx.log").read_text(errors="replace").splitlines()[before:]
            reasons = [l.split("WAR", 1)[-1].strip() for l in lines if "WAR" in l]
            results[case["name"]] = {
                "status": status,
                "verdict": "allow" if status == 404 else "deny" if status == 401 else f"other-{status}",
                "reason": reasons[0][:200] if reasons else "",
            }
    finally:
        process.terminate()
        try:
            process.wait(5)
        except subprocess.TimeoutExpired:
            process.kill()
        log.close()
        server.shutdown()
    GOLDEN.parent.mkdir(parents=True, exist_ok=True)
    GOLDEN.write_text(
        json.dumps({"mediamtx": "1.21.3", "request": "GET /cam1/index.m3u8, Authorization: Bearer", "jwks_fetches": hits["n"], "cases": results}, indent=1) + "\n",
        newline="\n",
    )
    allowed = sum(1 for r in results.values() if r["verdict"] == "allow")
    print(f"{len(results)} verdicts, {allowed} allowed, JWKS fetched {hits['n']} time(s) -> {GOLDEN}")


if __name__ == "__main__":
    main()
