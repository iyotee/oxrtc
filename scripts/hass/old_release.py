"""An OLDER Home Assistant that still ships `rtsp_to_webrtc`, end to end against oxrtc (HASSHM3, D185).

`python scripts/hass/old_release.py up --server oxrtc|go2rtc|none` starts, every port probed free and none the owner's:

  * MediaMTX as the camera's RTSP server (bound on all interfaces: Home Assistant is in WSL2, so it reaches this PC by the
    WSL gateway address) and one FFmpeg publishing a synthetic 1280x720 H.264 camera;
  * the server under test (`oxrtc` with basic authentication, or go2rtc 1.9.15 which has none, or nothing);
  * Home Assistant 2024.10.4 (the last release with the legacy `camera/web_rtc_offer`, `scripts/hass/releases.py`) from its own
    venv in the WSL2 distribution's own folder `/root/hass-old` (never a shared venv), a configuration directory of its own,
    onboarded, the `rtsp_to_webrtc` integration pointed at the server and a camera (Home Assistant's `ffmpeg` platform) whose stream source is the synthetic camera's RTSP.
    The WSL2 distribution cannot dial this PC (Windows' firewall rules are bound to program paths), so the server's address in
    Home Assistant is `wsl/reverse_relay.py`: Windows dials into the distribution and the relay carries Home Assistant's calls.

`down` stops what `up` started by the PIDs it recorded, never by name. The state (ports, PIDs, no credential) is
`<work>/state.json`; the token and the password go to `<work>/secret.json` (git-ignored, never printed).
`OXRTC_OLD_WORK` moves the work folder (default: `scripts/hass/.rig-old`).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import secrets
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

import psutil

HERE = Path(__file__).resolve().parent
WORK = Path(os.environ.get("OXRTC_OLD_WORK", HERE / ".rig-old"))
STATE = WORK / "state.json"
SECRET = WORK / "secret.json"
DISTRO = os.environ.get("OXRTC_OLD_DISTRO", "Debian")
ROOT = "/root/hass-old"
OXRTC = os.environ.get("OXRTC_BIN", "K:/LABS/CascadeProjects/oxrtc-lanes/targets/hasshasshm/debug/oxrtc.exe")
GO2RTC = os.environ.get("OXRTC_GO2RTC", "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe")
MEDIAMTX = os.environ.get("OXRTC_MEDIAMTX", "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe")
FFMPEG = os.environ.get("OXRTC_FFMPEG", "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe")
#: Ports another rig holds: never ours.
RESERVED = {1984, 8554, 8555, 7998, 7999, 8000, 8443, 11984, 18554, 18555, 18998, 21984, 28554, 44721, 44722, 44702, 44711}


def wsl_path(path: Path) -> str:
    drive, rest = str(path.resolve()).replace("\\", "/").split(":", 1)
    return f"/mnt/{drive.lower()}{rest}"


def wsl(script: str, timeout: int = 120, check: bool = True) -> str:
    done = subprocess.run(  # noqa: S603 - a fixed argument vector, no shell on this side
        ["wsl", "-d", DISTRO, "-u", "root", "--", "bash", "-c", script], capture_output=True, timeout=timeout, check=False
    )
    text = done.stdout.decode("utf-8", "replace").replace("\x00", "")
    if check and done.returncode != 0:
        raise RuntimeError(f"wsl failed ({done.returncode}): {script[:80]}\n{text[-800:]}\n{done.stderr.decode('utf-8', 'replace')[-300:]}")
    return text


def free_port() -> int:
    """A port free for TCP AND UDP on every interface, none reserved."""
    for _ in range(200):
        with socket.socket() as tcp:
            tcp.bind(("0.0.0.0", 0))
            port = tcp.getsockname()[1]
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
                udp.bind(("0.0.0.0", port))
        except OSError:
            continue
        if port not in RESERVED:
            return port
    raise RuntimeError("no free TCP+UDP port")


def wait_until(check, seconds: float) -> bool:
    end = time.time() + seconds
    while time.time() < end:
        if check():
            return True
        time.sleep(0.5)
    return False


def http_ok(url: str) -> bool:
    try:
        with urllib.request.urlopen(url, timeout=2) as reply:  # noqa: S310 - local
            return reply.status < 500
    except urllib.error.HTTPError as err:
        return err.code < 500
    except OSError:
        return False


def port_open(port: int) -> bool:
    try:
        socket.create_connection(("127.0.0.1", port), timeout=1).close()
        return True
    except OSError:
        return False


def rtsp_describe_ok(port: int, path: str) -> bool:
    """True when the RTSP server on `port` answers DESCRIBE of `path` with 200 (a publisher is there)."""
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=2) as sock:
            sock.sendall(f"DESCRIBE rtsp://127.0.0.1:{port}/{path} RTSP/1.0\r\nCSeq: 1\r\nAccept: application/sdp\r\n\r\n".encode())
            return sock.recv(64).startswith(b"RTSP/1.0 200")
    except OSError:
        return False


def gateway() -> str:
    """The address of this PC as the WSL2 distribution sees it."""
    return wsl("ip route show default | head -1 | cut -d' ' -f3").strip()


def spawn(args: list[str], log: Path, cwd: Path | None = None) -> int:
    flags = getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0)
    proc = subprocess.Popen(args, stdout=log.open("wb"), stderr=subprocess.STDOUT, cwd=cwd, creationflags=flags)  # noqa: S603
    return stamp(proc.pid)


def stamp(pid: int) -> dict:
    """A PID with the moment its process began: `down` kills only a process that is still the one `up` started."""
    return {"pid": pid, "created": psutil.Process(pid).create_time()}


def server_config(kind: str, ports: dict, auth: dict) -> str:
    lines = [
        "api:", f'  listen: "0.0.0.0:{ports["api"]}"',
    ]
    if kind == "oxrtc":
        lines += [f"  username: {auth['username']}", f"  password: {auth['password']}", "  rtsp_to_web_idle_s: 5"]
    lines += ["rtsp:", f'  listen: "127.0.0.1:{ports["rtsp"]}"', "webrtc:", f'  listen: "0.0.0.0:{ports["webrtc"]}"',
              f'  candidates: ["127.0.0.1:{ports["webrtc"]}"]']
    if kind == "go2rtc":
        lines += ["srtp:", '  listen: ""']
    return "\n".join(lines) + "\n"


#: Home Assistant's own live card: the frontend asks for WebRTC when the camera offers it (`frontend_stream_type`).
DASHBOARD = """title: oxrtc
views:
  - title: cam
    path: cam
    cards:
      - type: picture-entity
        entity: camera.cam2
        camera_view: live
        show_state: false
        show_name: false
