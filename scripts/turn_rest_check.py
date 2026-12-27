"""TURN time-limited credentials (`username: AUTH_SECRET`, F20P2, D162) on the real path.

Run by hand (nothing in CI needs MediaMTX or a built binary beside the tests):

    python -I scripts/turn_rest_check.py --oxrtc target/release/oxrtc.exe --mediamtx PATH/mediamtx.exe

A TURN server of ours, written from draft-uberti-behave-turn-rest and RFC 8656
(stdlib only, UDP, long-term credentials), answers an Allocate only when the
user name is `<expiry>:<anything>` with the expiry ahead and the password the
base64 of its HMAC-SHA1 under the secret: coturn's `use-auth-secret`. Two
things are measured against it:

* MediaMTX 1.21.3 with `webrtcICEServers2: [{username: AUTH_SECRET, ...}]`:
  the `Link` headers of its WHEP `OPTIONS` carry a generated pair; every pair
  must pass the verifier, and its shape (expiry 24 h ahead, 20 characters of
  a-z0-9, a 28-character base64 password) is printed.
* oxrtc with the same entry: it must make an allocation at the server with a
  pair of the same shape that the verifier accepts, and a wrong secret none.

Prints one JSON object. Exit 1 when a check fails.
"""

import argparse
import base64
import hashlib
import hmac
import json
import os
import re
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

MAGIC = 0x2112A442
REALM = "oxrtc.test"
NONCE = "0123456789abcdef"
ALLOCATE, ALLOCATE_OK, ALLOCATE_ERR = 0x0003, 0x0103, 0x0113
USERNAME, REALM_A, NONCE_A, INTEGRITY, ERROR_CODE, LIFETIME, XOR_RELAYED, XOR_MAPPED = (
    0x0006, 0x0014, 0x0015, 0x0008, 0x0009, 0x000D, 0x0016, 0x0020,
)
LIFETIME_S = 24 * 3600


def free_port(kind=socket.SOCK_STREAM):
    s = socket.socket(socket.AF_INET, kind)
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


# ----------------------------------------------------------------- the draft


def password_for(secret: str, username: str) -> str:
    return base64.b64encode(hmac.new(secret.encode(), username.encode(), hashlib.sha1).digest()).decode()


def verify(secret: str, username: str, password: str, now: float) -> bool:
    """The check of coturn's `use-auth-secret`: the expiry ahead, the password the HMAC's base64."""
    head, _, _ = username.partition(":")
    if not head.isdigit() or int(head) <= now:
        return False
    return hmac.compare_digest(password_for(secret, username), password)


def shape(username: str, password: str, now: float) -> dict:
    head, _, tail = username.partition(":")
    return {
        "expiry_ahead_s": int(head) - int(now) if head.isdigit() else None,
        "random_len": len(tail),
        "random_alphabet_ok": bool(re.fullmatch(r"[a-z0-9]{20}", tail)),
        "password_len": len(password),
        "password_is_base64_of_20_bytes": len(base64.b64decode(password, validate=True)) == 20,
    }


# ------------------------------------------------------- a TURN server (UDP)


def attrs_of(data: bytes) -> dict:
    out, at = {}, 20
    while at + 4 <= len(data):
        kind, length = struct.unpack_from("!HH", data, at)
        out[kind] = data[at + 4 : at + 4 + length]
        at += 4 + length + (-length % 4)
    return out


def attribute(kind: int, value: bytes) -> bytes:
    return struct.pack("!HH", kind, len(value)) + value + b"\0" * (-len(value) % 4)


def message(kind: int, tid: bytes, body: bytes, key: bytes | None = None) -> bytes:
    if key is not None:
        # MESSAGE-INTEGRITY covers the header with the length counting the attribute itself.
        head = struct.pack("!HHI", kind, len(body) + 24, MAGIC) + tid
        mac = hmac.new(key, head + body, hashlib.sha1).digest()
        body += attribute(INTEGRITY, mac)
    return struct.pack("!HHI", kind, len(body), MAGIC) + tid + body


