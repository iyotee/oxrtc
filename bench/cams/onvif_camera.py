"""The ONVIF fixture camera of the bench (OV01, OV02, OV03; PLAN-F18-ONVIF.md OVD3).

One or many ONVIF devices, each on a port of its own, answering SOAP over HTTP/1.1 (keep-alive) on the Device,
Media (ver10) and Media2 (ver20) services, with the authentication ladders real cameras ask for (WS-Security digest,
HTTP Digest, Basic) and switches (`Quirks`) for what real cameras do wrong. `GetStreamUri` points at the bench camera
server's RTSP stream, through a relay of the fixture's own, so that a "camera restart" (a new token set and another RTSP
port) is something a test can do on purpose: `Fixture.restart()`.

The device counts every call it answers, by service and operation, and says so on `GET /__bench/stats` (outside
/onvif/, so that the count is never the thing being measured); that count is OV01's "SOAP calls per connection".

The WS-Discovery side is cams/onvif_wsd.py. The module runs on its own thread and loop (`Fixture.start()`), so the
bench's driver stays free; `python cams/onvif_camera.py` serves one device until it is interrupted (the lane's proofs
call it with onvif-zeep-async and go2rtc's client).
"""

from __future__ import annotations

import argparse
import asyncio
import json
import secrets
import sys
import threading
import time
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from cams import onvif_soap as soap  # noqa: E402

MAX_BODY = 1 << 20
AUTH_MODES = ("none", "wsse", "digest", "basic", "any")
REALM = "oxrtc-bench-camera"


@dataclass
class Quirks:
    """What this camera does that a careful client has to live with. Every switch is a thing a real camera does."""

    #: none | wsse | digest | basic | any (any of the three): what a request must carry, but for `soap.PRE_AUTH`.
    auth: str = "wsse"
    #: The Media2 service (Profile T). Off: a Profile S-only camera, which refuses Media2 requests with a fault.
    media2: bool = True
    #: The device's clock is this many seconds from the machine's: a client that signs with its own clock is refused.
    clock_skew_s: float = 0.0
    #: Every answer waits this long first (a slow camera).
    delay_ms: float = 0.0
    #: The host written in a stream address, whatever the request's `Host` was (`0.0.0.0` is a real camera's answer).
    uri_host: str | None = None
    #: Answers are sent chunked, not with a Content-Length.
    chunked: bool = False
    #: Credentials written in the stream address (`rtsp://user:pass@host/...`), as some cameras do.
    uri_credentials: bool = False
    #: PasswordText is accepted besides the digest.
    allow_password_text: bool = True


