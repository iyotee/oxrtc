"""A UDP relay with loss, burst loss, reordering, duplication, delay with jitter and a rate limit, for a WebRTC pair
on Windows, where netem does not exist (WQ3, PLAN-F29-WEBRTCSRC.md; WR04 is its first user).

The relay sits between a puller and the WebRTC port of the camera server it pulls from. One session (`Session`) a
pair: it binds a port the puller is told about (impair_signal.py rewrites the answer's candidate to it), learns the
puller's address from the first datagram that arrives there, and forwards both ways through an `impair_model.Link`
each. ICE, DTLS, RTP and RTCP all cross it, so loss hits the media, its repairs (NACK, RTX, PLI) and the handshake alike.

Every datagram is counted by what it is (STUN, DTLS, RTP, RTCP), and every dropped one is counted by direction, kind
and, for RTP, SSRC (`stats()`), and written to the drop log when one is asked for, one JSON line each: a number
measured through this tool is checked against the client's own counts (bench/tests/test_udp_impair.py).

A test tool, not shipped: it forwards to whatever address it is told, so it refuses a target that is one of its own
ports (a loop guard) and keeps at most `max_sessions` sessions, each closed after `idle_s` without traffic.
"""

from __future__ import annotations

import asyncio
import json
import os
import socket
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from impair_count import Tally, kind, merge, rtp_seq, rtp_ssrc  # noqa: E402
from impair_model import Impairment, Link  # noqa: E402

UP, DOWN = "up", "down"  # up: puller to camera server; down: camera server to puller (the media)
DIRECTIONS = {"both": (UP, DOWN), "down": (DOWN,), "up": (UP,)}


class RelayError(Exception):
    """A session that cannot be opened."""


class _End(asyncio.DatagramProtocol):
    """One socket of a session: hands every datagram to the session with the side it came in on."""

    def __init__(self, session: Session, side: str) -> None:
        self.session, self.side = session, side
        self.transport: asyncio.DatagramTransport | None = None

    def connection_made(self, transport) -> None:
        self.transport = transport

    def datagram_received(self, data: bytes, addr) -> None:
        self.session.received(self.side, data, addr)

    def error_received(self, exc: Exception) -> None:  # ICMP port unreachable of a peer that went away
        self.session.errors += 1


def quiet_reset(sock: socket.socket) -> None:
    """Windows reports an ICMP port-unreachable as a read error on a UDP socket (SIO_UDP_CONNRESET): switch that off."""
    if sys.platform != "win32":
        return
    import ctypes
    from ctypes import wintypes

    ws2 = ctypes.WinDLL("ws2_32")
    ws2.WSAIoctl.argtypes = [ctypes.c_size_t, wintypes.DWORD, ctypes.c_void_p, wintypes.DWORD, ctypes.c_void_p,
                             wintypes.DWORD, ctypes.POINTER(wintypes.DWORD), ctypes.c_void_p, ctypes.c_void_p]
    off, got = wintypes.DWORD(0), wintypes.DWORD(0)
    ws2.WSAIoctl(sock.fileno(), 0x9800000C, ctypes.byref(off), 4, None, 0, ctypes.byref(got), None, None)


