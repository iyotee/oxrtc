"""The keys of the two-way audio scenarios (TW01-TW04; PLAN-F12-TWOWAY.md F12D3).

A talk scenario is a family scenario (`family: {kind: talk_play | talk_mic | talk_viewers | talk_hostile}`, the drivers are
bench/families/talk_*.py) with the top keys `talk:` (what is played, how many, how long) and, for the browser's microphone,
`mic:`. Its camera is the SPEAKER CAMERA fixture (cams/speaker.py, an ONVIF Profile T camera that records what is sent to its
speaker): no camera server and no FFmpeg publisher is started for it, the contender's stream `cam1` is the fixture's address.

    talk_play     TW01  a sound played on the camera's speaker by an API call
      inputs        [{name, kind: file|live, rate, channels, format: wav|mp3, seconds}]  what is played, one after the other
      spellings     [streams, ffmpeg]   POST /api/streams?dst=&src=  and  POST /api/ffmpeg?dst=&file=  (go2rtc's two calls)
      speaker       pcma|pcmu|l16       the format the camera's speaker takes
      freq          1000                the tone of the files, read back at the camera (Hz)
    talk_mic      TW02  a browser's microphone to the camera: `mic:` {modes, seconds, freq, burst_ms, gap_ms}
      modes         [pcma, l16, aac]    the speaker formats tried, one run of the browser each
    talk_viewers  TW03  a talk started and stopped under N WebRTC viewers of the camera's picture
      viewers       3;  start_s 20;  stop_s 50;  seconds 70;  file_seconds 40
    talk_hostile  TW04  many speakers and hostile talkers
      talkers       8     plays at once on one speaker (takeover and limits)
      requests      1000  play requests in `window_s` (30) seconds
      flood         {seconds: 10, speed: 20}  an RTSP talker that sends `speed` times faster than real time
      stuck         {seconds: 15}  a camera that stops reading its speaker

MediaMTX has no two-way audio at all (no source of the kind, no route that plays a sound, no back channel: measured on
1.21.3): its rows say "unsupported by the reference", neither a row oxrtc loses nor one it has no verdict on (the adapter's
`unsupported["talk"]`, which run.family_unsupported reads for every family kind that starts with `talk`). What oxrtc lacks (an older binary) shows as a failed run whose cause is the answer it got.
"""

from __future__ import annotations

KEYS = frozenset({"talk", "mic"})
KINDS = ("talk_play", "talk_mic", "talk_viewers", "talk_hostile")
SPEAKERS = ("pcma", "pcmu", "l16")
MIC_MODES = ("pcma", "pcmu", "l16", "aac", "opus")
SPELLINGS = ("streams", "ffmpeg")
INPUT_KINDS = ("file", "live")
FORMATS = ("wav", "mp3")
MAX_SECONDS = 600

DEFAULTS = {
    "talk_play": {"inputs": [{"name": "file8k", "kind": "file", "rate": 8000, "channels": 1, "format": "wav", "seconds": 30}],
                  "spellings": ["streams"], "speaker": "pcma", "freq": 1000},
    "talk_mic": {"speaker": "pcma", "freq": 1000},
    "talk_viewers": {"viewers": 3, "start_s": 20, "stop_s": 50, "seconds": 70, "file_seconds": 40, "speaker": "pcma"},
    "talk_hostile": {"talkers": 8, "requests": 1000, "window_s": 30, "flood": {"seconds": 10, "speed": 20},
                     "stuck": {"seconds": 15}, "speaker": "pcma", "file_seconds": 30},
}
MIC_DEFAULTS = {"modes": ["pcma"], "seconds": 20, "freq": 1000, "burst_ms": 200, "gap_ms": 1800}


def kind(data: dict) -> str | None:
    fam = data.get("family") or {}
    return fam.get("kind") if fam.get("kind") in KINDS else None


def is_talk(data: dict) -> bool:
    return kind(data) is not None


def settings(data: dict) -> dict:
    """The scenario's `talk:` keys with their defaults."""
    k = kind(data)
    return {**DEFAULTS[k], **(data.get("talk") or {})} if k else {}


def mic(data: dict) -> dict:
    """The scenario's `mic:` keys with their defaults (talk_mic only)."""
    return {**MIC_DEFAULTS, **(data.get("mic") or {})} if kind(data) == "talk_mic" else {}


def _number(value, name: str, low: float, high: float, error) -> None:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not low <= value <= high:
        raise error(f"{name} must be {low:g}..{high:g}")


