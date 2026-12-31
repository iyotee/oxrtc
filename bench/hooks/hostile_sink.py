"""Web hook receivers that misbehave, one listener per behaviour, on 127.0.0.1 only (F23 HKD3).

`python bench/hooks/hostile_sink.py [mode ...]` prints one JSON line `{"ports": {mode: port}}`, serves until
its stdin closes, then prints `{"counts": {mode: {"connections": n, "requests": n}}}`.

Modes: ok (the control), hang, trickle (one byte of the answer at a time), huge_head, huge_body,
many_headers, reset, loop301 (a redirect to itself), junk (bytes that are neither HTTP nor TLS),
slow_accept (the request is never read, the socket's receive buffer is small), late (a good answer after the
caller's deadline), busy (429 with Retry-After for ever), echo (the request sent back in a 500's body, for the
caller's scrubbing). Everything a mode holds or writes is bounded: connections, seconds and bytes.
"""

from __future__ import annotations

import asyncio
import json
import socket
import sys

MAX_CONNECTIONS = 512
MAX_SECONDS = 120.0
MAX_BYTES = 64 * 1024 * 1024
MAX_REQUEST = 1024 * 1024
TRICKLE_S = 0.5
LATE_S = 8.0

OK = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"
JUNK = bytes((0x15, 0x03, 0x09, 0xFF, 0xFF, 0x00, 0x7F, 0x0D, 0x0A, 0x0D, 0x0A))


def answer(status: str, extra: str = "", body: bytes = b"") -> bytes:
    return f"HTTP/1.1 {status}\r\n{extra}Content-Length: {len(body)}\r\n\r\n".encode() + body


async def read_request(reader: asyncio.StreamReader) -> bytes | None:
    """One request (head and Content-Length body), or None when the peer left or it is over the bound."""
    try:
        head = await reader.readuntil(b"\r\n\r\n")
        length = 0
        for line in head.split(b"\r\n"):
            name, sep, value = line.partition(b":")
            if sep and name.strip().lower() == b"content-length":
                length = int(value.strip())
        if length < 0 or length > MAX_REQUEST:
            return None
        return head + await reader.readexactly(length)
    except (asyncio.IncompleteReadError, asyncio.LimitOverrunError, ConnectionError, ValueError):
        return None


