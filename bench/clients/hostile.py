"""X01's misbehaving clients: connections held or dripped, oversized requests, bursts of valid openings.

Generic, well-known behaviours of a bad client, each bounded in count, bytes and time, and aimed at loopback
only (`loopback()` refuses any other host: the bench never touches a machine that is not its own). The attacker
speaks from 127.0.0.2 and up, never from 127.0.0.1, which is the normal viewer's address: a server that bounds
connections per address (oxrtc) then sees two clients, as it would in a house, and a flood from many addresses
is a flood from many source addresses (`sources(16)`).

The figures a function returns are plain data (`summarize_held`, `summarize_burst`: no socket, tested alone).
"""

from __future__ import annotations

import asyncio
import random
import statistics
import time
from collections.abc import Awaitable, Callable

from clients import hostile_wire as wire

#: Hard bounds: whatever a scenario file says, a function here never goes past them.
MAX_CONNECTIONS = 5000
MAX_SECONDS = 180.0
MAX_RATE = 200.0
MAX_INFLIGHT = 1024
STEP_TIMEOUT_S = 10.0
POLL_S = 0.25


def loopback(host: str) -> str:
    if not host.startswith("127."):
        raise ValueError(f"X01 aims at loopback only, not {host!r}")
    return host


def sources(n: int) -> list[str]:
    """`n` loopback source addresses for the attacker: 127.0.0.2 and up, never the normal viewer's 127.0.0.1."""
    if not 1 <= n <= 64:
        raise ValueError("1 to 64 source addresses")
    return [f"127.0.{(i + 2) // 256}.{(i + 2) % 256}" for i in range(n)]


async def connect(host: str, port: int, source: str, timeout: float = STEP_TIMEOUT_S):
    return await asyncio.wait_for(asyncio.open_connection(loopback(host), port, local_addr=(source, 0)), timeout)


def quiet_loop() -> None:
    """A connection reset while a socket is closing is what these clients provoke, not an error to print: the running
    loop keeps its handler for everything else."""

    def handler(loop: asyncio.AbstractEventLoop, context: dict) -> None:
        if isinstance(context.get("exception"), OSError):
            return
        loop.default_exception_handler(context)

    asyncio.get_running_loop().set_exception_handler(handler)


def error_name(err: BaseException) -> str:
    if isinstance(err, asyncio.TimeoutError):
        return "timeout"
    if isinstance(err, ConnectionRefusedError):
        return "refused"
    if isinstance(err, ConnectionResetError):
        return "reset"
    return type(err).__name__


# -- connections held: idle ones and slow ones ---------------------------------------------------------------------


class Held:
    """What the connections of one `hold` share: how many have tried, and when the observation ends."""

    def __init__(self) -> None:
        self.attempted = 0
        self.deadline = time.monotonic() + 3600.0  # until the last connection has tried


async def _hold_one(i: int, host: str, port: int, source: str, shared: Held, initial: bytes, drip: bytes | None,
                    interval_s: float) -> dict:
    out: dict = {"i": i, "connected": False, "error": None, "closed_s": None, "how": None, "answered": None, "dripped": 0}
    try:
        reader, writer = await connect(host, port, source)
    except (OSError, asyncio.TimeoutError) as err:
        out["error"] = error_name(err)
        shared.attempted += 1
        return out
    shared.attempted += 1
    out["connected"] = True
    began = last_drip = time.monotonic()
    answer = bytearray()
    read = None
    try:
        if initial:
            writer.write(initial)
            await writer.drain()
        read = asyncio.ensure_future(reader.read(4096))
        while time.monotonic() < shared.deadline:
            done, _ = await asyncio.wait({read}, timeout=POLL_S)
            if done:
                data = read.result()
                if not data:
                    out["closed_s"], out["how"] = time.monotonic() - began, "eof"
                    break
                answer += data[:256]
                read = asyncio.ensure_future(reader.read(4096))
            elif drip and time.monotonic() - last_drip >= interval_s:
                last_drip = time.monotonic()
                writer.write(drip)
                await writer.drain()
                out["dripped"] += len(drip)
    except (OSError, asyncio.TimeoutError) as err:
        out["closed_s"], out["how"] = time.monotonic() - began, error_name(err)
    finally:
        if read is not None:
            read.cancel()
        out["answered"] = wire.status_of(bytes(answer)) if answer else None
        writer.close()
    return out


