"""A stand-in for the Home Assistant Supervisor, as an app sees it: the API at
`http://supervisor`, the proxy to Home Assistant Core, and Ingress.

    python3 supervisor_standin.py --config standin.json

It runs in a container at 172.30.32.2 (scripts/addon/run_app.py). Who may call
what follows the Supervisor's security middleware (supervisor
`supervisor/api/middleware/security.py` and `proxy.py`, read 2026-12-30): no
token 401, a wrong one 403, an app without `hassio_api` reaches its own info and
options and nothing else, the default role any `.../info`.

A stand-in is not the Supervisor. It proves the calls an app makes and the
headers it receives; installing, the options form, the watchdog, AppArmor and
the ratings need the real one.
"""

from __future__ import annotations

import argparse
import json
import re
import socketserver
import subprocess
import sys
import threading
from dataclasses import dataclass, field
from pathlib import Path

import httptunnel
import ingress_proxy

# Paths the middleware lets through unchecked; the proxy behind the first two
# checks the token itself.
UNCHECKED = (r"/core/api/.*", r"/core/websocket", r"/supervisor/ping")
# What an app reaches without `hassio_api`.
OWN = (r"/addons/self/(?!security|update)[^/]+", r"/addons/self/options/config", r"/info", r"/services.*", r"/discovery.*", r"/auth")
# What `hassio_role` adds (`manager` is not modelled: no oxrtc app asks for it).
ROLES = {
    "default": (r"/.+/info",),
    "homeassistant": (r"/.+/info", r"/core/.+", r"/homeassistant/.+"),
    "backup": (r"/.+/info", r"/backups.*"),
    "admin": (r".*",),
}
# The Ingress listener inside the container.
INGRESS_PORT = 8123
CORE_VERSION = "2026.12.1"
ARCH = "amd64"


def matches(path: str, patterns: tuple[str, ...]) -> bool:
    return any(re.fullmatch(pattern, path) for pattern in patterns)


@dataclass
class App:
    """What the Supervisor knows of the one app."""

    token: str
    options: dict = field(default_factory=dict)
    homeassistant_api: bool = False
    hassio_api: bool = False
    hassio_role: str = "default"
    host_network: bool = True
    # The address the Supervisor reaches the app at: the bridge's gateway for a
    # host-network app, its own address on the bridge otherwise.
    ip_address: str = "172.30.32.1"
    ingress_port: int = 8099
    ingress_token: str = "standin-ingress-token"
    slug: str = "local_oxrtc"
    version: str = "0.0.0"
    # The machine's LAN address and interface name, as /network/info gives them.
    lan_address: str = "192.168.1.10/24"
    lan_interface: str = "eth0"
    lan_gateway: str = "192.168.1.1"


def bearer(value: str | None) -> str | None:
    parts = (value or "").split()
    return parts[-1] if parts else None


def access(app: App, path: str, authorization: str | None) -> int:
    """200, or the status the Supervisor refuses with."""
    token = bearer(authorization)
    if matches(path, UNCHECKED):
        if path.startswith("/core/api/") and (token != app.token or not app.homeassistant_api):
            return 401
        return 200
    if token is None:
        return 401
    if token != app.token:
        return 403
    if matches(path, OWN):
        return 200
    if app.hassio_api and matches(path, ROLES[app.hassio_role]):
        return 200
    return 403


def interface(app: App) -> dict:
    ipv4 = {"method": "auto", "address": [app.lan_address], "nameservers": [app.lan_gateway],
            "gateway": app.lan_gateway, "ready": True}
    return {"interface": app.lan_interface, "type": "ethernet", "enabled": True, "connected": True, "primary": True,
            "mac": "02:00:00:00:00:01", "ipv4": ipv4,
            "ipv6": {"method": "auto", "address": [], "nameservers": [], "gateway": None, "ready": False},
            "wifi": None, "vlan": None}


def data(app: App, path: str) -> dict | None:
    """The `data` of a GET the Supervisor answers, `None` for no such resource."""
    entry = ingress_proxy.PREFIX_ROOT + app.ingress_token
    if path == "/supervisor/ping":
        return {}
    if path == "/addons/self/options/config":
        return app.options
    if path == "/addons/self/info":
        return {
            "slug": app.slug, "name": "oxrtc", "hostname": app.slug.replace("_", "-"), "version": app.version,
            "state": "started", "boot": "auto", "options": app.options, "host_network": app.host_network,
            "ip_address": app.ip_address, "ingress": True, "ingress_port": app.ingress_port,
            "ingress_entry": entry, "ingress_url": entry + "/", "ingress_panel": True, "watchdog": True,
            "homeassistant_api": app.homeassistant_api, "hassio_api": app.hassio_api, "hassio_role": app.hassio_role,
        }
    if path == "/info":
        return {"supervisor": "2026.12.0", "homeassistant": CORE_VERSION, "hassos": None, "docker": "28.0.0",
                "hostname": "homeassistant", "operating_system": "Debian GNU/Linux 13 (trixie)", "features": [],
                "machine": "generic-x86-64", "arch": ARCH, "supported_arch": [ARCH], "supported": True,
                "channel": "stable", "logging": "info", "state": "running", "timezone": "UTC"}
    if path == "/core/info":
        return {"version": CORE_VERSION, "ip_address": ingress_proxy.CORE_ADDRESS, "arch": ARCH,
                "machine": "generic-x86-64", "port": 8123, "ssl": False, "boot": True, "watchdog": True}
    if path == "/network/info":
        docker = {"interface": "hassio", "address": "172.30.32.0/23", "gateway": "172.30.32.1", "dns": "172.30.32.3"}
        return {"interfaces": [interface(app)], "docker": docker, "host_internet": True, "supervisor_internet": True}
    if path in ("/network/interface/default/info", f"/network/interface/{app.lan_interface}/info"):
        return interface(app)
    return None


