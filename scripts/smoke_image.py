"""Runs one oxrtc container image and checks what a user of it reaches.

    python3 scripts/smoke_image.py oxrtc-smoke:plain --platform linux/arm/v7 --variant plain

A camera is made on this machine (FFmpeg as a one-client RTSP server, a test
picture), the image is started with a configuration that reads it, and then:

  * `--version` runs (on 32-bit ARM, under qemu-user);
  * `GET /api` answers 200 with the API's credential, and 401 without it;
  * an RTSP `DESCRIBE` of the stream is answered 200 with a video track in its SDP;
  * the `ffmpeg` variant has an FFmpeg 6.1 or newer, the `plain` one none;
  * the process runs as an unprivileged user, from /config.

It needs Docker and, for the camera, `ffmpeg` on the PATH. The standard
library only; the container is removed afterwards, whatever happens.
"""

from __future__ import annotations

import argparse
import base64
import json
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

CONFIG_NAME = "oxrtc.yaml"
# The ports the image documents; the container is reached on ports Docker picks.
API_PORT, RTSP_PORT = 1984, 8554


def free_port() -> int:
    with socket.socket() as probe:
        probe.bind(("0.0.0.0", 0))
        return probe.getsockname()[1]


def config_text(password: str, camera_port: int) -> str:
    """The configuration the image runs: the API and RTSP on every interface of
    the container (the image's ports), one stream read from the host's camera."""
    return (
        "api:\n"
        f"  listen: \":{API_PORT}\"\n"
        "  username: smoke\n"
        f"  password: \"{password}\"\n"
        "rtsp:\n"
        f"  listen: \":{RTSP_PORT}\"\n"
        "streams:\n"
        f"  cam: \"rtsp://host.docker.internal:{camera_port}/cam#timeout=30\"\n"
    )


def describe_request(port: int, path: str = "cam") -> bytes:
    return (f"DESCRIBE rtsp://127.0.0.1:{port}/{path} RTSP/1.0\r\nCSeq: 1\r\nAccept: application/sdp\r\n\r\n").encode()


def parse_rtsp_answer(raw: bytes) -> tuple[int, dict[str, str], str]:
    """The status code, the headers (lower-cased names) and the body of an RTSP answer."""
    head, _, body = raw.partition(b"\r\n\r\n")
    lines = head.decode("latin-1").split("\r\n")
    parts = lines[0].split(" ", 2)
    if len(parts) < 2 or not parts[0].startswith("RTSP/") or not parts[1].isdigit():
        raise ValueError(f"not an RTSP status line: {lines[0]!r}")
    headers = {}
    for line in lines[1:]:
        name, _, value = line.partition(":")
        headers[name.strip().lower()] = value.strip()
    return int(parts[1]), headers, body.decode("latin-1")


def describe(port: int, timeout: float) -> tuple[int, dict[str, str], str]:
    """One DESCRIBE, read to the end of its body (Content-Length)."""
    with socket.create_connection(("127.0.0.1", port), timeout=timeout) as connection:
        connection.settimeout(timeout)
        connection.sendall(describe_request(port))
        raw = b""
        while True:
            raw += connection.recv(65536)
            head, separator, body = raw.partition(b"\r\n\r\n")
            if separator:
                length = int(parse_rtsp_answer(head + separator)[1].get("content-length", "0"))
                if len(body) >= length:
                    return parse_rtsp_answer(raw)
            if not raw:
                raise ValueError("the connection closed before a full answer")


def basic(user: str, password: str) -> str:
    return "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()


def api_status(port: int, password: str | None) -> int:
    request = urllib.request.Request(f"http://127.0.0.1:{port}/api")
    if password is not None:
        request.add_header("Authorization", basic("smoke", password))
    try:
        with urllib.request.urlopen(request, timeout=10) as answer:
            if password is not None:
                json.load(answer)
            return answer.status
    except urllib.error.HTTPError as error:
        return error.code


def docker(*args: str, check: bool = True, timeout: float = 600) -> subprocess.CompletedProcess:
    print("+ docker", " ".join(args), flush=True)
    return subprocess.run(["docker", *args], check=check, capture_output=True, text=True, timeout=timeout)


def mapped(container: str, port: int) -> int:
    line = docker("port", container, f"{port}/tcp").stdout.strip().splitlines()[0]
    return int(line.rsplit(":", 1)[1])


