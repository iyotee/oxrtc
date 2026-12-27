"""A MediaMTX process as the rig uses it: a gateway under test or the camera server behind it.

Ports are probed free (never the owner's: bench/common.py's FORBIDDEN_PORTS), every listener is on 127.0.0.1, every
protocol the rig does not read is off, and a configuration is only ever written to a temporary file and renamed
(plan N-PATHS-REGEX section 2: a watched file rewritten in place made MediaMTX reload DEFAULTS and rebind the
owner's ports for 100 ms). The process is stopped through its own handle, never by name.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

import yaml

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "bench"))

from common import FORBIDDEN_PORTS, Child, free_port, wait_until  # noqa: E402

DEFAULT_EXE = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe"
ANSI = re.compile(r"\x1b\[[0-9;]*m")
#: `2026/12/14 20:55:01 ERR [path cam1] ...`: the timestamp and level, then the message.
LOG_LINE = re.compile(r"^(\d{4}/\d\d/\d\d \d\d:\d\d:\d\d) (\w{3}) (.*)$")


def probe_port() -> int:
    for _ in range(50):
        port = free_port()
        if port not in FORBIDDEN_PORTS:
            return port
    raise RuntimeError("no free port outside the reserved ones")


def base_config(rtsp_port: int, api_port: int) -> dict:
    """What every MediaMTX of the rig has: RTSP over TCP and the control API on probed loopback ports."""
    return {
        "logLevel": "debug",
        "logDestinations": ["stdout"],
        "api": True,
        "apiAddress": f"127.0.0.1:{api_port}",
        "rtsp": True,
        "rtspAddress": f"127.0.0.1:{rtsp_port}",
        "rtspTransports": ["tcp"],
        "rtmp": False,
        "hls": False,
        "webrtc": False,
        "srt": False,
        "moq": False,
        "metrics": False,
        "pprof": False,
        "playback": False,
    }


def render(config: dict) -> str:
    return yaml.safe_dump(config, sort_keys=False, default_flow_style=False, allow_unicode=True)


def write_atomic(path: Path, text: str) -> None:
    """Temporary file in the same folder, then a rename: a watcher never reads half a file."""
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(text, encoding="utf-8", newline="\n")
    os.replace(tmp, path)


def validate(exe: str, text: str, workdir: Path) -> dict:
    """`mediamtx --validate-conf` (M11): whether the file is accepted and the words of the refusal."""
    path = workdir / "validate.yml"
    write_atomic(path, text)
    run = subprocess.run([exe, "--validate-conf", str(path)], capture_output=True, text=True, timeout=60, cwd=workdir)
    out = ANSI.sub("", run.stdout + run.stderr).strip().splitlines()
    if run.returncode == 0:
        return {"accepted": True}
    message = next((line[5:] for line in out if line.startswith("ERR: ")), out[-1] if out else "")
    return {"accepted": False, "message": message.strip()}


def version(exe: str) -> str:
    run = subprocess.run([exe, "--version"], capture_output=True, text=True, timeout=30)
    return (run.stdout + run.stderr).strip().splitlines()[0]


class Gateway:
    """One MediaMTX: write its configuration, start it, ask its API, rewrite and stop it."""

    def __init__(self, exe: str, workdir: Path, name: str = "gateway", extra: dict | None = None):
        self.exe, self.workdir, self.name = exe, workdir, name
        self.rtsp_port, self.api_port = probe_port(), probe_port()
        self.config = base_config(self.rtsp_port, self.api_port)
        self.config.update(extra or {})
        self.conf_path = workdir / f"{name}.yml"
        self.child: Child | None = None
        workdir.mkdir(parents=True, exist_ok=True)

    @property
    def log_path(self) -> Path:
        return self.workdir / f"{self.name}.log"

    def start(self, config_text: str | None = None, ready_timeout: float = 20.0) -> "Gateway":
        write_atomic(self.conf_path, config_text if config_text is not None else render(self.config))
        self.child = Child(self.name, [self.exe, str(self.conf_path)], self.log_path, cwd=self.workdir).start()
        if not wait_until(lambda: self.api("GET", "/v3/paths/list")[0] == 200, ready_timeout):
            tail = self.child.tail(10)
            self.stop()
            raise RuntimeError(f"{self.name} did not come up: {tail}")
        return self

    def rewrite(self, config_text: str) -> None:
        write_atomic(self.conf_path, config_text)

    def stop(self) -> None:
        if self.child is not None:
            self.child.stop()
            self.child = None

    def api(self, method: str, path: str, body: dict | None = None) -> tuple[int, dict | None]:
        data = json.dumps(body).encode() if body is not None else None
        request = urllib.request.Request(
            f"http://127.0.0.1:{self.api_port}{urllib.parse.quote(path, safe='/?&=%~')}", data=data, method=method, headers={"Content-Type": "application/json"}
        )
        try:
            with urllib.request.urlopen(request, timeout=10) as r:
                raw = r.read()
                return r.status, (json.loads(raw) if raw else None)
        except urllib.error.HTTPError as e:
            raw = e.read()
            try:
                return e.code, json.loads(raw) if raw else None
            except ValueError:
                return e.code, None
        except (urllib.error.URLError, OSError):
            return 0, None

    def log_lines(self) -> list[str]:
        try:
            text = self.log_path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            return []
        return [ANSI.sub("", line).rstrip() for line in text.splitlines()]


#: Lines that are the camera transport's own chatter, not a verdict about a name.
NOISE = ("switching to TCP",)
CLOSED = re.compile(r"\] closed: (?!EOF$)(.+)$")


def log_messages(lines: list[str], levels: tuple[str, ...] = ("ERR", "WAR")) -> list[str]:
    """What the server said about a name: ERR and WAR lines, and why a connection was closed (never a bare EOF).

    The timestamp is dropped; every `127.0.0.1:port` and session id is masked, so a golden is stable.
    """
    out = []
    for line in lines:
        m = LOG_LINE.match(line)
        if not m or any(n in m.group(3) for n in NOISE):
            continue
        if m.group(2) in levels or (m.group(2) == "INF" and CLOSED.search(m.group(3))):
            out.append(mask(m.group(3)))
    return out


def mask(text: str) -> str:
    text = re.sub(r"127\.0\.0\.1:\d+", "127.0.0.1:*", text)
    return re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "<id>", text)
