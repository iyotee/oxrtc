"""The Home Assistant rig of oxrtc (HASRIG1): `python scripts/hass/rig.py up|wait|down|status|tool` (start.sh, stop.sh).

What `up` starts, every port probed free (TCP and UDP where a listener binds both), none the owner's, none of the
CLIENTS rig's (44721, 44722):

  * a go2rtc 1.9.15 as the cameras' RTSP server, and one FFmpeg publishing a synthetic camera into it (bench/cams);
  * the PROVIDER server, `--provider oxrtc|go2rtc`: Home Assistant's go2rtc integration points at it;
  * Home Assistant 2026.11.3 in the WSL1 distribution `ivr-test`, its venv read only, a lane-own configuration
    directory (/root/hass-lane/ha-config), onboarded, with a long-lived token in `<work>/ha-token.json` (git-ignored),
    a generic camera (config flow), an mjpeg camera (config flow), an ffmpeg platform camera and the probe camera
    (custom_components/oxrtc_probe_cam, YAML), the stream and go2rtc integrations.

`down` stops what `up` started, by the PIDs it recorded (Home Assistant by the PID file of its own run script), never by
name. The state, with every port, is `<work>/rig.json`. Work folder: $OXRTC_HASS_WORK or scripts/hass/.rig.
"""

from __future__ import annotations

import argparse
import json
import os
import secrets
import shlex
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
sys.path.insert(0, str(REPO / "bench"))

import psutil  # noqa: E402
import yaml  # noqa: E402
from cams.media import Profile, build  # noqa: E402
from cams.publisher import CameraServer, Publisher  # noqa: E402
from common import binary, free_port, free_udp_port, wait_until  # noqa: E402

DISTRO = os.environ.get("OXRTC_HASS_DISTRO", "ivr-test")
WORK = Path(os.environ.get("OXRTC_HASS_WORK", HERE / ".rig"))
STATE = WORK / "rig.json"
TOKEN = WORK / "ha-token.json"
STOP = WORK / "stop"
#: The CLIENTS rig's ports: another lane's Home Assistant may hold them.
OTHER_RIGS = {44721, 44722, 44702, 44711}
WSL_ROOT = "/root/hass-lane"
HA_BIN = "/root/m5-clients/ha-venv/bin"
PROFILE = Profile(width=640, height=360, sub_width=320, sub_height=180, bitrate="600k", sub_bitrate="150k", gop=25, audio="pcma")


class RigCameraServer(CameraServer):
    """The bench's camera server plus an MJPEG re-encode of camera 1's substream (the rig's mjpeg camera reads it)."""

    def config(self) -> dict:
        config = super().config()
        config["streams"]["cam1_mjpeg"] = "ffmpeg:cam1_sub#video=mjpeg"
        config["ffmpeg"] = {"bin": binary("ffmpeg")}
        return config


def wsl_path(path: Path) -> str:
    drive, rest = str(path.resolve()).replace("\\", "/").split(":", 1)
    return f"/mnt/{drive.lower()}{rest}"


def wsl(script: str, timeout: int = 120, check: bool = True) -> str:
    done = subprocess.run(  # noqa: S603 - a fixed argument vector, no shell on this side
        ["wsl", "-d", DISTRO, "-u", "root", "--", "bash", "-c", script],
        capture_output=True, timeout=timeout, check=False,
    )
    text = done.stdout.decode("utf-8", "replace").replace("\x00", "")
    if check and done.returncode != 0:
        raise RuntimeError(f"wsl failed ({done.returncode}): {script[:80]}\n{text[-800:]}\n{done.stderr.decode('utf-8', 'replace')[-400:]}")
    return text


def free_pair() -> int:
    for _ in range(100):
        port = free_udp_port()
        if port not in OTHER_RIGS:
            return port
    raise RuntimeError("no free TCP+UDP port")


def http_ok(url: str) -> bool:
    try:
        with urllib.request.urlopen(url, timeout=2) as reply:  # noqa: S310 - loopback
            return reply.status < 500
    except urllib.error.HTTPError as err:  # a 401 is an answer: the server is up
        return err.code < 500
    except OSError:
        return False


