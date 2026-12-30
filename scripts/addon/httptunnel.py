"""The HTTP plumbing of the two stand-ins: read a request head, rewrite it, and
relay the bytes both ways until one side is done.

A relay, not a re-framing proxy: responses that stream (MSE, HLS, MJPEG, server
sent events) and WebSocket upgrades pass as they are, which is what the
Supervisor's proxy does for a user of the app.
"""

from __future__ import annotations

import select
import socket

MAX_HEAD = 64 * 1024
HEAD_TIMEOUT = 30.0


def read_head(connection: socket.socket) -> tuple[str, list[tuple[str, str]], bytes]:
    """The request or status line, the headers in order, and what was read past them."""
    raw = b""
    while b"\r\n\r\n" not in raw:
        if len(raw) > MAX_HEAD:
            raise ValueError("the head is longer than 64 KiB")
        chunk = connection.recv(65536)
        if not chunk:
            raise ValueError("the connection closed inside a head")
        raw += chunk
    head, _, rest = raw.partition(b"\r\n\r\n")
    lines = head.decode("latin-1").split("\r\n")
    headers = []
    for line in lines[1:]:
        name, separator, value = line.partition(":")
        if not separator or not name or name != name.strip():
            raise ValueError("not a header line")
        headers.append((name, value.strip()))
    return lines[0], headers, rest


def build_head(line: str, headers: list[tuple[str, str]]) -> bytes:
    return "".join([line, "\r\n", *(f"{name}: {value}\r\n" for name, value in headers), "\r\n"]).encode("latin-1")


def header(headers: list[tuple[str, str]], name: str) -> str | None:
    """The first header of that name, any case."""
    wanted = name.lower()
    return next((value for key, value in headers if key.lower() == wanted), None)


def without(headers: list[tuple[str, str]], *names: str) -> list[tuple[str, str]]:
    dropped = {name.lower() for name in names}
    return [(key, value) for key, value in headers if key.lower() not in dropped]


def is_upgrade(headers: list[tuple[str, str]]) -> bool:
    connection = (header(headers, "connection") or "").lower()
    return "upgrade" in connection and (header(headers, "upgrade") or "").lower() == "websocket"


def answer(connection: socket.socket, status: str, body: bytes = b"", content_type: str = "text/plain") -> None:
    headers = [("Content-Type", content_type), ("Content-Length", str(len(body))), ("Connection", "close")]
    connection.sendall(build_head(f"HTTP/1.1 {status}", headers) + body)


def relay(one: socket.socket, other: socket.socket) -> None:
    """Copies both ways until either side closes."""
    pair = {one: other, other: one}
    while True:
        readable, _, _ = select.select(list(pair), [], [])
        for source in readable:
            chunk = source.recv(65536)
            if not chunk:
                return
            pair[source].sendall(chunk)


def forward(client: socket.socket, upstream: tuple[str, int], line: str, headers: list[tuple[str, str]], rest: bytes) -> None:
    """Sends the rewritten request to `upstream` and relays until the answer ends.

    One request per connection: a plain request asks the upstream to close, and
    the answer tells the client the same, so that no second request is lost on a
    connection that is going away.
    """
    upgrade = is_upgrade(headers)
    if not upgrade:
        headers = [*without(headers, "connection", "keep-alive"), ("Connection", "close")]
    try:
        server = socket.create_connection(upstream, timeout=HEAD_TIMEOUT)
    except OSError:
        answer(client, "502 Bad Gateway", b"502: Bad Gateway")
        return
    with server:
        server.sendall(build_head(line, headers) + rest)
        client.settimeout(None)
        server.settimeout(None)
        if not upgrade:
            client_close(client, server)
        else:
            relay(client, server)


def client_close(client: socket.socket, server: socket.socket) -> None:
    """A plain request: the request body goes up as it comes, and the answer's
    head gets `Connection: close` before the rest is relayed."""
    held = b""
    head_sent = False
    while True:
        readable, _, _ = select.select([client, server], [], [])
        if client in readable:
            chunk = client.recv(65536)
            if not chunk:
                return
            server.sendall(chunk)
        if server not in readable:
            continue
        chunk = server.recv(65536)
        if head_sent:
            if not chunk:
                return
            client.sendall(chunk)
            continue
        held += chunk
        if b"\r\n\r\n" not in held:
            if not chunk or len(held) > MAX_HEAD:
                answer(client, "502 Bad Gateway", b"502: Bad Gateway")
                return
            continue
        head, _, body = held.partition(b"\r\n\r\n")
        lines = head.decode("latin-1").split("\r\n")
        headers = [(name, value.strip()) for name, _, value in (text.partition(":") for text in lines[1:])]
        headers = [*without(headers, "connection", "keep-alive"), ("Connection", "close")]
        client.sendall(build_head(lines[0], headers) + body)
        head_sent = True
        if not chunk:
            return
