"""The keys of the ONVIF scenarios (OV01, OV02, OV03; PLAN-F18-ONVIF.md OVD3).

An ONVIF scenario is a family scenario (`family: {kind: onvif_source | onvif_device | onvif_discovery}`, the drivers are
bench/families/onvif_*.py) with a top key `onvif:` holding its parameters. A run starts the fixture camera
(cams/onvif_camera.py) and the server under test itself, once for every size of the scenario.

    onvif_source     OV01  the server reads `onvif://` sources of the fixture camera
      sizes            [1, 16, 64]  the numbers of sources, one server start each
      readers          16           readers of the first sources while the CPU is measured
      settle_s         4            the quiet before the idle window; measure_s its length (10)
      auth             wsse         what the fixture asks for (none|wsse|digest|basic|any)
    onvif_device     OV02  the server answers SOAP as a device (`/onvif/device_service`)
      streams          [1, 64, 256] the numbers of streams it serves, one server start each
      concurrency      [1, 16, 128] the requests in flight, one load of `seconds` each (30)
    onvif_discovery  OV03  discovery by WS-Discovery on the fixture's devices
      devices          [1, 10, 50]  the numbers of fixture devices answering a Probe
      flood            {seconds: 10, rate: 200}  the Probe flood the responder row is measured under (oxrtc only)

What a contender lacks is asked of it: MediaMTX has no ONVIF at all and its rows say so ("unsupported by the reference",
which is neither a row oxrtc loses nor one it has no verdict on); oxrtc's own are probed in servers/oxrtc_probe.py, so that
a scenario whose step has not landed yet is skipped with the step that is missing, and runs by itself once it has.
"""

from __future__ import annotations

import re
from pathlib import Path

KEYS = frozenset({"onvif"})
KINDS = ("onvif_source", "onvif_device", "onvif_discovery")
AUTHS = ("none", "wsse", "digest", "basic", "any")
#: kind -> the feature a contender needs (`Server.lacks`): the source, the device, the discovery client.
FEATURES = {"onvif_source": "onvif-source", "onvif_device": "onvif-server", "onvif_discovery": "onvif-discovery"}
MAX_SIZE = {"onvif_source": 64, "onvif_device": 256, "onvif_discovery": 50}
MAX_CONCURRENCY = 256
MAX_SECONDS = 600

DEFAULTS = {
    "onvif_source": {"sizes": [1, 16, 64], "readers": 16, "settle_s": 4, "measure_s": 10, "auth": "wsse", "recovery": True},
    "onvif_device": {"streams": [1, 64, 256], "concurrency": [1, 16, 128], "seconds": 30, "auth": "wsse"},
    "onvif_discovery": {"devices": [1, 10, 50], "flood": {"seconds": 10, "rate": 200}, "auth": "wsse"},
}
#: Where oxrtc's own configuration says it has the interface key of the discovery client: the tree's marker (as
#: hass_keys.py does for the stand-in), so that nothing is probed on a LAN until the key that pins it exists.
ROOT = Path(__file__).resolve().parent.parent
PINNING = (r"\bwsd\b", "crates/api/src", "OVD1/OVD2: the wsd.interfaces key that pins discovery to one interface")


def kind(data: dict) -> str | None:
    fam = data.get("family") or {}
    return fam.get("kind") if fam.get("kind") in KINDS else None


def is_onvif(data: dict) -> bool:
    return kind(data) is not None


def settings(data: dict) -> dict:
    """The scenario's `onvif:` keys with their defaults."""
    k = kind(data)
    return {**DEFAULTS[k], **(data.get("onvif") or {})} if k else {}


def _ints(value, name: str, top: int, error) -> None:
    if not isinstance(value, list) or not value or not all(isinstance(v, int) and not isinstance(v, bool) and 1 <= v <= top
                                                           for v in value):
        raise error(f"onvif.{name} is a non-empty list of numbers, each 1..{top}")


def _number(value, name: str, low: float, high: float, error) -> None:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not low <= value <= high:
        raise error(f"onvif.{name} must be {low:g}..{high:g}")


def validate(data: dict, error) -> None:
    """Check the `onvif:` key (`error` builds the exception to raise)."""
    k = kind(data)
    if k is None:
        if "onvif" in data:
            raise error("onvif: belongs to the family kinds " + ", ".join(KINDS))
        return
    raw = data.get("onvif", {})
    if not isinstance(raw, dict) or set(raw) - set(DEFAULTS[k]):
        raise error(f"onvif for {k} has the keys {sorted(DEFAULTS[k])}")
    cfg = {**DEFAULTS[k], **raw}
    if cfg["auth"] not in AUTHS:
        raise error(f"onvif.auth must be one of {list(AUTHS)}")
    if k == "onvif_source":
        _ints(cfg["sizes"], "sizes", MAX_SIZE[k], error)
        _number(cfg["readers"], "readers", 1, MAX_SIZE[k], error)
        _number(cfg["settle_s"], "settle_s", 0, 60, error)
        _number(cfg["measure_s"], "measure_s", 1, 120, error)
        if not isinstance(cfg["recovery"], bool):
            raise error("onvif.recovery is true or false")
    elif k == "onvif_device":
        _ints(cfg["streams"], "streams", MAX_SIZE[k], error)
        _ints(cfg["concurrency"], "concurrency", MAX_CONCURRENCY, error)
        _number(cfg["seconds"], "seconds", 1, MAX_SECONDS, error)
    else:
        _ints(cfg["devices"], "devices", MAX_SIZE[k], error)
        flood = cfg["flood"]
        if not isinstance(flood, dict) or set(flood) != {"seconds", "rate"}:
            raise error("onvif.flood is {seconds, rate}")
        _number(flood["seconds"], "flood.seconds", 1, 120, error)
        _number(flood["rate"], "flood.rate", 1, 5000, error)
    cams = (data.get("cameras") or {}).get("count")
    if cams != 1:
        raise error("an ONVIF scenario has one camera (the stream the fixture camera's address points at): cameras.count 1")


def features(data: dict) -> list[str]:
    """What a contender must offer to run this scenario."""
    k = kind(data)
    return [FEATURES[k]] if k else []


def pinning_lacks(root: Path | None = None) -> str | None:
    """Why oxrtc's discovery cannot be pinned to the fixture's interface in THIS tree yet, or None. A Probe is sent to a
    LAN: with no key that names the interface, the run is not made (the owner's cameras are on that LAN)."""
    pattern, where, step = PINNING
    base = (root or ROOT) / where
    files = sorted(base.glob("config*.rs")) if base.is_dir() else []
    if any(re.search(pattern, f.read_text(encoding="utf-8", errors="replace")) for f in files):
        return None
    return f"this tree has no way to pin oxrtc's discovery to one interface yet ({step}): nothing is probed on a LAN"


def unsupported(data: dict, server_cls, root: Path | None = None) -> str | None:
    """Why this contender has no run of the scenario, or None: the adapter's own reason (a reference without ONVIF), or
    what the binary lacks, or - for the discovery of a contender that probes on every interface - the missing pin."""
    k = kind(data)
    if k is None:
        return None
    why = server_cls.unsupported.get("onvif")
    if why:
        return why
    why = server_cls.lacks(FEATURES[k])
    if why:
        return why
    if k == "onvif_discovery" and server_cls.name == "oxrtc":
        return pinning_lacks(root)
    return None