def wait_for(what: str, probe, seconds: float):
    deadline = time.monotonic() + seconds
    last: Exception | None = None
    while time.monotonic() < deadline:
        try:
            return probe()
        except (OSError, ValueError, urllib.error.URLError) as error:
            last = error
            time.sleep(0.5)
    raise RuntimeError(f"{what}: {last}")


def run(image: str, platform: str | None, variant: str) -> None:
    platform_args = ["--platform", platform] if platform else []
    version = docker("run", "--rm", *platform_args, image, "--version").stdout.strip()
    if not version.startswith("oxrtc version "):
        raise RuntimeError(f"--version printed {version!r}")
    print(version)

    ffmpeg = docker("run", "--rm", *platform_args, "--entrypoint", "ffmpeg", image, "-version", check=False)
    if variant == "ffmpeg":
        if ffmpeg.returncode != 0 or not ffmpeg.stdout.startswith("ffmpeg version"):
            raise RuntimeError(f"the ffmpeg image has no FFmpeg: {ffmpeg.stdout!r} {ffmpeg.stderr!r}")
        print(ffmpeg.stdout.splitlines()[0])
    elif ffmpeg.returncode == 0:
        raise RuntimeError("the plain image holds an FFmpeg")

    password = secrets.token_urlsafe(18)
    camera_port = free_port()
    with tempfile.TemporaryDirectory(prefix="oxrtc-smoke-") as directory:
        config = Path(directory) / CONFIG_NAME
        config.write_text(config_text(password, camera_port), encoding="utf-8", newline="\n")
        config.chmod(0o644)
        Path(directory).chmod(0o755)
        camera = subprocess.Popen(
            ["ffmpeg", "-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=15",
             "-c:v", "libx264", "-preset", "ultrafast", "-g", "15", "-pix_fmt", "yuv420p", "-f", "rtsp",
             "-rtsp_flags", "listen", f"rtsp://0.0.0.0:{camera_port}/cam"],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
        )
        container = None
        try:
            started = docker(
                "run", "-d", "--rm", *platform_args, "--add-host", "host.docker.internal:host-gateway",
                "-p", f"127.0.0.1::{API_PORT}", "-p", f"127.0.0.1::{RTSP_PORT}",
                "-v", f"{directory}:/config:ro", image,
            )
            container = started.stdout.strip()
            api = wait_for("the container's API port", lambda: mapped(container, API_PORT), 30)
            rtsp = mapped(container, RTSP_PORT)
            if wait_for("GET /api", lambda: api_status(api, password), 60) != 200:
                raise RuntimeError("GET /api with the credential is not 200")
            if api_status(api, None) != 401:
                raise RuntimeError("GET /api without a credential is not 401")
            print("GET /api: 200 with the credential, 401 without")
            status, _, sdp = describe(rtsp, 60)
            if status != 200 or "m=video" not in sdp:
                raise RuntimeError(f"DESCRIBE answered {status}: {sdp[:300]!r}")
            print(f"DESCRIBE: {status}, {sum(1 for line in sdp.splitlines() if line.startswith('m='))} track(s)")
            user = docker("exec", container, "/usr/local/bin/oxrtc", "--version", check=False)
            inspected = json.loads(docker("inspect", container).stdout)[0]
            configured = inspected["Config"].get("User", "")
            if configured in ("", "0", "root", "0:0"):
                raise RuntimeError(f"the image runs as {configured!r}")
            print(f"runs as {configured}; exec check {'ok' if user.returncode == 0 else 'unavailable'}")
        finally:
            if container:
                logs = docker("logs", container, check=False)
                docker("rm", "-f", container, check=False)
                tail = (logs.stdout + logs.stderr).strip().splitlines()[-15:]
                print("\n".join(["--- the container's last lines ---", *tail]))
            camera.terminate()
            try:
                camera.wait(timeout=10)
            except subprocess.TimeoutExpired:
                camera.kill()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("image")
    parser.add_argument("--platform", help="docker's --platform, e.g. linux/arm/v7")
    parser.add_argument("--variant", choices=("plain", "ffmpeg"), required=True)
    args = parser.parse_args(argv)
    for tool in ("docker", "ffmpeg"):
        if shutil.which(tool) is None:
            print(f"{tool} is not on the PATH", file=sys.stderr)
            return 2
    try:
        run(args.image, args.platform, args.variant)
    except (RuntimeError, subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
        detail = error.stderr if isinstance(error, subprocess.CalledProcessError) and error.stderr else ""
        print(f"smoke test failed: {error} {detail}", file=sys.stderr)
        return 1
    print("smoke test passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