@dataclass
class Device:
    """One ONVIF device: its identity, its profiles, its counters and its authentication."""

    index: int
    user: str
    password: str
    quirks: Quirks
    profiles: int = 1
    host: str = "127.0.0.1"
    port: int = 0
    uuid: str = field(default_factory=lambda: "urn:uuid:" + secrets.token_hex(16)[:8] + "-bench-4000-8000-" + secrets.token_hex(6))
    generation: int = 1
    rtsp_port: int = 0
    rtsp_path: str = "camera_1"
    calls: Counter = field(default_factory=Counter)
    refused: Counter = field(default_factory=Counter)
    connections: int = 0
    requests: int = 0
    nonces: set[str] = field(default_factory=set)
    started: float = field(default_factory=time.time)

    @property
    def name(self) -> str:
        return f"cam-{self.index}"

    @property
    def hardware(self) -> str:
        return f"fixture-{self.index}"

    @property
    def tokens(self) -> list[str]:
        suffix = "" if self.generation == 1 else f"g{self.generation}"
        return [f"Profile_{i}{suffix}" for i in range(1, self.profiles + 1)]

    @property
    def clock(self) -> float:
        return time.time() + self.quirks.clock_skew_s

    def scopes(self) -> list[str]:
        return [f"onvif://www.onvif.org/name/{self.name}", f"onvif://www.onvif.org/hardware/{self.hardware}",
                "onvif://www.onvif.org/location/bench", "onvif://www.onvif.org/type/video_encoder",
                "onvif://www.onvif.org/Profile/Streaming", "onvif://www.onvif.org/Profile/S"]

    def stats(self) -> dict:
        return {"index": self.index, "port": self.port, "generation": self.generation, "rtsp_port": self.rtsp_port,
                "connections": self.connections, "requests": self.requests, "calls": dict(self.calls),
                "total_calls": sum(self.calls.values()), "refused": dict(self.refused)}

    # -- authentication ---------------------------------------------------------
    def challenge(self) -> list[str]:
        nonce = secrets.token_hex(16)
        self.nonces.add(nonce)
        if len(self.nonces) > 4096:
            self.nonces.pop()
        out = []
        if self.quirks.auth in ("digest", "any"):
            out.append(f'Digest realm="{REALM}", qop="auth", nonce="{nonce}", algorithm=MD5')
        if self.quirks.auth in ("basic", "any"):
            out.append(f'Basic realm="{REALM}"')
        return out

    def authorized(self, request: soap.Request, method: str, headers: dict[str, str]) -> bool:
        mode = self.quirks.auth
        if mode == "none" or request.operation in soap.PRE_AUTH:
            return True
        header = headers.get("authorization", "")
        if mode in ("wsse", "any") and soap.wsse_ok(request.security, self.user, self.password, self.clock,
                                                      self.quirks.allow_password_text):
            return True
        if mode in ("digest", "any") and soap.digest_ok(header, method, self.user, self.password, self.nonces):
            return True
        return mode in ("basic", "any") and soap.basic_ok(header, self.user, self.password)

    # -- the answer -----------------------------------------------------------------
    def stream_uri(self, host: str, token: str) -> str:
        shown = self.quirks.uri_host or host
        who = f"{self.user}:{self.password}@" if self.quirks.uri_credentials else ""
        return f"rtsp://{who}{shown}:{self.rtsp_port}/{self.rtsp_path}"

    def answer(self, request: soap.Request, host: str) -> tuple[int, bytes]:
        """(HTTP status, body) for an authorized request; SOAP faults are 400 as the SOAP 1.2 binding says."""
        op, tokens = request.operation, self.tokens
        endpoint = f"{host}:{self.port}"
        if request.service == "media2" and not self.quirks.media2:
            return 400, soap.fault("ter:ActionNotSupported", "Media2 is not supported")
        if request.service == "device":
            table = {
                "GetSystemDateAndTime": lambda: soap.system_date_and_time(self.clock),
                "GetDeviceInformation": lambda: soap.device_information("oxrtc-bench", "fixture", "1.0", f"FX{self.index:06d}"),
                "GetCapabilities": lambda: soap.capabilities(endpoint),
                "GetServices": lambda: soap.services(endpoint, self.quirks.media2),
                "GetScopes": lambda: soap.scopes(self.scopes()),
            }
        elif request.service == "media":
            table = {
                "GetProfiles": lambda: soap.profiles1(tokens),
                "GetServiceCapabilities": soap.media_capabilities,
            }
            if op in ("GetProfile", "GetStreamUri", "GetSnapshotUri"):
                token = request.text("ProfileToken")
                if token not in tokens:
                    return 400, soap.fault("ter:InvalidArgVal", f"no profile {token!r}")
                table["GetProfile"] = lambda: soap.profile1(token)
                table["GetStreamUri"] = lambda: soap.media_uri("GetStreamUri", self.stream_uri(host, token))
                table["GetSnapshotUri"] = lambda: soap.media_uri("GetSnapshotUri", f"http://{endpoint}/snapshot/{token}")
        elif request.service == "media2":
            table = {"GetProfiles": lambda: soap.profiles2(tokens)}
            if op in ("GetStreamUri", "GetSnapshotUri"):
                token = request.text("ProfileToken")
                if token not in tokens:
                    return 400, soap.fault("ter:InvalidArgVal", f"no profile {token!r}")
                table[op] = lambda: soap.media_uri(op, self.stream_uri(host, token) if op == "GetStreamUri"
                                                   else f"http://{endpoint}/snapshot/{token}", media2=True)
        else:
            table = {}
        if op not in table:
            return 400, soap.fault("ter:ActionNotSupported", f"{op} is not supported")
        self.calls[f"{request.service}.{op}"] += 1
        return 200, table[op]()