class Session:
    """One relayed pair: the puller reaches `port` (on `host`), the relay talks to `target` from the socket at
    `back_port`. The target is known once the camera server has answered, but the camera server must already be told
    `back_port` (in the offer) so that it never sends to the puller directly: a session is reserved first."""

    def __init__(self, service: Relay, target: tuple[str, int] | None, specs: dict[str, Impairment]) -> None:
        self.service, self.target = service, target
        self.unrouted = 0  # datagrams that arrived before the puller or the target was known
        self.links = {side: Link(spec, 0 if side == UP else 1) for side, spec in specs.items()}
        self.tally = {UP: Tally(), DOWN: Tally()}
        self.client: tuple | None = None  # the puller's address, learned from its first datagram
        self.strays = 0
        self.errors = 0
        self.port = self.back_port = 0
        self.host = ""
        self.last = self.opened = time.monotonic()
        self._front: _End | None = None
        self._back: _End | None = None
        self._timers: set[asyncio.TimerHandle] = set()
        self.closed = False

    async def open(self, host: str) -> None:
        loop = asyncio.get_running_loop()
        self.host = host
        front = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        back = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        for s, bind in ((front, host), (back, host)):
            quiet_reset(s)
            s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)  # a burst must not be lost to the OS
            s.bind((bind, 0))
        self.port = front.getsockname()[1]
        _, self._front = await loop.create_datagram_endpoint(lambda: _End(self, "front"), sock=front)
        _, self._back = await loop.create_datagram_endpoint(lambda: _End(self, "back"), sock=back)
        self.back_port = back.getsockname()[1]

    def received(self, side: str, data: bytes, addr) -> None:
        if self.closed:
            return
        self.last = time.monotonic()
        if side == "front":
            if self.target is None:
                self.unrouted += 1
                return
            if self.client is None:
                self.client = addr
            elif addr != self.client:
                self.strays += 1  # someone else wrote to the puller's port: not relayed
                return
            direction, out = UP, self._back
        else:
            if self.client is None:
                self.unrouted += 1
                return
            direction, out = DOWN, self._front
        tally = self.tally[direction]
        what = kind(data)
        if self.service.trace is not None:
            self.service.trace.write(f"{time.time():.3f} {direction} {what} {len(data)} {data[:2].hex()} {addr[1]}\n")
        if what == "rtp" and direction == DOWN and self.service.held:
            tally.held += 1
            return
        tally.seen += 1
        tally.kinds[what] += 1
        ssrc = rtp_ssrc(data) if what == "rtp" else None
        if ssrc is not None:
            tally.ssrc_seen[ssrc] += 1
        link = self.links.get(direction)
        plan = link.plan(time.monotonic(), len(data)) if link else None
        if plan is not None and plan.dropped:
            tally.dropped[f"{what}:{plan.dropped}"] += 1
            if ssrc is not None:
                tally.ssrc_dropped[ssrc] += 1
            self.service.log_drop(direction, what, plan.dropped, len(data), data)
            return
        now = time.monotonic()
        for at in (plan.leaves if plan else [now]):
            self._send(out, direction, data, max(0.0, at - now))
        if plan is not None:
            tally.duplicated += len(plan.leaves) - 1
            tally.reordered += plan.reordered

    def _send(self, out: _End | None, direction: str, data: bytes, wait: float) -> None:
        def go() -> None:
            self._timers.discard(handle)
            if self.closed or out is None or out.transport is None:
                return
            dest = self.client if direction == DOWN else self.target
            if dest is not None:
                out.transport.sendto(data, dest)
                self.tally[direction].delivered += 1
                self.tally[direction].delivered_kinds[kind(data)] += 1
                if self.service.track_seqs and kind(data) == "rtp":
                    self.tally[direction].sent_seqs.setdefault(rtp_ssrc(data), set()).add(rtp_seq(data))
                self.tally[direction].bytes += len(data)

        if wait <= 0:
            handle = asyncio.get_running_loop().call_soon(go)
        else:
            handle = asyncio.get_running_loop().call_later(wait, go)
        self._timers.add(handle)

    def close(self) -> None:
        if self.closed:
            return
        self.closed = True
        for handle in self._timers:
            handle.cancel()
        for end in (self._front, self._back):
            if end is not None and end.transport is not None:
                end.transport.close()

    def stats(self) -> dict:
        return {"target": f"{self.target[0]}:{self.target[1]}" if self.target else None, "port": self.port,
                "back_port": self.back_port, "strays": self.strays, "unrouted": self.unrouted, "errors": self.errors, "up": self.tally[UP].as_dict(), "down": self.tally[DOWN].as_dict()}


