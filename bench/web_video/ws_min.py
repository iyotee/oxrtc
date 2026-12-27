"""A minimal WebSocket client (RFC 6455, no extensions) for go2rtc's `/api/ws`: text out, text and binary in.

No dependency: the bench has no WebSocket package and the measurement needs a dozen lines of it.
"""

from __future__ import annotations

import base64
import os
import socket
import struct
import time
from urllib.parse import urlparse


class WebSocket:
    def __init__(self, url: str, timeout: float = 5.0) -> None:
        parsed = urlparse(url)
        self.sock = socket.create_connection((parsed.hostname, parsed.port or 80), timeout=timeout)
        key = base64.b64encode(os.urandom(16)).decode()
        path = parsed.path + (f"?{parsed.query}" if parsed.query else "")
        self.sock.sendall(
            (f"GET {path} HTTP/1.1\r\nHost: {parsed.hostname}:{parsed.port}\r\nUpgrade: websocket\r\n"
             f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
             f"Origin: http://{parsed.hostname}:{parsed.port}\r\n\r\n").encode()
        )
        head = b""
        while b"\r\n\r\n" not in head:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise ConnectionError("closed during the handshake")
            head += chunk
        header, _, self.pending = head.partition(b"\r\n\r\n")
        self.status_line = header.split(b"\r\n", 1)[0].decode("latin-1")
        if " 101 " not in self.status_line:
            raise ConnectionError(self.status_line)

    def send_text(self, text: str) -> None:
        data = text.encode()
        mask = os.urandom(4)
        head = bytes([0x81])
        if len(data) < 126:
            head += bytes([0x80 | len(data)])
        elif len(data) < 65536:
            head += bytes([0x80 | 126]) + struct.pack(">H", len(data))
        else:
            head += bytes([0x80 | 127]) + struct.pack(">Q", len(data))
        self.sock.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def _read(self, n: int) -> bytes:
        while len(self.pending) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ConnectionError("closed")
            self.pending += chunk
        out, self.pending = self.pending[:n], self.pending[n:]
        return out

    def recv(self) -> tuple[str, bytes]:
        """The next data message: ('text' | 'binary' | 'close', payload)."""
        message = b""
        kind = ""
        while True:
            b0, b1 = self._read(2)
            opcode, length = b0 & 0x0F, b1 & 0x7F
            if length == 126:
                length = struct.unpack(">H", self._read(2))[0]
            elif length == 127:
                length = struct.unpack(">Q", self._read(8))[0]
            payload = self._read(length)
            if opcode == 8:
                return "close", payload
            if opcode in (9, 10):
                continue
            if opcode in (1, 2):
                kind = "text" if opcode == 1 else "binary"
            message += payload
            if b0 & 0x80:
                return kind, message

    def messages(self, seconds: float) -> list[tuple[str, bytes, float]]:
        """Every message received within `seconds`: (kind, payload, seconds since the call)."""
        out: list[tuple[str, bytes, float]] = []
        start = time.monotonic()
        while time.monotonic() - start < seconds:
            self.sock.settimeout(max(0.1, seconds - (time.monotonic() - start)))
            try:
                kind, payload = self.recv()
            except (TimeoutError, OSError, ConnectionError):
                break
            out.append((kind, payload, time.monotonic() - start))
            if kind == "close":
                break
        return out

    def close(self) -> None:
        self.sock.close()