class Relay:
    """A TCP relay in front of the camera server's RTSP port: the camera's RTSP address, which can move."""

    def __init__(self, target_host: str, target_port: int, host: str = "127.0.0.1"):
        self.target = (target_host, target_port)
        self.host, self.port = host, 0
        self.server: asyncio.AbstractServer | None = None
        self.pipes: set[asyncio.Task] = set()

    async def start(self) -> "Relay":
        self.server = await asyncio.start_server(self._serve, self.host, 0)
        self.port = self.server.sockets[0].getsockname()[1]
        return self

    async def _serve(self, down_r: asyncio.StreamReader, down_w: asyncio.StreamWriter) -> None:
        try:
            up_r, up_w = await asyncio.open_connection(*self.target)
        except OSError:
            down_w.close()
            return

        async def pump(src: asyncio.StreamReader, dst: asyncio.StreamWriter) -> None:
            try:
                while data := await src.read(65536):
                    dst.write(data)
                    await dst.drain()
            except (OSError, asyncio.CancelledError):
                pass
            finally:
                dst.close()

        tasks = {asyncio.ensure_future(pump(down_r, up_w)), asyncio.ensure_future(pump(up_r, down_w))}
        self.pipes |= tasks
        await asyncio.wait(tasks)
        self.pipes -= tasks

    async def stop(self) -> None:
        if self.server is not None:
            self.server.close()
        for task in list(self.pipes):
            task.cancel()
        self.pipes.clear()


async def read_request(reader: asyncio.StreamReader) -> tuple[str, str, dict[str, str], bytes] | None:
    """(method, path, headers, body) of the next request on a connection, or None when it closed or was refused."""
    try:
        head = await reader.readuntil(b"\r\n\r\n")
    except (asyncio.IncompleteReadError, asyncio.LimitOverrunError, ConnectionError):
        return None
    lines = head.decode("latin-1").split("\r\n")
    parts = lines[0].split(" ")
    if len(parts) != 3:
        return None
    headers = {k.strip().lower(): v.strip() for k, _, v in (line.partition(":") for line in lines[1:] if line)}
    length = int(headers.get("content-length", "0") or 0) if headers.get("content-length", "0").isdigit() else -1
    if not 0 <= length <= MAX_BODY:
        return None
    body = await reader.readexactly(length) if length else b""
    return parts[0], parts[1], headers, body


def render(status: int, body: bytes, extra: list[tuple[str, str]], chunked: bool, content_type: str) -> bytes:
    reason = {200: "OK", 400: "Bad Request", 401: "Unauthorized", 404: "Not Found"}.get(status, "Error")
    head = [f"HTTP/1.1 {status} {reason}", f"Content-Type: {content_type}", *(f"{k}: {v}" for k, v in extra)]
    if chunked and body:
        return ("\r\n".join(head + ["Transfer-Encoding: chunked", "", ""])).encode() + f"{len(body):x}\r\n".encode() + body + b"\r\n0\r\n\r\n"
    return ("\r\n".join(head + [f"Content-Length: {len(body)}", "", ""])).encode() + body


