"""The `always:` key of a scenario: streams that stay available while their camera is away (AA01-AA05; PLAN-F24-ALWAYS.md F24B1).

MediaMTX 1.21.3 has `alwaysAvailable` per path, oxrtc has the `always_available:` section (F24), go2rtc has nothing:
its viewers keep the last picture, frozen, which is that contender's row, never hidden. A scenario switches the feature
on for the cameras it names:

    always:
      cameras: all          `all` (default) or camera numbers (1-based)
      sub: false            also the camera's substream (default: the main stream alone)
      tracks: profile       `profile` (default): MediaMTX is given the tracks of the camera's profile (it refuses a
                            source whose tracks differ from the declared ones: measured 2026-12-01, PLAN-F24 2.1),
                            or an explicit list of {codec, sampleRate, channelCount, muLaw} as MediaMTX reads it
      file: false           `grey`: both contenders take a mid-grey clip made by FFmpeg (cams/slate_media.py) as the
                            slate - what lets the probes tell a slate from the camera (a picture whose twelve code
                            squares all read mid-grey, framecode.classify); MediaMTX's own default picture is dark
                            and reads as `other`. A clip is a progressive MP4 and MediaMTX refuses G.711 ones, so a
                            file needs a camera with AAC, Opus or no sound
      after_ms, connect_ms  oxrtc's timings (always_available.after_ms / connect_ms), unset: its defaults
      hold: false           oxrtc keeps the source connected with no reader (always_available.hold), as MediaMTX always does
      camera: up            `never`: the camera is never started (AA02, AA03: a dead camera, away streams): its server
                            answers nothing for the stream, no publisher runs, no frame code is read; faults are
                            refused with it (the camera is already away for the whole run)

A scenario with the key reads its viewers' pictures as `camera`, `slate` or `other` (framecode.classify) and its outages
as always_metrics.py says. The `file` and `tracks` keys exclude each other, as MediaMTX's `alwaysAvailableFile` and
`alwaysAvailableTracks` do.
"""

from __future__ import annotations

KEYS = frozenset({"always"})
SUB_KEYS = frozenset({"cameras", "sub", "tracks", "file", "after_ms", "connect_ms", "hold", "camera"})
#: The values of `camera`: it runs (faults cut it) or it never starts.
CAMERAS = ("up", "never")
#: The values of `file`: the slate clips the harness can make.
FILES = ("grey",)
#: The mid-grey of the slate every contender is asked for: eight-bit full range, read back as luma 118-136 once the
#: encoder, the limited-range conversion and the browser's scaling have had their way (the classifier's band is wider).
GREY = "#808080"
#: MediaMTX's codec names (conf/always_available_track_codec.go) the harness derives or accepts.
VIDEO = {"h264": "H264", "h265": "H265"}
#: Camera profile `audio` -> MediaMTX track (alwaysAvailableTracks), None: no sound track.
AUDIO = {
    "pcma": {"codec": "G711", "sampleRate": 8000, "channelCount": 1, "muLaw": False},
    "pcma16": {"codec": "G711", "sampleRate": 16000, "channelCount": 1, "muLaw": False},
    "aac": {"codec": "MPEG4Audio", "sampleRate": 16000, "channelCount": 1},
    "opus": {"codec": "Opus"},
    "none": None,
}
#: Audio a progressive MP4 slate can carry for MediaMTX (it refuses G.711 files: `codec information not found`).
FILE_AUDIO = frozenset({"aac", "opus", "none"})
TRACK_KEYS = frozenset({"codec", "sampleRate", "channelCount", "muLaw"})
MAX_MS = 600_000


def normalize(data: dict) -> dict | None:
    """The scenario's `always:` with every default filled in, or None for a scenario without the feature."""
    if "always" not in data:
        return None
    raw = data["always"] or {}
    return {
        "cameras": raw.get("cameras", "all"),
        "sub": bool(raw.get("sub", False)),
        "tracks": raw.get("tracks", "profile"),
        "file": raw.get("file", False),
        "after_ms": raw.get("after_ms"),
        "connect_ms": raw.get("connect_ms"),
        "hold": bool(raw.get("hold", False)),
        "camera": raw.get("camera", "up"),
    }


def never_started(data: dict) -> bool:
    """True when the scenario's camera is never started (`always.camera: never`)."""
    return (data.get("always") or {}).get("camera", "up") == "never"


def wanted(data: dict) -> bool:
    """True when the scenario asks for always-available streams (and so reads pictures as camera or slate)."""
    return "always" in data


def tracks_of(profile) -> list[dict]:
    """MediaMTX's `alwaysAvailableTracks` for a camera profile (cams/media.Profile): its video, then its sound."""
    out = [{"codec": VIDEO[profile.codec]}]
    sound = AUDIO[profile.audio]
    if sound is not None:
        out.append(dict(sound))
    return out


def tracks(always: dict, profile, order: list[str] | None = None) -> list[dict]:
    """The tracks MediaMTX is told: the profile's own (`tracks: profile`) or the scenario's list, in `order`."""
    listed = tracks_of(profile) if always["tracks"] == "profile" else [dict(t) for t in always["tracks"]]
    return in_order(listed, order)


