"""X01's attacks as a scenario file asks for them, and the figures a phase keeps.

Each `attack_*` runs in a thread of its own (an asyncio loop) beside the normal viewer, calls `hooks.ready(wall ms)`
once the attack has taken hold (the last connection tried, the first offer sent) and returns plain data.
"""

from __future__ import annotations

import asyncio
import time
from urllib.parse import urlsplit

from clients import hostile
from clients import hostile_wire as wire

HOST = "127.0.0.1"
#: What an attack on a listener says first and drips after: a request that is never finished.
SLOW = {
    "http": (b"GET /api HTTP/1.1\r\nHost: 127.0.0.1\r\n", b"a"),
    "rtsp": (b"OPTIONS rtsp://127.0.0.1/ RTSP/1.0\r\nCSeq: 1\r\n", b"a"),
}


def listener_ports(server, listeners: list[str]) -> tuple[dict[str, int], str | None]:
    """The port of each listener a phase names, or why the server has none of them (no row for it)."""
    have = server.hostile_listeners()
    ports = {}
    for name in listeners:
        port = have.get(name)
        if port is None:
            return {}, server.hostile_unsupported.get(name, f"no {name} listener")
        ports[name] = port
    return ports, None


def attack_hold(spec: dict, ports: dict[str, int], scale: float, hooks) -> dict:
    """Idle connections (count each, spec.hold_s) or slow ones (spec.kind == "slow": a byte every interval_s)."""
    slow = spec["kind"] == "slow"
    seconds = max(3.0, float(spec["hold_s"]) * scale)

    async def main():
        hostile.quiet_loop()
        first = []

        def ready(ms: float) -> None:
            if not first:
                first.append(ms)
                hooks.ready(ms)

        jobs = []
        for name, port in ports.items():
            initial, drip = SLOW.get(name, (b"", b"a")) if slow else (b"", None)
            jobs.append(hostile.hold(HOST, port, int(spec["count"]), seconds, hostile.sources(int(spec.get("sources", 1))),
                                     initial=initial, drip=drip if slow else None,
                                     interval_s=float(spec.get("interval_s", 3.0)), on_ready=ready))
        return dict(zip(ports, await asyncio.gather(*jobs)))

    return asyncio.run(main())


def oversized_request(what: str, size: int, server, ports: dict[str, int], auth: bool) -> tuple[str, tuple]:
    """(function name, arguments) of one oversized request of kind `what`: the bytes and where they go."""
    headers = server.auth_header() if auth else {}
    stream = server.stream(1)
    if what == "http_header":
        return "send", (ports["http"], wire.padded_http_header("/api", HOST, ports["http"], size, headers))
    if what in ("rtsp_describe", "rtsp_setup"):
        url = f"rtsp://{HOST}:{ports['rtsp']}/{stream}"
        if what == "rtsp_describe":
            return "send", (ports["rtsp"], wire.padded_rtsp("DESCRIBE", url, size, {"Accept": "application/sdp"}))
        return "send", (ports["rtsp"], wire.padded_rtsp("SETUP", url + "/trackID=0", size,
                                                         {"Transport": "RTP/AVP/TCP;unicast;interleaved=0-1"}))
    if what == "whep_offer":
        url = urlsplit(server.whep_url(stream))
        target = url.path + ("?" + url.query if url.query else "")
        import random

        body = wire.whep_offer(random.Random(5), size).encode()
        return "send", (url.port, wire.http_request("POST", target, HOST, url.port,
                                                     {**headers, "Content-Type": "application/sdp"}, body))
    if what == "ws_message":
        return "ws", (ports["http"], f"{server.ws_path(stream)}", headers, wire.ws_text_message(size))
    raise ValueError(f"no oversized request {what!r}")


def attack_oversize(spec: dict, server, ports: dict[str, int], scale: float, hooks) -> dict:
    repeat = max(2, round(int(spec.get("repeat", 8)) * scale))
    size, gap = int(spec.get("bytes", 1 << 20)), float(spec.get("gap_s", 1.0))
    what, auth = spec["what"], bool(spec.get("auth", True))
    sources = hostile.sources(int(spec.get("sources", 1)))

    async def main():
        hostile.quiet_loop()
        kind, args = oversized_request(what, size, server, ports, auth)
        hooks.ready(time.time() * 1000)
        results = []
        for i in range(repeat):
            src = sources[i % len(sources)]
            if kind == "send":
                results.append(await hostile.send_and_read(HOST, args[0], args[1], src))
            else:
                results.append(await hostile.ws_send_message(HOST, args[0], args[1], args[2], args[3], src))
            await asyncio.sleep(gap)
        return results

    results = asyncio.run(main())
    return summarize_oversized(results, what, size)


def summarize_oversized(results: list[dict], what: str, size: int) -> dict:
    """How the server answered each oversized request: refused (4xx/5xx, a closing, a close frame), taken (2xx, a reply), no answer."""
    refused = taken = silent = 0
    seen: dict[str, int] = {}
    for r in results:
        status = r.get("upgrade") if what == "ws_message" else r.get("status")
        code = r.get("close_code")
        if what == "ws_message" and status == 101:
            label = f"ws close {code}" if code is not None else ("ws reply" if r.get("replied") else f"ws {r.get('ended')}")
            bad = code is not None or r.get("ended") in ("eof", "reset") and not r.get("replied")
            good = bool(r.get("replied"))
        elif status:
            label, bad, good = str(status), status >= 400, 200 <= status < 300
        elif r.get("ended") in ("eof", "reset") or r.get("error") in ("reset", "ConnectionAbortedError", "BrokenPipeError"):
            label, bad, good = f"closed ({r.get('ended') or r.get('error')})", True, False
        else:
            label, bad, good = f"no answer ({r.get('ended') or r.get('error')})", False, False
        seen[label] = seen.get(label, 0) + 1
        refused += bad
        taken += good
        silent += not (bad or good)
    times = [r["ms"] for r in results if r.get("ms") is not None]
    return {"what": what, "bytes": size, "requests": len(results), "refused": refused, "taken": taken, "no_answer": silent,
            "answers": seen, "answer_ms_mean": round(sum(times) / len(times)) if times else None}


def attack_burst(spec: dict, server, ports: dict[str, int], scale: float, hooks) -> dict:
    seconds = max(5.0, float(spec["seconds"]) * scale)
    rate = float(spec["rate"])
    sources = hostile.sources(int(spec.get("sources", 1)))

    async def main():
        hostile.quiet_loop()
        if spec["kind"] == "burst_whep":
            url = urlsplit(server.whep_url(server.stream(1)))
            target = url.path + ("?" + url.query if url.query else "")
            opener = lambda i, src: hostile.whep_offer_once(HOST, url.port, target, server.auth_header(), src, i)  # noqa: E731
        else:
            until = time.monotonic() + seconds + 3.0
            rtsp_url = f"rtsp://{HOST}:{ports['rtsp']}/{server.stream(1)}"
            opener = lambda i, src: hostile.rtsp_play_once(HOST, ports["rtsp"], rtsp_url, src, until)  # noqa: E731
        return await hostile.burst(opener, rate, seconds, sources, on_ready=hooks.ready)

    return asyncio.run(main())
