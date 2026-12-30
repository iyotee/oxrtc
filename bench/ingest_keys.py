"""The scenario keys of publication and of RTMP: `ingest`, `rtmp`, `flv`, `push` (F10; scenario.py).

    ingest: [{protocol, cameras, per_camera, audio, suffix, partial}]
        cameras that PUBLISH into the server under test instead of being pulled by it. `protocol` is how
        (`rtmp`, `rtsp` (ANNOUNCE/RECORD over TCP), `whip`; another protocol adds
        itself to PROTOCOLS and to cams/ingest.py). One FFmpeg a camera pushes
        `per_camera` copies of it, to `camera_N<suffix>`, `camera_N<suffix>-2`, ... `audio` is the sound it
        pushes (aac, pcma, opus, none; the profile's by default). A camera is in one group at most.
        `partial: true` makes a server that refuses some publications a result (the tables count the ones that showed)
        instead of an error (RM03); the run is an error only when none showed.
        `protocol: whip` has more keys (client, codec, bitrate_kbps, fault: whip_keys.py).
    rtmp:  [{cameras, per_camera, suffix, tool, duration_s, frames}]   RTMP readers of the server under test
    flv:   [the same]                                                  HTTP-FLV readers (/api/stream.flv)
        `tool` is ffprobe (packets, stamped as they arrive) or ffmpeg (`-c copy -f null`); `frames` decodes
        and counts pictures instead; `duration_s` is a read shorter than the run.
    push:  [{protocol, cameras, suffix}]   a stream the server under test pushes to a sink (not driven yet)

A contender that cannot do what a scenario needs (`features`) is left out of it with the reason
(`unsupported`), as the family scenarios do: MediaMTX has no HTTP-FLV.
"""

from __future__ import annotations

import whip_keys

#: The protocols a camera may publish with.
PROTOCOLS = frozenset({"rtmp", "rtsp", "whip"})
#: The sounds FLV carries as FFmpeg writes it: G.711 at 16 kHz has no FLV form.
AUDIOS = {"rtmp": frozenset({"aac", "pcma", "opus", "none"}), "rtsp": frozenset({"aac", "pcma", "pcma16", "opus", "none"}),
          "whip": whip_keys.AUDIOS}
TOOLS = frozenset({"ffprobe", "ffmpeg"})
#: Readers' groups: the key and the feature a contender needs for it.
READER_KEYS = {"rtmp": "rtmp-play", "flv": "flv"}
KEYS = frozenset({"ingest", "push", *READER_KEYS})
#: The most copies of one camera a publisher pushes.
MAX_COPIES = 8

_INGEST = {"protocol", "cameras", "per_camera", "audio", "suffix", "partial", *whip_keys.KEYS}
_READER = {"cameras", "per_camera", "suffix", "tool", "duration_s", "frames"}
_PUSH = {"protocol", "cameras", "suffix"}


def _groups(data: dict, key: str, allowed: set[str], error) -> list[dict]:
    groups = data.get(key)
    if groups is None:
        return []
    if not isinstance(groups, list) or not all(isinstance(g, dict) for g in groups) or not groups:
        raise error(f"{key} is a non-empty list of groups")
    for group in groups:
        unknown = set(group) - allowed
        if unknown:
            raise error(f"unknown {key} keys {sorted(unknown)}")
    return groups


def _count(group: dict, key: str, most: int, error) -> int:
    value = group.get("per_camera", 1)
    if not isinstance(value, int) or not 1 <= value <= most:
        raise error(f"{key}.per_camera must be 1..{most}")
    return value