def in_order(listed: list[dict], order: list[str] | None) -> list[dict]:
    """`listed` (MediaMTX tracks) in the order of the camera's own media sections, `order` (`video` and `audio`, as
    ffprobe reads them from the camera's DESCRIBE answer). MediaMTX compares the tracks of a source with the declared
    ones POSITION BY POSITION: measured on 1.21.3 (F24B2), a camera that lists its sound first is refused with `wants
    to publish [G711 H264], but stream expects [H264 G711]`, for ever. go2rtc as the bench's camera server lists the
    two in an order that changes from run to run, so the harness reads it and tells MediaMTX the same. None or a
    different count: the list as given."""
    kinds = ["video" if t["codec"] in VIDEO.values() else "audio" for t in listed]
    if not order or sorted(order) != sorted(kinds):
        return listed
    pool = list(zip(kinds, listed))
    out = []
    for want in order:
        i = next(i for i, (k, _) in enumerate(pool) if k == want)
        out.append(pool.pop(i)[1])
    return out


def cameras(always: dict, count: int, camera_list) -> list[int]:
    """The camera numbers the feature is on for."""
    return camera_list({"cameras": always["cameras"]}, count)


def stream_names(always: dict, server, count: int, camera_list) -> list[str]:
    """The stream names (the contender's own naming) the feature is on for."""
    names = []
    for cam in cameras(always, count, camera_list):
        names.append(server.stream(cam))
        if always["sub"]:
            names.append(server.stream(cam, sub=True))
    return names


def validate(data: dict, count: int, camera_list, profiles: list, layout: str, error) -> None:
    """Check `always:` (`error` builds the exception to raise); `profiles` are the cameras' profiles."""
    if "always" not in data:
        return
    raw = data["always"]
    if raw is None:
        raw = {}
    if not isinstance(raw, dict):
        raise error("always is a mapping")
    unknown = set(raw) - SUB_KEYS
    if unknown:
        raise error(f"unknown always keys {sorted(unknown)}")
    if layout != "plain":
        raise error("always is for the plain layout: the real cameras are not ours to cut")
    for key in ("family", "stall", "record", "playback"):
        if data.get(key) not in (None, False):
            raise error(f"always is for the WebRTC viewers and RTSP readers of a camera that goes away: no {key}")
    # A camera that publishes over RTSP may stay available while it is away (AA05); no other ingest does.
    if any(g.get("protocol") != "rtsp" for g in data.get("ingest") or []):
        raise error("always with ingest is for cameras that publish over RTSP (AA05)")
    always = normalize(data)
    camera_list({"cameras": always["cameras"]}, count)
    if not isinstance(raw.get("sub", False), bool) or not isinstance(raw.get("hold", False), bool):
        raise error("always.sub and always.hold are true or false")
    for key in ("after_ms", "connect_ms"):
        value = always[key]
        if value is not None and (isinstance(value, bool) or not isinstance(value, int) or not 0 <= value <= MAX_MS):
            raise error(f"always.{key} is a whole number of milliseconds from 0 to {MAX_MS}")
    if always["camera"] not in CAMERAS:
        raise error(f"always.camera is one of {list(CAMERAS)}")
    if always["camera"] == "never" and data.get("faults"):
        raise error("always.camera `never` has no faults: the camera is away for the whole run")
    if always["file"] not in (False, *FILES):
        raise error(f"always.file is false or one of {list(FILES)}")
    explicit = always["tracks"] != "profile"
    if explicit:
        if not isinstance(always["tracks"], list) or not always["tracks"]:
            raise error("always.tracks is `profile` or a non-empty list of tracks")
        for track in always["tracks"]:
            if not isinstance(track, dict) or "codec" not in track or set(track) - TRACK_KEYS:
                raise error(f"an always track is a mapping with codec and, among {sorted(TRACK_KEYS)}, nothing else")
        if always["file"]:
            raise error("always.file excludes always.tracks (MediaMTX: alwaysAvailableFile excludes alwaysAvailableTracks)")
    for profile in profiles:
        if profile.codec not in VIDEO:
            raise error(f"always has no MediaMTX track for the video codec {profile.codec!r}")
        if profile.audio not in AUDIO:
            raise error(f"always has no MediaMTX track for the sound {profile.audio!r}")
        if always["file"] and profile.audio not in FILE_AUDIO:
            raise error(f"always.file needs a camera with sound in {sorted(FILE_AUDIO)}: MediaMTX refuses G.711 in a file")


def facts(always: dict, profile, told: list[dict] | None = None, order: list[str] | None = None) -> dict:
    """What a run says of its always-available set-up (the tracks MediaMTX was told, the slate's source); `told` the
    tracks it was given (in the camera's order), `order` that order."""
    return {
        "cameras": always["cameras"],
        "sub": always["sub"],
        "slate_source": always["file"] or "default",
        "mediamtx_tracks": None if always["file"] else (told if told is not None else tracks(always, profile)),
        "camera_order": order,
        "after_ms": always["after_ms"],
        "connect_ms": always["connect_ms"],
        "hold": always["hold"],
        "camera": always["camera"],
        # oxrtc's background is always the grey (servers/oxrtc.py): its text defaults are otherwise kept.
        "oxrtc_background": GREY,
    }
