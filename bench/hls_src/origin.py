"""An HLS origin the bench controls: a directory, a live window over a VOD fixture or a proxy, with faults on demand.

    python bench/hls_src/origin.py serve DIR [--port 0] [--tls] [--live PLAYLIST --window 6]

Every request is one JSON line in `Origin.log` (and in the file `log_path` names): the time since start, the
method, path, query, status, the bytes sent, the client port (one port = one connection) and the request's headers.
The count of requests a second is a measurement of a client, so the origin never answers for free: it logs first.

What it can do, each one a switch of a test or a matrix cell and nothing a real origin must do:

  files         Range (single ranges, 206, 416), ETag and Last-Modified with their conditional requests, gzip of
                playlists on request, keep-alive (HTTP/1.1), content types right or wrong (`types`)
  live          `Replay`: a VOD playlist shown as a live one, a window of N segments sliding in real time
                (replay.py); `restart_after` sends the window back to sequence 0, `freeze` repeats one playlist
  rules         `Rule`: per path (glob) a delay, a status, a truncated body, an endless one, a throttled one, a
                dropped connection, a redirect, a cookie, a required query token, Basic or Digest authentication,
                active only inside a window of the origin's life or for the first N requests
  proxy         `upstream`: forward every request to another HTTP server and log it (the request log of a server
                that has none: MediaMTX's LL-HLS origin)
  tls           a self-signed certificate; the ALPN protocol the client offered is in the log (`alpn`)
"""

from __future__ import annotations

import argparse
import fnmatch
import gzip
import hashlib
import http.client
import json
import os
import socket
import ssl
import sys
import threading
import time
from dataclasses import dataclass, field
from email.utils import formatdate, parsedate_to_datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

TYPES = {".m3u8": "application/vnd.apple.mpegurl", ".ts": "video/mp2t", ".m4s": "video/iso.segment", ".mp4": "video/mp4",
         ".aac": "audio/aac", ".mp3": "audio/mpeg", ".key": "application/octet-stream", ".vtt": "text/vtt"}
WRONG = "application/octet-stream"
REALM = "hls-origin"


@dataclass
class Rule:
    """A fault or a requirement on the paths that match `match` (fnmatch on the path, without the query)."""

    match: str
    delay: float = 0.0  # seconds held before the answer
    status: int | None = None  # answer this status with a short body instead of the file
    truncate: int | None = None  # declare the full length, send this many bytes, close
    endless: int | None = None  # declare this many bytes (a 10 GB body) and send zeros until the client leaves
    slow_bps: int | None = None  # send the body at this many bytes a second
    drop: bool = False  # close the connection without an answer
    redirect: str | None = None  # 302 to this URL
    cookie: str | None = None  # Set-Cookie: <this>
    token: str | None = None  # the query must carry token=<this>, else 403
    auth: tuple[str, str, str] | None = None  # ("basic" | "digest", user, password)
    content_type: str | None = None
    body: bytes | None = None  # replaces the file
    start: float = 0.0  # active from this second of the origin's life ...
    end: float | None = None  # ... until this one
    times: int | None = None  # at most this many requests are affected
    hits: int = 0

    def applies(self, path: str, age: float) -> bool:
        if not fnmatch.fnmatch(path, self.match) or age < self.start or (self.end is not None and age >= self.end):
            return False
        return self.times is None or self.hits < self.times


