"""oxrtc - the candidate, through its go2rtc-compatible edge (docs/COMPATIBILITY.md).

Same configuration file and API as go2rtc, by design (DECISIONS D1), with one
difference the adapter must honour: the API is authenticated on loopback too
(D7), so a per-run random username/password is written into `api:` and every
request (health, WHEP, preload) carries HTTP Basic. The binary is
target/release/oxrtc(.exe), or OXRTC_BIN.

Run on every ready scenario on 2026-11-14 (smoke runs, then R01 and R02 at
full length); the runs found and fixed four oxrtc defects, see the commits.
"""

from __future__ import annotations

import json
import os
import secrets
from pathlib import Path
from typing import ClassVar

import always_keys
from servers import oxrtc_probe
from servers.go2rtc import Go2rtc


# Above the largest scenario's viewer count (B05: 100).
BENCH_MAX_SESSIONS = 256
# The RTMP connections of a scenario, publishers and readers, all from loopback.
BENCH_MAX_RTMP = 256

# `OXRTC_BENCH_LIP_SYNC=0` runs oxrtc with `webrtc.lip_sync: false` (the
# picture shown as it arrives, D30); unset, the default (lip sync on).
LIP_SYNC_ENV = "OXRTC_BENCH_LIP_SYNC"

# `OXRTC_BENCH_SOUND_LAG_MS=<ms>` runs oxrtc with that `webrtc.sound_lag_ms`
# (W1c, D30): how much later than the picture the sound is dated with lip sync
# on, 0 to 40; `0` is the sound dated when it arrived. An experiment (the
# sweep that chose the default); an acceptance run leaves it unset.
SOUND_LAG_ENV = "OXRTC_BENCH_SOUND_LAG_MS"

# `OXRTC_BENCH_STALL_HOLD_MS=<ms>` runs oxrtc with that `webrtc.stall_hold_ms`
# (W8, D70): the most a picture is held for a source's late keyframes, 0 to 500;
# `0` never holds one (the "without" side of W8's measure). An experiment;
# an acceptance run leaves it unset (500).
STALL_HOLD_ENV = "OXRTC_BENCH_STALL_HOLD_MS"

# `OXRTC_BENCH_LOG_LEVEL=debug` runs oxrtc with that `log.level`, to draw a
# run's timeline from its log (W2: when a source was found silent, each retry
# and its error). A diagnosis only: an acceptance run leaves it unset (info, as
# go2rtc's adapter writes).
LOG_LEVEL_ENV = "OXRTC_BENCH_LOG_LEVEL"

# `OXRTC_BENCH_TRANSCODE_GRACE_MS=<ms>` runs oxrtc with that
# `api.transcode_idle_grace_ms` (W4, D36): how long an `ffmpeg:` source keeps
# running after its last consumer. An experiment; unset, the default.
TRANSCODE_GRACE_ENV = "OXRTC_BENCH_TRANSCODE_GRACE_MS"

# `OXRTC_BENCH_NATIVE_AUDIO=0` runs oxrtc with `ffmpeg.native_audio: false`
# (W5, D37): every sound transcode an FFmpeg, as before W5. The "without"
# side of W5's measure; unset, the default (G.711 made into Opus in process).
NATIVE_AUDIO_ENV = "OXRTC_BENCH_NATIVE_AUDIO"

# `OXRTC_BENCH_RTSP_INPUT=<template>` runs oxrtc with that `ffmpeg.rtsp` input
# template (M4 fix round 1): go2rtc's own, `-fflags nobuffer` first, against
# oxrtc's default (D11), to weigh what each costs a transcode. An experiment;
# unset, the default.
RTSP_INPUT_ENV = "OXRTC_BENCH_RTSP_INPUT"


# `OXRTC_BENCH_FFMPEG_TEMPLATES='{"h264": "...", "rtsp": "..."}'` runs oxrtc with those
# `ffmpeg:` templates (P3 FFMEM: a decoder's `-threads`, the encoder's, one at a time).
# An experiment; unset, the defaults.
FFMPEG_TEMPLATES_ENV = "OXRTC_BENCH_FFMPEG_TEMPLATES"


# `OXRTC_BENCH_ALWAYS_AVAILABLE=0` runs oxrtc WITHOUT the `always_available:` section a scenario with `always:` asks
# for (AA01's "oxrtc without the section": its viewers then keep the last picture, as go2rtc's do).
ALWAYS_ENV = "OXRTC_BENCH_ALWAYS_AVAILABLE"
# `OXRTC_BENCH_ALWAYS_AFTER_MS=<ms>` and `OXRTC_BENCH_ALWAYS_CONNECT_MS=<ms>` run oxrtc with those
# `always_available.after_ms` / `connect_ms` (F24B5's sweep of the defaults); they override the scenario's.
ALWAYS_AFTER_ENV = "OXRTC_BENCH_ALWAYS_AFTER_MS"
ALWAYS_CONNECT_ENV = "OXRTC_BENCH_ALWAYS_CONNECT_MS"


