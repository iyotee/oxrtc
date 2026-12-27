"""What MediaMTX 1.21.3 does with a JWKS that fails, rotates or is flooded (F20X3).

Run by hand, with the openIVR venv (never a build step):

    K:/LABS/CascadeProjects/openIVR/venv/Scripts/python.exe -I scripts/auth_jwks_rotation_mtx.py

A Python identity-server stand-in serves a JWKS from 127.0.0.1 (port 0) and counts
what it is asked. MediaMTX is started with authMethod jwt on it; a token is sent as
`Authorization: Bearer` to the HLS port for a stream that does not exist (404 means
the token authenticated, 401 means it was refused). Three measurements, printed as
JSON and recorded in docs/DECISIONS.md next to oxrtc's:

  outage    the stand-in answers 500: how many fetches do 20 requests cost, and does
            the first request after it recovers pass
  rotation  the stand-in publishes a second key: is a token of the new key accepted,
            and how many fetches does a flood of 200 tokens with invented kids cost
  refresh   POST /v3/auth/jwks/refresh, then the token of the new key

The tokens are signed here with Ed25519 keys generated in memory (cryptography), the
private halves are dropped on exit. The MediaMTX process is the one this script
started, and the only one it stops.
"""

import base64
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

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

MTX = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe"
PAYLOAD = {"sub": "alice", "exp": 4102444800, "oxrtc_permissions": [{"action": "read", "path": ""}]}


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def free_ports(count):
    sockets = [socket.socket() for _ in range(count)]
    for s in sockets:
        s.bind(("127.0.0.1", 0))
    ports = [s.getsockname()[1] for s in sockets]
    for s in sockets:
        s.close()
    return ports


class Pair:
    def __init__(self, kid):
        self.kid = kid
        self.key = Ed25519PrivateKey.generate()

    def jwk(self):
        raw = self.key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
        return {"kty": "OKP", "crv": "Ed25519", "x": b64(raw), "kid": self.kid, "use": "sig"}

    def token(self, kid=None):
        header = b64(json.dumps({"alg": "EdDSA", "kid": kid or self.kid}).encode())
        body = b64(json.dumps(PAYLOAD).encode())
        return f"{header}.{body}.{b64(self.key.sign(f'{header}.{body}'.encode()))}"


def main():
    a, b, other = Pair("a"), Pair("b"), Pair("x")
    state = {"keys": [a], "down": False, "hits": 0}

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            state["hits"] += 1
            if state["down"]:
                self.send_response(500)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            body = json.dumps({"keys": [k.jwk() for k in state["keys"]]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    api, rtsp, hls = free_ports(3)
    work = pathlib.Path(tempfile.mkdtemp(prefix="mtx-jwks-"))
    (work / "mediamtx.yml").write_text(f"""
logLevel: warn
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
authJWTJWKS: http://127.0.0.1:{server.server_address[1]}/jwks
authJWTClaimKey: oxrtc_permissions
authJWTExclude:
  - action: api
paths:
  all_others:
""")
    log = open(work / "mediamtx.log", "wb")
    process = subprocess.Popen([MTX, str(work / "mediamtx.yml")], stdout=log, stderr=subprocess.STDOUT, cwd=work)

    def ask(token):
        request = urllib.request.Request(
            f"http://127.0.0.1:{hls}/cam1/index.m3u8", headers={"Authorization": "Bearer " + token}
        )
        try:
            with urllib.request.urlopen(request, timeout=15) as reply:
                return reply.status
        except urllib.error.HTTPError as error:
            return error.code

    result = {"mediamtx": "1.21.3"}
    try:
        time.sleep(2)
        state["down"] = True
        statuses = [ask(a.token()) for _ in range(20)]
        result["outage"] = {"requests": 20, "statuses": sorted(set(statuses)), "jwks_fetches": state["hits"]}
        state["down"] = False
        result["outage"]["first_after_recovery"] = ask(a.token())
        result["outage"]["jwks_fetches_after_recovery"] = state["hits"]

        state["hits"] = 0
        state["keys"] = [a, b]
        before = state["hits"]
        result["rotation"] = {
            "token_of_old_key": ask(a.token()),
            "token_of_new_key_right_after": ask(b.token()),
            "jwks_fetches_for_both": state["hits"] - before,
        }
        before = state["hits"]
        flood = [ask(other.token(kid=f"invented-{n}")) for n in range(200)]
        result["rotation"]["flood_200_invented_kids"] = {"statuses": sorted(set(flood)), "jwks_fetches": state["hits"] - before}
        time.sleep(5)
        result["rotation"]["token_of_new_key_5s_later"] = ask(b.token())

        before = state["hits"]
        request = urllib.request.Request(f"http://127.0.0.1:{api}/v3/auth/jwks/refresh", method="POST", data=b"")
        with urllib.request.urlopen(request, timeout=15) as reply:
            refresh_status = reply.status
        result["refresh"] = {
            "api_status": refresh_status,
            "token_of_new_key_after": ask(b.token()),
            "jwks_fetches": state["hits"] - before,
        }
    finally:
        process.terminate()
        try:
            process.wait(5)
        except subprocess.TimeoutExpired:
            process.kill()
        log.close()
        server.shutdown()
    print(json.dumps(result, indent=1))


if __name__ == "__main__":
    main()