@dataclass
class Origin:
    """The server. `root` is the directory served; `replays` maps a path prefix to a `Replay`."""

    root: Path | None = None
    rules: list[Rule] = field(default_factory=list)
    replays: dict[str, object] = field(default_factory=dict)
    upstream: str | None = None
    aliases: dict[str, str] = field(default_factory=dict)  # a path answered as another (a playlist URL without .m3u8)
    types: str = "right"  # right | wrong (every file octet-stream) | none (no Content-Type at all)
    gzip_playlists: bool = True
    keepalive: bool = True
    tls: bool = False
    alpn: tuple[str, ...] = ("http/1.1",)
    log_path: Path | None = None
    host: str = "127.0.0.1"
    port: int = 0
    log: list[dict] = field(default_factory=list)

    def __post_init__(self) -> None:
        self._lock = threading.Lock()
        self._nonces: set[str] = set()
        self._server: ThreadingHTTPServer | None = None
        self._t0 = time.monotonic()

    # --- lifecycle -------------------------------------------------------------------------------------

    def start(self) -> "Origin":
        origin = self
        if self.tls:
            self._context = _tls_context(self.alpn)

        class Handler(_Handler):
            owner = origin

        class Server(ThreadingHTTPServer):
            def get_request(self):  # noqa: ANN202 - a TLS handshake that fails is still a client that came
                conn, addr = super().get_request()
                if origin.tls:
                    try:
                        conn.settimeout(2)
                        peek = conn.recv(2048, socket.MSG_PEEK)
                        conn.settimeout(None)
                        hello = client_hello(peek)
                        conn = origin._context.wrap_socket(conn, server_side=True, do_handshake_on_connect=False)
                        origin.record({"t": round(origin.age(), 4), "method": "TLS", "path": "", "query": "", "status": 0, "bytes": 0,
                                       "client": addr[1], "headers": {}, **hello})
                    except OSError:
                        pass
                return conn, addr

            def handle_error(self, request, client_address) -> None:  # noqa: ANN001 - a refused handshake is a result, not a crash
                pass

        self._server = Server((self.host, self.port), Handler)
        self._server.daemon_threads = True
        self._server.request_queue_size = 128
        self.port = self._server.server_address[1]
        self._t0 = time.monotonic()
        threading.Thread(target=self._server.serve_forever, daemon=True, name="origin").start()
        return self

    def stop(self) -> None:
        if self._server:
            self._server.shutdown()
            self._server.server_close()
            self._server = None

    @property
    def url(self) -> str:
        return f"{'https' if self.tls else 'http'}://{self.host}:{self.port}"

    def restart_clock(self) -> None:
        """Age zero is now and the log is empty: the cell's clock starts when its reader connects."""
        with self._lock:
            self._t0 = time.monotonic()
            self.log.clear()
            for rule in self.rules:
                rule.hits = 0

    def age(self) -> float:
        return time.monotonic() - self._t0

    def record(self, entry: dict) -> None:
        with self._lock:
            self.log.append(entry)
            if self.log_path:
                with open(self.log_path, "a", encoding="utf-8") as out:
                    out.write(json.dumps(entry) + "\n")

    def wait_for(self, count: int, timeout: float = 5.0) -> list[dict]:
        """The log once it holds `count` entries (an entry is written after its answer is sent)."""
        end = time.monotonic() + timeout
        while len(self.log) < count and time.monotonic() < end:
            time.sleep(0.01)
        return self.log

    def requests(self, pattern: str = "*") -> list[dict]:
        with self._lock:
            return [e for e in self.log if fnmatch.fnmatch(e["path"], pattern)]

    def rule_for(self, path: str) -> Rule | None:
        for rule in self.rules:
            if rule.applies(path, self.age()):
                rule.hits += 1
                return rule
        return None

    def nonce(self) -> str:
        value = hashlib.md5(os.urandom(16)).hexdigest()  # noqa: S324 - a challenge, not a secret
        self._nonces.add(value)
        return value


def client_hello(data: bytes) -> dict:
    """The server name and the ALPN protocols a TLS ClientHello offers (what a handshake that fails still tells)."""
    out: dict = {"alpn_offered": [], "sni": None}
    try:
        if data[0] != 22 or data[5] != 1:
            return out
        at = 5 + 4 + 2 + 32  # record header, handshake header, version, random
        at += 1 + data[at]  # session id
        at += 2 + int.from_bytes(data[at:at + 2], "big")  # cipher suites
        at += 1 + data[at]  # compression methods
        end = at + 2 + int.from_bytes(data[at:at + 2], "big")
        at += 2
        while at + 4 <= min(end, len(data)):
            kind, size = int.from_bytes(data[at:at + 2], "big"), int.from_bytes(data[at + 2:at + 4], "big")
            body = data[at + 4:at + 4 + size]
            if kind == 16:  # application_layer_protocol_negotiation
                pos = 2
                while pos < len(body):
                    out["alpn_offered"].append(body[pos + 1:pos + 1 + body[pos]].decode("ascii", "replace"))
                    pos += 1 + body[pos]
            elif kind == 0 and len(body) > 5:
                out["sni"] = body[5:5 + int.from_bytes(body[3:5], "big")].decode("ascii", "replace")
            at += 4 + size
    except IndexError:
        pass
    return out