def provider_config(kind: str, ports: dict, auth: dict | None = None) -> dict:
    config = {
        "api": {"listen": f"127.0.0.1:{ports['api']}"},
        "rtsp": {"listen": f"127.0.0.1:{ports['rtsp']}"},
        "webrtc": {"listen": f"127.0.0.1:{ports['webrtc']}", "ice_servers": [], "candidates": [f"127.0.0.1:{ports['webrtc']}"]},
        "log": {"level": "info"},
    }
    if kind == "go2rtc":
        config["srtp"] = {"listen": ""}
    else:
        config["webrtc"].pop("ice_servers")
        config["api"].update(auth or {})  # oxrtc refuses an API without credentials (the go2rtc one has none by default)
    return config


def ha_configuration(state: dict) -> str:
    cam = state["camera_rtsp"]
    config = {
        "homeassistant": {"name": "oxrtc-rig", "unit_system": "metric", "time_zone": "Europe/Zurich", "country": "CH",
                          "internal_url": state["ha_url"]},
        "http": {"server_host": "127.0.0.1", "server_port": state["ha_port"]},
        "frontend": None, "config": None, "api": None, "stream": None, "websocket_api": None,
        "camera": [
            {"platform": "ffmpeg", "name": "cam2", "input": cam["cam2"]},
            {"platform": "oxrtc_probe_cam", "name": "probe", "whep_url": f"http://127.0.0.1:{state['camera_api']}/api/webrtc?src=cam1_main",
             "log_file": f"{WSL_ROOT}/probe.jsonl"},
        ],
        "go2rtc": {"url": f"http://127.0.0.1:{state['provider']['api']}/", **state.get("provider_auth", {})},
        "logger": {"default": "info", "logs": {"homeassistant.components.go2rtc": "debug", "go2rtc_client": "debug",
                                               "homeassistant.components.camera": "debug", "custom_components.oxrtc_probe_cam": "debug"}},
    }
    return yaml.safe_dump(config, sort_keys=False)


def up(args: argparse.Namespace) -> None:
    if STATE.exists():
        sys.exit(f"the rig is already up ({STATE}); `down` first")
    WORK.mkdir(parents=True, exist_ok=True)
    STOP.unlink(missing_ok=True)
    state: dict = {"provider_kind": args.provider, "pids": {}, "started": time.time(), "supervisor": os.getpid(), "ready": False}
    cam = RigCameraServer(WORK / "camera", cameras=2)
    ha_port, p_api, p_rtsp, p_web = free_port(), free_port(), free_port(), free_pair()
    state.update(
        ha_port=ha_port, ha_url=f"http://127.0.0.1:{ha_port}", camera_api=cam.api_port, camera_rtsp_port=cam.rtsp_port,
        provider={"api": p_api, "rtsp": p_rtsp, "webrtc": p_web},
        camera_rtsp={"cam1": cam.url("cam1_main"), "cam2": cam.url("cam2_main")},
    )
    if {ha_port, p_api, p_rtsp, p_web, cam.api_port, cam.rtsp_port} & OTHER_RIGS:
        sys.exit("a probed port is one of another rig's: run `up` again")
    started: list = []
    try:
        media = build(PROFILE)
        cam.start()
        started.append(cam)
        for index in (1, 2):
            publisher = Publisher(index, media, PROFILE, cam, WORK / "camera").start()
            started.append(publisher)
            state["pids"][f"publisher{index}"] = publisher.child.popen.pid
        state["pids"]["camera_server"] = cam.child.popen.pid
        for index in (1, 2):
            started[index].wait_ready()
        # The provider: Home Assistant's go2rtc integration points at it; oxrtc from OXRTC_BIN.
        pconfig = WORK / f"provider-{args.provider}.yaml"
        state["provider_auth"] = {"username": "ha", "password": secrets.token_urlsafe(12)} if args.provider == "oxrtc" else {}
        pconfig.write_text(yaml.safe_dump(provider_config(args.provider, state["provider"], state["provider_auth"])), encoding="utf-8")
        exe = binary("go2rtc" if args.provider == "go2rtc" else "oxrtc")
        if exe is None:
            sys.exit(f"the {args.provider} binary is not found (OXRTC_GO2RTC / OXRTC_BIN)")
        # A copy: a lane that rebuilds its target folder must not pull the binary from under the rig.
        (WORK / "bin").mkdir(exist_ok=True)
        shutil.copyfile(exe, WORK / "bin" / Path(exe).name)
        exe = str(WORK / "bin" / Path(exe).name)
        log = (WORK / f"provider-{args.provider}.log").open("wb")
        provider = subprocess.Popen([exe, "-config", str(pconfig)], stdout=log, stderr=subprocess.STDOUT)  # noqa: S603
        state["pids"]["provider"] = provider.pid
        if not wait_until(lambda: http_ok(f"http://127.0.0.1:{p_api}/api"), 20):
            sys.exit("the provider did not come up: " + (WORK / f"provider-{args.provider}.log").read_text(errors="replace")[-600:])
        STATE.write_text(json.dumps(state, indent=1), encoding="utf-8")
        start_home_assistant(state, args)
        state["ready"] = True
        STATE.write_text(json.dumps(state, indent=1), encoding="utf-8")
        print("READY", flush=True)
        # The rig lives as long as this process: the bench's Child ties the camera server and the publishers to it.
        while not STOP.exists():
            time.sleep(1)
    finally:
        shutdown(state)


