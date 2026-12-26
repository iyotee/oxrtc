"""The scenario's `record:` and `playback:` keys (bench/scenario.py), F19B1 (PLAN-F19-REC.md).

    record: {format, segment_s, part_ms, delete_after_s, dir}
        Recording turned on, for the run's length, on every camera's own stream (`_rec` on the
        `openivr` and `real` layouts, the copy stream on `plain`): the contenders this bench
        measures record the same bytes a viewer would read.
            format          fmp4 | mpegts                                   default fmp4
            segment_s       segment length, seconds                         default 60, 1..3600
            part_ms         part length (RPO), milliseconds                 default 1000, 100..10000
            delete_after_s  retention from the segment's end, seconds; 0 keeps every segment
                                                                             default 0, 0 or >= segment_s
            dir             where segments go, one path segment relative to the run's own
                                                                             working directory, default "rec"
    playback: bool
        the playback listener (MediaMTX's `playback`/`playbackAddress`, oxrtc's `playback.listen`)
        turned on and pointed at `record.dir` (or the default "rec" with no `record:`), for a
        scenario that reads a tree built ahead of the run (bench/rec_tree.py) rather than one it
        records itself (REC2's playback-at-scale).                          default: on with `record:`, off otherwise
        "if-served" turns it on where the contender has a playback route and leaves the contender with none in
        the run (REC3's recorder-only figures are still its own: only the list after a restart is blank).

F19B2 (REC1 to REC5, S02) adds five keys, each read by rec_run.py:
    record_tree: {segments, segment_s, stream}
        a recorded tree built before the server starts (rec_tree.py, from a MediaMTX-written fixture of
        `segment_s` seconds): `segments` files, one after the other and ending now, under `stream`.
    playback_load: {warm_lists, get_s, concurrent, repeats}                  (REC2)
        what is asked of the tree: cold list, `warm_lists` warm lists, the first byte of a `get_s` second range at the
        start and at the middle of the tree, `concurrent` gets of that range at once; the whole `repeats` times.
    crash: {kills, after_s, resume_wait_s}                                    (REC3)
        kill -9 of the server and its recording helpers `after_s` seconds into a segment, `kills` times, each
        followed by a restart: what the file holds, how long until it records and lists again.
    probe: {every_s, get_s}                                                   (S02)
        a list and a get of the newest `get_s` seconds every `every_s` seconds for the whole run.
    disk: {size_mib}                                                          (REC5, needs Linux)
        the recording directory is a tmpfs of `size_mib` MiB: what a server does when it fills.

Validated here, not in scenario.py, as ingest_keys.py validates `ingest`/`rtmp`/`flv`/`push`.
"""

from __future__ import annotations

KEYS = frozenset({"record", "playback", "record_tree", "playback_load", "crash", "probe", "disk"})
FORMATS = frozenset({"fmp4", "mpegts"})
_RECORD_KEYS = {"format", "segment_s", "part_ms", "delete_after_s", "dir"}

#: Every key of `record:` filled in: servers/mediamtx.py and servers/oxrtc.py read this, never the raw scenario dict.
DEFAULTS = {"format": "fmp4", "segment_s": 60, "part_ms": 1000, "delete_after_s": 0, "dir": "rec"}


def record(data: dict) -> dict | None:
    """The run's normalized `record:` settings (every default filled in), or None without the key."""
    raw = data.get("record")
    return {**DEFAULTS, **raw} if raw is not None else None


def playback(data: dict) -> bool:
    """Whether the playback listener is on: `playback:` itself, or `record:` present with no `playback:` said."""
    if "playback" in data:
        return bool(data["playback"])
    return data.get("record") is not None


