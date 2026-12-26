"""The speaker camera's connections, sessions and tracks (the state speaker.py drives)."""

from __future__ import annotations

import asyncio
import time
from dataclasses import dataclass, field

from cams.speaker_capture import Talk
from cams.speaker_rtsp import Parser, ProtocolError, Request

MAX_PENDING_REQUESTS = 64
MAX_DEFERRED = 100_000


@dataclass
class Track:
    index: int
    kind: str  # video | camera_audio | backchannel
    transport: str  # tcp | udp
    rtp_ch: int | None = None
    rtcp_ch: int | None = None
    client_host: str = ""
    client_ports: tuple[int, int] = (0, 0)
    udp_rtp: asyncio.DatagramTransport | None = None
    udp_rtcp: asyncio.DatagramTransport | None = None

    def protocol(self, cam, session: "Session", is_rtcp: bool) -> asyncio.DatagramProtocol:  # noqa: ANN001
        return _UdpIn(cam, session, self, is_rtcp)


@dataclass
class Session:
    id: str
    conn: "Connection"
    tracks: dict[int, Track] = field(default_factory=dict)
    playing: bool = False
    talk: Talk | None = None
    video_sub: object | None = None
    ended: bool = False
    stalled: bool = False
    last_activity: float = field(default_factory=time.monotonic)


class _UdpIn(asyncio.DatagramProtocol):
    """The camera's UDP socket of a track: what a client sends to server_port."""

    def __init__(self, cam, session: Session, track: Track, is_rtcp: bool):  # noqa: ANN001
        self.cam, self.session, self.track, self.is_rtcp = cam, session, track, is_rtcp

    def datagram_received(self, data: bytes, addr) -> None:  # noqa: ANN001
        t, w = time.perf_counter_ns(), time.time_ns()
        talk = self.session.talk
        if self.track.kind != "backchannel" or talk is None or self.session.ended or self.session.stalled:
            return
        self.session.last_activity = time.monotonic()
        if addr[0] != self.track.client_host:
            talk.counts["foreign_source"] += 1
            return
        if addr[1] != self.track.client_ports[1 if self.is_rtcp else 0]:
            talk.counts["odd_source_port"] = talk.counts.get("odd_source_port", 0) + 1
        if self.is_rtcp:
            talk.add_rtcp(t, w, data)
        else:
            self.cam.on_audio(self.session, self.track, data, t, w)

    def error_received(self, exc: Exception) -> None:
        pass  # a client that closed its port: ICMP errors are not the fixture's business


class Connection(asyncio.Protocol):
    """One RTSP connection: requests answered in order by a worker, interleaved frames stamped on arrival."""

    def __init__(self, cam):  # noqa: ANN001
        self.cam = cam
        self.transport: asyncio.Transport
        self.peer: tuple = ("", 0)
        self.parser = Parser()
        self.session: Session | None = None
        self.queue: asyncio.Queue[Request] = asyncio.Queue(MAX_PENDING_REQUESTS)
        self.worker: asyncio.Task | None = None
        #: items read after the talk stalled: processed, with a new stamp, when the fixture reads again
        self.deferred: list[tuple] = []

    def connection_made(self, transport: asyncio.Transport) -> None:
        self.transport = transport
        self.peer = transport.get_extra_info("peername") or ("", 0)
        if len(self.cam.connections) >= self.cam.config.max_connections:
            self.cam.refused_connections += 1
            transport.abort()
            return
        self.cam.connections.add(self)
        self.worker = asyncio.ensure_future(self._serve())

    def data_received(self, data: bytes) -> None:
        t, w = time.perf_counter_ns(), time.time_ns()
        try:
            items = self.parser.feed(data)
        except ProtocolError as err:
            self.cam.capture.event("protocol_error", error=str(err))
            self.transport.close()
            return
        for item in items:
            if self.session is not None and self.session.stalled:
                if len(self.deferred) < MAX_DEFERRED:
                    self.deferred.append(item)
                continue
            if not self._process(item, t, w):
                return

    def _process(self, item: tuple, t: int, w: int) -> bool:
        if item[0] == "frame":
            self.cam.on_frame(self, item[1], item[2], t, w)
            return True
        try:
            self.queue.put_nowait(item[1])
        except asyncio.QueueFull:
            self.transport.abort()
            return False
        return True

    def resume(self) -> None:
        """Process what arrived while the talk was stalled, stamped now."""
        t, w = time.perf_counter_ns(), time.time_ns()
        items, self.deferred = self.deferred, []
        for i, item in enumerate(items):
            if self.session is not None and self.session.stalled:  # stalled again: keep the rest
                self.deferred = items[i:] + self.deferred
                return
            if not self._process(item, t, w):
                return

    async def _serve(self) -> None:
        while True:
            request = await self.queue.get()
            try:
                answer = await self.cam.handle(self, request)
            except Exception as err:  # noqa: BLE001 - a fixture bug must show as a 500, not a hang
                self.cam.capture.event("handler_error", method=request.method, error=repr(err)[:300])
                from cams.speaker_rtsp import response

                answer = response(500, request.cseq)
            if not self.transport.is_closing():
                self.transport.write(answer)

    def connection_lost(self, exc: Exception | None) -> None:
        if self.worker is not None:
            self.worker.cancel()
        self.cam.connection_lost(self)
