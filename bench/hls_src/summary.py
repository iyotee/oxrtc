"""What an origin's request log says a client did: the figures of the matrix's cells, read from JSON lines.

Pure functions over `Origin.log` entries (dicts of time, method, path, query, status, bytes, client, headers),
so a cell's figure is a count or a time at the origin, never a server's own account of itself.
"""

from __future__ import annotations

import re
import statistics
from collections import Counter
from urllib.parse import parse_qs

MEDIA = (".ts", ".m4s", ".mp4", ".aac", ".mp3", ".ac3", ".webm", ".cmfv", ".cmfa")


def _kind(path: str) -> str:
    if path.endswith(".m3u8"):
        return "playlist"
    if path.endswith((".key", ".bin")) or "key" in path.rsplit("/", 1)[-1]:
        return "key"
    if path.rsplit("/", 1)[-1].endswith("init.mp4"):
        return "init"
    return "media" if path.endswith(MEDIA) else "other"


def _index(path: str) -> int | None:
    found = re.findall(r"(\d+)(?=\.\w+$)", path.rsplit("/", 1)[-1])
    return int(found[-1]) if found else None


def summarize(log: list[dict]) -> dict:
    """The facts of one run: counts, timings and the header names a client sent."""
    tls = [e for e in log if e["method"] == "TLS"]
    reqs = [e for e in log if e["method"] != "TLS"]
    out: dict = {"requests": len(reqs), "tls_handshakes": len(tls), "alpn_offered": sorted({a for e in tls for a in e.get("alpn_offered", [])}),
                 "alpn_selected": sorted({str(e["alpn"]) for e in reqs if "alpn" in e})}
    if not reqs:
        return out
    by_kind: dict[str, list[dict]] = {}
    for e in reqs:
        by_kind.setdefault(_kind(e["path"]), []).append(e)
    span = max(reqs[-1]["t"] - reqs[0]["t"], 0.001)
    out |= {"first_t": reqs[0]["t"], "last_t": reqs[-1]["t"], "per_second": round(len(reqs) / span, 2),
            "counts": {k: len(v) for k, v in by_kind.items()}, "statuses": dict(Counter(e["status"] for e in reqs)),
            "connections": len({e["client"] for e in reqs}), "bytes": sum(e["bytes"] for e in reqs)}
    # playlist reloads: the interval between two requests of the same media playlist
    paths = Counter(e["path"] for e in by_kind.get("playlist", []))
    if paths:
        busiest, _ = paths.most_common(1)[0]
        times = [e["t"] for e in by_kind["playlist"] if e["path"] == busiest]
        gaps = [round((b - a) * 1000) for a, b in zip(times, times[1:])]
        out["playlist"] = {"path": busiest, "requests": len(times), "reload_ms_median": round(statistics.median(gaps)) if gaps else None,
                           "reload_ms_min": min(gaps) if gaps else None, "reload_ms_max": max(gaps) if gaps else None,
                           "paths": sorted(paths), "first_t": times[0]}
    media = by_kind.get("media", [])
    if media:
        names = []
        for e in media:
            if e["path"] not in names:
                names.append(e["path"])
        out["media"] = {"first": names[0], "first_index": _index(names[0]), "first_t": media[0]["t"], "distinct": len(names), "requests": len(media),
                        "order": names[:10], "refetched": len(media) - len(names)}
    headers = [e["headers"] for e in reqs]
    out["headers"] = {
        "user_agent": sorted({h.get("user-agent", "") for h in headers}),
        "accept_encoding": sorted({h.get("accept-encoding", "") for h in headers}),
        "accept": sorted({h.get("accept", "") for h in headers}),
        "names": sorted({k for h in headers for k in h} - {"host"}),
        "cookie": sum(1 for h in headers if "cookie" in h),
        "authorization": sorted({h["authorization"].split(" ")[0] for h in headers if "authorization" in h}),
        "range": sorted({h["range"] for h in headers if "range" in h})[:6],
        "range_requests": sum(1 for h in headers if "range" in h),
        "conditional": sum(1 for h in headers if "if-none-match" in h or "if-modified-since" in h),
        "connection_close": sum(1 for h in headers if h.get("connection", "").lower() == "close"),
    }
    queries = Counter(k for e in by_kind.get("playlist", []) for k in parse_qs(e["query"]))
    out["playlist_query_keys"] = dict(queries)
    out["gzip_served"] = sum(1 for e in reqs if e.get("gzip"))
    out["faults"] = dict(Counter(e["fault"] for e in reqs if e.get("fault")))
    return out


def after(log: list[dict], seconds: float, kind: str = "playlist") -> int:
    """How many requests of `kind` (playlist, media...) arrived at or after origin age `seconds`."""
    return sum(1 for e in log if e["method"] != "TLS" and e["t"] >= seconds and _kind(e["path"]) == kind)


def window(log: list[dict], start: float, end: float, kind: str | None = None) -> list[dict]:
    return [e for e in log if e["method"] != "TLS" and start <= e["t"] < end and (kind is None or _kind(e["path"]) == kind)]