class Fixture:
    """`devices` ONVIF devices on one asyncio loop in a thread of its own, and the RTSP relay they point at."""

    def __init__(self, devices: int = 1, profiles: int = 1, user: str = "bench", password: str | None = None,
                 quirks: Quirks | None = None, rtsp_target: tuple[str, int] | None = None, rtsp_path: str = "camera_1",
                 host: str = "127.0.0.1", per_device: dict[int, Quirks] | None = None):
        self.password = password or secrets.token_urlsafe(12)
        self.host, self.rtsp_target, self.rtsp_path = host, rtsp_target, rtsp_path
        base = quirks or Quirks()
        self.devices = [Device(i, user, self.password, (per_device or {}).get(i, base), profiles, host)
                        for i in range(1, devices + 1)]
        self.loop = asyncio.new_event_loop()
        self.thread = threading.Thread(target=self.loop.run_forever, daemon=True, name="onvif-fixture")
        self._servers: list[asyncio.AbstractServer] = []
        self._relay: Relay | None = None

    def _run(self, coro):
        return asyncio.run_coroutine_threadsafe(coro, self.loop).result(30)

    def start(self) -> "Fixture":
        self.thread.start()
        self._run(self._start())
        return self

    async def _start(self) -> None:
        if self.rtsp_target:
            self._relay = await Relay(*self.rtsp_target).start()
        for device in self.devices:
            device.rtsp_path = self.rtsp_path
            device.rtsp_port = self._relay.port if self._relay else 0
            server = await asyncio.start_server(lambda r, w, d=device: self._serve(d, r, w), self.host, 0)
            device.port = server.sockets[0].getsockname()[1]
            self._servers.append(server)

    def stop(self) -> None:
        if self.thread.is_alive():
            self._run(self._stop())
            self.loop.call_soon_threadsafe(self.loop.stop)
            self.thread.join(timeout=10)

    async def _stop(self) -> None:
        for server in self._servers:
            server.close()
        if self._relay:
            await self._relay.stop()

    def restart(self) -> dict:
        """The camera restarts: a new set of profile tokens and its RTSP stream on another port (the old one is gone)."""
        return self._run(self._restart())

    async def _restart(self) -> dict:
        old = self._relay
        if old is not None:
            self._relay = await Relay(*self.rtsp_target).start()
            await old.stop()
        for device in self.devices:
            device.generation += 1
            device.rtsp_port = self._relay.port if self._relay else 0
        return {"generation": self.devices[0].generation, "rtsp_port": self.devices[0].rtsp_port}

    def stats(self) -> dict:
        per = [d.stats() for d in self.devices]
        return {"devices": per, "total_calls": sum(d["total_calls"] for d in per),
                "requests": sum(d["requests"] for d in per), "connections": sum(d["connections"] for d in per)}

    def reset(self) -> None:
        for d in self.devices:
            d.calls.clear()
            d.refused.clear()
            d.connections = d.requests = 0

    async def _serve(self, device: Device, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        device.connections += 1
        try:
            while (req := await read_request(reader)) is not None:
                method, path, headers, body = req
                device.requests += 1
                writer.write(await self._respond(device, method, path, headers, body, writer))
                await writer.drain()
                if headers.get("connection", "").lower() == "close":
                    break
        except (ConnectionError, asyncio.IncompleteReadError):
            pass
        finally:
            writer.close()

    async def _respond(self, device: Device, method: str, path: str, headers: dict[str, str], body: bytes, writer) -> bytes:
        if path.startswith("/__bench/"):
            return self._control(device, method, path)
        if device.quirks.delay_ms:
            await asyncio.sleep(device.quirks.delay_ms / 1000)
        plain = "text/plain; charset=utf-8"
        request = soap.parse_request(body) if method == "POST" and path.startswith("/onvif/") else None
        if request is None:
            return render(400, b"this is an ONVIF device: POST a SOAP envelope to /onvif/device_service\n", [], False, plain)
        if not device.authorized(request, method, headers):
            device.refused[request.operation] += 1
            if challenges := device.challenge():  # HTTP authentication: the challenge is the answer
                return render(401, b"", [("WWW-Authenticate", c) for c in challenges], False, plain)
            return render(400, soap.fault("ter:NotAuthorized", "Sender not authorized"), [], device.quirks.chunked,
                          "application/soap+xml; charset=utf-8")
        host = (headers.get("host") or f"{device.host}:{device.port}").rsplit(":", 1)[0]
        status, answer = device.answer(request, host)
        return render(status, answer, [], device.quirks.chunked, "application/soap+xml; charset=utf-8")

    def _control(self, device: Device, method: str, path: str) -> bytes:
        json_type = "application/json"
        if path == "/__bench/stats":
            return render(200, json.dumps(self.stats()).encode(), [], False, json_type)
        if path == "/__bench/reset" and method == "POST":
            self.reset()
            return render(200, b"{}", [], False, json_type)
        return render(404, b"{}", [], False, json_type)


def main() -> None:
    ap = argparse.ArgumentParser(description="serve an ONVIF fixture device until interrupted")
    ap.add_argument("--devices", type=int, default=1)
    ap.add_argument("--profiles", type=int, default=2)
    ap.add_argument("--auth", choices=AUTH_MODES, default="wsse")
    ap.add_argument("--rtsp", default="127.0.0.1:8554", help="the RTSP server GetStreamUri points at (host:port)")
    ap.add_argument("--path", default="camera_1")
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--password", default="")
    ns = ap.parse_args()
    host, _, port = ns.rtsp.rpartition(":")
    fixture = Fixture(ns.devices, ns.profiles, password=ns.password or None, quirks=Quirks(auth=ns.auth),
                      rtsp_target=(host, int(port)), rtsp_path=ns.path, host=ns.host).start()
    for d in fixture.devices:
        print(f"device {d.index}: onvif://{d.user}:{fixture.password}@{ns.host}:{d.port} ({d.uuid})", flush=True)
    try:
        threading.Event().wait()
    except KeyboardInterrupt:
        fixture.stop()


if __name__ == "__main__":
    main()
