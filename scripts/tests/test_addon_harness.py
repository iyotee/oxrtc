"""The Home Assistant harness of scripts/addon: the stand-in Supervisor's access
rules and routes, the Ingress headers, both over real sockets, the reader of an
app's config.yaml, and the `docker run` an app gets. The containers themselves
need Docker (scripts/addon/README.md).

Run: python -m unittest discover -s scripts/tests   (from the repository root)
"""

from __future__ import annotations

import json
import os
import re
import shutil
import socket
import socketserver
import subprocess
import sys
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path

ADDON = Path(__file__).resolve().parent.parent / "addon"
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ADDON))

import app_config  # noqa: E402
import httptunnel  # noqa: E402
import ingress_proxy  # noqa: E402
import run_app  # noqa: E402
import supervisor_standin as standin  # noqa: E402

TOKEN = "test-supervisor-token"


class Upstream(socketserver.BaseRequestHandler):
    """An app or a Core: it says what it received; an upgrade echoes."""

    def handle(self) -> None:
        line, headers, rest = httptunnel.read_head(self.request)
        if httptunnel.is_upgrade(headers):
            self.request.sendall(httptunnel.build_head("HTTP/1.1 101 Switching Protocols", [("Upgrade", "websocket"), ("Connection", "Upgrade")]))
            self.request.sendall(json.dumps([line, headers]).encode() + b"\n")
            data = rest or self.request.recv(1024)
            self.request.sendall(b"echo:" + data)
            return
        length = int(httptunnel.header(headers, "content-length") or 0)
        while len(rest) < length:
            rest += self.request.recv(1024)
        body = json.dumps({"line": line, "headers": headers, "body": rest.decode()}).encode()
        # No Content-Length: the answer ends with the connection, as a stream does.
        self.request.sendall(b"HTTP/1.1 200 OK\r\nConnection: keep-alive\r\n\r\n" + body)


def serve(case: unittest.TestCase, server: socketserver.BaseServer) -> int:
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    case.addCleanup(server.server_close)
    case.addCleanup(server.shutdown)
    return server.server_address[1]


def upstream(case: unittest.TestCase) -> int:
    server = socketserver.ThreadingTCPServer(("127.0.0.1", 0), Upstream)
    return serve(case, server)


def fetch(url: str, headers: dict | None = None, data: bytes | None = None):
    request = urllib.request.Request(url, headers=headers or {}, data=data)
    try:
        with urllib.request.urlopen(request, timeout=10) as answer:
            return answer.status, answer.headers, answer.read()
    except urllib.error.HTTPError as error:
        return error.code, error.headers, error.read()


class Access(unittest.TestCase):
    def app(self, **settings) -> standin.App:
        return standin.App(token=TOKEN, **settings)

    def test_no_token_is_401_and_another_token_403(self):
        app = self.app()
        self.assertEqual(standin.access(app, "/addons/self/info", None), 401)
        self.assertEqual(standin.access(app, "/addons/self/info", "Bearer nope"), 403)
        self.assertEqual(standin.access(app, "/addons/self/info", f"Bearer {TOKEN}"), 200)
        self.assertEqual(standin.access(app, "/supervisor/ping", None), 200)

    def test_network_info_needs_hassio_api(self):
        bearer = f"Bearer {TOKEN}"
        self.assertEqual(standin.access(self.app(), "/network/info", bearer), 403)
        self.assertEqual(standin.access(self.app(hassio_api=True), "/network/info", bearer), 200)
        self.assertEqual(standin.access(self.app(), "/info", bearer), 200)
        self.assertEqual(standin.access(self.app(), "/addons/self/options/config", bearer), 200)
        self.assertEqual(standin.access(self.app(hassio_api=True), "/addons/other/security", bearer), 403)

    def test_the_core_proxy_needs_homeassistant_api(self):
        bearer = f"Bearer {TOKEN}"
        self.assertEqual(standin.access(self.app(), "/core/api/", bearer), 401)
        self.assertEqual(standin.access(self.app(homeassistant_api=True), "/core/api/", bearer), 200)
        self.assertEqual(standin.access(self.app(homeassistant_api=True), "/core/api/", "Bearer nope"), 401)
        # The websocket's token is in its first message.
        self.assertEqual(standin.access(self.app(), "/core/websocket", None), 200)

    def test_the_routes(self):
        app = self.app(hassio_api=True, ingress_port=61234, ingress_token="abc", options={"log_level": "debug"})
        bearer = f"Bearer {TOKEN}"
        info = standin.api(app, "GET", "/addons/self/info", bearer)[1]["data"]
        self.assertEqual((info["ingress_port"], info["ingress_url"]), (61234, "/api/hassio_ingress/abc/"))
        self.assertEqual(standin.api(app, "GET", "/addons/self/options/config", bearer)[1]["data"], {"log_level": "debug"})
        network = standin.api(app, "GET", "/network/info", bearer)[1]["data"]
        self.assertEqual(network["interfaces"][0]["ipv4"]["address"], ["192.168.1.10/24"])
        self.assertEqual(network["docker"]["gateway"], "172.30.32.1")
        one = standin.api(app, "GET", "/network/interface/default/info", bearer)[1]["data"]
        self.assertEqual(one["interface"], "eth0")
        for path in ("/info", "/core/info"):
            self.assertEqual(standin.api(app, "GET", path, bearer)[0], 200, path)
        self.assertEqual(standin.api(app, "GET", "/network/interface/nope/info", bearer)[0], 404)
        self.assertEqual(standin.api(app, "POST", "/addons/self/info", bearer)[0], 404)


