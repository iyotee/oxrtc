"""The keys of a scenario that reads a camera through the RTSPtoWeb shim (HA02, HA02W, HA02L, HA02K; PLAN-N-HASS.md HASRIG3).

Home Assistant's older `rtsp_to_webrtc` integration (library `rtsp-to-webrtc` 0.6.1) does not read a configured
stream: it makes one. A viewer asks `GET /streams`, adds the camera's RTSP address with
`POST /stream/<id>/add` (or edits it) and posts its offer to `POST /stream/<id>/channel/0/webrtc`. The contender
starts with NO stream; the camera is an RTSP address the viewer hands over.

    shim:
      protocol   rtsptoweb (default)   RTSPtoWeb's API, the one the library picks when a server answers both
                 rtsptowebrtc          the older server's `POST /stream` (url + sdp64), which makes an ephemeral stream

A scenario with a `shim:` key is for the layout `plain`, one camera, and its WebRTC viewers (`webrtc:`) or its
`family:` (shim_library, shim_leak) do the asking. The contender is asked what it can do (`shim_unsupported`), a
binary that lacks the routes is skipped saying so (`FEATURES`, probed from its OpenAPI description).
"""

from __future__ import annotations

KEYS = frozenset({"shim"})
#: The family kinds (bench/families/<kind>.py) of a shim scenario: 50 offers of the library, a leak check.
KINDS = frozenset({"shim_library", "shim_leak"})
PROTOCOLS = ("rtsptoweb", "rtsptowebrtc")
#: The feature a contender needs for each protocol: oxrtc's own are probed (oxrtc_probe.py).
FEATURES = {"rtsptoweb": "rtsptoweb-shim", "rtsptowebrtc": "rtsptowebrtc-shim"}
#: The stream id a viewer uses (the library's own is a hash of the address; any id of the allowed alphabet does).
STREAM_ID = "ha_cam1"
#: Keys a shim scenario does not take (each has a layout or a camera of its own).
EXCLUDED = ("hass", "ingest", "stall", "rtmp", "flv", "push", "record", "playback", "always", "netem",
            "camera_source", "upstream", "preloads", "rtsp")


def shim(data: dict) -> dict | None:
    """The scenario's `shim:` settings with their defaults, or None for a scenario that has none."""
    raw = data.get("shim")
    if raw is None:
        return None
    return {"protocol": raw.get("protocol", "rtsptoweb")}


def is_shim(data: dict) -> bool:
    return "shim" in data


def protocol(data: dict) -> str:
    return (shim(data) or {}).get("protocol", "rtsptoweb")


def validate(data: dict, layout: str, count: int, error) -> None:
    """Check the `shim:` key (`error` builds the exception to raise)."""
    kind = (data.get("family") or {}).get("kind")
    if kind in KINDS and "shim" not in data:
        raise error(f"the family {kind} needs a shim: key")
    if "shim" not in data:
        return
    raw = data["shim"]
    if raw is None:
        raw = {}
    if not isinstance(raw, dict) or set(raw) - {"protocol"}:
        raise error("shim is {protocol: rtsptoweb|rtsptowebrtc}")
    if raw.get("protocol", "rtsptoweb") not in PROTOCOLS:
        raise error(f"shim.protocol must be one of {list(PROTOCOLS)}")
    if layout != "plain":
        raise error("a shim scenario has the layout plain")
    if count != 1:
        raise error("a shim scenario has one camera: cameras.count 1")
    for key in EXCLUDED:
        if data.get(key) not in (None, False):
            raise error(f"a shim scenario asks the shim for its pictures: no {key}")
    for group in data.get("webrtc") or []:
        if group.get("want", "copy") != "copy":
            raise error("the shim's WebRTC answers the camera as it is: want copy")


def features(data: dict) -> list[str]:
    """What a contender must offer to run this scenario (probed for oxrtc; asked by the adapter for the others)."""
    return [FEATURES[protocol(data)]] if is_shim(data) else []


def reason(data: dict, server_cls) -> str | None:
    """Why the adapter has no run of the scenario, or None: nothing is started to ask (the tables use it)."""
    if not is_shim(data):
        return None
    kind = (data.get("family") or {}).get("kind")
    if kind in server_cls.unsupported:  # a check of the shim's own registry (HA02K): a reference has none
        return server_cls.unsupported[kind]
    return server_cls.shim_unsupported(protocol(data))


def unsupported(data: dict, server_cls) -> str | None:
    """Why this contender has no run of the scenario, or None: it has the routes for the protocol. A reference's
    reason is said as such (the adapter's), a binary's missing routes as what the binary lacks."""
    if not is_shim(data):
        return None
    return reason(data, server_cls) or server_cls.lacks(FEATURES[protocol(data)])


#: How long the shim's routes may take to answer after the server's API does. go2rtc 1.9.15 opens its API first and
#: registers `/static` and `/streams` (its `hass` module) several seconds later: 404 until then (measured 2026-12-28).
READY_S = 45.0


def wait_ready(server, timeout: float = READY_S) -> bool:
    """Wait until the shim answers `GET /streams` with 200 (not the API alone); False when it does not in `timeout`."""
    from common import wait_until

    return wait_until(lambda: server.request("GET", f"http://127.0.0.1:{server.api_port}/streams")[0] == 200,
                      timeout, 0.5)


def camera_body(url: str, stream_id: str = STREAM_ID) -> dict:
    """The body of RTSPtoWeb's add, as the library writes it (`offer_stream_id`)."""
    return {"name": stream_id, "channels": {"0": {"name": "ch1", "url": url}}}


def spec(proto: str, camera_url: str, stream_id: str = STREAM_ID) -> dict:
    """What the probe needs to ask the shim for a picture (clients/whep_probe.mjs `shim`): the addresses are
    paths of the origin the page is served from, so that every request is same-origin."""
    out = {"protocol": proto, "id": stream_id, "url": camera_url}
    if proto == "rtsptoweb":
        out.update({
            "streams": "/streams",
            "add": f"/stream/{stream_id}/add",
            "edit": f"/stream/{stream_id}/edit",
            "webrtc": f"/stream/{stream_id}/channel/0/webrtc",
            "body": camera_body(camera_url, stream_id),
        })
    else:
        out.update({"stream": "/stream"})
    return out
