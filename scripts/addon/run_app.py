"""Runs an oxrtc Home Assistant app behind the stand-in Supervisor.

    python3 run_app.py up (--image IMG | --build DIR | --binary PATH)
                          [--app-config config.yaml] [--fake-ha PATH]
                          [--option key=value] [--result run.json]
    python3 run_app.py probe
    python3 run_app.py down

It runs where Docker runs (on the development PC: WSL2 Debian, as root). `up`
makes the `hassio` network, the stand-in at 172.30.32.2 and the app as the
Supervisor would start it: `/data/options.json`, `SUPERVISOR_TOKEN`, the maps as
bind mounts, host or bridge network, `--stop-timeout` from the config. `down`
removes what `up` made, by name, and nothing else.

`--binary` runs a plain `oxrtc` in the Home Assistant base image, with its API
where an app's Ingress port is, for the time before there is an app image.
"""

from __future__ import annotations

import argparse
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

import app_config
import supervisor_standin

HERE = Path(__file__).resolve().parent
LABEL = "io.oxrtc.harness"
SUPERVISOR, APP = "haadd-supervisor", "haadd-app"
NETWORK = "hassio"
SUPERVISOR_ADDRESS, GATEWAY = "172.30.32.2", "172.30.32.1"
# A bridged app's address.
BRIDGED_ADDRESS = "172.30.33.2"
STANDIN_IMAGE = "python:3.13-slim-trixie"
BASE_IMAGE = "ghcr.io/home-assistant/base-debian:trixie"
BUILT_IMAGE = "haadd-app:harness"
# Where the app's folders are made: somewhere any user may write (a CI runner is
# no root).
WORK = Path(tempfile.gettempdir()) / "oxrtc-addon-harness"
# The ports a host-network app would open are moved away from oxrtc's own
# (1984, 8554, 8555), which another process of this machine may hold: WSL2
# forwards a port bound inside it to the Windows host.
PORT_RANGE = range(31000, 32000)


def docker(*args: str, check: bool = True, timeout: float = 900) -> subprocess.CompletedProcess:
    return subprocess.run(["docker", *args], check=check, capture_output=True, text=True, timeout=timeout)


def free_ports(count: int) -> list[int]:
    """Ports free for TCP and UDP both."""
    found = []
    start = secrets.randbelow(len(PORT_RANGE))
    for step in range(len(PORT_RANGE)):
        port = PORT_RANGE[(start + step) % len(PORT_RANGE)]
        try:
            for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM):
                with socket.socket(socket.AF_INET, kind) as probe:
                    probe.bind(("0.0.0.0", port))
        except OSError:
            continue
        found.append(port)
        if len(found) == count:
            return found
    raise RuntimeError("no free port")


def lan_of(route_output: str, address_output: str) -> tuple[str, str, str]:
    """`(interface, address/prefix, gateway)` from `ip -4 route show default` and
    `ip -4 -o addr show <interface>`."""
    words = route_output.split()
    interface, gateway = words[words.index("dev") + 1], words[words.index("via") + 1]
    fields = address_output.split()
    return interface, fields[fields.index("inet") + 1], gateway


def machine_lan() -> tuple[str, str, str]:
    def ip(*args: str) -> str:
        return subprocess.run(["ip", "-4", *args], check=True, capture_output=True, text=True).stdout

    route = ip("route", "show", "default")
    return lan_of(route, ip("-o", "addr", "show", route.split()[route.split().index("dev") + 1]))


def options_of(config: dict, overrides: list[str]) -> dict:
    """The app's default options, with `key=value` overrides typed like the defaults."""
    options = dict(config.get("options") or {})
    for override in overrides:
        key, separator, value = override.partition("=")
        if not separator:
            raise ValueError(f"--option {override!r} is not key=value")
        options[key] = app_config.scalar(value, 0) if value else ""
    return options


def oxrtc_yaml(ports: dict, camera_port: int, api: dict | None) -> str:
    """The user's file of the harness. With `api`, a plain binary stands for the
    app: its API is the Ingress port, with a credential since it is no loopback."""
    text = ""
    if api:
        text += (f"api:\n  listen: \"{api['listen']}\"\n  username: haadd\n  password: \"{api['password']}\"\n"
                 f"  trusted_proxies: [\"{SUPERVISOR_ADDRESS}\"]\n")
    else:
        text += f"api:\n  listen: \"127.0.0.1:{ports['api']}\"\n"
    text += f"rtsp:\n  listen: \":{ports['rtsp']}\"\n"
    text += f"webrtc:\n  listen: \":{ports['webrtc']}\"\n"
    text += f"streams:\n  cam: \"rtsp://{SUPERVISOR_ADDRESS}:{camera_port}/cam#timeout=30\"\n"
    return text