"""


def ha_configuration(ports: dict, cam_url: str) -> str:
    return "\n".join([
        "homeassistant:", "  name: oxrtc-old", "  unit_system: metric", "  time_zone: Europe/Zurich", "  country: CH",
        f"  internal_url: http://127.0.0.1:{ports['ha']}",
        "http:", f"  server_port: {ports['ha']}",
        "frontend:", "config:", "api:", "stream:", "websocket_api:", "lovelace:", "  mode: yaml",
        "camera:", "  - platform: ffmpeg", "    name: cam2", f"    input: {cam_url}",
        "logger:", "  default: info", "  logs:", "    homeassistant.components.rtsp_to_webrtc: debug", "    rtsp_to_webrtc: debug",
        "    homeassistant.components.camera: debug", "",
    ])


def up(args: argparse.Namespace) -> None:
    if STATE.exists():
        sys.exit(f"already up ({STATE}); `down` first")
    WORK.mkdir(parents=True, exist_ok=True)
    host = gateway()
    ports = {name: free_port() for name in ("cam", "api", "rtsp", "webrtc", "ha", "front", "back")}
    auth = {"username": "admin", "password": secrets.token_urlsafe(12)}
    state: dict = {"host": host, "ports": ports, "server": args.server, "pids": {}}
    pids = state["pids"]
    (WORK / "mtx.yml").write_text(
        "\n".join(["logLevel: warn", f"rtspAddress: 0.0.0.0:{ports['cam']}", "rtspTransports: [tcp]", "rtmp: no", "hls: no",
                   "webrtc: no", "srt: no", "api: no", "metrics: no", "pprof: no", "moq: no", "playback: no", "paths:",
                   "  all_others:", ""]), encoding="utf-8")
    pids["mediamtx"] = spawn([MEDIAMTX, str(WORK / "mtx.yml")], WORK / "mtx.log")
    STATE.write_text(json.dumps(state), encoding="utf-8")
    if not wait_until(lambda: port_open(ports["cam"]), 30):
        raise RuntimeError("MediaMTX did not start")
    ffmpeg_args = [FFMPEG, "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=25", "-c:v", "libx264",
                   "-preset", "ultrafast", "-tune", "zerolatency", "-g", "25", "-pix_fmt", "yuv420p", "-f", "rtsp", "-rtsp_transport",
                   "tcp", f"rtsp://127.0.0.1:{ports['cam']}/cam"]
    for attempt in range(3):
        pids["camera"] = spawn(ffmpeg_args, WORK / "cam.log")
        STATE.write_text(json.dumps(state), encoding="utf-8")
        if wait_until(lambda: rtsp_describe_ok(ports["cam"], "cam"), 10):
            break
        psutil.Process(pids["camera"]["pid"]).kill()
    else:
        raise RuntimeError("the synthetic camera did not publish")
    # Home Assistant (WSL2) cannot dial this PC (the firewall's rules are bound to program paths), so the camera's address is the one
    # the SERVER reads, and the server's address as Home Assistant sees it is a relay that Windows dials into (reverse_relay.py).
    cam_url = f"rtsp://127.0.0.1:{ports['cam']}/cam"
    state["camera_url"] = cam_url
    server_url = None
    if args.server != "none":
        (WORK / "server.yaml").write_text(server_config(args.server, ports, auth), encoding="utf-8")
        binary = OXRTC if args.server == "oxrtc" else GO2RTC
        flag = "-config" if args.server == "oxrtc" else "-config"
        pids["server"] = spawn([binary, flag, str(WORK / "server.yaml")], WORK / "server.log")
        STATE.write_text(json.dumps(state), encoding="utf-8")
        userinfo = f"{auth['username']}:{auth['password']}@" if args.server == "oxrtc" else ""
        server_url = f"http://{userinfo}127.0.0.1:{ports['front']}"
        pids["agent"] = spawn([sys.executable, str(HERE / "wsl" / "reverse_relay.py"), "agent", f"127.0.0.1:{ports['back']}",
                               f"127.0.0.1:{ports['api']}"], WORK / "agent.log")
        if not wait_until(lambda: http_ok(f"http://127.0.0.1:{ports['api']}/"), 20):
            raise RuntimeError("the server did not answer: " + (WORK / "server.log").read_text(errors="replace")[-600:])
    STATE.write_text(json.dumps(state, indent=1), encoding="utf-8")
    SECRET.write_text(json.dumps({"server_url": server_url, "api_auth": auth}), encoding="utf-8")
    (WORK / "configuration.yaml").write_text(ha_configuration(ports, cam_url), encoding="utf-8")
    (WORK / "ui-lovelace.yaml").write_text(DASHBOARD, encoding="utf-8")
    wsl(f"rm -rf {ROOT}/config && mkdir -p {ROOT}/config && cp {wsl_path(WORK / 'configuration.yaml')} {ROOT}/config/configuration.yaml"
        f" && cp {wsl_path(WORK / 'ui-lovelace.yaml')} {ROOT}/config/ui-lovelace.yaml")
    # wsl.exe expands `$VAR` itself, so the launcher is a file: `$$` and `$PATH` reach bash untouched.
    relay = ""
    if server_url:
        relay = (f"python3 {wsl_path(HERE)}/wsl/reverse_relay.py front 127.0.0.1:{ports['front']} 0.0.0.0:{ports['back']}"
                 " > relay.log 2>&1 &\necho $! > relay.pid\n")
    launcher = WORK / "run_ha.sh"
    launcher.write_bytes(f"cd {ROOT}\nexport PATH={ROOT}/venv/bin:/usr/local/bin:/usr/bin:/bin\necho $$ > ha.pid\n{relay}exec venv/bin/hass -c config --log-file ha.log\n".encode())
    script = f"bash {wsl_path(launcher)}"
    runner = subprocess.Popen(  # noqa: S603 - held for the life of the run
        ["wsl", "-d", DISTRO, "-u", "root", "--", "bash", "-c", script], stdout=(WORK / "ha.out").open("wb"), stderr=subprocess.STDOUT,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0) | getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0))
    pids["ha_wsl_session"] = stamp(runner.pid)
    STATE.write_text(json.dumps(state), encoding="utf-8")
    STATE.write_text(json.dumps(state, indent=1), encoding="utf-8")
    ha_url = f"http://127.0.0.1:{ports['ha']}"
    started = time.time()
    if not wait_until(lambda: http_ok(ha_url + "/api/onboarding"), 600):
        raise RuntimeError("Home Assistant did not answer in 600 s: " + wsl(f"tail -15 {ROOT}/ha.log", check=False))
    state["ha_start_s"] = round(time.time() - started, 1)
    password = secrets.token_urlsafe(18)
    tools = f"{ROOT}/venv/bin/python {wsl_path(HERE)}/wsl/ha_tools.py"
    token = wsl_path(WORK / "ha-token.json")
    ha_wsl = f"http://127.0.0.1:{ports['ha']}"
    print(wsl(f"{tools} onboard {ha_wsl} {token} {password}"))
    secrets_doc = json.loads(SECRET.read_text())
    secrets_doc["ha_password"] = password
    SECRET.write_text(json.dumps(secrets_doc), encoding="utf-8")
    time.sleep(2)
    def run_flow(handler: str, steps: list[dict]) -> str:
        steps_file = WORK / f"flow-{handler}.json"
        steps_file.write_text(json.dumps(steps), encoding="utf-8")
        return wsl(f"{tools} flow {ha_wsl} {token} {handler} @{wsl_path(steps_file)}", check=False)

    if server_url:
        # the integration's library is installed by Home Assistant at its first use: the flow is unknown until then
        for _ in range(12):
            text = run_flow("rtsp_to_webrtc", [{"server_url": server_url}])
            if "result create_entry" in text or "abort" in text:
                break
            time.sleep(15)
        print(text.replace(server_url, "<server_url>"))
    print(re.sub(r"//[^@/ ]*@", "//<credential>@", wsl(f"{tools} entries {ha_wsl} {token}", check=False)))
    print(wsl(f"{tools} states {ha_wsl} {token} camera.", check=False))
    STATE.write_text(json.dumps(state, indent=1), encoding="utf-8")
    print("ready", json.dumps({"ha": ha_url, "api": ports["api"], "ha_start_s": state["ha_start_s"]}))


def down(_: argparse.Namespace | None = None) -> None:
    if not STATE.exists():
        return
    state = json.loads(STATE.read_text())
    stop = WORK / "stop_ha.sh"
    stop.write_bytes(f"[ -f {ROOT}/ha.pid ] && kill $(cat {ROOT}/ha.pid)\n[ -f {ROOT}/relay.pid ] && kill $(cat {ROOT}/relay.pid)\nsleep 3\nrm -f {ROOT}/ha.pid {ROOT}/relay.pid\n".encode())
    wsl(f"bash {wsl_path(stop)}", check=False)
    for name, entry in state["pids"].items():
        try:
            proc = psutil.Process(entry["pid"])
            if abs(proc.create_time() - entry["created"]) > 1:
                print("skipped", name, "(the PID is another process now)")
                continue
            for child in proc.children(recursive=True):
                child.kill()
            proc.kill()
        except psutil.Error:
            pass
        print("stopped", name)
    STATE.unlink()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="cmd", required=True)
    start = sub.add_parser("up")
    start.add_argument("--server", choices=("oxrtc", "go2rtc", "none"), default="oxrtc")
    start.set_defaults(fn=up)
    sub.add_parser("down").set_defaults(fn=down)
    args = parser.parse_args()
    args.fn(args)


if __name__ == "__main__":
    main()
