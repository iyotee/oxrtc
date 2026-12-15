"""A camera whose keyframes come late (W8): a TCP proxy between the camera
server and a contender that holds back each H.264 keyframe.

The owner's XM cameras send a keyframe 0.4 to 0.9 s after the picture before
it, every 6.4 s, and the pictures behind it come in one burst (the camera's
encoder works on the keyframe, its link carries it). Every contender reads the
same stall; this proxy makes it happen on the synthetic camera so that it can
be measured with a real browser without opening the owner's cameras.

It speaks just enough RTSP: everything passes unchanged in both directions
except that a SETUP that does not ask for interleaved TCP is answered 461 (the
camera server would otherwise send its UDP packets straight to the reader,
past the proxy; a reader that tries UDP first goes on to TCP), and on the way
back the interleaved RTP packets are parsed to find the first packet of each
keyframe (SPS, IDR, a STAP-A or FU-A that starts one). That packet and every
byte behind it are released `stall_ms` after the keyframe arrived, at once, in
order: what a link that was held up delivers when it comes back.
"""

from __future__ import annotations

import asyncio
import socket
import threading
import time


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def nal_types(payload: bytes) -> list[int]:
    """The H.264 NAL types an RTP payload starts: a single NAL, the units of a
    STAP-A, the original type of an FU-A that starts a unit (none for its
    middle and end)."""
    if not payload:
        return []
    kind = payload[0] & 0x1F
    if kind == 24:  # STAP-A: 2-byte sizes
        out, at = [], 1
        while at + 2 < len(payload):
            size = int.from_bytes(payload[at:at + 2], "big")
            if at + 2 < len(payload):
                out.append(payload[at + 2] & 0x1F)
            at += 2 + size
        return out
    if kind == 28:  # FU-A
        if len(payload) > 1 and payload[1] & 0x80:
            return [payload[1] & 0x1F]
        return []
    return [kind]


def starts_a_keyframe(packet: bytes) -> tuple[bool, int | None]:
    """Whether an interleaved RTP packet (header included) starts a keyframe's
    access unit, and the access unit's RTP timestamp."""
    rtp = packet[4:]
    if len(rtp) < 13 or rtp[0] >> 6 != 2:
        return False, None
    head = 12 + 4 * (rtp[0] & 0x0F)
    if rtp[0] & 0x10:  # an extension
        if len(rtp) < head + 4:
            return False, None
        head += 4 + 4 * int.from_bytes(rtp[head + 2:head + 4], "big")
    stamp = int.from_bytes(rtp[4:8], "big")
    types = nal_types(rtp[head:])
    return any(t in (5, 7) for t in types), stamp


class StallProxy:
    """`StallProxy(upstream_port, stall_ms).start()`, then `url(stream)`."""

    def __init__(self, upstream_port: int, stall_ms: int, video_channels: tuple[int, ...] = (0, 2, 4, 6)) -> None:
        self.upstream = upstream_port
        self.stall = stall_ms / 1000.0
        self.port = free_port()
        self.video_channels = video_channels
        self.keyframes = 0
        self._loop: asyncio.AbstractEventLoop | None = None
        self._thread: threading.Thread | None = None
        self._ready = threading.Event()
        self._server: asyncio.AbstractServer | None = None

    def url(self, stream: str) -> str:
        return f"rtsp://127.0.0.1:{self.port}/{stream}"

    def start(self) -> "StallProxy":
        self._thread = threading.Thread(target=self._run, name="stall-proxy", daemon=True)
        self._thread.start()
        if not self._ready.wait(10):
            raise RuntimeError("the stall proxy did not come up")
        return self

    def stop(self) -> None:
        loop = self._loop
        if loop is not None and loop.is_running():
            asyncio.run_coroutine_threadsafe(self._shutdown(), loop)
        if self._thread is not None:
            self._thread.join(5)

    @staticmethod
    async def _shutdown() -> None:
        for task in asyncio.all_tasks():
            if task is not asyncio.current_task():
                task.cancel()
        await asyncio.sleep(0.05)
        asyncio.get_running_loop().stop()

    def _run(self) -> None:
        self._loop = asyncio.new_event_loop()
        asyncio.set_event_loop(self._loop)
        self._server = self._loop.run_until_complete(asyncio.start_server(self._handle, "127.0.0.1", self.port))
        self._ready.set()
        try:
            self._loop.run_forever()
        finally:
            self._server.close()
            self._loop.close()

    async def _handle(self, client_r: asyncio.StreamReader, client_w: asyncio.StreamWriter) -> None:
        try:
            up_r, up_w = await asyncio.open_connection("127.0.0.1", self.upstream)
        except OSError:
            client_w.close()
            return
        tasks = [asyncio.ensure_future(self._to_server(client_r, client_w, up_w)),
                 asyncio.ensure_future(self._to_client(up_r, client_w))]
        await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        for task in tasks:
            task.cancel()
        for writer in (client_w, up_w):
            writer.close()

    async def _to_server(self, reader, client_w, up_w) -> None:
        while data := await reader.read(65536):
            if data.startswith(b"SETUP ") and b"interleaved" not in data.lower() and b"tcp" not in data.lower():
                cseq = next((ln.split(b":", 1)[1].strip() for ln in data.split(b"\r\n")
                             if ln.lower().startswith(b"cseq:")), b"1")
                client_w.write(b"RTSP/1.0 461 Unsupported Transport\r\nCSeq: " + cseq + b"\r\n\r\n")
                await client_w.drain()
                continue
            up_w.write(data)
            await up_w.drain()

    async def _to_client(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        queue: asyncio.Queue[tuple[float, bytes] | None] = asyncio.Queue()
        sender = asyncio.ensure_future(self._send(queue, writer))
        held_until = 0.0
        key_stamp: int | None = None
        buf = b""
        try:
            while True:
                chunk = await reader.read(65536)
                if not chunk:
                    break
                buf += chunk
                while True:
                    packet, buf = self._split(buf)
                    if packet is None:
                        break
                    now = time.monotonic()
                    if packet[0] == 0x24 and len(packet) > 4 and packet[1] in self.video_channels:
                        key, stamp = starts_a_keyframe(packet)
                        if key and stamp != key_stamp:
                            key_stamp = stamp
                            held_until = max(held_until, now + self.stall)
                            self.keyframes += 1
                    await queue.put((max(now, held_until), packet))
        finally:
            await queue.put(None)
            await sender

    @staticmethod
    def _split(buf: bytes) -> tuple[bytes | None, bytes]:
        """One interleaved packet or RTSP message off the front of buf, and the rest."""
        if not buf:
            return None, buf
        if buf[0] == 0x24:
            if len(buf) < 4:
                return None, buf
            size = 4 + int.from_bytes(buf[2:4], "big")
            return (buf[:size], buf[size:]) if len(buf) >= size else (None, buf)
        end = buf.find(b"\r\n\r\n")
        if end < 0:
            return None, buf
        head = buf[:end].lower()
        at = head.find(b"content-length:")
        body = int(head[at + 15:].split(b"\r\n", 1)[0].strip() or 0) if at >= 0 else 0
        size = end + 4 + body
        return (buf[:size], buf[size:]) if len(buf) >= size else (None, buf)

    @staticmethod
    async def _send(queue: asyncio.Queue, writer: asyncio.StreamWriter) -> None:
        while (item := await queue.get()) is not None:
            release, packet = item
            wait = release - time.monotonic()
            if wait > 0:
                await asyncio.sleep(wait)
            writer.write(packet)
            await writer.drain()
