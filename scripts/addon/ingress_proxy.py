"""The path a browser takes to an app's Ingress: Home Assistant Core's view and
the Supervisor's proxy, as one hop.

What the two add and remove is taken from their sources (core
`components/hassio/ingress.py`, supervisor `supervisor/api/ingress.py`, read
2026-12-30). Not modelled: the `ingress_session` cookie the Supervisor checks
(the browser is taken to be signed in), and the two proxies' own re-framing of
answers and WebSocket messages (the bytes are relayed).
"""

from __future__ import annotations

import socketserver
from dataclasses import dataclass, field

import httptunnel

PREFIX_ROOT = "/api/hassio_ingress/"
# Core's address toward the Supervisor, appended to X-Forwarded-For by the latter.
CORE_ADDRESS = "172.30.32.1"
# Core and the Supervisor drop these from the client's request before adding
# their own. `Content-Length` stays: the body is relayed as it comes.
STRIPPED = (
    "accept-encoding", "sec-websocket-extensions", "x-supervisor-token", "x-hassio-key", "x-hass-source",
    "x-ingress-path", "x-forwarded-for", "x-forwarded-host", "x-forwarded-proto",
    "x-remote-user-id", "x-remote-user-name", "x-remote-user-display-name", "x-remote-user-groups",
)


@dataclass
class Ingress:
    """Where one app's Ingress goes."""

    token: str
    app: tuple[str, int]
    # Home Assistant 2026.12 and newer send X-Forwarded-Prefix. An older one
    # sends X-Ingress-Path only and passes the client's own header through.
    send_prefix: bool = True
    user: dict = field(default_factory=lambda: {"Id": "0123456789abcdef", "Name": "tester", "Display-Name": "Tester"})

    @property
    def entry(self) -> str:
        return PREFIX_ROOT + self.token


def rewrite_headers(headers: list[tuple[str, str]], ingress: Ingress, peer: str) -> list[tuple[str, str]]:
    """The client's headers as the app receives them."""
    sent = httptunnel.without(headers, *STRIPPED)
    if ingress.send_prefix:
        sent = httptunnel.without(sent, "x-forwarded-prefix")
        sent.append(("X-Forwarded-Prefix", ingress.entry))
    chain = [value for value in (httptunnel.header(headers, "x-forwarded-for"), peer, CORE_ADDRESS) if value]
    sent += [
        ("X-Hass-Source", "core.ingress"),
        ("X-Ingress-Path", ingress.entry),
        ("X-Forwarded-For", ", ".join(chain)),
        ("X-Forwarded-Host", httptunnel.header(headers, "x-forwarded-host") or httptunnel.header(headers, "host") or ""),
        ("X-Forwarded-Proto", httptunnel.header(headers, "x-forwarded-proto") or "http"),
    ]
    sent += [(f"X-Remote-User-{name}", value) for name, value in ingress.user.items()]
    return sent


def route(path: str, ingress: Ingress) -> tuple[str, str]:
    """`("forward", app path)`, or `("503 ...", "")` for another app's token and
    `("404 ...", "")` for anything that is no Ingress path."""
    target, question, query = path.partition("?")
    if not target.startswith(PREFIX_ROOT):
        return "404 Not Found", ""
    token, slash, rest = target[len(PREFIX_ROOT):].partition("/")
    if token != ingress.token:
        return "503 Service Unavailable", ""
    if not slash:
        return "404 Not Found", ""
    return "forward", "/" + rest + question + query


class Handler(socketserver.BaseRequestHandler):
    def handle(self) -> None:
        self.request.settimeout(httptunnel.HEAD_TIMEOUT)
        try:
            line, headers, rest = httptunnel.read_head(self.request)
            method, path, version = line.split(" ", 2)
            verdict, target = route(path, self.server.ingress)
            if verdict != "forward":
                httptunnel.answer(self.request, verdict, verdict.encode())
                return
            headers = rewrite_headers(headers, self.server.ingress, self.client_address[0])
            httptunnel.forward(self.request, self.server.ingress.app, f"{method} {target} {version}", headers, rest)
        except (OSError, ValueError):
            return


class Server(socketserver.ThreadingTCPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, address: tuple[str, int], ingress: Ingress):
        self.ingress = ingress
        super().__init__(address, Handler)
