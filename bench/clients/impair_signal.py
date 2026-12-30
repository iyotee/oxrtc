"""The signalling proxy of the impairment relay (WQ3, PLAN-F29-WEBRTCSRC.md): an HTTP proxy in front of a camera
server's WHEP route that makes the media cross udp_impair.py's relay.

The puller POSTs its offer here; the proxy forwards every request to the camera server, replacing the offer's
candidates by the relay's (the camera server must not be told where the puller is: it would check the puller's
addresses itself and the pair it finds that way goes round the relay), and in the answer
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

from udp_impair import Relay, RelayError, Session  # noqa: E402

CANDIDATE = re.compile(r"^a=candidate:(\S+) (\d+) (\S+) (\d+) (\S+) (\d+) typ (\S+)(.*)$")
#: Headers a proxy must not forward (RFC 9110 7.6.1) and the ones it recomputes.
HOP = {"connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailers",
       "transfer-encoding", "upgrade", "content-length", "host"}
MAX_BODY = 1 << 20


def rewrite_sdp(sdp: str, open_session, prefer: str | None = None) -> tuple[str, tuple[str, int] | None]:
    """The SDP with its candidates replaced by one on a relay session, and the camera server's own candidate.
    `open_session(ip, port)` returns the (ip, port) to advertise. The candidate kept is the UDP host one at `prefer`
    (the address the camera server listens on), else any UDP host one, else the first UDP one (a server-reflexive
    address of a camera server behind a STUN lookup is no address the relay can reach). An SDP with no UDP
    candidate comes back as is."""
    eol = "\r\n" if "\r\n" in sdp else "\n"
    lines = sdp.split(eol)
    udp = [m for m in map(CANDIDATE.match, lines) if m and m.group(3).lower() == "udp"]
    pick = (next((m for m in udp if m.group(7) == "host" and m.group(5) == prefer), None)
            or next((m for m in udp if m.group(7) == "host"), None) or next(iter(udp), None))
    if pick is None:
        return sdp, None
    chosen = (pick.group(5), int(pick.group(6)))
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


def rewrite_offer(sdp: str, address: tuple[str, int]) -> str:
    """The puller's offer with its candidates replaced by ONE per media section, the relay's `address` for the camera
    server: the camera server is never told where the puller is, so it cannot send to it round the relay (an ICE agent
    checks every candidate it is given, and a pair it finds that way is as good as the relayed one)."""
    eol = "\r\n" if "\r\n" in sdp else "\n"
    lines = sdp.split(eol)
    tail = [lines.pop()] if lines and lines[-1] == "" else []
    candidate = f"a=candidate:1 1 udp 2130706431 {address[0]} {address[1]} typ host"
    out: list[str] = []
    seen_media = False
    for line in lines:
        if line.startswith("m="):
            if seen_media:
                out.append(candidate)
            seen_media = True
        if not line.startswith("a=candidate:"):
            out.append(line)
    if seen_media:
        out.append(candidate)
    return eol.join(out + tail)


def strip_candidates(body: bytes) -> bytes:
    """A trickled SDP fragment without its candidates (the offer already carried the relay's)."""
    eol = b"\r\n" if b"\r\n" in body else b"\n"
    return eol.join(x for x in body.split(eol) if not x.startswith(b"a=candidate:"))


class _Server(ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, client_address) -> None:
        """A puller that gave up while its camera server was slow is no error of the proxy (its own log says it)."""
        if not isinstance(sys.exc_info()[1], ConnectionError):
            super().handle_error(request, client_address)


class Proxy:
    """The proxy: `port` on the loopback address, every WHEP answer rewritten to a relay session of `relay`.
    `upstream` is the camera server's signalling `host:port`; `media_host` the address the relay binds and puts in both
    candidates (the camera server's address, where the puller would have reached it, and the puller's, where the
    camera server can reach it)."""

    def __init__(self, upstream: str, relay: Relay, media_host: str = "127.0.0.1") -> None:
        self.upstream, self.relay, self.media_host = upstream, relay, media_host
        self.answers = 0
        self.last: tuple[str, bytes] = ("", b"")
        self.last_error = ""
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
                session = None
                if body and self.command == "PATCH":
                    body = strip_candidates(body)
                elif body and self.command == "POST":
                    try:
                        body, session = proxy.offer(body, self.headers.get("Content-Type", ""))
                    except RelayError:
                        proxy.refused += 1
                        self.send_error(502, "the relay has no session left")
                        return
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
                    proxy.drop(session)
                    proxy.last_error = repr(err)
                    self.send_error(502, f"upstream: {type(err).__name__}")  # the OS text may not be latin-1
                    return
                finally:
                    conn.close()
                try:
                    data = proxy.answer(data, resp.getheader("Content-Type", ""), session)
                except RelayError:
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

        self.server = _Server(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self._thread = threading.Thread(target=self.server.serve_forever, name="impair-signal", daemon=True)
        self._thread.start()

    def offer(self, body: bytes, content_type: str) -> tuple[bytes, Session | None]:
        """The puller's offer with its candidates replaced by the relay's, and the session reserved for it (None for a
        body that is not an offer)."""
        try:
            if "json" in content_type.lower():
                doc = json.loads(body)
                sdp = doc.get("sdp") if isinstance(doc, dict) else None
            else:
                doc, sdp = None, body.decode("utf-8")
        except (ValueError, UnicodeDecodeError):
            return body, None
        if not isinstance(sdp, str) or not sdp.startswith("v=0"):
            return body, None
        session = self.relay.reserve(self.media_host)
        new = rewrite_offer(sdp, (self.media_host, session.back_port))
        if doc is not None:
            doc["sdp"] = new
            return json.dumps(doc).encode(), session
        return new.encode(), session

    def drop(self, session: Session | None) -> None:
        if session is not None:
            self.relay.release(session)

    def answer(self, data: bytes, content_type: str, session: Session | None = None) -> bytes:
        """`data`, an answer, with its candidates on the relay session (anything that is not an SDP is left alone; a
        session reserved for an offer is released then)."""
        self.last = (content_type, data[:4000])  # what the camera server answered, for a run that did not cross the relay
        if b"a=candidate" not in data:
            self.drop(session)
            return data
        held = [session]

        def open_session(ip: str, port: int) -> tuple[str, int]:
            if held[0] is None:  # an answer to a request that was not an offer: nothing told the camera server
                held[0] = self.relay.reserve(self.media_host)
            return self.media_host, self.relay.attach(held[0], (ip, port))

        if "json" in content_type.lower():
            doc = json.loads(data)
            if not isinstance(doc, dict) or not isinstance(doc.get("sdp"), str):
                self.drop(session)
                return data
            doc["sdp"], chosen = rewrite_sdp(doc["sdp"], open_session, self.media_host)
            self.answers += chosen is not None
            self._settle(session, chosen)
            return json.dumps(doc).encode()
        text, chosen = rewrite_sdp(data.decode("utf-8", "replace"), open_session, self.media_host)
        self.answers += chosen is not None
        self._settle(session, chosen)
        return text.encode()

    def _settle(self, session: Session | None, chosen) -> None:
        if chosen is None:
            self.drop(session)  # no UDP candidate in the answer: the reservation was for nothing

    def stop(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self._thread.join(5)
