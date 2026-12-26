"""The speaker camera fixture's configuration: what kind of camera it is, and which faults it has.

One dataclass, so that a test, a bench scenario and the command line all say
the same thing. `modes()` lists the non-default settings, for the capture's
header: a capture records what camera produced it.
"""

from __future__ import annotations

import argparse
from dataclasses import asdict, dataclass, fields
from pathlib import Path

#: What the camera does with `Require: www.onvif.org/ver20/backchannel` in a DESCRIBE.
BACKCHANNEL_MODES = {
    "onvif": "offers the sendonly audio line when the client asks (ONVIF Profile T)",
    "always": "offers it to every DESCRIBE, asked or not (a non-standard camera)",
    "ignore": "ignores the header and answers the video alone (a camera that has no speaker)",
    "551": "answers 551 Option not supported to the header (go2rtc then dials again without it)",
}
PROFILES = {
    "default": "any packet size, any timestamps",
    "reolink": "a doorbell that takes A-law in 1024-byte packets, timestamp 0, marker on every packet (go2rtc issue 331)",
}


@dataclass
class SpeakerConfig:
    path: str = "cam"
    formats: str = "pcma"  # the backchannel line's formats, comma separated: pcma pcmu l16 aac opus g726 ...
    backchannel: str = "onvif"
    video: bool = True
    camera_audio: str | None = None  # the camera's own microphone line (recvonly, no media is sent)
    transports: str = "tcp,udp"
    user: str | None = None
    password: str = "secret"
    auth: str = "digest"  # basic | digest | both
    digest_qop: bool = True
    setup_audio_status: int | None = None  # 453 mode: the backchannel's SETUP is answered with this status
    single_backchannel: bool = False  # a backchannel is open: another one's SETUP gets 453 (Dahua, Amcrest)
    profile: str = "default"
    profile_strict: bool = False  # a packet outside the profile is dropped, not recorded
    ptime_ms: int | None = None  # a=ptime on the backchannel line
    stall_after_packets: int | None = None  # stop reading the talk after this many packets
    stall_s: float | None = None  # ... for this long (None: until the connection ends)
    close_after_packets: int | None = None  # close the connection in the middle of a talk
    close_after_s: float | None = None  # ... this long after the first packet
    close_kind: str = "fin"  # fin | rst
    session_timeout_s: float = 60.0
    max_connections: int = 64
    max_talks: int = 256
    out_dir: str | None = None
    ffmpeg: str | None = None

    def modes(self) -> dict:
        """The settings that differ from the default camera."""
        default = SpeakerConfig()
        return {f.name: getattr(self, f.name) for f in fields(self)
                if getattr(self, f.name) != getattr(default, f.name) and f.name not in ("out_dir", "ffmpeg")}

    def to_dict(self) -> dict:
        d = asdict(self)
        d["password"] = "***" if self.user else None
        return d

    def validate(self) -> "SpeakerConfig":
        from cams.speaker_formats import parse_formats

        parse_formats(self.formats)
        if self.backchannel not in BACKCHANNEL_MODES:
            raise ValueError(f"backchannel {self.backchannel!r}: one of {', '.join(BACKCHANNEL_MODES)}")
        if self.profile not in PROFILES:
            raise ValueError(f"profile {self.profile!r}: one of {', '.join(PROFILES)}")
        if self.auth not in ("basic", "digest", "both"):
            raise ValueError("auth: basic, digest or both")
        if self.close_kind not in ("fin", "rst"):
            raise ValueError("close_kind: fin or rst")
        if not set(self.transports.split(",")) <= {"tcp", "udp"}:
            raise ValueError("transports: tcp, udp or both")
        if self.profile == "reolink" and self.formats != "pcma":
            raise ValueError("the reolink profile takes pcma")
        return self


def add_arguments(parser: argparse.ArgumentParser) -> None:
    for f in fields(SpeakerConfig):
        flag = "--" + f.name.replace("_", "-")
        default = f.default
        if isinstance(default, bool):
            parser.add_argument(flag, action=argparse.BooleanOptionalAction, default=default)
        elif f.name in ("camera_audio", "user", "out_dir", "ffmpeg"):
            parser.add_argument(flag, default=default)
        elif f.name in ("setup_audio_status", "stall_after_packets", "close_after_packets", "ptime_ms"):
            parser.add_argument(flag, type=int, default=default)
        elif f.name in ("stall_s", "close_after_s", "session_timeout_s"):
            parser.add_argument(flag, type=float, default=default)
        elif isinstance(default, int):
            parser.add_argument(flag, type=int, default=default)
        else:
            parser.add_argument(flag, default=default)


def from_namespace(ns: argparse.Namespace) -> SpeakerConfig:
    return SpeakerConfig(**{f.name: getattr(ns, f.name) for f in fields(SpeakerConfig)}).validate()


def out_path(config: SpeakerConfig) -> Path | None:
    return Path(config.out_dir) if config.out_dir else None
