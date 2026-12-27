"""Which `pass:` lines MediaMTX 1.21.3 accepts, and whether it checks the ones oxrtc prints (F20A2).

Run by hand (nothing in CI needs MediaMTX):

    python -I scripts/auth_credentials_mtx.py --oxrtc target/release/oxrtc.exe --mediamtx PATH/mediamtx.exe

Each case starts MediaMTX alone on free loopback ports with one user whose
`pass:` is the case's line and the `api` permission, waits for it to run or
exit, and then asks its API (`GET /v3/config/global/get`) with the case's
passwords: 200 for the right one, 401 for a wrong one. A case MediaMTX refuses
at start has no answer and prints its last log line. The lines of oxrtc come
from `oxrtc auth hash` itself, the password on its standard input, so the
binary that prints them is the one tried. Prints one JSON object.
"""

import argparse
import base64
import hashlib
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

PASSWORD = "correct horse"


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def oxrtc_line(oxrtc, *flags):
    out = subprocess.run([oxrtc, "auth", "hash", *flags], input=PASSWORD + "\n", capture_output=True, text=True, timeout=60)
    if out.returncode != 0:
        raise SystemExit(f"oxrtc auth hash {flags}: {out.stderr.strip()}")
    return out.stdout.strip()


def phc(variant, password, m=64, t=1, p=1):
    """A real PHC string of `password`, made by `cryptography` (needs it: run with the venv's python)."""
    from cryptography.hazmat.primitives.kdf import argon2

    kdf = {"argon2id": argon2.Argon2id, "argon2i": argon2.Argon2i, "argon2d": argon2.Argon2d}[variant]
    salt = bytes(range(1, 17))
    key = kdf(salt=salt, length=32, iterations=t, lanes=p, memory_cost=m).derive(password.encode())
    b64 = lambda raw: base64.b64encode(raw).decode().rstrip("=")  # noqa: E731
    return f"${variant}$v=19$m={m},t={t},p={p}${b64(salt)}${b64(key)}"


def ask(port, user, password):
    token = base64.b64encode(f"{user}:{password}".encode()).decode()
    request = urllib.request.Request(f"http://127.0.0.1:{port}/v3/config/global/get", headers={"Authorization": "Basic " + token})
    try:
        with urllib.request.urlopen(request, timeout=10) as answer:
            return answer.status
    except urllib.error.HTTPError as error:
        return error.code
    except Exception as error:  # noqa: BLE001 - the answer of a server that is not there
        return f"no answer: {type(error).__name__}"


def run_case(mediamtx, line, user, passwords, work):
    port = free_port()
    config = os.path.join(work, "mtx.yml")
    quoted = json.dumps(line)  # a JSON string is a YAML string
    with open(config, "w", encoding="utf-8") as handle:
        handle.write(
            "logLevel: info\napi: yes\n"
            f"apiAddress: 127.0.0.1:{port}\n"
            "rtsp: no\nrtmp: no\nhls: no\nwebrtc: no\nsrt: no\nmoq: no\nmetrics: no\nplayback: no\n"
            f"authInternalUsers:\n  - user: {json.dumps(user)}\n    pass: {quoted}\n    permissions: [{{action: api}}]\npaths:\n  all_others:\n"
        )
    log_path = os.path.join(work, "mtx.log")
    with open(log_path, "wb") as log:
        process = subprocess.Popen([mediamtx, config], stdout=log, stderr=subprocess.STDOUT, cwd=work)
        result = {}
        try:
            for _ in range(40):
                time.sleep(0.1)
                if process.poll() is not None:
                    break
                if ask(port, "nobody", "x") in (200, 401):
                    break
            if process.poll() is not None:
                with open(log_path, "rb") as handle:
                    last = handle.read().decode("utf-8", "replace").strip().splitlines()[-1:]
                return {"starts": False, "log": last[0][:200] if last else ""}
            result["starts"] = True
            for name, password in passwords.items():
                result[name] = ask(port, user, password)
        finally:
            process.terminate()
            try:
                process.wait(5)
            except subprocess.TimeoutExpired:
                process.kill()
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--oxrtc", required=True)
    parser.add_argument("--mediamtx", required=True)
    args = parser.parse_args()
    right_and_wrong = {"right": PASSWORD, "wrong": PASSWORD + "x"}
    sha = base64.b64encode(hashlib.sha256(PASSWORD.encode()).digest()).decode()
    report = {"oxrtc_lines": {}, "forms": {}}
    with tempfile.TemporaryDirectory() as work:
        for name, flags in {
            "sha256": ["--algo", "sha256"],
            "argon2id_default": ["--algo", "argon2id"],
            "argon2id_m4096_t3_p1": ["--algo", "argon2id", "--m", "4096", "--t", "3", "--p", "1"],
            "argon2id_m64_t1_p1": ["--algo", "argon2id", "--m", "64", "--t", "1", "--p", "1"],
            "bcrypt_cost6": ["--algo", "bcrypt", "--cost", "6"],
        }.items():
            line = oxrtc_line(args.oxrtc, *flags)
            report["oxrtc_lines"][name] = run_case(args.mediamtx, line, "alice", right_and_wrong, work)
        plain_cases = {
            "plain": PASSWORD,  # a space is outside MediaMTX's character class
            "plain_charset": "Abc123!$()*+.;<=>[]^_-{}@#&",
            "plain_colon": "a:b",
            "plain_accent": "café",
            "plain_1024": "a" * 1024,
            "plain_1025": "a" * 1025,
            "sha256_padded": "sha256:" + sha,
            "sha256_unpadded": "sha256:" + sha.rstrip("="),
            "sha256_short": "sha256:" + base64.b64encode(b"short").decode(),
            "argon2_bare": phc("argon2id", PASSWORD),
            "argon2_prefixed": "argon2:" + phc("argon2id", PASSWORD),
            "argon2i": "argon2:" + phc("argon2i", PASSWORD),
            "argon2d": "argon2:" + phc("argon2d", PASSWORD),
            "argon2_two_lanes": "argon2:" + phc("argon2id", PASSWORD, m=1024, t=2, p=2),
            "argon2_m_4GiB": "argon2:$argon2id$v=19$m=4194304,t=1,p=1$c29tZXNhbHQ$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc",
            "bcrypt_prefixed": "bcrypt:$2y$05$klExO/7HvufgPR/yR5dlw.kphYCAnL8N1P1CRoreg475k8CFgX0dm",
            "bcrypt_bare": "$2y$05$klExO/7HvufgPR/yR5dlw.kphYCAnL8N1P1CRoreg475k8CFgX0dm",
            "ha1": "ha1:26542b8cc2d427d1a5d9305e0538f69c",
        }
        for name, line in plain_cases.items():
            if name == "argon2_m_4GiB":
                right = "password"  # a made-up hash: only whether MediaMTX starts matters
            elif name.startswith(("argon2", "sha256", "bcrypt", "ha1")):
                right = PASSWORD  # (the bcrypt and ha1 lines are made for it)
            else:
                right = line
            report["forms"][name] = run_case(args.mediamtx, line, "alice", {"right": right, "wrong": right + "x"}, work)
    json.dump(report, sys.stdout, indent=1)
    print()


if __name__ == "__main__":
    main()
