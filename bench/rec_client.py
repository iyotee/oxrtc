"""A playback client that times what it asks: MediaMTX's `/list` and `/get`, which oxrtc's
`playback.listen` answers byte for byte (PLAN-F19-REC.md 3.4), read the way REC2, REC3 and S02 need.

Standard library only (`http.client`): the client must cost the machine next to nothing, since it
runs while the server's CPU is being measured. Every function returns a plain dict and never raises
on a network or HTTP failure - a refused connection, a timeout and a 500 are figures of the run
(`ok: False` and an `error`), not a crash of the harness.

    spans = list_spans(base, "camera_1", headers)       # {"ok", "status", "seconds", "spans": [...]}
    got = get_range(base, "camera_1", start, 600, headers)   # {"ok", "ttfb_s", "bytes", "seconds", ...}
"""

from __future__ import annotations

import http.client
import json
import threading
import time
from datetime import datetime, timedelta
from urllib.parse import quote, urlencode, urlsplit


def _connect(base: str, timeout: float) -> http.client.HTTPConnection:
    parts = urlsplit(base)
    return http.client.HTTPConnection(parts.hostname, parts.port or 80, timeout=timeout)


def iso(moment: datetime) -> str:
    """An RFC 3339 time with its offset, as both servers' `start` takes it (a naive time is refused:
    the bench's clocks are all timezone-aware, D12)."""
    if moment.tzinfo is None:
        raise ValueError("iso: a playback time carries its timezone")
    return moment.isoformat(timespec="microseconds")


def parse_start(text: str) -> datetime:
    """An RFC 3339 `start` as MediaMTX writes it in `/list` (microseconds, an offset like +01:00 or Z)."""
    return datetime.fromisoformat(text.replace("Z", "+00:00"))


def list_spans(base: str, path: str, headers: dict[str, str] | None = None, *, timeout: float = 30.0) -> dict:
    """`GET /list?path=`: the spans the server finds, and how long it took to answer in full."""
    began = time.monotonic()
    out: dict = {"ok": False, "status": None, "seconds": None, "spans": [], "error": None}
    try:
        conn = _connect(base, timeout)
        try:
            conn.request("GET", "/list?" + urlencode({"path": path}), headers=headers or {})
            resp = conn.getresponse()
            body = resp.read()
            out["status"] = resp.status
        finally:
            conn.close()
        out["seconds"] = time.monotonic() - began
        if resp.status == 200:
            spans = json.loads(body.decode("utf-8"))
            if not isinstance(spans, list):
                raise ValueError("the list is not a JSON array")
            out["spans"] = spans
            out["ok"] = True
        else:
            out["error"] = f"HTTP {resp.status}: {body[:200].decode('utf-8', 'replace')}"
    except (OSError, ValueError, http.client.HTTPException) as err:
        out["seconds"] = time.monotonic() - began
        out["error"] = f"{type(err).__name__}: {err}"
    return out


def span_bounds(spans: list[dict]) -> tuple[datetime, float] | None:
    """(start of the first span, seconds from there to the end of the last), or None without a span."""
    if not spans:
        return None
    first = parse_start(spans[0]["start"])
    last = spans[-1]
    end = parse_start(last["start"]) + timedelta(seconds=float(last["duration"]))
    return first, (end - first).total_seconds()


def get_range(base: str, path: str, start: datetime, duration_s: float, headers: dict[str, str] | None = None, *,
              fmt: str = "fmp4", read: bool = True, timeout: float = 60.0, chunk: int = 65536,
              stop: threading.Event | None = None) -> dict:
    """`GET /get?path=&start=&duration=&format=`: the time to the headers, to the first body byte, to the
    end, and the bytes read. `read: False` stops after the first body byte (a time-to-first-byte probe).
    `stop` ends a long read early (the run is over)."""
    query = urlencode({"path": path, "start": iso(start), "duration": f"{duration_s:g}", "format": fmt},
                      quote_via=quote)
    out: dict = {"ok": False, "status": None, "headers_s": None, "ttfb_s": None, "seconds": None, "bytes": 0,
                 "error": None}
    began = time.monotonic()
    try:
        conn = _connect(base, timeout)
        try:
            conn.request("GET", "/get?" + query, headers=headers or {})
            resp = conn.getresponse()
            out["status"] = resp.status
            out["headers_s"] = time.monotonic() - began
            if resp.status != 200:
                out["error"] = f"HTTP {resp.status}: {resp.read(200).decode('utf-8', 'replace')}"
                return out
            first = resp.read(1)
            out["ttfb_s"] = time.monotonic() - began
            out["bytes"] = len(first)
            while read and first and not (stop and stop.is_set()):
                data = resp.read(chunk)
                if not data:
                    break
                out["bytes"] += len(data)
            out["ok"] = bool(first)
            if not first:
                out["error"] = "an empty body"
        finally:
            conn.close()
    except (OSError, http.client.HTTPException) as err:
        out["error"] = f"{type(err).__name__}: {err}"
    out["seconds"] = time.monotonic() - began
    return out


def concurrent_gets(base: str, path: str, start: datetime, duration_s: float, headers: dict[str, str] | None, count: int, *,
                    fmt: str = "fmp4", timeout: float = 120.0, stop: threading.Event | None = None) -> dict:
    """`count` gets of the same range at once, each read to its end: the wall time of the whole batch,
    the bytes of all, and each get's own figures."""
    results: list[dict | None] = [None] * count

    def one(i: int) -> None:
        results[i] = get_range(base, path, start, duration_s, headers, fmt=fmt, timeout=timeout, stop=stop)

    threads = [threading.Thread(target=one, args=(i,), daemon=True) for i in range(count)]
    began = time.monotonic()
    for t in threads:
        t.start()
    for t in threads:
        t.join(timeout=timeout + 5)
    seconds = time.monotonic() - began
    done = [r for r in results if r]
    total = sum(r["bytes"] for r in done)
    return {"count": count, "seconds": seconds, "bytes": total,
            "bytes_per_s": total / seconds if seconds > 0 else None,
            "ok": len(done) == count and all(r["ok"] for r in done), "gets": done}