class Tunnels(unittest.TestCase):
    def supervisor(self, core: int, **settings) -> str:
        app = standin.App(token=TOKEN, **settings)
        return f"127.0.0.1:{serve(self, standin.Server(('127.0.0.1', 0), app, ('127.0.0.1', core)))}"

    def test_the_api_answers_401_without_the_token(self):
        address = self.supervisor(upstream(self))
        status, _, body = fetch(f"http://{address}/addons/self/info")
        self.assertEqual((status, json.loads(body)["result"]), (401, "error"))
        status, _, body = fetch(f"http://{address}/addons/self/info", {"Authorization": f"Bearer {TOKEN}"})
        self.assertEqual((status, json.loads(body)["result"]), (200, "ok"))

    def test_the_core_api_is_forwarded_with_the_prefix_removed(self):
        address = self.supervisor(upstream(self), homeassistant_api=True)
        status, headers, body = fetch(f"http://{address}/core/api/states?x=1", {"Authorization": f"Bearer {TOKEN}"})
        seen = json.loads(body)
        self.assertEqual((status, seen["line"]), (200, "GET /api/states?x=1 HTTP/1.1"))
        self.assertEqual(headers["Connection"], "close")

    def upgrade(self, address: str, path: str, extra: str = "") -> bytes:
        host, port = address.split(":")
        with socket.create_connection((host, int(port)), timeout=10) as connection:
            connection.sendall(f"GET {path} HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n{extra}\r\n".encode())
            received = b""
            while b"\n\r\n" not in received and b"\r\n\r\n" not in received:
                received += connection.recv(4096)
            if b" 101 " not in received:
                return received
            connection.sendall(b"ping")
            while b"echo:ping" not in received:
                chunk = connection.recv(4096)
                if not chunk:
                    break
                received += chunk
            return received

    def test_the_core_websocket_passes_both_ways(self):
        address = self.supervisor(upstream(self), homeassistant_api=True)
        received = self.upgrade(address, "/core/websocket")
        self.assertIn(b"GET /core/websocket HTTP/1.1", received)
        self.assertTrue(received.endswith(b"echo:ping"))
        refused = self.upgrade(self.supervisor(upstream(self)), "/core/websocket")
        self.assertIn(b"403", refused.split(b"\r\n")[0])

    def ingress(self, **settings) -> str:
        ingress = ingress_proxy.Ingress("tok", ("127.0.0.1", upstream(self)), **settings)
        return f"127.0.0.1:{serve(self, ingress_proxy.Server(('127.0.0.1', 0), ingress))}"

    def test_ingress_strips_the_prefix_and_says_who_asks(self):
        address = self.ingress()
        status, _, body = fetch(
            f"http://{address}/api/hassio_ingress/tok/api/streams?src=a%20b",
            {"X-Remote-User-Id": "forged", "X-Forwarded-Prefix": "/forged", "Accept-Encoding": "gzip"}, data=b"hello",
        )
        seen = json.loads(body)
        self.assertEqual((status, seen["line"], seen["body"]), (200, "POST /api/streams?src=a%20b HTTP/1.1", "hello"))
        headers = {name.lower(): value for name, value in seen["headers"]}
        self.assertEqual(headers["x-forwarded-prefix"], "/api/hassio_ingress/tok")
        self.assertEqual(headers["x-ingress-path"], "/api/hassio_ingress/tok")
        self.assertEqual(headers["x-remote-user-id"], "0123456789abcdef")
        self.assertEqual(headers["x-forwarded-for"], "127.0.0.1, 172.30.32.1")
        self.assertEqual(headers["host"], address)
        self.assertNotIn("accept-encoding", headers)
        self.assertNotIn("forged", json.dumps(seen["headers"]))

    def test_an_older_home_assistant_sends_no_prefix_header_of_its_own(self):
        sent = ingress_proxy.rewrite_headers(
            [("X-Forwarded-Prefix", "/clients-own")], ingress_proxy.Ingress("tok", ("x", 1), send_prefix=False), "10.0.0.2"
        )
        self.assertEqual(httptunnel.header(sent, "x-forwarded-prefix"), "/clients-own")

    def test_ingress_passes_a_websocket(self):
        received = self.upgrade(self.ingress(), "/api/hassio_ingress/tok/api/ws?src=cam", "Sec-WebSocket-Extensions: permessage-deflate\r\n")
        self.assertIn(b"GET /api/ws?src=cam HTTP/1.1", received)
        self.assertNotIn(b"permessage-deflate", received)
        self.assertTrue(received.endswith(b"echo:ping"))

    def test_another_path_or_token_reaches_no_app(self):
        address = self.ingress()
        self.assertEqual(fetch(f"http://{address}/api/streams")[0], 404)
        self.assertEqual(fetch(f"http://{address}/api/hassio_ingress/other/")[0], 503)
        self.assertEqual(fetch(f"http://{address}/api/hassio_ingress/tok")[0], 404)

    def test_an_app_that_is_down_is_502(self):
        ingress = ingress_proxy.Ingress("tok", ("127.0.0.1", 1))
        port = serve(self, ingress_proxy.Server(("127.0.0.1", 0), ingress))
        self.assertEqual(fetch(f"http://127.0.0.1:{port}/api/hassio_ingress/tok/")[0], 502)