class Relay:
    """The sessions of one run, on one event loop in a thread of its own (the bench is not asyncio)."""

    def __init__(self, spec: Impairment, directions: str = "both", log_path: Path | None = None,
                 max_sessions: int = 64, idle_s: float = 30.0, track_seqs: bool = False) -> None:
        if directions not in DIRECTIONS:
            raise ValueError(f"directions is one of {sorted(DIRECTIONS)}")
        self.spec, self.directions = spec.check(), directions
        self.max_sessions, self.idle_s = max_sessions, idle_s
        self.sessions: list[Session] = []
        self.retired: list[Session] = []
        self.closed_stats: list[dict] = []
        self._log = log_path.open("w", encoding="utf-8", buffering=1) if log_path else None
        self._log_lock = threading.Lock()
        self._n = 0
        self.held = False
        self.track_seqs = track_seqs
        #: Every datagram that arrives, one line each (time, direction, kind, size, first bytes, source port): a debugging aid
        self.trace = open(os.environ["OXRTC_IMPAIR_TRACE"], "w", encoding="utf-8", buffering=1) if os.environ.get(
            "OXRTC_IMPAIR_TRACE") else None
        self._ports: set[tuple[str, int]] = set()
        self._loop = asyncio.new_event_loop()
        self._thread = threading.Thread(target=self._run, name="udp-impair", daemon=True)
        self._thread.start()

    def _run(self) -> None:
        asyncio.set_event_loop(self._loop)
        self._reaper = self._loop.create_task(self._reap())
        try:
            self._loop.run_forever()
        finally:
            self._loop.run_until_complete(asyncio.sleep(0))  # let the closed transports finish
            self._loop.close()

    async def _reap(self) -> None:
        while True:
            await asyncio.sleep(1.0)
            now = time.monotonic()
            for s in [s for s in self.sessions if now - s.last > self.idle_s]:
                self._retire(s)

    def _retire(self, session: Session) -> None:
        session.close()
        self.closed_stats.append(session.stats())
        self.sessions.remove(session)
        self._ports.discard((session.host, session.port))
        self._ports.discard((session.host, session.back_port))
        self.retired.append(session)

    async def _reserve(self, host: str) -> Session:
        if len(self.sessions) >= self.max_sessions:
            raise RelayError(f"{self.max_sessions} sessions are open")
        session = Session(self, None, {d: self.spec for d in DIRECTIONS[self.directions]})
        await session.open(host)
        self._ports.update({(host, session.port), (host, session.back_port)})
        self.sessions.append(session)
        return session

    def reserve(self, host: str) -> Session:
        """A session with its two ports bound and no target yet: `back_port` is what the camera server is told the
        puller's address is, `port` what the puller is told the camera server's is (`attach` sets the target)."""
        return asyncio.run_coroutine_threadsafe(self._reserve(host), self._loop).result(10)

    def attach(self, session: Session, target: tuple[str, int]) -> int:
        """Set where the session's datagrams go; the port the puller is to be handed."""
        if target in self._ports or (session.host, target[1]) in self._ports:
            raise RelayError(f"{target[0]}:{target[1]} is a port of this relay: a loop")
        session.target = target
        return session.port

    def release(self, session: Session) -> None:
        """Give back a reserved session that no answer came for."""
        if session in self.sessions:
            self._loop.call_soon_threadsafe(self._retire, session)

    def open(self, target: tuple[str, int], host: str) -> int:
        """Reserve a session and attach it to `target`; the port, on `host`, to hand the puller in place of the target's."""
        session = self.reserve(host)
        try:
            return self.attach(session, target)
        except RelayError:
            self.release(session)
            raise

    def sent_seqs(self, direction: str = DOWN) -> dict[int, set]:
        """The RTP sequence numbers sent on, per SSRC, over every session (needs `track_seqs`)."""
        out: dict[int, set] = {}
        for session in [*self.retired, *self.sessions]:
            for ssrc, seqs in session.tally[direction].sent_seqs.items():
                out.setdefault(ssrc, set()).update(seqs)
        return out

    def hold(self) -> None:
        """From now on the media (RTP, camera server to puller) is neither forwarded nor counted as lost: a client's
        own counters, read a moment later, can then be set against the relay's without a packet in flight between them."""
        self.held = True

    def log_drop(self, direction: str, what: str, why: str, size: int, data: bytes) -> None:
        if self._log is None:
            return
        with self._log_lock:
            self._n += 1
            line = {"n": self._n, "t": round(time.time(), 4), "dir": direction, "kind": what, "why": why, "size": size}
            if what == "rtp":
                line.update(ssrc=rtp_ssrc(data), seq=rtp_seq(data), pt=data[1] & 0x7F)
            self._log.write(json.dumps(line) + "\n")

    def _on_loop(self, call):
        """`call()` on the relay's loop, which alone writes the sessions and their counts: a reading taken from
        another thread would see a count half made."""
        if not self._thread.is_alive() or threading.current_thread() is self._thread:
            return call()

        async def run():
            return call()

        return asyncio.run_coroutine_threadsafe(run(), self._loop).result(10)

    def stats(self) -> dict:
        """What the run did: the totals per direction and each session apart, closed ones included."""
        return self._on_loop(self._stats)

    def _stats(self) -> dict:
        done = self.closed_stats + [s.stats() for s in self.sessions]
        return {"spec": self.spec.__dict__, "directions": self.directions, "sessions": done,
                "up": merge([s["up"] for s in done]) if done else None,
                "down": merge([s["down"] for s in done]) if done else None}

    def stop(self) -> dict:
        """Close every session and the loop; returns `stats()`."""
        def close_all() -> None:
            for s in list(self.sessions):
                self._retire(s)

        self._on_loop(close_all)  # waited for: the figures below are those of closed sessions, however late the loop
        out = self.stats()
        self._loop.call_soon_threadsafe(self._reaper.cancel)
        self._loop.call_soon_threadsafe(self._loop.stop)
        self._thread.join(5)
        if self._log is not None:
            self._log.close()
        return out


