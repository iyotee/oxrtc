"""The signalling proxy of the impairment relay (WQ3, PLAN-F29-WEBRTCSRC.md): an HTTP proxy in front of a camera
server's WHEP route that makes the media cross udp_impair.py's relay.

The puller POSTs its offer here; the proxy forwards every request unchanged to the camera server, and in the answer
(`application/sdp`, or the JSON `{"type": "answer", "sdp": ...}` go2rtc's own page uses) it replaces the candidates
by ONE: the camera server's first UDP candidate, with the port of a fresh relay session that forwards to it. TCP
candidates and the others are dropped, otherwise a puller that prefers them would go round the relay (the
contenders that cannot use the UDP one fail the run, they do not escape the loss). Both go2rtc 1.9.15's and
MediaMTX 1.21.3's answers read in the proof (bench/tests/test_udp_impair.py, bench/results of WR04).

What it does not do: WebSocket signalling (go2rtc's `/api/ws`) is not proxied (the upgrade is refused with 501).
"""

from __future__ import annotations

import http.client
import json
import re
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))

from udp_impair import Relay, RelayError  # noqa: E402

CANDIDATE = re.compile(r"^a=candidate:(\S+) (\d+) (\S+) (\d+) (\S+) (\d+) typ (\S+)(.*)$")
#: Headers a proxy must not forward (RFC 9110 7.6.1) and the ones it recomputes.
HOP = {"connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailers",
       "transfer-encoding", "upgrade", "content-length", "host"}
MAX_BODY = 1 << 20


def rewrite_sdp(sdp: str, open_session) -> tuple[str, tuple[str, int] | None]:
    """The SDP with its candidates replaced by one on a relay session, and the camera server's own candidate.
    `open_session(ip, port)` returns the (ip, port) to advertise. An SDP with no UDP candidate comes back as is."""
    eol = "\r\n" if "\r\n" in sdp else "\n"
    lines = sdp.split(eol)
    chosen = None
    for line in lines:
        m = CANDIDATE.match(line)
        if m and m.group(3).lower() == "udp":
            chosen = (m.group(5), int(m.group(6)))
            break
    if chosen is None:
        return sdp, None
    advertised = open_session(*chosen)
    out, placed = [], set()
    section = -1
    for line in lines:
        if line.startswith("m="):
            section += 1
        m = CANDIDATE.match(line)
        if m is None:
            out.append(line)
        elif m.group(3).lower() == "udp" and (m.group(5), int(m.group(6))) == chosen and (section, m.group(2)) not in placed:
            placed.add((section, m.group(2)))
            out.append(f"a=candidate:{m.group(1)} {m.group(2)} udp {m.group(4)} {advertised[0]} {advertised[1]} "
                       f"typ host{m.group(8)}")
        # any other candidate is dropped: the relay is the only way in
    return eol.join(out), chosen


class Proxy:
    """The proxy: `port` on the loopback address, every WHEP answer rewritten to a relay session of `relay`.
    `upstream` is the camera server's signalling `host:port`; `media_host` the address the relay binds (the one the
    camera server's candidate carries, so the puller reaches it where it would reach the camera server)."""

    def __init__(self, upstream: str, relay: Relay, media_host: str | None = None) -> None:
        self.upstream, self.relay, self.media_host = upstream, relay, media_host
        self.answers = 0
        self.refused = 0
        proxy = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args) -> None:  # the bench reads its own records
                pass

            def _forward(self) -> None:
                if self.headers.get("Upgrade", "").lower() == "websocket":
                    self.send_error(501, "the impairment proxy does not relay WebSocket signalling")
                    return
                size = int(self.headers.get("Content-Length") or 0)
                if size > MAX_BODY:
                    self.send_error(413)
                    return
                body = self.rfile.read(size) if size else None
                host, _, port = proxy.upstream.partition(":")
                conn = http.client.HTTPConnection(host, int(port), timeout=15)
                try:
                    headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP}
                    conn.request(self.command, self.path, body=body, headers=headers)
                    resp = conn.getresponse()
                    data = resp.read(MAX_BODY)
                    headers_out = [(k, v) for k, v in resp.getheaders() if k.lower() not in HOP]
                    status = resp.status
                except OSError as err:
                    self.send_error(502, f"upstream: {type(err).__name__}")  # the OS text may not be latin-1
                    return
                finally:
                    conn.close()
                try:
                    data = proxy.answer(data, resp.getheader("Content-Type", ""))
                except RelayError as err:
                    proxy.refused += 1
                    self.send_error(502, "the relay refused the answer")
                    return
                self.send_response(status)
                for k, v in headers_out:
                    self.send_header(k, v)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            do_GET = do_POST = do_PATCH = do_DELETE = do_OPTIONS = do_PUT = do_HEAD = _forward

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        self._thread = threading.Thread(target=self.server.serve_forever, name="impair-signal", daemon=True)
        self._thread.start()

    def answer(self, data: bytes, content_type: str) -> bytes:
        """`data`, an answer, with its candidates on a relay session (anything that is not an SDP is left alone)."""
        if b"a=candidate" not in data:
            return data

        def open_session(ip: str, port: int) -> tuple[str, int]:
            host = self.media_host or ip
            return host, self.relay.open((ip, port), host)

        if "json" in content_type.lower():
            doc = json.loads(data)
            if not isinstance(doc, dict) or not isinstance(doc.get("sdp"), str):
                return data
            doc["sdp"], chosen = rewrite_sdp(doc["sdp"], open_session)
            self.answers += chosen is not None
            return json.dumps(doc).encode()
        text, chosen = rewrite_sdp(data.decode("utf-8", "replace"), open_session)
        self.answers += chosen is not None
        return text.encode()

    def stop(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self._thread.join(5)