def app_args(plan: dict) -> list[str]:
    """The `docker run` of the app, as the Supervisor would set it up."""
    args = ["run", "-d", "--name", APP, "--label", f"{LABEL}=1", "--stop-timeout", str(plan["timeout"]),
            "-e", f"SUPERVISOR_TOKEN={plan['token']}", "-e", "TZ=Etc/UTC"]
    if plan["host_network"]:
        args += ["--network", "host"]
    else:
        args += ["--network", NETWORK, "--ip", plan["ip_address"]]
    args += ["--add-host", f"supervisor:{SUPERVISOR_ADDRESS}", "--add-host", f"hassio:{SUPERVISOR_ADDRESS}"]
    for source, target, read_only in plan["mounts"]:
        args += ["-v", f"{source}:{target}" + (":ro" if read_only else "")]
    if plan.get("binary"):
        args += ["-v", f"{plan['binary']}:/usr/local/bin/oxrtc:ro", "--entrypoint", "/usr/local/bin/oxrtc",
                 BASE_IMAGE, "-c", "/config/oxrtc.yaml"]
    else:
        args.append(plan["image"])
    return args


def owned(name: str) -> bool | None:
    """Whether the container is the harness's; `None` when there is none."""
    inspected = docker("inspect", name, "--format", f'{{{{index .Config.Labels "{LABEL}"}}}}', check=False)
    return None if inspected.returncode != 0 else inspected.stdout.strip() == "1"


def net(command: str) -> str:
    return subprocess.run(["bash", str(HERE / "hassio_net.sh"), command], check=True, capture_output=True, text=True).stdout.strip()


def down(work: Path) -> None:
    for name in (APP, SUPERVISOR):
        mine = owned(name)
        if mine is False:
            raise RuntimeError(f"a container named {name} is not the harness's: left alone")
        if mine:
            docker("rm", "-f", name)
    print(net("down"))
    if (work / "plan.json").exists():
        # The app runs as root: what it wrote may not be this user's to remove.
        shutil.rmtree(work, ignore_errors=True)
        if work.exists():
            print(f"left in place (files of the app's user): {work}")


def ingress_answers(url: str) -> int:
    try:
        with urllib.request.urlopen(url, timeout=5) as answer:
            return answer.status
    except urllib.error.HTTPError as error:
        return error.code


def wait_for_app(url: str, seconds: float) -> int:
    deadline = time.monotonic() + seconds
    status = 0
    while time.monotonic() < deadline:
        try:
            status = ingress_answers(url)
            if status not in (502, 503):
                return status
        except OSError:
            pass
        time.sleep(0.5)
    raise RuntimeError(f"the app did not answer through Ingress (last status {status})")


def up(args: argparse.Namespace) -> None:
    work: Path = args.work
    for name in (APP, SUPERVISOR):
        if owned(name) is not None:
            raise RuntimeError(f"{name} exists already: run `run_app.py down` first")
    config = app_config.parse(Path(args.app_config).read_text(encoding="utf-8")) if args.app_config else {
        "homeassistant_api": True, "hassio_api": True, "host_network": True, "ingress": True, "ingress_port": 0,
        "map": ["app_config:rw", "homeassistant_config:ro", "media:rw", "ssl:ro"], "timeout": 30,
    }
    work.mkdir(parents=True, exist_ok=True)
    mounted = []
    for kind, target, read_only in app_config.mounts(config):
        source = work / kind
        source.mkdir(exist_ok=True)
        mounted.append((str(source), target, read_only))
    options = options_of(config, args.option)
    (work / "data" / "options.json").write_text(json.dumps(options), encoding="utf-8")

    ports = dict(zip(("api", "rtsp", "webrtc", "camera", "ingress", "published"), free_ports(6)))
    host_network = bool(config.get("host_network"))
    # `ingress_port: 0` lets the Supervisor pick; a number is the app's own.
    ingress_port = config.get("ingress_port", 8099) or ports["ingress"]
    token = secrets.token_hex(56)
    # Where the Supervisor reaches the app: the gateway for a host-network app,
    # its own address on the bridge otherwise.
    ip_address = GATEWAY if host_network else BRIDGED_ADDRESS
    api = None
    if args.binary:
        ingress_port = ports["ingress"]
        api = {"listen": f"{ip_address}:{ingress_port}", "password": secrets.token_urlsafe(18)}
    user_config = next((Path(source) for source, target, _ in mounted if target == "/config"), None)
    if user_config:
        (user_config / "oxrtc.yaml").write_text(oxrtc_yaml(ports, ports["camera"], api), encoding="utf-8", newline="\n")
    elif args.binary:
        raise RuntimeError("--binary needs an app_config map for its configuration")

    image = args.image
    if args.build:
        docker("build", "-t", BUILT_IMAGE, str(args.build))
        image = BUILT_IMAGE

    lan_interface, lan_address, lan_gateway = machine_lan()
    version = str(config.get("version", "0.0.0"))
    standin = {
        "app": {
            "token": token, "options": options, "homeassistant_api": bool(config.get("homeassistant_api")),
            "hassio_api": bool(config.get("hassio_api")), "hassio_role": config.get("hassio_role", "default"),
            "host_network": host_network, "ip_address": ip_address, "ingress_port": ingress_port,
            "ingress_token": secrets.token_urlsafe(32), "version": version,
            "lan_interface": lan_interface, "lan_address": lan_address, "lan_gateway": lan_gateway,
        },
        "camera_port": ports["camera"], "send_prefix": not args.old_ingress_headers,
        "fake_ha": "/usr/local/bin/fake_ha" if args.fake_ha else None,
        "camera_file": "/camera.h264" if args.camera else None,
    }
    (work / "standin.json").write_text(json.dumps(standin), encoding="utf-8")

    print(net("up"))
    run = ["run", "-d", "--name", SUPERVISOR, "--label", f"{LABEL}=1", "--network", NETWORK, "--ip", SUPERVISOR_ADDRESS,
           "-p", f"127.0.0.1:{ports['published']}:{supervisor_standin.INGRESS_PORT}",
           "-e", "PYTHONDONTWRITEBYTECODE=1", "-e", "PYTHONPATH=/harness/addon:/harness",
           "-v", f"{HERE.parent}:/harness:ro", "-v", f"{work / 'standin.json'}:/standin.json:ro"]
    if args.fake_ha:
        run += ["-v", f"{Path(args.fake_ha).resolve()}:/usr/local/bin/fake_ha:ro"]
    if args.camera:
        run += ["-v", f"{Path(args.camera).resolve()}:/camera.h264:ro"]
    run += [STANDIN_IMAGE, "python3", "/harness/addon/supervisor_standin.py", "--config", "/standin.json"]
    docker(*run)

    plan = {
        "token": token, "timeout": config.get("timeout", 10), "host_network": host_network, "mounts": mounted,
        "binary": str(Path(args.binary).resolve()) if args.binary else None, "image": image, "ip_address": ip_address,
    }
    (work / "plan.json").write_text(json.dumps(plan | {"ingress_port": ingress_port}), encoding="utf-8")
    docker(*app_args(plan))

    entry = "/api/hassio_ingress/" + standin["app"]["ingress_token"]
    result = {"base_url": f"http://127.0.0.1:{ports['published']}", "prefix": entry}
    if api:
        result |= {"username": "haadd", "password": api["password"]}
    status = wait_for_app(result["base_url"] + entry + "/", args.wait)
    print(f"the app answers {status} through Ingress")
    if args.result:
        Path(args.result).write_text(json.dumps(result), encoding="utf-8")
    print(f"Ingress: {result['base_url']}{entry}/")