CONFIG = """\
# an app
name: oxrtc
version: "0.3.0"
arch:
  - aarch64
  - amd64
init: false
host_network: true
ingress_port: 0
homeassistant_api: true
map:
  - app_config:rw
  - type: media
    read_only: false
  - ssl   # read only
ports_description: {}
options:
  log_level: info
  webrtc_candidates: []
schema:
  log_level: list(trace|debug|info)?
  webrtc_candidates:
    - str
watchdog: http://[HOST]:[PORT:1984]/api
"""


class Config(unittest.TestCase):
    def test_an_app_config_is_read(self):
        config = app_config.parse(CONFIG)
        self.assertEqual(config["version"], "0.3.0")
        self.assertEqual(config["arch"], ["aarch64", "amd64"])
        self.assertEqual((config["host_network"], config["init"], config["ingress_port"]), (True, False, 0))
        self.assertEqual(config["options"], {"log_level": "info", "webrtc_candidates": []})
        self.assertEqual(config["schema"]["webrtc_candidates"], ["str"])
        self.assertEqual(config["watchdog"], "http://[HOST]:[PORT:1984]/api")
        self.assertEqual(
            app_config.mounts(config),
            [("data", "/data", False), ("app_config", "/config", False), ("media", "/media", False), ("ssl", "/ssl", True)],
        )

    def test_what_is_outside_the_subset_is_refused(self):
        for text in ("a: &x 1", "a: |\n  text", "a: {b: 1}", "a: 1\n\tb: 2", "a: 1\n  b: 2", "just words"):
            with self.assertRaises(ValueError, msg=text):
                app_config.parse(text)
        with self.assertRaises(ValueError):
            app_config.mounts({"map": ["nowhere:rw"]})