def _inputs(value, error) -> None:
    if not isinstance(value, list) or not value or len(value) > 8:
        raise error("talk.inputs is a list of 1 to 8 inputs")
    names = set()
    for item in value:
        allowed = {"name", "kind", "rate", "channels", "format", "seconds"}
        if not isinstance(item, dict) or set(item) - allowed or not {"name", "kind"} <= set(item):
            raise error(f"a talk input has the keys {sorted(allowed)} (name and kind are needed)")
        if not isinstance(item["name"], str) or not item["name"].isidentifier() or item["name"] in names:
            raise error("a talk input has a name of its own, made of letters, digits and _")
        names.add(item["name"])
        if item["kind"] not in INPUT_KINDS:
            raise error(f"talk input kind must be one of {list(INPUT_KINDS)}")
        if item.get("format", "wav") not in FORMATS:
            raise error(f"talk input format must be one of {list(FORMATS)}")
        _number(item.get("rate", 8000), "talk input rate", 8000, 48000, error)
        _number(item.get("channels", 1), "talk input channels", 1, 2, error)
        _number(item.get("seconds", 30), "talk input seconds", 1, MAX_SECONDS, error)


def validate(data: dict, error) -> None:
    """Check the `talk:` and `mic:` keys (`error` builds the exception to raise)."""
    k = kind(data)
    if k is None:
        if KEYS & set(data):
            raise error("talk: and mic: belong to the family kinds " + ", ".join(KINDS))
        return
    raw = data.get("talk", {})
    if not isinstance(raw, dict) or set(raw) - set(DEFAULTS[k]):
        raise error(f"talk for {k} has the keys {sorted(DEFAULTS[k])}")
    cfg = {**DEFAULTS[k], **raw}
    if cfg["speaker"] not in SPEAKERS:
        raise error(f"talk.speaker must be one of {list(SPEAKERS)}")
    if "mic" in data and k != "talk_mic":
        raise error("mic: belongs to the family kind talk_mic")
    if k == "talk_play":
        _inputs(cfg["inputs"], error)
        if not isinstance(cfg["spellings"], list) or not cfg["spellings"] or set(cfg["spellings"]) - set(SPELLINGS):
            raise error(f"talk.spellings is a non-empty list of {list(SPELLINGS)}")
        _number(cfg["freq"], "talk.freq", 100, 3000, error)
    elif k == "talk_mic":
        _number(cfg["freq"], "talk.freq", 100, 3000, error)
        raw_mic = data.get("mic", {})
        if not isinstance(raw_mic, dict) or set(raw_mic) - set(MIC_DEFAULTS):
            raise error(f"mic has the keys {sorted(MIC_DEFAULTS)}")
        m = {**MIC_DEFAULTS, **raw_mic}
        if not isinstance(m["modes"], list) or not m["modes"] or set(m["modes"]) - set(MIC_MODES):
            raise error(f"mic.modes is a non-empty list of {list(MIC_MODES)}")
        _number(m["seconds"], "mic.seconds", 5, MAX_SECONDS, error)
        _number(m["freq"], "mic.freq", 100, 3000, error)
        _number(m["burst_ms"], "mic.burst_ms", 20, 2000, error)
        _number(m["gap_ms"], "mic.gap_ms", 100, 5000, error)
    elif k == "talk_viewers":
        _number(cfg["viewers"], "talk.viewers", 1, 16, error)
        for key in ("start_s", "stop_s", "seconds", "file_seconds"):
            _number(cfg[key], f"talk.{key}", 1, MAX_SECONDS, error)
        if not cfg["start_s"] < cfg["stop_s"] < cfg["seconds"]:
            raise error("talk: start_s < stop_s < seconds")
    else:
        _number(cfg["talkers"], "talk.talkers", 2, 32, error)
        _number(cfg["requests"], "talk.requests", 10, 5000, error)
        _number(cfg["window_s"], "talk.window_s", 5, MAX_SECONDS, error)
        _number(cfg["file_seconds"], "talk.file_seconds", 5, MAX_SECONDS, error)
        flood, stuck = cfg["flood"], cfg["stuck"]
        if not isinstance(flood, dict) or set(flood) != {"seconds", "speed"}:
            raise error("talk.flood is {seconds, speed}")
        _number(flood["seconds"], "talk.flood.seconds", 1, 120, error)
        _number(flood["speed"], "talk.flood.speed", 2, 200, error)
        if not isinstance(stuck, dict) or set(stuck) != {"seconds"}:
            raise error("talk.stuck is {seconds}")
        _number(stuck["seconds"], "talk.stuck.seconds", 3, 120, error)
    if (data.get("cameras") or {}).get("count") != 1:
        raise error("a talk scenario has one camera (the speaker camera fixture): cameras.count 1")

