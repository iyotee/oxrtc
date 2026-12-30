"""The keys of a scenario whose cameras are PULLED over WebRTC (WR01-WR08; PLAN-F29-WEBRTCSRC.md WQ1).

Every other scenario reads its cameras over RTSP: the camera server (cams/publisher.py) serves each camera's
RTSP and every contender pulls it. These two keys change what the contenders pull from:

    camera_source   rtsp (default, the cameras' RTSP) | whep | ws
                    whep   the contender reads the camera server's WebRTC through WHEP: go2rtc and oxrtc as
                           `webrtc:http://<host>:<port>/api/webrtc?src=<camera>`, MediaMTX as
                           `whep://<host>:<port>/api/webrtc?src=<camera>`
                    ws     go2rtc's WebSocket dialect: `webrtc:ws://<host>:<port>/api/ws?src=<camera>` for go2rtc and
                           oxrtc; MediaMTX has no such dialect: its run is not made, and the session says why
    upstream        go2rtc (default) | mediamtx: the camera server the pull is made from, so that the rows are not
                    go2rtc-to-go2rtc alone. Both are reported apart (the key is part of the scenario). `ws` needs a
                    go2rtc upstream: MediaMTX serves WHEP only
    upstream_tcp    false (default) | true: the camera server's WebRTC listens on TCP only (go2rtc `listen:
                    "<host>:<port>/tcp"`, MediaMTX `webrtcLocalUDPAddress: ""` with `webrtcLocalTCPAddress`), so that a
                    contender must connect over ICE-TCP (WR07)

The media crosses the PC's LAN address, never the loopback one: go2rtc 1.9.15's WebRTC client does not connect
over 127.0.0.1 (measured 2026-12-01: its producer started, delivered nothing and was retried 30 s later), so the
camera server's WebRTC listener is on the LAN address (common.lan_address) and the run records that address with
its last octet stripped. The signalling (the HTTP request that carries the offer) stays on the loopback address:
measured 2026-12-14, both go2rtc and MediaMTX pull with loopback signalling and a LAN candidate, so the camera
server's control API is never opened to the network (go2rtc's API can start any program it is told to).
"""

from __future__ import annotations

SOURCES = ("rtsp", "whep", "ws")
UPSTREAMS = ("go2rtc", "mediamtx")
KEYS = frozenset({"camera_source", "upstream", "upstream_tcp", "impair"})
#: What `impair` may hold: clients/impair_model.Impairment's fields, and the directions it applies to.
IMPAIR_KEYS = frozenset({"loss", "burst", "duplicate", "reorder", "reorder_ms", "delay_ms", "jitter_ms", "rate_kbps", "seed",
                         "directions"})
#: The camera servers that answer each dialect.
SERVES = {"whep": frozenset(UPSTREAMS), "ws": frozenset({"go2rtc"})}
#: The feature a contender needs for a pulled scenario (servers/base.py `lacks`: oxrtc's own is probed).
FEATURE = "webrtc-pull"


def source(data: dict) -> str:
    """How the cameras are read by the contenders: `rtsp`, `whep` or `ws`."""
    return data.get("camera_source", "rtsp")


def upstream(data: dict) -> str:
    """The camera server a pulled scenario reads from (always `go2rtc` when the cameras are read over RTSP)."""
    return data.get("upstream", "go2rtc")


def tcp_only(data: dict) -> bool:
    """True when the camera server's WebRTC listens on TCP only (`upstream_tcp`)."""
    return bool(data.get("upstream_tcp", False))


def impair(data: dict) -> dict | None:
    """The `impair` key (what the media crosses on its way to the contender), or None."""
    return data.get("impair")


def pulled(data: dict) -> bool:
    """True when the contenders pull the cameras over WebRTC."""
    return source(data) != "rtsp"


def validate(data: dict, layout: str, error) -> None:
    """Check `camera_source` and `upstream` (`error` builds the exception to raise)."""
    present = KEYS & set(data)
    if not present:
        return
    if source(data) not in SOURCES:
        raise error(f"camera_source must be one of {list(SOURCES)}")
    if upstream(data) not in UPSTREAMS:
        raise error(f"upstream must be one of {list(UPSTREAMS)}")
    if not pulled(data):
        for key in ("upstream", "upstream_tcp", "impair"):
            if key in data:
                raise error(f"{key} belongs to camera_source: whep or ws (the cameras are read over RTSP)")
        return
    if not isinstance(data.get("upstream_tcp", False), bool):
        raise error("upstream_tcp is true or false")
    if layout != "plain":
        raise error("a pulled scenario has the plain layout (the real cameras and openIVR's streams are RTSP)")
    for key in ("family", "ingest", "stall", "rtmp", "flv", "push", "record", "playback"):
        if data.get(key) not in (None, False):
            raise error(f"camera_source {source(data)} is for the WebRTC viewers: no {key}")
    if (spec := impair(data)) is not None:
        if source(data) != "whep":
            raise error("impair is for camera_source: whep (the WebSocket signalling is not proxied)")
        if tcp_only(data):
            raise error("impair relays UDP: not with upstream_tcp")
        if not isinstance(spec, dict) or not spec or set(spec) - IMPAIR_KEYS:
            raise error(f"impair is a mapping of {sorted(IMPAIR_KEYS)}")
        if spec.get("directions", "both") not in ("both", "down", "up"):
            raise error("impair.directions is both, down or up")
        try:
            from clients.udp_impair import Impairment

            Impairment(**{k: v for k, v in spec.items() if k != "directions"}).check()
        except (TypeError, ValueError) as err:
            raise error(f"impair: {err}") from None
    if upstream(data) not in SERVES[source(data)]:
        raise error(f"camera_source {source(data)} needs a go2rtc upstream: {upstream(data)} has no such dialect")


def features(data: dict) -> list[str]:
    """What a contender must offer to run this scenario (empty for the cameras read over RTSP)."""
    return [FEATURE] if pulled(data) else []


def unsupported(data: dict, server_cls) -> str | None:
    """Why this contender has no run of the scenario, or None: it reads the dialect, and has the feature."""
    if not pulled(data):
        return None
    return server_cls.pull_unsupported(source(data), upstream(data)) or server_cls.lacks(FEATURE)


def facts(data: dict, lan: str | None, camera_server: str | None) -> dict:
    """What a run says of its pulled cameras (never the machine's own address: its network, last octet stripped)."""
    from common import lan_label

    return {
        "camera_source": source(data),
        "upstream": upstream(data),
        "upstream_tcp": tcp_only(data),
        "impair": impair(data),
        "camera_server": camera_server,
        "lan": lan_label(lan) if lan else None,
        "signalling": "127.0.0.1",
        "why_lan": "go2rtc 1.9.15's WebRTC client does not connect over 127.0.0.1 (measured 2026-12-01): "
                   "the camera server's WebRTC listener is on the LAN address, for every contender alike",
    }