async def hold(host: str, port: int, count: int, observe_s: float, source_list: list[str], initial: bytes = b"",
               drip: bytes | None = None, interval_s: float = 3.0, batch: int = 100, batch_gap_s: float = 0.05,
               on_ready: Callable[[float], None] | None = None) -> dict:
    """`count` connections, held for `observe_s` after the last one was tried; with `drip`, one byte of it every
    `interval_s` on each (a request that never ends). `on_ready(wall ms)` is called once the last was tried."""
    count = min(int(count), MAX_CONNECTIONS)
    observe_s = min(float(observe_s), MAX_SECONDS)
    shared = Held()
    t0 = time.monotonic()
    tasks = []
    for i in range(count):
        if i and i % batch == 0:
            await asyncio.sleep(batch_gap_s)
        tasks.append(asyncio.ensure_future(_hold_one(i, host, port, source_list[i % len(source_list)], shared,
                                                     initial, drip, interval_s)))
    while shared.attempted < count and time.monotonic() - t0 < STEP_TIMEOUT_S + 5 + count * batch_gap_s / batch:
        await asyncio.sleep(0.05)
    ramp = time.monotonic() - t0
    shared.deadline = time.monotonic() + observe_s
    if on_ready:
        on_ready(time.time() * 1000)
    results = await asyncio.gather(*tasks)
    out = summarize_held(results, observe_s)
    out["ramp_s"] = round(ramp, 2)
    return out


def summarize_held(results: list[dict], observe_s: float) -> dict:
    """What a server did with the connections: kept, refused, closed (and when), answered."""
    connected = [r for r in results if r["connected"]]
    closed = [r["closed_s"] for r in connected if r["closed_s"] is not None]
    errors: dict[str, int] = {}
    for r in results:
        if r.get("error"):
            errors[r["error"]] = errors.get(r["error"], 0) + 1
    answered: dict[str, int] = {}
    for r in connected:
        if r.get("answered"):
            answered[str(r["answered"])] = answered.get(str(r["answered"]), 0) + 1
    capped = [r["closed_s"] if r["closed_s"] is not None else observe_s for r in connected]
    return {
        "requested": len(results), "connected": len(connected), "failed_to_connect": len(results) - len(connected),
        "errors": errors, "open_at_end": len(connected) - len(closed), "closed_by_server": len(closed),
        "closed_within_1s": sum(1 for c in closed if c < 1.0), "answered": answered,
        "close_s_min": round(min(closed), 2) if closed else None,
        "close_s_median": round(statistics.median(closed), 2) if closed else None,
        "close_s_max": round(max(closed), 2) if closed else None,
        # the median of every connection's life, a connection nobody closed counting the whole observation:
        # lower is a server that lets go sooner
        "close_s_median_capped": round(statistics.median(capped), 2) if capped else None,
        "observe_s": observe_s, "dripped_bytes": sum(r.get("dripped", 0) for r in connected),
    }


# -- one oversized request -----------------------------------------------------------------------------------------


async def _collect(reader: asyncio.StreamReader, into: bytearray, cap: int = 65536) -> str:
    """Read until the server ends the connection: 'eof', or 'reset' when it was torn down."""
    try:
        while True:
            data = await reader.read(65536)
            if not data:
                return "eof"
            if len(into) < cap:
                into += data[:cap - len(into)]
    except (ConnectionError, OSError):
        return "reset"


async def send_and_read(host: str, port: int, payload: bytes, source: str, read_s: float = 10.0,
                        send_s: float = 30.0, chunk: int = 65536) -> dict:
    """Send `payload` whole (as far as the server lets us) and read what comes back, at once and until it closes."""
    t0 = time.monotonic()
    out: dict = {"sent": 0, "status": None, "ended": None, "head": "", "ms": None, "error": None}
    got = bytearray()
    try:
        reader, writer = await connect(host, port, source)
    except (OSError, asyncio.TimeoutError) as err:
        out.update(error=error_name(err), ms=round((time.monotonic() - t0) * 1000))
        return out
    collector = asyncio.ensure_future(_collect(reader, got))
    try:
        for pos in range(0, len(payload), chunk):
            writer.write(payload[pos:pos + chunk])
            await asyncio.wait_for(writer.drain(), send_s)
            out["sent"] = min(len(payload), pos + chunk)
            if collector.done():
                break
    except (OSError, asyncio.TimeoutError) as err:
        out["error"] = error_name(err)
    try:
        out["ended"] = await asyncio.wait_for(asyncio.shield(collector), read_s)
    except asyncio.TimeoutError:
        out["ended"] = "open"
    out["status"] = wire.status_of(bytes(got))
    out["head"] = bytes(got).split(b"\r\n", 1)[0][:80].decode("latin-1", "replace")
    out["ms"] = round((time.monotonic() - t0) * 1000)
    collector.cancel()
    writer.close()
    return out