async def flood(writer: asyncio.StreamWriter, prefix: bytes, filler: bytes) -> None:
    writer.write(prefix)
    block = filler * 8192
    for _ in range(MAX_BYTES // len(block)):
        writer.write(block)
        await writer.drain()


class Sink:
    def __init__(self, mode: str) -> None:
        if mode not in MODES:
            raise ValueError(f"unknown mode {mode!r}")
        self.mode = mode
        self.port = 0
        self.connections = 0
        self.requests = 0
        self._open = 0
        self._server: asyncio.AbstractServer | None = None
        self._tasks: set[asyncio.Task] = set()

    async def start(self) -> int:
        sock = None
        if self.mode == "slow_accept":
            sock = socket.socket()
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1024)
            sock.bind(("127.0.0.1", 0))
            self._server = await asyncio.start_server(self._client, sock=sock, limit=1024)
        else:
            self._server = await asyncio.start_server(self._client, "127.0.0.1", 0)
        self.port = self._server.sockets[0].getsockname()[1]
        return self.port

    async def stop(self) -> None:
        if self._server is not None:
            self._server.close()
        for task in list(self._tasks):
            task.cancel()
        await asyncio.gather(*self._tasks, return_exceptions=True)

    def counts(self) -> dict:
        return {"connections": self.connections, "requests": self.requests}

    async def _client(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        self.connections += 1
        task = asyncio.current_task()
        if self._open >= MAX_CONNECTIONS or task is None:
            writer.close()
            return
        self._open += 1
        self._tasks.add(task)
        try:
            await asyncio.wait_for(MODES[self.mode](self, reader, writer), MAX_SECONDS)
        except (asyncio.TimeoutError, TimeoutError, ConnectionError, OSError):
            pass
        finally:
            self._open -= 1
            self._tasks.discard(task)
            writer.close()

    async def each_request(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter, reply) -> None:
        """Keeps the connection, answering every request with `reply(request)`."""
        while (request := await read_request(reader)) is not None:
            self.requests += 1
            writer.write(reply(request))
            await writer.drain()

    async def ok(self, reader, writer) -> None:
        await self.each_request(reader, writer, lambda _: OK)

    async def hang(self, reader, writer) -> None:
        if await read_request(reader) is not None:
            self.requests += 1
            while await reader.read(4096):
                pass

    async def slow_accept(self, reader, writer) -> None:
        await asyncio.sleep(MAX_SECONDS)

    async def trickle(self, reader, writer) -> None:
        if await read_request(reader) is None:
            return
        self.requests += 1
        for byte in OK:
            writer.write(bytes((byte,)))
            await writer.drain()
            await asyncio.sleep(TRICKLE_S)

    async def late(self, reader, writer) -> None:
        if await read_request(reader) is None:
            return
        self.requests += 1
        await asyncio.sleep(LATE_S)
        writer.write(OK)
        await writer.drain()

    async def huge_head(self, reader, writer) -> None:
        if await read_request(reader) is not None:
            self.requests += 1
            await flood(writer, b"HTTP/1.1 200 OK\r\nX-Endless: ", b"a")

    async def huge_body(self, reader, writer) -> None:
        if await read_request(reader) is not None:
            self.requests += 1
            await flood(writer, b"HTTP/1.1 200 OK\r\nContent-Length: 10737418240\r\n\r\n", b"x")

    async def many_headers(self, reader, writer) -> None:
        head = "HTTP/1.1 200 OK\r\n" + "".join(f"X-{i}: y\r\n" for i in range(5000)) + "Content-Length: 0\r\n\r\n"
        await self.each_request(reader, writer, lambda _: head.encode())

    async def reset(self, reader, writer) -> None:
        if await read_request(reader) is not None:
            self.requests += 1
            writer.transport.abort()

    async def loop301(self, reader, writer) -> None:
        where = f"Location: http://127.0.0.1:{self.port}/again\r\n"
        await self.each_request(reader, writer, lambda _: answer("301 Moved", where))

    async def junk(self, reader, writer) -> None:
        self.requests += 1
        writer.write(JUNK)
        await writer.drain()
        await asyncio.sleep(0.05)

    async def busy(self, reader, writer) -> None:
        await self.each_request(reader, writer, lambda _: answer("429 Slow", "Retry-After: 1\r\n"))

    async def echo(self, reader, writer) -> None:
        await self.each_request(reader, writer, lambda request: answer("500 Echo", body=request[:4096]))


MODES = {
    name: getattr(Sink, name)
    for name in (
        "ok", "hang", "trickle", "huge_head", "huge_body", "many_headers", "reset",
        "loop301", "junk", "slow_accept", "late", "busy", "echo",
    )
}


def quiet(loop: asyncio.AbstractEventLoop, context: dict) -> None:
    """A peer that resets a connection being closed is what these sinks are for."""
    if not isinstance(context.get("exception"), ConnectionError):
        loop.default_exception_handler(context)


async def serve(modes: list[str]) -> None:
    asyncio.get_running_loop().set_exception_handler(quiet)
    sinks = {mode: Sink(mode) for mode in modes}
    ports = {mode: await sink.start() for mode, sink in sinks.items()}
    print(json.dumps({"ports": ports}), flush=True)
    # A thread, so that it works on Windows as on Linux.
    await asyncio.get_running_loop().run_in_executor(None, sys.stdin.read)
    print(json.dumps({"counts": {mode: sink.counts() for mode, sink in sinks.items()}}), flush=True)
    for sink in sinks.values():
        await sink.stop()


if __name__ == "__main__":
    asyncio.run(serve(sys.argv[1:] or list(MODES)))