def validate(data: dict, error) -> None:
    raw = data.get("record")
    if raw is not None:
        if not isinstance(raw, dict):
            raise error("record is a mapping")
        unknown = set(raw) - _RECORD_KEYS
        if unknown:
            raise error(f"unknown record keys {sorted(unknown)}")
        if raw.get("format", DEFAULTS["format"]) not in FORMATS:
            raise error(f"record.format must be one of {sorted(FORMATS)}")
        segment_s = raw.get("segment_s", DEFAULTS["segment_s"])
        if not isinstance(segment_s, int) or isinstance(segment_s, bool) or not 1 <= segment_s <= 3600:
            raise error("record.segment_s must be 1..3600")
        part_ms = raw.get("part_ms", DEFAULTS["part_ms"])
        if not isinstance(part_ms, int) or isinstance(part_ms, bool) or not 100 <= part_ms <= 10000:
            raise error("record.part_ms must be 100..10000")
        delete_after_s = raw.get("delete_after_s", DEFAULTS["delete_after_s"])
        if (not isinstance(delete_after_s, int) or isinstance(delete_after_s, bool) or delete_after_s < 0
                or 0 < delete_after_s < segment_s):
            raise error("record.delete_after_s must be 0 (keep) or >= segment_s")
        dir_ = raw.get("dir", DEFAULTS["dir"])
        if not isinstance(dir_, str) or not dir_ or dir_ in (".", "..") or "/" in dir_ or "\\" in dir_:
            raise error("record.dir is a single path segment (no separators)")
    if "playback" in data and not (isinstance(data["playback"], bool) or data["playback"] == "if-served"):
        raise error('playback must be true, false or "if-served"')
    _validate_sections(data, error)
    if data.get("family") and (raw is not None or "playback" in data):
        raise error("record and playback belong to the plain, openivr and real layouts, not a family driver")


#: Every key of the F19B2 sections, filled in: rec_run.py reads these, never the raw scenario dict.
SECTIONS = {
    "record_tree": {"segments": 1000, "segment_s": 6, "stream": "camera_1"},
    "playback_load": {"warm_lists": 20, "get_s": 600, "concurrent": 8, "repeats": 1},
    "crash": {"kills": 10, "after_s": 13, "resume_wait_s": 60},
    "probe": {"every_s": 60, "get_s": 10},
    "disk": {"size_mib": 64},
}
_RANGES = {
    "record_tree": {"segments": (1, 20000), "segment_s": (2, 60)},
    "playback_load": {"warm_lists": (1, 1000), "get_s": (1, 86400), "concurrent": (1, 64), "repeats": (1, 20)},
    "crash": {"kills": (1, 100), "after_s": (1, 3600), "resume_wait_s": (5, 600)},
    "probe": {"every_s": (1, 3600), "get_s": (1, 3600)},
    "disk": {"size_mib": (8, 4096)},
}


def section(data: dict, name: str) -> dict | None:
    """The scenario's section `name` (record_tree, playback_load, crash, probe, disk) with every default filled in."""
    raw = data.get(name)
    return {**SECTIONS[name], **raw} if raw is not None else None


def _validate_sections(data: dict, error) -> None:
    for name, ranges in _RANGES.items():
        raw = data.get(name)
        if raw is None:
            continue
        if not isinstance(raw, dict):
            raise error(f"{name} is a mapping")
        unknown = set(raw) - set(SECTIONS[name])
        if unknown:
            raise error(f"unknown {name} keys {sorted(unknown)}")
        for key, (low, high) in ranges.items():
            value = raw.get(key, SECTIONS[name][key])
            if not isinstance(value, int) or isinstance(value, bool) or not low <= value <= high:
                raise error(f"{name}.{key} must be {low}..{high}")
    stream = (data.get("record_tree") or {}).get("stream", SECTIONS["record_tree"]["stream"])
    if not isinstance(stream, str) or not stream or "/" in stream or "\\" in stream or stream in (".", ".."):
        raise error("record_tree.stream is a single path segment")
    if data.get("playback_load") is not None and data.get("record_tree") is None:
        raise error("playback_load reads a tree: it needs record_tree")
    if data.get("record_tree") is not None and playback(data) is False:
        raise error("record_tree is read through the playback listener: playback cannot be false")
    for name in ("crash", "probe", "disk"):
        if data.get(name) is not None and data.get("record") is None:
            raise error(f"{name} measures a recording run: it needs record")
    if data.get("probe") is not None and not playback(data):
        raise error("probe asks the playback listener: playback cannot be false")


def features(data: dict) -> list[str]:
    """What a contender must be able to do for this scenario, in a stable order."""
    needed = []
    if data.get("record") is not None:
        needed.append("record")
    if playback(data) and data.get("playback") != "if-served":
        needed.append("playback")
    return needed


def unsupported(data: dict, server_cls) -> str | None:
    """Why this contender has no run of the scenario (record_keys.features), or None."""
    for feature in features(data):
        if why := server_cls.lacks(feature):
            return why
    return None
