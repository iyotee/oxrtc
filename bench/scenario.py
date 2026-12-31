"""Scenario files (scenarios/<ID>.yaml): loading, validation, and expansion into clients.

A scenario is data, never code. Its keys:

    id, title, measures           what docs/BENCHMARKS.md says it is
    status                        ready | needs-linux | not-implemented
    reason                        why, when status is not `ready`
    duration_s                    length of the measured window
    layout                        plain (default) | openivr: the streams openIVR
                                  writes (servers/go2rtc.py openivr_streams) |
                                  real: the same streams on the owner's real
                                  cameras (real.py); `cameras: {ids: [...]}`
                                  names them and their numbers are the camera
                                  numbers of every group below
    cameras: {count, profile}     profile = cams/media.Profile fields
    webrtc:  [{cameras, per_camera, want, sub, decode_first, cycles, hold_ms, gap_ms, spread_ms, stagger_ms, reconnect,
               browsers, tile_px}]
             `browsers: N` (real layout): N browser processes, each holding a copy of the
             group's viewers (N people on N devices), tiles of `tile_px` at 16:9
    rtsp:    [{cameras, per_camera, sub, suffix, frames}]
    preloads: [{cameras, sub, suffix, queries}]
    family:  {kind, ...}         a family scenario (H, M, J, O: bench/families/): what `kind` it is and
                                 its parameters; its run is a family_run.FamilyRun, not the WebRTC one.
                                 `cameras.profiles` gives each camera a profile of its own (M01's cases)

A `suffix` is appended to the camera's stream name (`_rec`: openIVR's
recording stream). `queries` are tried in order until one is not answered
500, as openIVR's hold_open() tries `audio=opus` then `video=`.
    cameras.origin: {kind: hls, segment, segment_s, window, ...}   the cameras are read as HLS, from an origin the
                                         bench makes of their media (hls_keys.py says each; HS01, HS02, PLAN-N-HLS-SRC.md)
    faults:  [{at_s, cameras, down_s}]   camera outages (R01, R02); `target: upstream` also stops the camera server of a
                                         pulled scenario, `every_s` + `times` repeat a fault (fault_keys.py says each)
    stall:   {keyframe_ms}               each camera's keyframes come `keyframe_ms` late, the pictures behind them
                                         in one burst, as the owner's XM cameras send them (W8): the contenders
                                         read the cameras through cams/stall_proxy.py

    ingest, rtmp, flv, push               cameras that publish into the server under test, and RTMP and
                                          HTTP-FLV readers of it (ingest_keys.py says each)
    record: {...}, playback: bool         recording turned on for the run, and the playback listener
                                          (record_keys.py says each; REC1-REC5, S02, PLAN-F19-REC.md)
    camera_source, upstream               how the contenders read the cameras: over RTSP (default), or pulled over
                                          WebRTC (`whep`, `ws`) from a go2rtc or MediaMTX camera server on the PC's
                                          LAN address (pull_keys.py says each; WR01-WR08, PLAN-F29-WEBRTCSRC.md)
    always: {...}                         streams that stay available while their camera is away, and pictures read
                                          as camera or slate (always_keys.py says each; AA01-AA05, PLAN-F24-ALWAYS.md)
    netem: {viewer, delay_ms, loss_pct, ...}   one WebRTC viewer runs in the netem lab's namespace, behind a shaped
                                         link, the others not (netem_keys.py says each; R03; netem/README.md)
    layout: hass, hass: {protocol, mode}  the camera is a Home Assistant camera of a stand-in Home Assistant, read by
                                         each contender's `hass://` source (hass_keys.py says each; HA01, HA03)
    shim: {protocol}                      the contender starts with NO stream and each viewer makes its own through the
                                         RTSPtoWeb shim, as Home Assistant's older integration does (shim_keys.py
                                         says each; HA02, HA02W, HA02L, HA02K)
    onvif:   {...}               the parameters of an ONVIF family scenario (family.kind onvif_source, onvif_device,
                                 onvif_discovery; onvif_keys.py says each; OV01, OV02, OV03)
    talk:    {...}, mic: {...}   two-way audio (family.kind talk_play, talk_mic, talk_viewers, talk_hostile): what is played on
                                 the speaker camera fixture's speaker, how many talks, how long; `mic` the browser's microphone
                                 (talk_keys.py says each; TW01-TW04, PLAN-F12-TWOWAY.md F12D3)
    smoke_only: bool                      this id proves a feature path works (F19B1's "Real path"), never
                                          published: left out of `--scenarios all` and of the published-ids
                                          test (test_stats.py); run it by name to prove something, nothing more

`cameras` in a group is `all` or a list of camera numbers (1-based).
"""

