"""What the three ONVIF drivers (families/onvif_source.py, onvif_device.py, onvif_discovery.py) share.

The fixture camera of a run, the pieces of time the scenario's length scales, the cold start of N sources read at once and
the reading of a discovery answer. Nothing here starts the server under test: the drivers do (`MANAGES_SERVER`), once for
every size, because a size is a server of its own.
"""

from __future__ import annotations

import json
import os
import threading
import time
from urllib.parse import urlparse

import onvif_keys
from cams.onvif_camera import Fixture, Quirks
from cams.publisher import stream_names
from clients.first_keyframe import first_keyframe
from clients.onvif_client import percentile
from sample import TreeSampler, summarize

#: A cold read that has not produced a picture after this long is a failure of the contender, not of the clock.
COLD_TIMEOUT_S = 40.0
ZEEP_PYTHON_ENV = "OXRTC_ZEEP_PYTHON"


def scale(run) -> float:
    """How much of the scenario's own length this run has (`--duration 20` against a 360 s scenario is a smoke run)."""
    return min(1.0, float(run.duration) / float(run.data["duration_s"])) if run.data.get("duration_s") else 1.0


def seconds(run, wanted: float, floor: float = 2.0) -> float:
    """`wanted` seconds, shortened with the run, never under `floor`."""
    return max(floor, wanted * scale(run))


def fixture(run, devices: int = 1, profiles: int = 1, auth: str = "wsse", host: str = "127.0.0.1") -> Fixture:
    """The fixture camera, its RTSP address the camera server's first camera (through the fixture's own relay)."""
    return Fixture(devices, profiles, quirks=Quirks(auth=auth), host=host,
                   rtsp_target=("127.0.0.1", run.cam_server.rtsp_port), rtsp_path=stream_names(1)[0]).start()


def source_url(fx: Fixture, device=None) -> str:
    """The `onvif://` address of a fixture device, with the credential the fixture asks for."""
    d = device or fx.devices[0]
    return f"onvif://{d.user}:{fx.password}@{d.host}:{d.port}"


def tree(pid: int):
    """A started sampler of the server tree (the caller stops it)."""
    return TreeSampler(pid).start()


def window(samples: list[dict], skip_s: float = 1.0) -> dict:
    """The figures of a window: CPU of the tree, of the process, and the resident memory."""
    out = summarize(samples, skip_s=skip_s)
    return {"cpu_pct_core": out.get("cpu_pct_core_mean"), "cpu_server_pct_core": out.get("cpu_server_pct_core_mean"),
            "rss_mb": out.get("rss_mb_mean"), "rss_mb_max": out.get("rss_mb_max"), "threads_max": out.get("threads_max"),
            "handles_max": out.get("handles_max")}


def cold_starts(port: int, streams: list[str], codec: str = "h264") -> list[dict]:
    """The first read of every stream at once: wall ms from the request to the stream described and to its first keyframe.

    One thread a stream, each a raw RTSP reader (clients/first_keyframe.py) that asks again until the server describes the
    stream; the request time is taken in the thread, just before its first DESCRIBE."""
    out: list[dict] = [{} for _ in streams]

    def one(i: int, stream: str) -> None:
        began = time.time() * 1000
        described, keyframe = first_keyframe(port, stream, codec, COLD_TIMEOUT_S)
        out[i] = {"stream": stream, "described_ms": None if described is None else round(described - began, 1),
                  "first_frame_ms": None if keyframe is None else round(keyframe - began, 1)}

    threads = [threading.Thread(target=one, args=(i, s), daemon=True) for i, s in enumerate(streams)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(COLD_TIMEOUT_S + 10)
    return out


def spread(values: list[float | None]) -> dict:
    """median, p95 and max of the figures that exist, and how many streams never produced one."""
    have = sorted(v for v in values if v is not None)
    return {"n": len(values), "missing": len(values) - len(have), "median": percentile(have, 0.5),
            "p95": percentile(have, 0.95), "max": have[-1] if have else None}


def discovered(body: bytes) -> list[dict]:
    """The devices a `/api/onvif` answer lists, as {host, port, url}: go2rtc's shape (`sources`), and `devices` for any
    other. An entry without a readable address has host None (it is counted, never dropped)."""
    try:
        data = json.loads(body.decode("utf-8", "replace"))
    except ValueError:
        return []
    items = data.get("sources", data.get("devices")) if isinstance(data, dict) else data
    out = []
    for item in items if isinstance(items, list) else []:
        raw = (item.get("url") or item.get("xaddr") or "") if isinstance(item, dict) else ""
        parsed = urlparse(raw if "://" in raw else f"//{raw}")
        out.append({"host": parsed.hostname, "port": parsed.port, "url": "<redacted>" if parsed.password else raw})
    return out


def judge(found: list[dict], iface: str, ports: list[int]) -> dict:
    """What discovery got right of the fixture's devices: `found` reachable at the interface and the device's own port;
    `wrong` entries for a fixture port at another address (an address nobody can use: 0.0.0.0, a made-up one);
    `foreign` entries that are not the fixture's (counted, never named: another device of a LAN is not ours to print);
    `missing` fixture devices with no right entry."""
    good = {p for p in ports}
    right = {f["port"] for f in found if f["host"] == iface and f["port"] in good}
    wrong = [f for f in found if f["port"] in good and f["host"] != iface]
    foreign = [f for f in found if f["port"] not in good]
    return {"listed": len(found), "found": len(right), "wrong": len(wrong), "foreign": len(foreign),
            "missing": len(good - right), "duplicates": len(found) - len({(f["host"], f["port"]) for f in found})}


def zeep_python() -> str | None:
    """The interpreter that has onvif-zeep-async 4.3.0 (the correctness gate's), or None."""
    path = os.environ.get(ZEEP_PYTHON_ENV)
    return path if path and os.path.isfile(path) else None


def auth(run) -> str:
    return onvif_keys.settings(run.data)["auth"]
