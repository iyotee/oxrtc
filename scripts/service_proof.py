"""Proves the Windows service on a real machine: installed, started, answering,
restarted after a failure, stopped and uninstalled.

    python scripts/service_proof.py target/release/oxrtc.exe

From a prompt opened as administrator (the service control manager asks for it,
and a shell that is not elevated gets "Access is denied"). It uses a service of
its own name (oxrtc-proof-<random>), a directory of its own under
C:\\ProgramData and ports it probes free: nothing of a running oxrtc is touched.
What it cannot do is restart the machine: that the service starts at boot is
read from its configuration (automatic, delayed), and a restart is the one
step left to the person who runs it.

The standard library only. Exit code 0 when every step held.
"""

from __future__ import annotations

import argparse
import base64
import ctypes
import json
import secrets
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path


def is_administrator() -> bool:
    try:
        return bool(ctypes.windll.shell32.IsUserAnAdmin())  # type: ignore[attr-defined]
    except (AttributeError, OSError):
        return False


def free_port() -> int:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def configuration(api_port: int, rtsp_port: int, password: str) -> str:
    return (
        "api:\n"
        f"  listen: \"127.0.0.1:{api_port}\"\n"
        "  username: proof\n"
        f"  password: \"{password}\"\n"
        "rtsp:\n"
        f"  listen: \"127.0.0.1:{rtsp_port}\"\n"
        "webrtc:\n"
        "  listen: \"127.0.0.1:0\"\n"
    )


def api_status(port: int, password: str | None) -> int:
    request = urllib.request.Request(f"http://127.0.0.1:{port}/api")
    if password is not None:
        request.add_header("Authorization", "Basic " + base64.b64encode(f"proof:{password}".encode()).decode())
    try:
        with urllib.request.urlopen(request, timeout=5) as answer:
            return answer.status
    except urllib.error.HTTPError as error:
        return error.code


def wait_for_api(port: int, password: str, seconds: float) -> None:
    deadline = time.monotonic() + seconds
    last = "no answer"
    while time.monotonic() < deadline:
        try:
            if api_status(port, password) == 200:
                return
            last = "not 200"
        except (OSError, urllib.error.URLError) as error:
            last = str(error)
        time.sleep(0.5)
    raise RuntimeError(f"GET /api: {last}")


def powershell(script: str) -> str:
    return subprocess.run(["powershell", "-NoProfile", "-Command", script], check=True, capture_output=True, text=True).stdout.strip()


def service_facts(name: str) -> dict:
    """The service's own record, in the control manager's words (no locale in them)."""
    text = powershell(
        f"Get-CimInstance Win32_Service -Filter \"Name='{name}'\" | "
        "Select-Object Name,StartMode,StartName,DelayedAutoStart,State,ProcessId | ConvertTo-Json -Compress"
    )
    return json.loads(text) if text else {}


def oxrtc(binary: Path, *args: str) -> subprocess.CompletedProcess:
    print("+ oxrtc", " ".join(args), flush=True)
    return subprocess.run([str(binary), *args], check=True, capture_output=True, text=True, timeout=120)


def prove(binary: Path) -> None:
    name = f"oxrtc-proof-{secrets.token_hex(3)}"
    directory = Path("C:/ProgramData") / name
    directory.mkdir(parents=True)
    password = secrets.token_urlsafe(18)
    api = free_port()
    config = directory / "oxrtc.yaml"
    config.write_text(configuration(api, free_port(), password), encoding="utf-8", newline="\n")
    installed = False
    try:
        oxrtc(binary, "service", "install", "-c", str(config), "-name", name)
        installed = True
        facts = service_facts(name)
        print(json.dumps(facts))
        assert facts["StartMode"] == "Auto", facts
        assert facts["DelayedAutoStart"] is True, facts
        assert facts["StartName"] == "NT AUTHORITY\\LocalService", facts
        oxrtc(binary, "service", "start", "-name", name)
        wait_for_api(api, password, 30)
        assert api_status(api, None) == 401
        print("started: GET /api 200 with the credential, 401 without")
        first = service_facts(name)["ProcessId"]
        subprocess.run(["taskkill", "/F", "/PID", str(first)], check=True, capture_output=True)
        print(f"killed process {first}: the service must come back by itself")
        deadline = time.monotonic() + 40
        second = first
        while time.monotonic() < deadline and second == first:
            time.sleep(1)
            second = service_facts(name).get("ProcessId", first) or first
        if second == first:
            raise RuntimeError("the service was not restarted after its process was killed")
        wait_for_api(api, password, 30)
        print(f"restarted as process {second}: GET /api 200")
        oxrtc(binary, "service", "stop", "-name", name)
        time.sleep(1)
        if service_facts(name).get("State") != "Stopped":
            raise RuntimeError("the service did not stop")
        print("stopped")
    finally:
        if installed:
            try:
                oxrtc(binary, "service", "uninstall", "-name", name)
            except subprocess.CalledProcessError as error:
                print(f"uninstall failed: {error.stderr}", file=sys.stderr)
        gone = not service_facts(name)
        print("uninstalled: the control manager no longer lists it" if gone else "STILL LISTED")
        log = directory / "oxrtc.log"
        if log.exists():
            print("--- the service's log, last lines ---")
            print("\n".join(log.read_text(encoding="utf-8", errors="replace").splitlines()[-8:]))
        shutil.rmtree(directory, ignore_errors=True)
        if not gone:
            raise RuntimeError("the service is still installed")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("binary", type=Path, help="oxrtc.exe")
    args = parser.parse_args(argv)
    if sys.platform != "win32":
        print("the Windows service proof runs on Windows", file=sys.stderr)
        return 2
    if not is_administrator():
        print("run this from a prompt opened as administrator", file=sys.stderr)
        return 2
    if not args.binary.is_file():
        print(f"{args.binary} is not a file", file=sys.stderr)
        return 2
    try:
        prove(args.binary.resolve())
    except (RuntimeError, AssertionError, subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
        detail = error.stderr if isinstance(error, subprocess.CalledProcessError) and error.stderr else ""
        print(f"service proof failed: {error!r} {detail}", file=sys.stderr)
        return 1
    print("service proof passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