def start_home_assistant(state: dict, args: argparse.Namespace) -> None:
    (WORK / "configuration.yaml").write_text(ha_configuration(state), encoding="utf-8")
    here = wsl_path(HERE)
    wsl(
        f"mkdir -p {WSL_ROOT} && rm -rf {WSL_ROOT}/ha-config && mkdir -p {WSL_ROOT}/ha-config/custom_components && "
        f"cp {wsl_path(WORK / 'configuration.yaml')} {WSL_ROOT}/ha-config/configuration.yaml && "
        f"cp -r {here}/custom_components/oxrtc_probe_cam {WSL_ROOT}/ha-config/custom_components/ && : > {WSL_ROOT}/probe.jsonl"
    )
    script = f"echo $$ > {WSL_ROOT}/ha.pid; exec {HA_BIN}/hass -c {WSL_ROOT}/ha-config --log-file {WSL_ROOT}/ha.log"
    runner = subprocess.Popen(  # noqa: S603 - held for the life of the rig: WSL1 ends a session's children with it
        ["wsl", "-d", DISTRO, "-u", "root", "--", "bash", "-c", script],
        stdout=(WORK / "ha.out").open("wb"), stderr=subprocess.STDOUT,
        creationflags=getattr(subprocess, "DETACHED_PROCESS", 0) | getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0),
    )
    state["pids"]["ha_wsl_session"] = runner.pid
    if not wait_until(lambda: http_ok(state["ha_url"] + "/api/onboarding"), 240):
        raise RuntimeError("Home Assistant did not answer in 240 s: " + wsl(f"tail -15 {WSL_ROOT}/ha.log", check=False))
    tools = f"{HA_BIN}/python {here}/wsl/ha_tools.py"
    token = wsl_path(TOKEN)
    print(wsl(f"{tools} onboard {state['ha_url']} {token} {secrets.token_urlsafe(18)}"))
    time.sleep(2)
    cam1 = json.dumps([{"stream_source": state["camera_rtsp"]["cam1"], "advanced": {"framerate": 2, "verify_ssl": False,
                                                                                   "rtsp_transport": "tcp", "authentication": "basic"}},
                       {"confirmed_ok": True}])
    print(wsl(f"{tools} flow {state['ha_url']} {token} generic '{cam1}'"))
    mjpeg = json.dumps([{"mjpeg_url": f"http://127.0.0.1:{state['camera_api']}/api/stream.mjpeg?src=cam1_mjpeg", "name": "cam3",
                         "verify_ssl": False}])
    print(wsl(f"{tools} flow {state['ha_url']} {token} mjpeg '{mjpeg}'", check=False))
    # The generic camera's entity is named from its host ("camera.127_0_0_1"): give it the id the plan and the fixtures use.
    rename = WORK / "rename.json"
    # Home Assistant 2026.x migrates the YAML `http:` block to a PENDING stored config and reverts to the stable one, with a
    # restart, five minutes later unless it is promoted (http/config/promote, measured 2026-12-14): promote it at once.
    rename.write_text(json.dumps([
        {"send": {"type": "http/config/promote"}, "wait": 1},
        {"send": {"type": "config/entity_registry/update", "entity_id": "camera.127_0_0_1", "new_entity_id": "camera.cam1", "name": "cam1"}, "wait": 1},
    ]), encoding="utf-8")
    print(wsl(f"{tools.replace('ha_tools', 'ha_ws')} {state['ha_url']} {token} {wsl_path(rename)} {wsl_path(WORK / 'rename.out.json')}"))
    print(wsl(f"{tools} entries {state['ha_url']} {token}"))


