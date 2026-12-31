"""The HLS-origin camera of a scenario (`cameras.origin:`), HS01 to HS08 (N-HLS-SRC, HSPR3).

    cameras:
      count: 1
      profile: {codec: h264, ..., audio: aac}
      origin: {kind: hls, segment: mpegts, segment_s: 2, window: 6}

Keys of `origin` (all but `kind` have a default):

    segment     mpegts | fmp4 | lowlatency: how the camera's picture is packaged. `mpegts` and `fmp4` are
                FFmpeg's own `hls` muxer on the publisher's process; `lowlatency` is a MediaMTX of the bench's
                own, fed by the publisher over RTSP, serving Low-Latency HLS
    segment_s   seconds a segment holds (2), whole: the camera's keyframes come every `profile.gop` pictures
    window      segments the playlist lists (6; at least 7 for lowlatency, MediaMTX's own minimum)
    part_ms     lowlatency only: what a part holds (200)
    variants    1 or 2: with 2, a multivariant playlist lists the camera's main and substream
    audio       whether the camera's sound is in the segments (default: the profile has sound)
    encrypted   AES-128 segments, the key served beside them (mpegts and fmp4)

A contender that cannot read the origin says why (`unsupported`), and the run is skipped for it, never a win.
"""

from __future__ import annotations

FEATURE = "hls-source"
SEGMENTS = ("mpegts", "fmp4", "lowlatency")
KEYS = frozenset({"kind", "segment", "segment_s", "window", "part_ms", "variants", "audio", "encrypted"})
#: Scenario keys that make the camera something else, or act on a camera an origin does not have.
OTHER_CAMERAS = ("faults", "stall", "preloads", "family", "camera_source", "upstream", "ingest", "always", "shim")
#: MediaMTX refuses a Low-Latency playlist of fewer segments.
MIN_LL_WINDOW = 7


def is_hls(data: dict) -> bool:
    return bool(((data.get("cameras") or {}).get("origin") or {}).get("kind") == "hls")


def spec(data: dict) -> dict | None:
    """The scenario's HLS origin with every default filled in, or None for a camera read over RTSP."""
    if not is_hls(data):
        return None
    raw = data["cameras"]["origin"]
    profile = (data.get("cameras") or {}).get("profile") or {}
    segment = raw.get("segment", "mpegts")
    return {
        "segment": segment,
        "segment_s": raw.get("segment_s", 2),
        "window": raw.get("window", MIN_LL_WINDOW if segment == "lowlatency" else 6),
        "part_ms": raw.get("part_ms", 200),
        "variants": raw.get("variants", 1),
        "audio": raw.get("audio", profile.get("audio", "pcma") != "none"),
        "encrypted": raw.get("encrypted", False),
    }


def _whole(value: object, low: int, high: int) -> bool:
    return isinstance(value, int) and not isinstance(value, bool) and low <= value <= high


def validate(data: dict, layout: str, error) -> None:
    origin = (data.get("cameras") or {}).get("origin")
    if origin is None:
        return
    if not isinstance(origin, dict) or origin.get("kind") != "hls" or set(origin) - KEYS:
        raise error(f"cameras.origin is {{kind: hls, ...}} with keys among {sorted(KEYS)}")
    got = spec(data)
    if got["segment"] not in SEGMENTS:
        raise error(f"cameras.origin.segment must be one of {list(SEGMENTS)}")
    if not _whole(got["segment_s"], 1, 10):
        raise error("cameras.origin.segment_s must be a whole number of seconds, 1..10")
    if not _whole(got["window"], 3, 30):
        raise error("cameras.origin.window must be 3..30")
    if not _whole(got["part_ms"], 100, 1000):
        raise error("cameras.origin.part_ms must be 100..1000")
    if "part_ms" in origin and got["segment"] != "lowlatency":
        raise error("cameras.origin.part_ms is for lowlatency")
    if not _whole(got["variants"], 1, 2):
        raise error("cameras.origin.variants must be 1 or 2")
    for key in ("audio", "encrypted"):
        if not isinstance(got[key], bool):
            raise error(f"cameras.origin.{key} must be true or false")
    if got["segment"] == "lowlatency" and (got["window"] < MIN_LL_WINDOW or got["variants"] != 1 or got["encrypted"]):
        raise error(f"lowlatency is one rendition, not encrypted, window at least {MIN_LL_WINDOW}")
    if got["audio"] and profile_audio(data) == "none":
        raise error("cameras.origin.audio needs a profile with sound")
    if layout != "plain":
        raise error("an HLS origin is for the plain layout")
    other = sorted(k for k in OTHER_CAMERAS if data.get(k))
    if other:
        raise error(f"an HLS origin scenario has no {', '.join(other)}: the origin's own faults are HS04's")


def profile_audio(data: dict) -> str:
    return ((data.get("cameras") or {}).get("profile") or {}).get("audio", "pcma")


def features(data: dict) -> list[str]:
    """What a contender must offer to run this scenario (empty for the cameras read over RTSP)."""
    return [FEATURE] if is_hls(data) else []


def unsupported(data: dict, server_cls) -> str | None:
    """Why this contender has no run of the scenario, or None."""
    got = spec(data)
    if got is None:
        return (f"{server_cls.name} is the row of an HLS-origin scenario only" if getattr(server_cls, "hls_only", False) else None)
    return server_cls.hls_unsupported(got)