def _tls_context(alpn: tuple[str, ...]) -> ssl.SSLContext:
    import datetime

    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    from cryptography.x509.oid import NameOID

    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "127.0.0.1")])
    now = datetime.datetime.now(datetime.timezone.utc)
    cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
            .serial_number(x509.random_serial_number()).not_valid_before(now - datetime.timedelta(minutes=1))
            .not_valid_after(now + datetime.timedelta(days=2))
            .add_extension(x509.SubjectAlternativeName([x509.DNSName("localhost"), x509.IPAddress(__import__("ipaddress").ip_address("127.0.0.1"))]), False)
            .sign(key, hashes.SHA256()))
    folder = Path(os.environ.get("TEMP", ".")) / f"hls-origin-{os.getpid()}"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "c.pem").write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    (folder / "k.pem").write_bytes(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(folder / "c.pem", folder / "k.pem")
    context.set_alpn_protocols(list(alpn))
    return context


def parse_range(header: str, size: int) -> tuple[int, int] | None:
    """The (first, last) byte of a single `bytes=` range of a body of `size` bytes; None when it cannot be met."""
    if not header.startswith("bytes=") or "," in header or size <= 0:
        return None
    first, _, last = header[6:].partition("-")
    try:
        if first == "":
            n = int(last)
            return (max(size - n, 0), size - 1) if n > 0 else None
        a = int(first)
        b = min(int(last), size - 1) if last else size - 1
    except ValueError:
        return None
    return (a, b) if a <= b and a < size else None


def digest_ok(header: str, method: str, user: str, password: str, nonces: set[str]) -> bool:
    """Verifies an RFC 7616 Digest answer (MD5, qop=auth or none) against `user` and `password`."""
    fields = {}
    for part in header[7:].split(","):
        key, _, value = part.strip().partition("=")
        fields[key] = value.strip('"')
    if fields.get("username") != user or fields.get("nonce") not in nonces or fields.get("realm") != REALM:
        return False
    md5 = lambda text: hashlib.md5(text.encode()).hexdigest()  # noqa: E731, S324
    ha1, ha2 = md5(f"{user}:{REALM}:{password}"), md5(f"{method}:{fields.get('uri', '')}")
    if fields.get("qop") == "auth":
        want = md5(f"{ha1}:{fields['nonce']}:{fields.get('nc', '')}:{fields.get('cnonce', '')}:auth:{ha2}")
    else:
        want = md5(f"{ha1}:{fields['nonce']}:{ha2}")
    return fields.get("response") == want


class _Handler(BaseHTTPRequestHandler):
    owner: Origin
    server_version = "hls-origin"

    def setup(self) -> None:
        self.protocol_version = "HTTP/1.1" if self.owner.keepalive else "HTTP/1.0"
        super().setup()

    def address_string(self) -> str:  # no reverse DNS
        return self.client_address[0]

    def log_message(self, *args) -> None:  # noqa: ANN002 - the request log is ours
        pass

    def do_GET(self) -> None:  # noqa: N802
        self._serve(head=False)

    def do_HEAD(self) -> None:  # noqa: N802
        self._serve(head=True)

    def _entry(self, status: int, sent: int, **extra) -> None:  # noqa: ANN003
        parts = urlsplit(self.path)
        entry = {"t": round(self.owner.age(), 4), "method": self.command, "path": parts.path, "query": parts.query,
                 "status": status, "bytes": sent, "client": self.client_address[1],
                 "headers": {k.lower(): v for k, v in self.headers.items()}, **extra}
        if self.owner.tls:
            entry["alpn"] = self.connection.selected_alpn_protocol()
        self.owner.record(entry)

    # --- the answer ------------------------------------------------------------------------------------

    def _serve(self, head: bool) -> None:
        owner, parts = self.owner, urlsplit(self.path)
        path = owner.aliases.get(parts.path, parts.path)
        try:
            rule = owner.rule_for(path)
            if rule and rule.delay:
                time.sleep(rule.delay)
            if rule and rule.drop:
                self._entry(0, 0, fault="drop")
                self.close_connection = True
                self.connection.close()
                return
            if rule and self._refuse(rule, parts):
                return
            if owner.upstream:
                return self._proxy(head)
            data, kind, stamp = self._content(path)
            if rule and rule.body is not None:
                data, kind = rule.body, kind or "application/octet-stream"
            if data is None and not (rule and rule.endless):
                return self._status(404, b"not found\n")
            if rule and rule.status:
                return self._status(rule.status, b"injected\n", rule)
            self._send(data or b"", kind, stamp, rule, head)
        except (ConnectionError, TimeoutError, ssl.SSLError):
            self.close_connection = True

    def _refuse(self, rule: Rule, parts) -> bool:  # noqa: ANN001
        if rule.redirect:
            self.send_response(302)
            self.send_header("Location", rule.redirect)
            self.send_header("Content-Length", "0")
            self.end_headers()
            self._entry(302, 0, fault="redirect")
            return True
        if rule.token is not None and parse_qs(parts.query).get("token") != [rule.token]:
            self._status(403, b"token\n", rule)
            return True
        if rule.auth:
            scheme, user, password = rule.auth
            given = self.headers.get("Authorization", "")
            if scheme == "basic":
                import base64

                ok = given == "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()
                challenge = f'Basic realm="{REALM}"'
            else:
                ok = given.startswith("Digest ") and digest_ok(given, self.command, user, password, self.owner._nonces)
                challenge = f'Digest realm="{REALM}", qop="auth", nonce="{self.owner.nonce()}", algorithm=MD5'
            if not ok:
                self._status(401, b"auth\n", rule, extra={"WWW-Authenticate": challenge})
                return True
        return False

    def _status(self, code: int, body: bytes, rule: Rule | None = None, extra: dict | None = None) -> None:
        self.send_response(code)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        for key, value in (extra or {}).items():
            self.send_header(key, value)
        if rule and rule.cookie:
            self.send_header("Set-Cookie", rule.cookie)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)
        self._entry(code, len(body))

    def _content(self, path: str) -> tuple[bytes | None, str, float]:
        """(body, content type, mtime) of `path`: a replay's playlist, else a file; (None, ...) if there is none."""
        for prefix, replay in self.owner.replays.items():
            if path.startswith(prefix):
                name = path[len(prefix):]
                if replay.owns(name):
                    return replay.playlist(name, self.owner.age()).encode(), TYPES[".m3u8"], 0.0
                return self._file(replay.root, name)
        return self._file(self.owner.root, path) if self.owner.root else (None, "", 0.0)

    @staticmethod
    def _file(root: Path, name: str) -> tuple[bytes | None, str, float]:
        target = (root / name.lstrip("/")).resolve()
        if root.resolve() not in target.parents or not target.is_file():
            return None, "", 0.0
        return target.read_bytes(), TYPES.get(target.suffix.lower(), "application/octet-stream"), target.stat().st_mtime

    def _send(self, data: bytes, kind: str, stamp: float, rule: Rule | None, head: bool) -> None:
        owner = self.owner
        kind = (rule.content_type if rule and rule.content_type else kind)
        if owner.types == "wrong":
            kind = WRONG
        etag = '"' + hashlib.sha1(data + str(stamp).encode()).hexdigest()[:20] + '"'  # noqa: S324
        accept = self.headers.get("Accept-Encoding", "")
        zipped = owner.gzip_playlists and "gzip" in accept and kind.startswith(("application/vnd.apple", "text/")) and len(data) > 100
        if zipped:
            data = gzip.compress(data, 1)
        status, first, last = 200, 0, len(data) - 1
        if self.headers.get("If-None-Match") == etag:
            status = 304
        elif stamp and self.headers.get("If-Modified-Since"):
            try:
                if parsedate_to_datetime(self.headers["If-Modified-Since"]).timestamp() >= int(stamp):
                    status = 304
            except (TypeError, ValueError):
                pass
        if status == 200 and self.headers.get("Range") and not zipped:
            span = parse_range(self.headers["Range"], len(data))
            if span is None:
                self.send_response(416)
                self.send_header("Content-Range", f"bytes */{len(data)}")
                self.send_header("Content-Length", "0")
                self.end_headers()
                return self._entry(416, 0)
            status, (first, last) = 206, span
        total = len(data)
        body = data[first:last + 1] if status != 304 else b""
        declared = rule.endless if rule and rule.endless else total
        self.send_response(status)
        if kind and owner.types != "none":
            self.send_header("Content-Type", kind)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("ETag", etag)
        if stamp:
            self.send_header("Last-Modified", formatdate(stamp, usegmt=True))
        if zipped:
            self.send_header("Content-Encoding", "gzip")
        if status == 206:
            self.send_header("Content-Range", f"bytes {first}-{last}/{total}")
        if rule and rule.cookie:
            self.send_header("Set-Cookie", rule.cookie)
        self.send_header("Content-Length", str(declared if status == 200 else len(body)))
        self.end_headers()
        sent = 0
        if not head and status != 304:
            sent = self._body(body, rule)
        self._entry(status, sent, gzip=zipped, **({"fault": "truncate"} if rule and rule.truncate is not None else {}))

    def _body(self, body: bytes, rule: Rule | None) -> int:
        sent = 0
        try:
            if rule and rule.endless:
                chunk = b"\0" * 65536
                for _ in range(rule.endless // len(chunk) + 1):
                    self.wfile.write(chunk)
                    sent += len(chunk)
                    if rule.slow_bps:
                        time.sleep(len(chunk) / rule.slow_bps)
                return sent
            if rule and rule.truncate is not None:
                self.wfile.write(body[:rule.truncate])
                self.wfile.flush()
                self.close_connection = True
                return min(rule.truncate, len(body))
            step = max(rule.slow_bps // 10, 1) if rule and rule.slow_bps else len(body) or 1
            for i in range(0, len(body), step):
                self.wfile.write(body[i:i + step])
                sent += len(body[i:i + step])
                if rule and rule.slow_bps:
                    time.sleep(0.1)
        except (ConnectionError, TimeoutError, ssl.SSLError):
            self.close_connection = True
        return sent

    def _proxy(self, head: bool) -> None:
        upstream = urlsplit(self.owner.upstream or "")
        conn = http.client.HTTPConnection(upstream.hostname, upstream.port, timeout=60)
        sent = 0
        try:
            conn.request(self.command, self.path, headers={k: v for k, v in self.headers.items() if k.lower() not in ("host", "connection")})
            answer = conn.getresponse()
            self.send_response(answer.status)
            skip = ("transfer-encoding", "connection", "server", "date")
            chunked = answer.getheader("transfer-encoding", "").lower() == "chunked"
            for key, value in answer.getheaders():
                if key.lower() not in skip:
                    self.send_header(key, value)
            body = b"" if head else answer.read()
            if chunked:
                self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if not head:
                self.wfile.write(body)
                sent = len(body)
            self._entry(answer.status, sent, proxied=True)
        except (OSError, http.client.HTTPException):
            self._entry(502, 0, proxied=True)
            self.close_connection = True
        finally:
            conn.close()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="cmd", required=True)
    serve = sub.add_parser("serve")
    serve.add_argument("root", type=Path)
    serve.add_argument("--port", type=int, default=0)
    serve.add_argument("--tls", action="store_true")
    serve.add_argument("--live", help="a VOD playlist of ROOT shown as a live one")
    serve.add_argument("--window", type=int, default=6)
    serve.add_argument("--log", type=Path)
    args = parser.parse_args()
    origin = Origin(root=args.root, port=args.port, tls=args.tls, log_path=args.log)
    if args.live:
        from hls_src.replay import Replay

        origin.replays["/live/"] = Replay.from_file(args.root / args.live, window=args.window)  # served at /live/<name>
    origin.start()
    print(origin.url, flush=True)
    try:
        while True:
            time.sleep(3600)
    except KeyboardInterrupt:
        origin.stop()


if __name__ == "__main__":
    main()