def down(_: argparse.Namespace | None) -> None:
    """Asks the supervisor to stop (the stop file) and waits for it; kills it by its recorded PID after 120 s."""
    if not STATE.exists():
        print("the rig is not up")
        return
    state = json.loads(STATE.read_text(encoding="utf-8"))
    if not psutil.pid_exists(state.get("supervisor", -1)):
        print("no supervisor is alive (it crashed or the machine restarted): cleaning up its leftovers by PID")
        shutdown(state)
        return
    STOP.write_text("stop", encoding="utf-8")
    if wait_until(lambda: not STATE.exists(), 120):
        print("rig stopped")
        return
    print("the supervisor did not stop in 120 s: killing its tree by PID")
    shutdown(state)


def wait_ready(args: argparse.Namespace) -> None:
    """Returns when `up` has printed READY (exit 1 after --timeout seconds)."""
    deadline = time.time() + args.timeout
    seen = False
    while time.time() < deadline:
        if STATE.exists():
            seen = True
            if json.loads(STATE.read_text(encoding="utf-8")).get("ready"):
                print("ready")
                return
        elif seen:  # the supervisor failed and cleaned up after itself
            sys.exit("the rig failed to start; the end of " + str(WORK / "up.log") + ":\n" + (WORK / "up.log").read_text(errors="replace")[-700:])
        time.sleep(2)
    sys.exit("the rig is not ready: see " + str(WORK / "up.log"))


def shutdown(state: dict) -> None:
    wsl(f"[ -f {WSL_ROOT}/ha.pid ] && kill $(cat {WSL_ROOT}/ha.pid) 2>/dev/null; for i in $(seq 1 30); do "
        f"kill -0 $(cat {WSL_ROOT}/ha.pid 2>/dev/null) 2>/dev/null || break; sleep 1; done; true", timeout=60, check=False)
    for name, pid in reversed(list(state.get("pids", {}).items())):
        try:
            process = psutil.Process(pid)
            for child in process.children(recursive=True):
                child.terminate()
            process.terminate()
            process.wait(5)
        except (psutil.NoSuchProcess, psutil.TimeoutExpired):
            pass
        print("stopped", name, pid)
    supervisor = state.get("supervisor")
    if supervisor and supervisor != os.getpid() and psutil.pid_exists(supervisor):
        psutil.Process(supervisor).terminate()
    STATE.unlink(missing_ok=True)
    STOP.unlink(missing_ok=True)


def status(_: argparse.Namespace) -> None:
    if not STATE.exists():
        print("down")
        return
    state = json.loads(STATE.read_text(encoding="utf-8"))
    print(json.dumps({k: v for k, v in state.items() if k not in ("pids", "provider_auth")}, indent=1))
    print("alive:", {n: psutil.pid_exists(p) for n, p in state["pids"].items()})


def wsl_run(args: argparse.Namespace) -> None:
    """Runs one of wsl/'s tools against the rig, with its URL and token file filled in.

    `rig.py tool ha_tools.py entries`, `rig.py tool ha_tools.py get /api/states`,
    `rig.py tool ha_ws.py script.json out.json` (Windows paths, converted)."""
    state = json.loads(STATE.read_text(encoding="utf-8"))
    tool = wsl_path(HERE / "wsl" / args.tool)
    url, token = state["ha_url"], wsl_path(TOKEN)
    if args.tool == "ha_tools.py":
        command, *rest = args.rest
        words = [command, url, token, *rest]
    else:
        words = [url, token, *(wsl_path(Path(item)) for item in args.rest)]
    quoted = " ".join(shlex.quote(word) for word in words)
    print(wsl(f"HA_ENTITY={shlex.quote(args.entity)} {HA_BIN}/python {tool} {quoted}", check=False))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    start = sub.add_parser("up")
    start.add_argument("--provider", choices=("oxrtc", "go2rtc"), default="oxrtc")
    start.set_defaults(func=up)
    sub.add_parser("down").set_defaults(func=down)
    ready = sub.add_parser("wait")
    ready.add_argument("--timeout", type=int, default=600)
    ready.set_defaults(func=wait_ready)
    sub.add_parser("status").set_defaults(func=status)
    run = sub.add_parser("tool", help="run a wsl/ tool against the rig")
    run.add_argument("tool")
    run.add_argument("rest", nargs="*")
    run.add_argument("--entity", default="camera.cam1")
    run.set_defaults(func=wsl_run)
    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    if shutil.which("wsl") is None:
        sys.exit("wsl.exe not found: the rig needs the WSL1 distribution " + DISTRO)
    main()