def signed_by(data: bytes, key: bytes) -> bool:
    at = 20
    while at + 4 <= len(data):
        kind, length = struct.unpack_from("!HH", data, at)
        if kind == INTEGRITY and length == 20:
            head = struct.pack("!HHI", *struct.unpack_from("!H", data, 0), at + 24 - 20, MAGIC) + data[8:20]
            mac = hmac.new(key, head + data[20:at], hashlib.sha1).digest()
            return hmac.compare_digest(mac, data[at + 4 : at + 24])
        at += 4 + length + (-length % 4)
    return False


def xor_addr(ip: str, port: int) -> bytes:
    raw = int.from_bytes(socket.inet_aton(ip), "big") ^ MAGIC
    return struct.pack("!BBH", 0, 1, port ^ (MAGIC >> 16)) + raw.to_bytes(4, "big")


class TurnVerifier(threading.Thread):
    def __init__(self, secret: str):
        super().__init__(daemon=True)
        self.secret = secret
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", 0))
        self.sock.settimeout(0.2)
        self.port = self.sock.getsockname()[1]
        self.stop = threading.Event()
        self.allocated, self.refused = [], []

    def run(self):
        while not self.stop.is_set():
            try:
                data, client = self.sock.recvfrom(2048)
            except TimeoutError:
                continue
            except OSError:
                return
            if len(data) < 20 or struct.unpack_from("!H", data, 0)[0] & 0x3EEF != ALLOCATE:
                continue
            kind, tid = struct.unpack_from("!H", data, 0)[0], data[8:20]
            attrs = attrs_of(data)
            name = attrs.get(USERNAME)
            if name is None:
                body = attribute(ERROR_CODE, struct.pack("!HBB", 0, 4, 1) + b"Unauthorized")
                body += attribute(REALM_A, REALM.encode()) + attribute(NONCE_A, NONCE.encode())
                self.sock.sendto(message(ALLOCATE_ERR, tid, body), client)
                continue
            user = name.decode(errors="replace")
            password = password_for(self.secret, user)
            key = hashlib.md5(f"{user}:{REALM}:{password}".encode()).digest()
            if not verify(self.secret, user, password, time.time()) or not signed_by(data, key):
                self.refused.append(user)
                body = attribute(ERROR_CODE, struct.pack("!HBB", 0, 4, 1) + b"Unauthorized")
                body += attribute(REALM_A, REALM.encode()) + attribute(NONCE_A, NONCE.encode())
                self.sock.sendto(message(ALLOCATE_ERR, tid, body), client)
                continue
            if kind == ALLOCATE:
                self.allocated.append(user)
            body = attribute(XOR_RELAYED, xor_addr("127.0.0.1", 40000)) + attribute(XOR_MAPPED, xor_addr(*client))
            body += attribute(LIFETIME, struct.pack("!I", 600))
            self.sock.sendto(message(ALLOCATE_OK, tid, body, key), client)


# ------------------------------------------------------------------- MediaMTX