from __future__ import annotations

import sys
from dataclasses import fields
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))

import always_keys  # noqa: E402
import fault_keys  # noqa: E402
import hass_keys  # noqa: E402
import hls_keys  # noqa: E402
import ingest_keys  # noqa: E402
import netem_keys  # noqa: E402
import onvif_keys  # noqa: E402
import pull_keys  # noqa: E402
import shim_keys  # noqa: E402
import talk_keys  # noqa: E402
import record_keys  # noqa: E402
from cams.media import Profile  # noqa: E402

SCENARIOS = Path(__file__).resolve().parent / "scenarios"
STATUSES = {"ready", "needs-linux", "not-implemented"}
TOP_KEYS = {"id", "title", "measures", "status", "reason", "duration_s", "cameras",
            "webrtc", "rtsp", "preloads", "faults", "notes", "layout", "family", "stall",
            "smoke_only", *netem_keys.KEYS, *always_keys.KEYS, *hass_keys.KEYS, *shim_keys.KEYS, *ingest_keys.KEYS, *onvif_keys.KEYS, *pull_keys.KEYS,
            *record_keys.KEYS, *talk_keys.KEYS}
#: The longest keyframe stall a scenario may ask for, in milliseconds.
MAX_STALL_MS = 5000
#: The kinds of family scenario (bench/families/<kind>.py): the HTTP outputs and the process itself.
FAMILY_KINDS = {"hls", "hls_readers", "hls_cold", "mse_cold", "mse", "mp4", "mjpeg", "snapshot", "start", "idle", "swarm", "hostile",
                *onvif_keys.KINDS, *shim_keys.KINDS, *talk_keys.KINDS}
LAYOUTS = {"plain", "openivr", "real", hass_keys.LAYOUT}
SUFFIXES = {"", "_rec", "_src"}
AUDIOS = {"pcma", "pcma16", "aac", "opus", "none"}
WANTS = {"copy", "h264"}
MAX_CAMERAS = 64
MAX_VIEWERS = 256
#: The most browser processes a group may ask for: the owner's real case is five.
MAX_BROWSERS = 8


class ScenarioError(ValueError):
    pass


def load(scenario_id: str) -> dict:
    path = SCENARIOS / f"{scenario_id}.yaml"
    if not path.is_file():
        raise ScenarioError(f"no scenario {scenario_id!r} in {SCENARIOS}")
    data = yaml.safe_load(path.read_text(encoding="utf-8"))
    validate(data)
    if isinstance(data.get("faults"), list):
        data["faults"] = fault_keys.expand(data["faults"], ScenarioError)  # a repeated fault is read flat
    if data["id"] != scenario_id:
        raise ScenarioError(f"{path.name}: id {data['id']!r} does not match the file name")
    return data


def all_ids() -> list[str]:
    return sorted(p.stem for p in SCENARIOS.glob("*.yaml"))


def published_ids() -> list[str]:
    """`all_ids()` minus the ones marked `smoke_only: true`: every id a session run with
    `--scenarios all` measures, or docs/BENCHMARKS.md lists a row for."""
    return sorted(sid for sid in all_ids() if not load(sid).get("smoke_only"))


def profile(data: dict) -> Profile:
    allowed = {f.name for f in fields(Profile)}
    raw = (data.get("cameras") or {}).get("profile") or {}
    unknown = set(raw) - allowed
    if unknown:
        raise ScenarioError(f"unknown profile keys {sorted(unknown)}")
    if raw.get("audio", "pcma") not in AUDIOS:
        raise ScenarioError(f"profile audio must be one of {sorted(AUDIOS)}")
    return Profile(**{k: (str(v) if k == "fps" else v) for k, v in raw.items()})