def main(argv: list[str] | None = None) -> int:
    """`serve` (a signalling proxy in front of a camera server's WHEP route) or `udp` (one relay to a UDP address):
    prints the port to give the puller, runs until interrupted, then prints what it did."""
    import argparse

    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="mode", required=True)
    serve = sub.add_parser("serve", help="proxy a WHEP route: the answers' candidates go through the relay")
    serve.add_argument("--upstream", required=True, help="the camera server's signalling host:port")
    serve.add_argument("--media-host", help="the address the relay binds (default: the upstream's host)")
    udp = sub.add_parser("udp", help="one relay session to a UDP address")
    udp.add_argument("--target", required=True, help="host:port")
    udp.add_argument("--host", default="127.0.0.1", help="the address the relay binds")
    for p in (serve, udp):
        for name, default in (("loss", 0.0), ("burst", 1.0), ("duplicate", 0.0), ("reorder", 0.0), ("reorder-ms", 20.0),
                              ("delay-ms", 0.0), ("jitter-ms", 0.0), ("rate-kbps", 0.0)):
            p.add_argument(f"--{name}", type=float, default=default)
        p.add_argument("--seed", type=int, default=1)
        p.add_argument("--directions", choices=sorted(DIRECTIONS), default="both")
        p.add_argument("--drops", type=Path, help="write one JSON line a dropped datagram here")
    args = ap.parse_args(argv)
    spec = Impairment(**{k.replace("-", "_"): getattr(args, k.replace("-", "_")) for k in (
        "loss", "burst", "duplicate", "reorder", "reorder-ms", "delay-ms", "jitter-ms", "rate-kbps", "seed")})
    relay = Relay(spec, args.directions, args.drops)
    proxy = None
    if args.mode == "serve":
        from impair_signal import Proxy

        proxy = Proxy(args.upstream, relay, args.media_host or args.upstream.rpartition(":")[0])
        print(json.dumps({"signalling_port": proxy.port}), flush=True)
    else:
        host, _, port = args.target.rpartition(":")
        print(json.dumps({"relay_port": relay.open((host, int(port)), args.host)}), flush=True)
    try:
        while True:
            time.sleep(1.0)
    except KeyboardInterrupt:
        pass
    finally:
        if proxy is not None:
            proxy.stop()
        print(json.dumps(relay.stop()), flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
