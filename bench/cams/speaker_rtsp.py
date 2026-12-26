"""RTSP framing and authentication for the speaker camera fixture.

Just enough RTSP/1.0 (RFC 2326): an incremental parser for a connection that
mixes requests and interleaved binary frames (`$` channel length payload),
response formatting, and Basic and Digest (RFC 2617, MD5) server-side checks.
Every buffer is bounded: a peer that sends a header without an end or a frame
longer than 64 KiB is cut.
"""

from __future__ import annotations

import base64
import hashlib
import secrets
from dataclasses import dataclass, field

MAX_HEADER = 16 * 1024
MAX_BODY = 64 * 1024
MAX_FRAME = 65535

REASONS = {
    200: "OK", 400: "Bad Request", 401: "Unauthorized", 404: "Not Found", 405: "Method Not Allowed",
    453: "Not Enough Bandwidth", 454: "Session Not Found", 455: "Method Not Valid in This State",
    459: "Aggregate Operation Not Allowed", 461: "Unsupported Transport", 501: "Not Implemented",
    551: "Option not supported",
}


class ProtocolError(Exception):
    """The peer broke the framing: the connection is closed."""


@dataclass
class Request:
    method: str
    url: str
    headers: dict[str, str]  # keys lower-cased
    body: bytes = b""

    @property
    def cseq(self) -> str:
        return self.headers.get("cseq", "0")


@dataclass
class Parser:
    """Feed it bytes, get requests and interleaved frames back in order."""

    buf: bytearray = field(default_factory=bytearray)

    def feed(self, data: bytes) -> list[tuple]:
        """A list of `("request", Request)` and `("frame", channel, payload)`."""
        self.buf += data
        out: list[tuple] = []
        while self.buf:
            if self.buf[0] == 0x24:  # '$'
                if len(self.buf) < 4:
                    break
                length = (self.buf[2] << 8) | self.buf[3]
                if len(self.buf) < 4 + length:
                    break
                out.append(("frame", self.buf[1], bytes(self.buf[4 : 4 + length])))
                del self.buf[: 4 + length]
                continue
            end = self.buf.find(b"\r\n\r\n")
            if end < 0:
                if len(self.buf) > MAX_HEADER:
                    raise ProtocolError("header too long")
                break
            if end > MAX_HEADER:
                raise ProtocolError("header too long")
            head = bytes(self.buf[:end]).decode("latin-1")
            lines = head.split("\r\n")
            parts = lines[0].split(" ")
            if len(parts) != 3 or not parts[2].startswith("RTSP/"):
                raise ProtocolError(f"bad request line {lines[0][:60]!r}")
            headers: dict[str, str] = {}
            for line in lines[1:]:
                name, sep, value = line.partition(":")
                if not sep:
                    raise ProtocolError("bad header line")
                headers[name.strip().lower()] = value.strip()
            try:
                length = int(headers.get("content-length", "0"))
            except ValueError as err:
                raise ProtocolError("bad content-length") from err
            if not 0 <= length <= MAX_BODY:
                raise ProtocolError("body too long")
            if len(self.buf) < end + 4 + length:
                break
            body = bytes(self.buf[end + 4 : end + 4 + length])
            del self.buf[: end + 4 + length]
            out.append(("request", Request(parts[0], parts[1], headers, body)))
        return out


def frame(channel: int, payload: bytes) -> bytes:
    """An interleaved frame."""
    return bytes((0x24, channel)) + len(payload).to_bytes(2, "big") + payload


def response(status: int, cseq: str, headers: list[tuple[str, str]] | None = None, body: str | bytes = b"") -> bytes:
    """A response; `Content-Length` is added when there is a body."""
    raw = body.encode("utf-8") if isinstance(body, str) else body
    lines = [f"RTSP/1.0 {status} {REASONS.get(status, 'Status')}", f"CSeq: {cseq}", "Server: oxrtc-speaker-fixture"]
    for name, value in headers or []:
        lines.append(f"{name}: {value}")
    if raw:
        lines.append(f"Content-Length: {len(raw)}")
    return ("\r\n".join(lines) + "\r\n\r\n").encode("latin-1") + raw


def parse_auth_params(text: str) -> dict[str, str]:
    """`username="a", realm="b", nc=00000001` to a dict (quoted values may hold commas)."""
    out: dict[str, str] = {}
    i = 0
    while i < len(text):
        while i < len(text) and text[i] in " ,":
            i += 1
        j = text.find("=", i)
        if j < 0:
            break
        key = text[i:j].strip().lower()
        i = j + 1
        if i < len(text) and text[i] == '"':
            k = text.find('"', i + 1)
            k = len(text) if k < 0 else k
            out[key] = text[i + 1 : k]
            i = k + 1
        else:
            k = text.find(",", i)
            k = len(text) if k < 0 else k
            out[key] = text[i:k].strip()
            i = k
    return out


def _md5(text: str) -> str:
    return hashlib.md5(text.encode("utf-8"), usedforsecurity=False).hexdigest()  # noqa: S324 - RFC 2617's digest


def digest_response(user: str, password: str, realm: str, nonce: str, method: str, uri: str,
                    qop: str | None = None, nc: str = "00000001", cnonce: str = "") -> str:
    ha1 = _md5(f"{user}:{realm}:{password}")
    ha2 = _md5(f"{method}:{uri}")
    if qop:
        return _md5(f"{ha1}:{nonce}:{nc}:{cnonce}:{qop}:{ha2}")
    return _md5(f"{ha1}:{nonce}:{ha2}")


@dataclass
class Authenticator:
    """The camera's credential check: `basic`, `digest` or `both` (two challenges in one 401)."""

    user: str
    password: str
    scheme: str = "digest"
    realm: str = "oxrtc-speaker"
    qop: bool = True
    nonces: list[str] = field(default_factory=list)  # the last 64 issued

    def challenges(self) -> list[tuple[str, str]]:
        out = []
        if self.scheme in ("digest", "both"):
            nonce = secrets.token_hex(16)
            self.nonces = [*self.nonces[-63:], nonce]
            qop = ', qop="auth"' if self.qop else ""
            out.append(("WWW-Authenticate", f'Digest realm="{self.realm}", nonce="{nonce}"{qop}'))
        if self.scheme in ("basic", "both"):
            out.append(("WWW-Authenticate", f'Basic realm="{self.realm}"'))
        return out

    def check(self, request: Request) -> bool:
        header = request.headers.get("authorization", "")
        scheme, _, rest = header.partition(" ")
        scheme = scheme.lower()
        if scheme == "basic" and self.scheme in ("basic", "both"):
            try:
                user, _, password = base64.b64decode(rest.strip(), validate=True).decode("utf-8").partition(":")
            except (ValueError, UnicodeDecodeError):
                return False
            return secrets.compare_digest(user, self.user) and secrets.compare_digest(password, self.password)
        if scheme == "digest" and self.scheme in ("digest", "both"):
            p = parse_auth_params(rest)
            if p.get("username") != self.user or p.get("realm") != self.realm or p.get("nonce") not in self.nonces:
                return False
            qop = p.get("qop")
            if self.qop and qop != "auth":
                return False
            want = digest_response(self.user, self.password, self.realm, p["nonce"], request.method, p.get("uri", ""),
                                   qop, p.get("nc", ""), p.get("cnonce", ""))
            return secrets.compare_digest(want, p.get("response", ""))
        return False