def profiles(data: dict) -> list[Profile]:
    """One profile per camera: `cameras.profiles` (a list, one per camera) or the profile every camera has."""
    cams = data.get("cameras") or {}
    listed = cams.get("profiles")
    if not listed:
        return [profile(data)] * int(cams.get("count", 1))
    allowed = {f.name for f in fields(Profile)}
    out = []
    for raw in listed:
        unknown = set(raw) - allowed
        if unknown:
            raise ScenarioError(f"unknown profile keys {sorted(unknown)}")
        if raw.get("audio", "pcma") not in AUDIOS:
            raise ScenarioError(f"profile audio must be one of {sorted(AUDIOS)}")
        out.append(Profile(**{k: (str(v) if k == "fps" else v) for k, v in raw.items()}))
    return out


def family(data: dict) -> dict | None:
    """The family scenario's parameters (`family:`), None for every other scenario."""
    return data.get("family")


def layout(data: dict) -> str:
    return data.get("layout", "plain")


def keyframe_stall_ms(data: dict) -> int:
    """How late each camera's keyframes come (`stall.keyframe_ms`); 0 for a scenario with no stall."""
    return int((data.get("stall") or {}).get("keyframe_ms", 0))


def real_ids(data: dict) -> list[int]:
    """The real cameras' numbers of a `real` scenario (empty for every other layout)."""
    return list((data.get("cameras") or {}).get("ids") or [])


def camera_list(group: dict, count: int, ids: list[int] | None = None) -> list[int]:
    """The camera numbers a group addresses: 1..count, or `ids` for the real cameras."""
    chosen = group.get("cameras", "all")
    universe = list(ids) if ids else list(range(1, count + 1))
    if chosen == "all":
        return universe
    if not isinstance(chosen, list) or not all(isinstance(c, int) and c in universe for c in chosen):
        raise ScenarioError(f"cameras must be 'all' or numbers within {universe}: {chosen!r}")
    return chosen