def validate(data: dict, count: int, camera_list, suffixes: set[str], max_consumers: int, error) -> int:
    """Check the keys of this module; the number of readers they open (for scenario.py's bound)."""
    present = KEYS & set(data)
    if present and (data.get("family") or data.get("layout", "plain") != "plain"):
        raise error(f"{sorted(present)} belong to the plain layout, without a family driver")
    fed: set[int] = set()
    for group in _groups(data, "ingest", _INGEST, error):
        protocol = group.get("protocol")
        if protocol not in PROTOCOLS:
            raise error(f"ingest.protocol must be one of {sorted(PROTOCOLS)}")
        if group.get("audio") is not None and group["audio"] not in AUDIOS[protocol]:
            raise error(f"ingest.audio must be one of {sorted(AUDIOS[protocol])}")
        profile_audio = ((data.get("cameras") or {}).get("profile") or {}).get("audio", "pcma")
        if group.get("audio") is None and profile_audio not in AUDIOS[protocol]:
            raise error(f"{protocol} carries no {profile_audio} sound: say ingest.audio")
        if group.get("suffix", "") not in suffixes:
            raise error(f"suffix must be one of {sorted(suffixes)}")
        whip_keys.validate(group, error)
        if not isinstance(group.get("partial", False), bool):
            raise error("ingest.partial is true or false")
        _count(group, "ingest", MAX_COPIES, error)
        cams = set(camera_list(group, count))
        if cams & fed:
            raise error(f"cameras {sorted(cams & fed)} are published by two ingest groups")
        fed |= cams
    if data.get("faults") and any(whip_keys.browser(g) for g in data.get("ingest") or []):
        raise error("a browser that publishes has its own fault (ingest.fault): no scenario-level faults beside it")
    readers = 0
    for key in READER_KEYS:
        for group in _groups(data, key, _READER, error):
            if group.get("tool", "ffprobe") not in TOOLS:
                raise error(f"{key}.tool must be one of {sorted(TOOLS)}")
            if group.get("suffix", "") not in suffixes:
                raise error(f"suffix must be one of {sorted(suffixes)}")
            if not isinstance(group.get("frames", False), bool):
                raise error(f"{key}.frames is true or false")
            seconds = group.get("duration_s")
            if seconds is not None and (not isinstance(seconds, (int, float)) or seconds <= 0):
                raise error(f"{key}.duration_s must be a positive number")
            readers += len(camera_list(group, count)) * _count(group, key, max_consumers, error)
    for group in _groups(data, "push", _PUSH, error):
        if group.get("protocol") not in PROTOCOLS:
            raise error(f"push.protocol must be one of {sorted(PROTOCOLS)}")
        if group.get("suffix", "") not in suffixes:
            raise error(f"suffix must be one of {sorted(suffixes)}")
        camera_list(group, count)
    return readers


def features(data: dict) -> list[str]:
    """What a contender must be able to do for this scenario, in a stable order."""
    needed = [f"{g['protocol']}-ingest" for g in data.get("ingest") or []]
    needed += [f for g in data.get("ingest") or [] for f in whip_keys.feature_needs(g)]
    needed += [feature for key, feature in READER_KEYS.items() if data.get(key)]
    if data.get("push"):
        needed.append("push")
    return list(dict.fromkeys(needed))


def needs_rtmp(data: dict) -> bool:
    """True when the server under test must open its RTMP listener."""
    return any(f.startswith("rtmp-") for f in features(data))


def unsupported(data: dict, server_cls) -> str | None:
    """Why this contender has no run of the scenario, or None."""
    needed = features(data)
    if "push" in needed:
        return "the harness does not drive push: yet"
    if (why := tools_missing(data)) is not None:
        return why
    for feature in needed:
        if why := server_cls.lacks(feature):
            return why
    return None


def tools_missing(data: dict) -> str | None:
    """Why the HARNESS cannot publish this scenario on any contender: a tool it needs is not on the machine."""
    from common import binary

    for group in data.get("ingest") or []:
        if group.get("protocol") == "whip" and whip_keys.client(group) == "ffmpeg" and binary("ffmpeg_whip") is None:
            return "no WHIP-capable FFmpeg here (OXRTC_FFMPEG_WHIP names one: this machine's FFmpeg has no whip muxer)"
    return None