async def ws_send_message(host: str, port: int, target: str, headers: dict[str, str], message: bytes, source: str,
                          read_s: float = 10.0) -> dict:
    """Open a WebSocket and send it one message; the answer is the upgrade's status, then a close frame's code, a
    reply, or the connection ending."""
    t0 = time.monotonic()
    out: dict = {"upgrade": None, "close_code": None, "replied": False, "ended": None, "sent": 0, "ms": None, "error": None}
    rng = random.Random(7)
    try:
        reader, writer = await connect(host, port, source)
    except (OSError, asyncio.TimeoutError) as err:
        out.update(error=error_name(err), ms=round((time.monotonic() - t0) * 1000))
        return out
    try:
        writer.write(wire.ws_upgrade(target, host, port, rng.randbytes(16), headers))
        await writer.drain()
        head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), STEP_TIMEOUT_S)
        out["upgrade"] = wire.status_of(head)
        if out["upgrade"] == 101:
            frame = wire.ws_frame(message, rng.randbytes(4), opcode=1)
            got = bytearray()
            collector = asyncio.ensure_future(_collect(reader, got, cap=1 << 20))
            try:
                for pos in range(0, len(frame), 65536):
                    writer.write(frame[pos:pos + 65536])
                    await asyncio.wait_for(writer.drain(), 30.0)
                    out["sent"] = min(len(frame), pos + 65536)
                    if collector.done():
                        break
            except (OSError, asyncio.TimeoutError) as err:
                out["error"] = error_name(err)
            try:
                out["ended"] = await asyncio.wait_for(asyncio.shield(collector), read_s)
            except asyncio.TimeoutError:
                out["ended"] = "open"
            for opcode, payload in wire.parse_ws_frames(bytes(got)):
                if opcode == 8:
                    out["close_code"] = wire.close_code(payload)
                elif opcode in (1, 2):
                    out["replied"] = True
            collector.cancel()
    except (OSError, asyncio.TimeoutError, asyncio.IncompleteReadError, asyncio.LimitOverrunError) as err:
        out["error"] = error_name(err)
    finally:
        out["ms"] = round((time.monotonic() - t0) * 1000)
        writer.close()
    return out


# -- bursts of valid openings --------------------------------------------------------------------------------------


async def burst(open_one: Callable[[int, str], Awaitable[dict]], rate: float, seconds: float, source_list: list[str],
                on_ready: Callable[[float], None] | None = None) -> dict:
    """`rate` openings a second for `seconds`, on a fixed schedule whatever the server answers."""
    rate, seconds = min(float(rate), MAX_RATE), min(float(seconds), MAX_SECONDS)
    total = int(rate * seconds)
    t0 = time.monotonic()
    tasks: list[asyncio.Future] = []
    skipped = 0
    if on_ready:
        on_ready(time.time() * 1000)
    for i in range(total):
        await asyncio.sleep(max(0.0, t0 + i / rate - time.monotonic()))
        if sum(1 for t in tasks if not t.done()) >= MAX_INFLIGHT:
            skipped += 1
            continue
        tasks.append(asyncio.ensure_future(open_one(i, source_list[i % len(source_list)])))
    results = await asyncio.gather(*tasks)
    out = summarize_burst(results)
    out.update(scheduled=total, skipped_by_client=skipped, rate=rate, seconds=seconds)
    return out