def validate(data: dict) -> None:
    if not isinstance(data, dict):
        raise ScenarioError("a scenario is a mapping")
    unknown = set(data) - TOP_KEYS
    if unknown:
        raise ScenarioError(f"unknown keys {sorted(unknown)}")
    for key in ("id", "title", "status", "measures"):
        if key not in data:
            raise ScenarioError(f"missing {key!r}")
    if data["status"] not in STATUSES:
        raise ScenarioError(f"status must be one of {sorted(STATUSES)}")
    if data["status"] != "ready" and not data.get("reason"):
        raise ScenarioError("a scenario that is not ready says why (reason)")
    if data["status"] == "not-implemented":
        return
    count = (data.get("cameras") or {}).get("count", 0)
    if not isinstance(count, int) or not 1 <= count <= MAX_CAMERAS:
        raise ScenarioError(f"cameras.count must be 1..{MAX_CAMERAS}")
    if not isinstance(data.get("duration_s"), (int, float)) or data["duration_s"] <= 0:
        raise ScenarioError("duration_s must be a positive number")
    profile(data)
    listed = (data.get("cameras") or {}).get("profiles")
    if listed is not None and (not isinstance(listed, list) or len(listed) != count):
        raise ScenarioError("cameras.profiles is a list with one profile per camera (cameras.count)")
    profiles(data)
    fam = data.get("family")
    if fam is not None:
        if not isinstance(fam, dict) or fam.get("kind") not in FAMILY_KINDS:
            raise ScenarioError(f"family.kind must be one of {sorted(FAMILY_KINDS)}")
        if layout(data) != "plain":
            raise ScenarioError("a family scenario has the plain layout")
        if data.get("webrtc") or data.get("rtsp") or data.get("preloads") or data.get("faults"):
            raise ScenarioError("a family scenario drives its own readers: no webrtc, rtsp, preloads or faults")
    stall = data.get("stall")
    if stall is not None:
        ms = stall.get("keyframe_ms") if isinstance(stall, dict) else None
        if set(stall) != {"keyframe_ms"} or not isinstance(ms, int) or not 0 < ms <= MAX_STALL_MS:
            raise ScenarioError(f"stall is {{keyframe_ms: 1..{MAX_STALL_MS}}}")
        if layout(data) != "plain" or data.get("faults"):
            raise ScenarioError("a stalled camera is for the plain layout, with no faults")
    record_keys.validate(data, ScenarioError)
    hls_keys.validate(data, layout(data), ScenarioError)
    onvif_keys.validate(data, ScenarioError)
    talk_keys.validate(data, ScenarioError)
    pull_keys.validate(data, layout(data), ScenarioError)
    hass_keys.validate(data, layout(data), count, ScenarioError)
    shim_keys.validate(data, layout(data), count, ScenarioError)
    always_keys.validate(data, count, camera_list, profiles(data), layout(data), ScenarioError)
    if "smoke_only" in data and not isinstance(data["smoke_only"], bool):
        raise ScenarioError("smoke_only must be true or false")
    if layout(data) not in LAYOUTS:
        raise ScenarioError(f"layout must be one of {sorted(LAYOUTS)}")
    ids = real_ids(data)
    if layout(data) == "real":
        if not ids or not all(isinstance(i, int) and i > 0 for i in ids) or len(set(ids)) != len(ids):
            raise ScenarioError("a real scenario names its cameras: cameras.ids, distinct positive numbers")
        if count != len(ids):
            raise ScenarioError("cameras.count must be the number of cameras.ids")
        if data.get("faults"):
            raise ScenarioError("a real scenario has no faults: the cameras are not ours to cut")
    elif ids:
        raise ScenarioError("cameras.ids belongs to the real layout")
    for group in (data.get("rtsp") or []) + (data.get("preloads") or []):
        if group.get("suffix", "") not in SUFFIXES:
            raise ScenarioError(f"suffix must be one of {sorted(SUFFIXES)}")
    for group in data.get("preloads") or []:
        queries = group.get("queries", [""])
        if not isinstance(queries, list) or not queries or not all(isinstance(q, str) for q in queries):
            raise ScenarioError("preload queries are a non-empty list of strings")
    viewers = 0
    for group in data.get("webrtc") or []:
        if group.get("want", "copy") not in WANTS:
            raise ScenarioError(f"want must be one of {sorted(WANTS)}")
        browsers = group.get("browsers", 0)
        if not isinstance(browsers, int) or not 0 <= browsers <= MAX_BROWSERS:
            raise ScenarioError(f"browsers must be 0..{MAX_BROWSERS}")
        if browsers and layout(data) != "real":
            raise ScenarioError("browsers belongs to the real layout")
        stagger = group.get("stagger_ms", 0)
        if isinstance(stagger, bool) or not isinstance(stagger, int) or not 0 <= stagger <= 60000:
            raise ScenarioError("stagger_ms must be 0..60000")
        tile = group.get("tile_px", 0)
        if not isinstance(tile, int) or not 0 <= tile <= 1920:
            raise ScenarioError("tile_px must be 0..1920")
        viewers += len(camera_list(group, count, ids)) * int(group.get("per_camera", 1)) * max(1, browsers)
    for group in data.get("rtsp") or []:
        viewers += len(camera_list(group, count, ids)) * int(group.get("per_camera", 1))
    for group in data.get("preloads") or []:
        camera_list(group, count, ids)
    for fault in fault_keys.expand(data.get("faults"), ScenarioError) or []:
        fault_keys.validate(fault, pull_keys.pulled(data), ScenarioError)
        camera_list(fault, count)
        if fault.get("down_s", 0) <= 0 or fault.get("at_s", -1) < 0:
            raise ScenarioError("a fault has at_s >= 0 and down_s > 0")
    viewers += ingest_keys.validate(data, count, camera_list, SUFFIXES, MAX_VIEWERS, ScenarioError)
    if "netem" in data and layout(data) == "real":
        raise ScenarioError("netem is for the lab's own cameras: the real layout has its own viewers")
    netem_keys.validate(data, sum(len(camera_list(g, count, ids)) * int(g.get("per_camera", 1))
                                  for g in data.get("webrtc") or []), ScenarioError)
    if viewers > MAX_VIEWERS:
        raise ScenarioError(f"{viewers} consumers: more than {MAX_VIEWERS}")


def netem(data: dict) -> dict | None:
    """The run's normalized `netem:` settings (one shaped viewer), or None (netem_keys.py)."""
    return netem_keys.spec(data)


def wants(data: dict) -> set[str]:
    return {"copy"} | {g.get("want", "copy") for g in data.get("webrtc") or []}


def record(data: dict) -> dict | None:
    """The run's normalized `record:` settings, or None (record_keys.py)."""
    return record_keys.record(data)


def playback(data: dict) -> bool:
    """Whether the playback listener is on for this run (record_keys.py)."""
    return record_keys.playback(data)


def always(data: dict) -> dict | None:
    """The run's normalized `always:` settings, or None (always_keys.py)."""
    return always_keys.normalize(data)