def api(app: App, method: str, path: str, authorization: str | None) -> tuple[int, dict]:
    """The answer to one API request that is not proxied to Core."""
    status = access(app, path, authorization)
    if status != 200:
        return status, {"result": "error", "message": "Unauthorized" if status == 401 else "Forbidden"}
    found = data(app, path) if method == "GET" else None
    if found is None:
        return 404, {"result": "error", "message": "Not found"}
    return 200, {"result": "ok", "data": found}


REASONS = {200: "OK", 401: "401 Unauthorized", 403: "403 Forbidden", 404: "404 Not Found"}


class Handler(socketserver.BaseRequestHandler):
    def handle(self) -> None:
        self.request.settimeout(httptunnel.HEAD_TIMEOUT)
        try:
            line, headers, rest = httptunnel.read_head(self.request)
            method, target, version = line.split(" ", 2)
            self.serve(method, target, version, headers, rest)
        except (OSError, ValueError):
            return

    def serve(self, method: str, target: str, version: str, headers: list, rest: bytes) -> None:
        app: App = self.server.app
        path, question, query = target.partition("?")
        authorization = httptunnel.header(headers, "authorization")
        if path == "/core/websocket" and httptunnel.is_upgrade(headers):
            # The token is checked in the first message, by the Home Assistant
            # behind (started with the same token).
            if not app.homeassistant_api or self.server.core is None:
                httptunnel.answer(self.request, "403 Forbidden", b"403: Forbidden")
                return
            httptunnel.forward(self.request, self.server.core, f"{method} {self.server.core_socket}{question}{query} {version}", headers, rest)
            return
        if path.startswith("/core/api/") and access(app, path, authorization) == 200 and self.server.core is not None:
            sent = httptunnel.without(headers, "authorization", "x-ha-access")
            sent.append(("Authorization", f"Bearer {app.token}"))
            upstream = "/api/" + path[len("/core/api/"):] + question + query
            httptunnel.forward(self.request, self.server.core, f"{method} {upstream} {version}", sent, rest)
            return
        status, body = api(app, method, path, authorization)
        reason = "200 OK" if status == 200 else REASONS[status]
        httptunnel.answer(self.request, reason, json.dumps(body).encode(), "application/json")


class Server(socketserver.ThreadingTCPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, address: tuple[str, int], app: App, core: tuple[str, int] | None = None, core_socket: str = "/core/websocket"):
        self.app, self.core, self.core_socket = app, core, core_socket
        super().__init__(address, Handler)


def start_fake_ha(binary: str, token: str) -> tuple[subprocess.Popen, tuple[str, int]]:
    """`crates/hass/examples/fake_ha.rs` on a loopback port, with the app's token."""
    process = subprocess.Popen([binary, "--token", token, "--ws-path", "/core/websocket"],
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    first = process.stdout.readline().strip()
    if not first.startswith("url="):
        process.kill()
        raise RuntimeError(f"fake_ha printed {first!r}")
    host, _, port = first[len("url="):].split("://", 1)[-1].rstrip("/").rpartition(":")
    return process, (host, int(port))


def serve_in_background(server: socketserver.BaseServer) -> None:
    threading.Thread(target=server.serve_forever, daemon=True).start()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--config", required=True, help="JSON written by run_app.py")
    args = parser.parse_args(argv)
    settings = json.loads(Path(args.config).read_text(encoding="utf-8"))
    app = App(**settings["app"])
    core, process = None, None
    if settings.get("fake_ha"):
        process, core = start_fake_ha(settings["fake_ha"], app.token)
    elif settings.get("core"):
        core = (settings["core"][0], int(settings["core"][1]))
    if settings.get("camera_port"):
        import smoke_camera

        picture = settings.get("camera_file")
        bitstream = Path(picture).read_bytes() if picture else smoke_camera.sample()
        smoke_camera.Camera(bitstream).start(settings["camera_port"])
    ingress = ingress_proxy.Ingress(app.ingress_token, (app.ip_address, app.ingress_port), settings.get("send_prefix", True))
    serve_in_background(ingress_proxy.Server(("0.0.0.0", INGRESS_PORT), ingress))
    print(f"stand-in: API on :80, Ingress on :{INGRESS_PORT} to {app.ip_address}:{app.ingress_port}", flush=True)
    try:
        Server(("0.0.0.0", 80), app, core).serve_forever()
    finally:
        if process:
            process.kill()
    return 0


if __name__ == "__main__":
    sys.exit(main())