def summarize_burst(results: list[dict]) -> dict:
    statuses: dict[str, int] = {}
    for r in results:
        key = str(r.get("status") or r.get("error") or "none")
        statuses[key] = statuses.get(key, 0) + 1
    ok = [r for r in results if r.get("status") and 200 <= r["status"] < 300]
    refused = [r for r in results if r.get("status") and r["status"] >= 300]
    times = sorted(r["ms"] for r in results if r.get("ms") is not None and r.get("status"))
    return {
        "offered": len(results), "accepted": len(ok), "refused": len(refused),
        "failed": len(results) - len(ok) - len(refused), "statuses": statuses,
        "answer_ms_mean": round(sum(times) / len(times), 1) if times else None,
        "answer_ms_p95": times[min(len(times) - 1, int(0.95 * (len(times) - 1) + 0.5))] if times else None,
        "answer_ms_max": times[-1] if times else None,
    }


async def whep_offer_once(host: str, port: int, target: str, headers: dict[str, str], source: str, seed: int,
                          timeout_s: float = STEP_TIMEOUT_S) -> dict:
    """One WHEP offer on a connection of its own, left unfinished (no ICE, no DELETE): the opening is the load."""
    t0 = time.monotonic()
    out: dict = {"status": None, "ms": None, "error": None}
    try:
        reader, writer = await connect(host, port, source, timeout_s)
    except (OSError, asyncio.TimeoutError) as err:
        out.update(error=error_name(err), ms=round((time.monotonic() - t0) * 1000))
        return out
    try:
        sdp = wire.whep_offer(random.Random(seed)).encode()
        writer.write(wire.http_request("POST", target, host, port,
                                       {**headers, "Content-Type": "application/sdp", "Connection": "close"}, sdp))
        await writer.drain()
        head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), timeout_s)
        out["status"] = wire.status_of(head)
    except (OSError, asyncio.TimeoutError, asyncio.IncompleteReadError, asyncio.LimitOverrunError) as err:
        out["error"] = error_name(err)
    finally:
        out["ms"] = round((time.monotonic() - t0) * 1000)
        writer.close()
    return out


async def rtsp_play_once(host: str, port: int, url: str, source: str, hold_until: float,
                         timeout_s: float = STEP_TIMEOUT_S) -> dict:
    """DESCRIBE, SETUP (interleaved over TCP) and PLAY, then hold the connection WITHOUT reading until `hold_until`
    (monotonic): a reader that never reads. The status is the first step's that was not 200, or PLAY's."""
    from clients.rtsp_swarm import parse_headers, video_control

    t0 = time.monotonic()
    out: dict = {"status": None, "step": None, "ms": None, "error": None}
    try:
        reader, writer = await connect(host, port, source, timeout_s)
    except (OSError, asyncio.TimeoutError) as err:
        out.update(error=error_name(err), ms=round((time.monotonic() - t0) * 1000))
        return out
    try:
        cseq = 0

        async def call(method: str, target: str, headers: dict[str, str]) -> tuple[int, dict, str]:
            nonlocal cseq
            cseq += 1
            writer.write(wire.rtsp_request(method, target, cseq, headers))
            await writer.drain()
            head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), timeout_s)
            status, hdrs = parse_headers(head.decode("latin-1", "replace").rstrip("\r\n"))
            length = int(hdrs.get("content-length", "0") or 0)
            body = await asyncio.wait_for(reader.readexactly(length), timeout_s) if 0 < length <= 65536 else b""
            return status, hdrs, body.decode("utf-8", "replace")

        out["step"] = "DESCRIBE"
        status, hdrs, sdp = await call("DESCRIBE", url, {"Accept": "application/sdp"})
        if status == 200:
            out["step"] = "SETUP"
            target = video_control(sdp, hdrs.get("content-base", url).rstrip("/")) or url
            status, hdrs, _ = await call("SETUP", target, {"Transport": "RTP/AVP/TCP;unicast;interleaved=0-1"})
        if status == 200:
            out["step"] = "PLAY"
            status, _, _ = await call("PLAY", url, {"Session": hdrs.get("session", "").split(";")[0], "Range": "npt=0.000-"})
        out["status"] = status
        if status == 200:
            await asyncio.sleep(max(0.0, hold_until - time.monotonic()))
    except (OSError, asyncio.TimeoutError, asyncio.IncompleteReadError, asyncio.LimitOverrunError) as err:
        out["error"] = error_name(err)
    finally:
        out["ms"] = round((time.monotonic() - t0) * 1000)
        writer.close()
    return out