class Run(unittest.TestCase):
    def plan(self, **changes) -> dict:
        plan = {"token": TOKEN, "timeout": 30, "host_network": True, "mounts": [("/w/data", "/data", False), ("/w/ssl", "/ssl", True)],
                "binary": None, "image": "app:1", "ip_address": "172.30.32.1"}
        return plan | changes

    def test_the_app_is_started_as_the_supervisor_starts_it(self):
        args = run_app.app_args(self.plan())
        text = " ".join(args)
        for wanted in ("--network host", "--add-host supervisor:172.30.32.2", f"-e SUPERVISOR_TOKEN={TOKEN}",
                       "--stop-timeout 30", "-v /w/data:/data", "-v /w/ssl:/ssl:ro"):
            self.assertIn(wanted, text)
        self.assertEqual(args[-1], "app:1")
        bridged = " ".join(run_app.app_args(self.plan(host_network=False, ip_address="172.30.33.2")))
        self.assertIn("--network hassio --ip 172.30.33.2", bridged)
        plain = run_app.app_args(self.plan(binary="/w/oxrtc", image=None))
        self.assertEqual(plain[-3:], [run_app.BASE_IMAGE, "-c", "/config/oxrtc.yaml"])

    def test_the_users_file_moves_every_listener_off_oxrtcs_own_ports(self):
        ports = {"api": 31001, "rtsp": 31002, "webrtc": 31003}
        image = run_app.oxrtc_yaml(ports, 31004, None)
        self.assertIn('listen: "127.0.0.1:31001"', image)
        binary = run_app.oxrtc_yaml(ports, 31004, {"listen": "172.30.32.1:31005", "password": "pw"})
        self.assertIn('listen: "172.30.32.1:31005"', binary)
        self.assertIn("password:", binary)
        for text in (image, binary):
            self.assertIn('cam: "rtsp://172.30.32.2:31004/cam', text)
            self.assertNotRegex(text, r":(1984|8554|8555)\b")

    def test_options_keep_their_types(self):
        config = {"options": {"log_level": "info", "max": 1, "on": False}}
        self.assertEqual(run_app.options_of(config, ["max=4", "on=true", "log_level=debug"]), {"log_level": "debug", "max": 4, "on": True})
        with self.assertRaises(ValueError):
            run_app.options_of(config, ["max"])

    def test_the_machines_lan_address(self):
        route = "default via 172.26.112.1 dev eth0 proto kernel\n"
        address = "2: eth0    inet 172.26.115.49/20 brd 172.26.127.255 scope global eth0\\ valid_lft forever\n"
        self.assertEqual(run_app.lan_of(route, address), ("eth0", "172.26.115.49/20", "172.26.112.1"))


class Contracts(unittest.TestCase):
    def test_the_browser_opens_every_page_oxrtc_serves(self):
        web = (ROOT / "crates" / "api" / "src" / "web.rs").read_text(encoding="utf-8")
        served = set(re.findall(r'asset!\((?:public )?"/([a-z_]+\.html)"', web))
        script = (ADDON / "edge_pages.mjs").read_text(encoding="utf-8")
        opened = set(re.findall(r"'([a-z_]+\.html)'", script.split("const PAGES = [", 1)[1].split("]", 1)[0]))
        self.assertEqual(opened, served)

    @unittest.skipIf(os.name == "nt", "the scripts run on Linux")
    def test_the_shell_scripts_pass_the_linters(self):
        for script in sorted(ADDON.glob("*.sh")):
            self.assertNotIn(b"\r", script.read_bytes(), script.name)
            subprocess.run(["bash", "-n", str(script)], check=True)
            if shutil.which("shellcheck"):
                done = subprocess.run(["shellcheck", str(script)], capture_output=True, text=True)
                self.assertEqual(done.returncode, 0, done.stdout)


if __name__ == "__main__":
    unittest.main()
