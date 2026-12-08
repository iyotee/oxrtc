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

Validated here, not in scenario.py, as ingest_keys.py validates `ingest`/`rtmp`/`flv`/`push`.
"""

from __future__ import annotations

KEYS = frozenset({"record", "playback"})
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
    if "playback" in data and not isinstance(data["playback"], bool):
        raise error("playback must be true or false")
    if data.get("family") and (raw is not None or "playback" in data):
        raise error("record and playback belong to the plain, openivr and real layouts, not a family driver")


def features(data: dict) -> list[str]:
    """What a contender must be able to do for this scenario, in a stable order."""
    needed = []
    if data.get("record") is not None:
        needed.append("record")
    if playback(data):
        needed.append("playback")
    return needed


def unsupported(data: dict, server_cls) -> str | None:
    """Why this contender has no run of the scenario (record_keys.features), or None."""
    for feature in features(data):
        if why := server_cls.lacks(feature):
            return why
    return None
