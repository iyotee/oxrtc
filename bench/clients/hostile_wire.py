"""The bytes of X01's misbehaving clients, and the parsers of what a server answers: no socket here.

Every builder makes a request that is well formed and only too big (or never finished): a header that is
one long value, an RTSP request with one long header, a WHEP offer whose SDP carries many attribute lines, a
WebSocket message that is one long JSON text. Nothing is crafted against a particular server's code.
"""

from __future__ import annotations

import base64
import random
import struct

#: A request the harness builds is never larger than this (X01 asks for 1 MiB).
MAX_PAYLOAD = 4 * 1024 * 1024
LINE = 1000  # one attribute line of the padded SDP, in bytes


def check_size(size: int) -> int:
    if not isinstance(size, int) or not 1 <= size <= MAX_PAYLOAD:
        raise ValueError(f"a payload is 1..{MAX_PAYLOAD} bytes, not {size!r}")
    return size


def http_request(method: str, target: str, host: str, port: int, headers: dict[str, str] | None = None,
                 body: bytes = b"") -> bytes:
    lines = [f"{method} {target} HTTP/1.1", f"Host: {host}:{port}"]
    lines += [f"{k}: {v}" for k, v in (headers or {}).items()]
    if body or method in ("POST", "PUT", "PATCH"):
        lines.append(f"Content-Length: {len(body)}")
    return ("\r\n".join(lines) + "\r\n\r\n").encode("latin-1") + body


def padded_http_header(target: str, host: str, port: int, size: int, headers: dict[str, str] | None = None) -> bytes:
    """A GET whose one header, X-Padding, is `size` bytes long."""
    return http_request("GET", target, host, port, {**(headers or {}), "X-Padding": "a" * check_size(size)})


def rtsp_request(method: str, url: str, cseq: int, headers: dict[str, str] | None = None) -> bytes:
    lines = [f"{method} {url} RTSP/1.0", f"CSeq: {cseq}", "User-Agent: oxrtc-bench"]
    lines += [f"{k}: {v}" for k, v in (headers or {}).items()]
    return ("\r\n".join(lines) + "\r\n\r\n").encode("latin-1")


def padded_rtsp(method: str, url: str, size: int, headers: dict[str, str] | None = None) -> bytes:
    """An RTSP request whose one header, X-Padding, is `size` bytes long."""
    return rtsp_request(method, url, 1, {**(headers or {}), "X-Padding": "a" * check_size(size)})


def whep_offer(rng: random.Random, size: int = 0) -> str:
    """A browser-shaped WHEP offer (one H.264 video line, receive only), padded with attribute lines to `size` bytes.

    The ICE credentials and the fingerprint are random, so every offer is another peer to the server.
    """
    fingerprint = ":".join(f"{rng.randrange(256):02X}" for _ in range(32))
    ufrag = "".join(rng.choice("abcdefghijklmnopqrstuvwxyz0123456789") for _ in range(8))
    pwd = "".join(rng.choice("abcdefghijklmnopqrstuvwxyz0123456789") for _ in range(24))
    lines = [
        "v=0", "o=- 4611731400430051336 2 IN IP4 127.0.0.1", "s=-", "t=0 0", "a=group:BUNDLE 0",
        "a=msid-semantic: WMS", "m=video 9 UDP/TLS/RTP/SAVPF 96", "c=IN IP4 0.0.0.0", "a=rtcp:9 IN IP4 0.0.0.0",
        f"a=ice-ufrag:{ufrag}", f"a=ice-pwd:{pwd}", "a=ice-options:trickle", f"a=fingerprint:sha-256 {fingerprint}",
        "a=setup:actpass", "a=mid:0", "a=recvonly", "a=rtcp-mux", "a=rtpmap:96 H264/90000", "a=rtcp-fb:96 nack",
        "a=rtcp-fb:96 nack pli",
        "a=fmtp:96 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f",
    ]
    text = "\r\n".join(lines) + "\r\n"
    n = 0
    while size and len(text) < check_size(size):
        n += 1
        tag = f"a=x-pad{n}:"
        text += tag + "p" * (LINE - len(tag) - 2) + "\r\n"
    return text


def mask_payload(data: bytes, key: bytes) -> bytes:
    if len(key) != 4:
        raise ValueError("a WebSocket masking key is 4 bytes")
    n = len(data)
    if not n:
        return b""
    full = (key * (n // 4 + 1))[:n]
    return (int.from_bytes(data, "big") ^ int.from_bytes(full, "big")).to_bytes(n, "big")


def ws_upgrade(target: str, host: str, port: int, key: bytes, headers: dict[str, str] | None = None) -> bytes:
    return http_request("GET", target, host, port, {
        "Upgrade": "websocket", "Connection": "Upgrade", "Sec-WebSocket-Key": base64.b64encode(key).decode(),
        "Sec-WebSocket-Version": "13", "Origin": f"http://{host}:{port}", **(headers or {})})


def ws_frame(payload: bytes, key: bytes, opcode: int = 1) -> bytes:
    """One masked, unfragmented client frame."""
    n = len(payload)
    head = bytes([0x80 | opcode])
    if n < 126:
        head += bytes([0x80 | n])
    elif n < 65536:
        head += bytes([0x80 | 126]) + struct.pack(">H", n)
    else:
        head += bytes([0x80 | 127]) + struct.pack(">Q", n)
    return head + key + mask_payload(payload, key)


def ws_text_message(size: int) -> bytes:
    """A JSON text of `size` bytes: {"type":"x-pad","value":"aaa..."}."""
    head, tail = b'{"type":"x-pad","value":"', b'"}'
    return head + b"a" * max(0, check_size(size) - len(head) - len(tail)) + tail


def parse_ws_frames(data: bytes) -> list[tuple[int, bytes]]:
    """The complete, unmasked server frames at the start of `data`: (opcode, payload); a partial one ends the list."""
    out, pos = [], 0
    while pos + 2 <= len(data):
        opcode, n = data[pos] & 0x0F, data[pos + 1] & 0x7F
        start = pos + 2
        if n == 126:
            if start + 2 > len(data):
                break
            n, start = struct.unpack(">H", data[start:start + 2])[0], start + 2
        elif n == 127:
            if start + 8 > len(data):
                break
            n, start = struct.unpack(">Q", data[start:start + 8])[0], start + 8
        if start + n > len(data):
            break
        out.append((opcode, data[start:start + n]))
        pos = start + n
    return out


def close_code(payload: bytes) -> int | None:
    return struct.unpack(">H", payload[:2])[0] if len(payload) >= 2 else None


def status_of(data: bytes) -> int | None:
    """The status of an HTTP or RTSP response that starts `data`, None when it is neither."""
    line = data.split(b"\r\n", 1)[0].decode("latin-1", "replace")
    parts = line.split(" ", 2)
    if len(parts) >= 2 and parts[0].startswith(("HTTP/", "RTSP/")) and parts[1].isdigit():
        return int(parts[1])
    return None