def probe(work: Path) -> int:
    """probe.sh in the Home Assistant base image, with the app's network and token:
    bashio and with-contenv themselves against the stand-in."""
    plan = json.loads((work / "plan.json").read_text(encoding="utf-8"))
    standin = json.loads((work / "standin.json").read_text(encoding="utf-8"))["app"]
    network = ["--network", "host" if plan["host_network"] else NETWORK]
    done = docker(
        "run", "--rm", "--label", f"{LABEL}=1", *network, "--add-host", f"supervisor:{SUPERVISOR_ADDRESS}",
        "-e", f"SUPERVISOR_TOKEN={plan['token']}",
        "-e", f"EXPECT_PORT={standin['ingress_port']}",
        "-e", f"EXPECT_ENTRY=/api/hassio_ingress/{standin['ingress_token']}",
        "-e", f"EXPECT_LAN={standin['lan_address']}",
        "-e", f"EXPECT_HASSIO_API={'true' if standin['hassio_api'] else 'false'}",
        "-v", f"{HERE / 'probe.sh'}:/probe.sh:ro", BASE_IMAGE, "/probe.sh",
        check=False, timeout=180,
    )
    print(done.stdout + done.stderr)
    return done.returncode


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("command", choices=("up", "probe", "down"))
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--image", help="an app image that is already there")
    source.add_argument("--build", type=Path, help="the app's folder, built first")
    source.add_argument("--binary", type=Path, help="a Linux oxrtc binary")
    parser.add_argument("--app-config", type=Path, help="the app's config.yaml")
    parser.add_argument("--fake-ha", type=Path, help="crates/hass/examples/fake_ha.rs, built for Linux")
    parser.add_argument("--camera", type=Path, help="an H.264 Annex B file the camera plays instead of its own sample")
    parser.add_argument("--option", action="append", default=[], metavar="KEY=VALUE")
    parser.add_argument("--old-ingress-headers", action="store_true", help="no X-Forwarded-Prefix, as before 2026.12")
    parser.add_argument("--result", type=Path, help="where to write the Ingress address as JSON")
    parser.add_argument("--wait", type=float, default=90, help="seconds for the app's first answer")
    parser.add_argument("--work", type=Path, default=WORK)
    args = parser.parse_args(argv)
    if args.command == "up" and not (args.image or args.build or args.binary):
        parser.error("up needs --image, --build or --binary")
    try:
        if args.command == "up":
            up(args)
        elif args.command == "probe":
            return probe(args.work)
        else:
            down(args.work)
    except (RuntimeError, ValueError, subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
        detail = getattr(error, "stderr", "") or ""
        print(f"run_app: {error} {detail}".rstrip(), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
