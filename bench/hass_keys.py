"""The keys of a scenario whose camera is a Home Assistant camera (HA01, HA01C, HA03*; PLAN-N-HASS.md HASRIG2).

A `hass:` scenario has the layout `hass`: ONE camera entity (`camera.cam1`) of a stand-in Home Assistant
(crates/hass/examples/fake_ha.rs) whose pictures come from the bench's camera server, and every contender's stream
is a `hass://` source that dials that stand-in. The viewers are the scenario's own (`webrtc:` groups), exactly as
for any other row.

    hass:
      protocol   current (default) | legacy
                 current  the protocol of Home Assistant 2026.11 (camera/webrtc/offer, a subscription with trickle)
                 legacy   the one go2rtc 1.9.15 speaks (camera/web_rtc_offer, one answer, discovery by
                          frontend_stream_type), emulated by the stand-in's `--legacy`: Home Assistant up to 2024.10.
                          No current Home Assistant speaks it: the table says so
      mode       webrtc (default) | mjpeg | hls | snapshot: the `#mode=` of oxrtc's source (HA03*). go2rtc 1.9.15
                 and MediaMTX 1.21.3 have no such modes: their runs are not made, and the session says why

The stand-in forwards each offer to the camera server's WHEP exactly as Home Assistant's go2rtc integration does
(`--provider <camera server> --stream <name>`), so the picture is the same for every contender and the stand-in's
own cost is outside the server under test (a separate process). The camera server's WebRTC listener is on the
PC's LAN address as in pull_keys.py: go2rtc 1.9.15's WebRTC client does not connect over 127.0.0.1.
"""

from __future__ import annotations

from pathlib import Path

KEYS = frozenset({"hass"})
LAYOUT = "hass"
PROTOCOLS = ("current", "legacy")
MODES = ("webrtc", "mjpeg", "hls", "snapshot")
#: The one camera entity of the stand-in.
ENTITY = "camera.cam1"
#: The feature a contender needs: oxrtc's own is probed (`/api/schemes` lists `hass`).
FEATURE = "hass-source"

#: What the stand-in's source must hold for a run to be possible (a marker, so that a scenario flips from skipped
#: to run by itself when the step that teaches the stand-in lands, with no edit here): the forwarding to a provider
#: (HASAPI3), the legacy protocol (HASAPI4), the HTTP views (HASAPI5).
STAND_IN = Path(__file__).resolve().parent.parent / "crates" / "hass"
NEEDS = {
    "provider": ('"--provider"', "crates/hass/examples/fake_ha.rs", "HASAPI3: forwarding the offer to a provider"),
    "legacy": ('"--legacy"', "crates/hass/examples/fake_ha.rs", "HASAPI4: the legacy protocol"),
    "mjpeg": ("camera_proxy_stream", "crates/hass/src/fake", "HASAPI5: the HTTP views (camera_proxy_stream)"),
    "snapshot": ("camera_proxy", "crates/hass/src/fake", "HASAPI5: the HTTP views (camera_proxy)"),
    "hls": ("master_playlist", "crates/hass/src/fake", "HASAPI5: the HLS view (master_playlist)"),
}


def hass(data: dict) -> dict | None:
    """The scenario's `hass:` settings with their defaults, or None for a scenario that has none."""
    raw = data.get("hass")
    if raw is None:
        return None
    return {"protocol": raw.get("protocol", "current"), "mode": raw.get("mode", "webrtc")}


def protocol(data: dict) -> str:
    return (hass(data) or {}).get("protocol", "current")


def mode(data: dict) -> str:
    return (hass(data) or {}).get("mode", "webrtc")


def is_hass(data: dict) -> bool:
    return data.get("layout") == LAYOUT


def validate(data: dict, layout: str, count: int, error) -> None:
    """Check the `hass:` key (`error` builds the exception to raise)."""
    if layout != LAYOUT:
        if "hass" in data:
            raise error("hass: belongs to the layout hass")
        return
    raw = data.get("hass")
    if raw is None:
        raw = {}
    if not isinstance(raw, dict) or set(raw) - {"protocol", "mode"}:
        raise error("hass is {protocol: current|legacy, mode: webrtc|mjpeg|hls|snapshot}")
    settings = {"protocol": raw.get("protocol", "current"), "mode": raw.get("mode", "webrtc")}
    if settings["protocol"] not in PROTOCOLS:
        raise error(f"hass.protocol must be one of {list(PROTOCOLS)}")
    if settings["mode"] not in MODES:
        raise error(f"hass.mode must be one of {list(MODES)}")
    if settings["protocol"] == "legacy" and settings["mode"] != "webrtc":
        raise error("the legacy protocol has WebRTC only: hass.mode webrtc")
    if count != 1:
        raise error("a hass scenario has one camera (the stand-in's camera.cam1): cameras.count 1")
    for key in ("family", "ingest", "stall", "rtmp", "flv", "push", "record", "playback", "always", "netem",
                "camera_source", "upstream"):
        if data.get(key) not in (None, False):
            raise error(f"a hass scenario has WebRTC viewers of the hass: stream: no {key}")


def needs(data: dict) -> list[str]:
    """The names (keys of NEEDS) of what the stand-in must have for this scenario."""
    out = ["provider"]
    if protocol(data) == "legacy":
        out.append("legacy")
    if mode(data) in ("mjpeg", "hls", "snapshot"):
        out.append(mode(data))
    return out


def stand_in_lacks(data: dict, root: Path | None = None) -> str | None:
    """Why the stand-in of THIS tree cannot serve the scenario yet, or None. Read in its source, so that nothing
    is started to ask: the scenario is skipped with the step that is missing, and runs once that step is merged."""
    base = (root or STAND_IN.parent.parent)
    for name in needs(data):
        marker, where, step = NEEDS[name]
        path = base / where
        files = [path] if path.is_file() else sorted(path.rglob("*.rs")) if path.is_dir() else []
        if not any(marker in f.read_text(encoding="utf-8", errors="replace") for f in files):
            return f"the stand-in Home Assistant of this tree has no {name} yet ({step})"
    return None


def features(data: dict) -> list[str]:
    """What a contender must offer to run this scenario (probed for oxrtc; asked by the adapter for the others)."""
    return [FEATURE] if is_hass(data) else []


def unsupported(data: dict, server_cls, root: Path | None = None) -> str | None:
    """Why this contender has no run of the scenario, or None: it can read the protocol and the mode, it has the
    source, and the stand-in is able to be its Home Assistant. A reference's reason is said as such."""
    if not is_hass(data):
        return None
    return (server_cls.hass_unsupported(protocol(data), mode(data)) or server_cls.lacks(FEATURE)
            or stand_in_lacks(data, root))