def mediamtx_pairs(binary: str, secret: str, turn_port: int, count: int = 3) -> list:
    http = free_port()
    config = f"""
logLevel: warn
api: no
rtsp: no
rtmp: no
hls: no
srt: no
webrtcAddress: 127.0.0.1:{http}
webrtcLocalUDPAddress: 127.0.0.1:{free_port(socket.SOCK_DGRAM)}
webrtcLocalTCPAddress: ''
webrtcICEServers2:
  - url: turn:127.0.0.1:{turn_port}
    username: AUTH_SECRET
    password: {secret}
paths:
  cam:
"""
    with tempfile.TemporaryDirectory() as folder:
        path = os.path.join(folder, "mediamtx.yml")
        with open(path, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(config)
        process = subprocess.Popen([binary, path], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        try:
            pairs, deadline = [], time.time() + 20
            while len(pairs) < count and time.time() < deadline:
                request = urllib.request.Request(f"http://127.0.0.1:{http}/cam/whep", method="OPTIONS")
                try:
                    with urllib.request.urlopen(request, timeout=2) as answer:
                        links = answer.headers.get_all("Link") or []
                except OSError:
                    time.sleep(0.3)
                    continue
                for link in links:
                    user = re.search(r'username="([^"]*)"', link)
                    credential = re.search(r'credential="([^"]*)"', link)
                    if user and credential:
                        pairs.append((user.group(1), credential.group(1)))
                        break
            return pairs
        finally:
            process.kill()
            process.wait()


# --------------------------------------------------------------------- oxrtc


def oxrtc_allocations(binary: str, secret_in_file: str, server: TurnVerifier, seconds: float = 20) -> int:
    api = free_port()
    config = f"""api:
  listen: "127.0.0.1:{api}"
  token: "turn-rest-proof"
rtsp:
  listen: "127.0.0.1:{free_port()}"
webrtc:
  listen: "127.0.0.1:0"
  ice_servers:
    - urls: ["turn:127.0.0.1:{server.port}?transport=udp"]
      username: AUTH_SECRET
      credential: "{secret_in_file}"
"""
    with tempfile.TemporaryDirectory() as folder:
        path = os.path.join(folder, "oxrtc.yaml")
        with open(path, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(config)
        process = subprocess.Popen([binary, "-c", path], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        try:
            deadline = time.time() + seconds
            while time.time() < deadline and not (server.allocated or server.refused):
                time.sleep(0.2)
            return len(server.allocated)
        finally:
            process.kill()
            process.wait()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--oxrtc", required=True)
    parser.add_argument("--mediamtx")
    args = parser.parse_args()
    secret = "a-shared-secret-for-turn"
    report, failed = {}, False
    now = time.time()

    # The verifier first checks itself against the draft's own cases.
    good = f"{int(now) + 3600}:x"
    cases = {
        "right": verify(secret, good, password_for(secret, good), now),
        "expired": not verify(secret, f"{int(now) - 5}:x", password_for(secret, f"{int(now) - 5}:x"), now),
        "other_secret": not verify(secret, good, password_for("other", good), now),
        "not_a_number": not verify(secret, "alice:x", password_for(secret, "alice:x"), now),
    }
    report["verifier_self_check"] = cases
    failed |= not all(cases.values())

    if args.mediamtx:
        server = TurnVerifier(secret)
        server.start()
        pairs = mediamtx_pairs(args.mediamtx, secret, server.port)
        server.stop.set()
        report["mediamtx"] = {
            "pairs_seen": len(pairs),
            "all_pass_the_verifier": bool(pairs) and all(verify(secret, u, p, time.time()) for u, p in pairs),
            "all_differ": len({u for u, _ in pairs}) == len(pairs),
            "shape": shape(*pairs[0], time.time()) if pairs else None,
        }
        failed |= not (report["mediamtx"]["pairs_seen"] and report["mediamtx"]["all_pass_the_verifier"])

    right = TurnVerifier(secret)
    right.start()
    allocations = oxrtc_allocations(args.oxrtc, secret, right)
    right.stop.set()
    report["oxrtc"] = {
        "allocations": allocations,
        "refused": len(right.refused),
        "shape": shape(right.allocated[0], password_for(secret, right.allocated[0]), time.time()) if right.allocated else None,
    }
    failed |= allocations < 1

    wrong = TurnVerifier(secret)
    wrong.start()
    allocations = oxrtc_allocations(args.oxrtc, "not the secret", wrong, seconds=8)
    wrong.stop.set()
    report["oxrtc_wrong_secret"] = {"allocations": allocations, "refused": len(wrong.refused)}
    failed |= allocations != 0 or not wrong.refused

    print(json.dumps(report, indent=2))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