class Oxrtc(Go2rtc):
    serves_dash = True
    mjpeg_needs_source = False
    name = "oxrtc"
    binary_name = "oxrtc"
    tested = True
    provenance = "docs/COMPATIBILITY.md and docs/DECISIONS.md (D1, D6, D7); run 2026-11-14"
    always_mode = "always_available: the camera's streams, the text and timing defaults, a mid-grey background"

    def __post_init__(self) -> None:
        self.username = "bench"
        self.password = secrets.token_urlsafe(18)

    @classmethod
    def hass_unsupported(cls, protocol: str, mode: str) -> str | None:
        return None  # both protocols and every mode: what the binary lacks is asked of it (`lacks`: hass-source)

    unsupported: ClassVar[dict[str, str]] = {}

    @classmethod
    def shim_unsupported(cls, protocol: str) -> str | None:
        return None  # both protocols: what the binary lacks is asked of it (`lacks`: rtsptoweb-shim, rtsptowebrtc-shim)

    @classmethod
    def hls_unsupported(cls, spec: dict) -> str | None:
        """Asked of the binary itself: the native HLS source lands in steps (N-HLS-SRC)."""
        if not cls.available():
            return None
        return oxrtc_probe.hls_missing(cls, spec["segment"], spec["encrypted"])

    @classmethod
    def hass_source(cls, url: str, mode: str) -> str:
        return f"{url}#mode={mode}"

    @classmethod
    def lacks(cls, feature: str) -> str | None:
        """Asked of the binary itself (oxrtc_probe.py): F10's parts land one at a time."""
        if not cls.available():
            return None
        if feature in ("record", "playback"):  # asked over RTSP: a binary with no RTMP listener may well record
            return oxrtc_probe.record_missing(cls).get(feature)
        return oxrtc_probe.missing(cls).get(feature)

    def config(self, wants: set[str]) -> dict:
        config = super().config(wants)
        config["api"]["username"] = self.username
        config["api"]["password"] = self.password
        config.pop("srtp", None)  # not part of oxrtc's subset: would only be warned about
        # Every bench viewer offers from loopback, as openIVR's backend does, and
        # B05 holds 100 at once: the defaults (64 in all, 32 per address, D9)
        # would measure the cap, not the server. go2rtc has no such limit.
        # X01 runs oxrtc at its defaults (options: default_limits): the bounds are what it measures.
        if not self.options.get("default_limits"):
            config.setdefault("webrtc", {}).update(max_sessions=BENCH_MAX_SESSIONS, max_sessions_per_ip=BENCH_MAX_SESSIONS)
        # Family scenarios (H03: a hundred HLS readers; O03: a thousand RTSP ones): the defaults'
        # bounds (16 sessions an address, D9) would measure the cap, not the server.
        hls = int(self.options.get("hls_sessions", 0))
        if hls:
            config["hls"] = {"max_sessions": hls, "max_sessions_per_ip": hls, "max_waiting": max(128, 2 * hls),
                             "max_waiting_per_ip": max(128, 2 * hls)}
        if self.options.get("max_consumers"):
            # The hub's default (64 readers, viewers and preloads of one stream, D16) would measure the cap.
            config["api"]["max_consumers_per_stream"] = int(self.options["max_consumers"])
        for key in ("rtsp_to_web_max", "rtsp_to_web_idle_s"):
            if self.options.get(key):
                config["api"][key] = int(self.options[key])  # HA02K: the shim's registry cap and idle removal
        if "rtsp" in self.ingest.values():
            config["rtsp"]["publish"] = "streams"  # AA05: a camera that publishes into a stream with no source
        if self.options.get("rtsp_publish"):
            config["rtsp"]["publish"] = self.options["rtsp_publish"]  # the record probe publishes over RTSP
        if self.options.get("rtsp_connections"):
            # The total (D83, 256 by default) and one address's share: the readers all come from loopback.
            config["rtsp"].update(max_connections=int(self.options["rtsp_connections"]),
                                  max_connections_per_ip=int(self.options["rtsp_connections"]))
        if self.rtmp:
            config["rtmp"].update(max_connections=BENCH_MAX_RTMP, max_connections_per_ip=BENCH_MAX_RTMP)
        if self.options.get("onvif_iface"):
            # OV03: discovery is pinned to the fixture's interface (the Hyper-V one: nothing is probed on the owner's
            # LAN), and the responder, when asked, is on it too with its own device listener (OVC1, OVD2).
            iface = self.options["onvif_iface"]
            config["wsd"] = {"interfaces": [iface]}
            if self.options.get("onvif_responder"):
                config["onvif"] = {"listen": f"{iface}:{self.options['onvif_responder']}",
                                   "discovery": {"enabled": True, "interfaces": [iface], "hello": False}}
        if self.options.get("talk"):
            # The two-way audio scenarios (TW01-TW04): `talk.media_dirs` (a local file is refused without it) and any other
            # `talk:` key a scenario sets, as oxrtc's own defaults would measure the cap, not the server.
            config["talk"] = dict(self.options["talk"])
        if os.environ.get(LIP_SYNC_ENV) == "0":
            config["webrtc"]["lip_sync"] = False
        if os.environ.get(SOUND_LAG_ENV):
            config["webrtc"]["sound_lag_ms"] = int(os.environ[SOUND_LAG_ENV])
        if os.environ.get(STALL_HOLD_ENV):
            config["webrtc"]["stall_hold_ms"] = int(os.environ[STALL_HOLD_ENV])
        if os.environ.get(TRANSCODE_GRACE_ENV):
            config["api"]["transcode_idle_grace_ms"] = int(os.environ[TRANSCODE_GRACE_ENV])
        if os.environ.get(LOG_LEVEL_ENV):
            config["log"] = {"level": os.environ[LOG_LEVEL_ENV]}
        if os.environ.get(NATIVE_AUDIO_ENV) == "0":
            config.setdefault("ffmpeg", {})["native_audio"] = False
        if os.environ.get(RTSP_INPUT_ENV):
            config.setdefault("ffmpeg", {})["rtsp"] = os.environ[RTSP_INPUT_ENV]
        if os.environ.get(FFMPEG_TEMPLATES_ENV):
            config.setdefault("ffmpeg", {}).update(json.loads(os.environ[FFMPEG_TEMPLATES_ENV]))
        if self.record:
            # `record:` (3.3 of PLAN-F19-REC.md): the record crate's settings (crates/record/src/section.rs),
            # not yet read by App::config (W2) - unknown to the binary today, harmless (config.rs denies no
            # unknown field), and ready for when it is.
            rec = self.record
            config["record"] = {
                "enabled": True,
                "streams": ([self.stream(c.index) for c in self.cameras] if self.layout == "plain" and self.cameras else "*"),
                "path": str((self.record_dir() / "%path/%Y-%m-%d_%H-%M-%S-%f_%z").as_posix()),
                "format": rec["format"],
                "part_ms": rec["part_ms"],
                "segment_seconds": rec["segment_s"],
                "delete_after_seconds": rec["delete_after_s"],
            }
        elif self.playback:
            # playback of a tree built ahead of the run (REC2): where to read it, and nothing recorded
            config["record"] = {"enabled": False,
                                "path": str((self.record_dir() / "%path/%Y-%m-%d_%H-%M-%S-%f_%z").as_posix())}
        if self.always and os.environ.get(ALWAYS_ENV) != "0":
            config["always_available"] = self.always_section()
        if self.record or self.playback:
            config["playback"] = {"listen": f"127.0.0.1:{self.playback_port}"}
        return config

    def talk_prepare(self, stream: str) -> None:
        """oxrtc opens a speaker on demand and remembers what it takes (talk.probe_cache_seconds): nothing to do first."""

    def always_section(self) -> dict:
        """oxrtc's `always_available:` for this run's `always:` (F24, PLAN-F24-ALWAYS.md 3.5): the named streams, the
        text, the clock and every other default as the binary has them, but the background a mid-grey, so that the
        probes read a slate (framecode.classify) and not a dark picture."""
        always = self.always or {}
        section: dict = {"streams": list(always["streams"]), "background": always_keys.GREY}
        for key, env in (("after_ms", ALWAYS_AFTER_ENV), ("connect_ms", ALWAYS_CONNECT_ENV)):
            value = os.environ.get(env) or always.get(key)
            if value is not None:
                section[key] = int(value)
        if always.get("hold"):
            section["hold"] = True
        if always.get("file"):
            section["file"] = Path(always["file"]).as_posix()
        return section

    def version(self) -> str | None:
        from common import binary_version

        return binary_version(self.binary_path(), ["-version"]) or binary_version(
            self.binary_path(), ["--version"]
        )


ADAPTER = Oxrtc
