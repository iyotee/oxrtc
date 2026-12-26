"""The audio formats a speaker camera offers on its backchannel, and its SDP.

A backchannel line (ONVIF Streaming Specification 5.3.2.2) is an `m=audio`
line marked `a=sendonly`: what the CLIENT may send to the camera. The camera
may list several payload types on one line; the client picks one.
`FORMATS` holds the formats the fixture knows, by the name used on its command
line and in its configuration.
"""

from __future__ import annotations

import base64
from dataclasses import dataclass

#: AAC sampling-frequency index (ISO 14496-3 table 1.18).
AAC_RATES = (96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350)


@dataclass(frozen=True)
class Format:
    """One payload type of a backchannel line."""

    name: str  # the fixture's own name: pcma, pcmu, l16, aac, opus, g726
    encoding: str  # the rtpmap encoding name, as the camera writes it
    pt: int
    rate: int  # the RTP clock rate
    channels: int = 1
    fmtp: str = ""
    #: bytes per sample for a format whose payload is raw samples (G.711: 1, L16: 2), else 0
    sample_bytes: int = 0

    def rtpmap(self) -> str:
        channels = f"/{self.channels}" if self.channels != 1 or self.encoding == "opus" else ""
        return f"a=rtpmap:{self.pt} {self.encoding}/{self.rate}{channels}"

    def lines(self) -> list[str]:
        out = [self.rtpmap()]
        if self.fmtp:
            out.append(f"a=fmtp:{self.pt} {self.fmtp}")
        return out

    @property
    def is_pcm(self) -> bool:
        return self.sample_bytes > 0


def aac_config(rate: int, channels: int = 1) -> str:
    """The hex AudioSpecificConfig of AAC-LC: object type 2, rate index, channel configuration."""
    bits = (2 << 11) | (AAC_RATES.index(rate) << 7) | (channels << 3)
    return f"{bits:04x}"


def _aac(rate: int) -> Format:
    fmtp = (f"streamtype=5;profile-level-id=1;mode=AAC-hbr;sizelength=13;indexlength=3;"
            f"indexdeltalength=3;config={aac_config(rate)}")
    return Format("aac", "MPEG4-GENERIC", 97, rate, 1, fmtp)


FORMATS: dict[str, Format] = {
    "pcma": Format("pcma", "PCMA", 8, 8000, sample_bytes=1),
    "pcmu": Format("pcmu", "PCMU", 0, 8000, sample_bytes=1),
    "pcma16": Format("pcma16", "PCMA", 96, 16000, sample_bytes=1),
    "pcmu16": Format("pcmu16", "PCMU", 96, 16000, sample_bytes=1),
    "l16": Format("l16", "L16", 97, 16000, sample_bytes=2),
    "l16_8k": Format("l16_8k", "L16", 97, 8000, sample_bytes=2),
    "aac": _aac(16000),
    "aac8": _aac(8000),
    "opus": Format("opus", "opus", 98, 48000, 2, "sprop-stereo=0;stereo=0"),
    "g726": Format("g726", "G726-32", 99, 8000),
}


def parse_formats(spec: str | list[str]) -> list[Format]:
    """`pcma,pcmu` (or a list of names) to formats; one payload type per format, dynamic ones renumbered when they clash."""
    names = [n.strip() for n in spec.split(",")] if isinstance(spec, str) else list(spec)
    if not names or any(n not in FORMATS for n in names):
        raise ValueError(f"unknown audio format in {names!r}; known: {', '.join(FORMATS)}")
    out: list[Format] = []
    used: set[int] = set()
    for name in names:
        fmt = FORMATS[name]
        if fmt.pt in used:
            free = next(p for p in range(96, 128) if p not in used)
            fmt = Format(fmt.name, fmt.encoding, free, fmt.rate, fmt.channels, fmt.fmtp, fmt.sample_bytes)
        used.add(fmt.pt)
        out.append(fmt)
    return out


@dataclass(frozen=True)
class VideoLine:
    """The camera's H.264 line, from FFmpeg's own SDP of the feed."""

    pt: int
    fmtp: str  # without the "a=fmtp:<pt> " prefix

    def lines(self) -> list[str]:
        return [f"a=rtpmap:{self.pt} H264/90000", f"a=fmtp:{self.pt} {self.fmtp}"]


def parse_ffmpeg_sdp(text: str) -> VideoLine | None:
    """The video line of an SDP file written by FFmpeg's `-sdp_file`."""
    pt = None
    fmtp = None
    in_video = False
    for raw in text.splitlines():
        line = raw.strip()
        if line.startswith("m="):
            in_video = line.startswith("m=video")
            if in_video:
                parts = line.split()
                pt = int(parts[3]) if len(parts) > 3 and parts[3].isdigit() else None
        elif in_video and line.startswith("a=fmtp:"):
            _, _, rest = line.partition(" ")
            fmtp = rest
    return VideoLine(pt, fmtp) if pt is not None and fmtp else None


def build_sdp(*, session_id: int, base: str, video: VideoLine | None, backchannel: list[Format] | None,
              camera_audio: Format | None = None, ptime_ms: int | None = None, maxptime_ms: int | None = None) -> str:
    """The camera's answer to a DESCRIBE.

    Track numbers are fixed: trackID=0 the video, trackID=1 the camera's own
    microphone (when it has one), trackID=2 the backchannel. The backchannel
    line is present only when `backchannel` is given.
    """
    out = ["v=0", f"o=- {session_id} 1 IN IP4 127.0.0.1", "s=oxrtc speaker camera fixture",
           "c=IN IP4 0.0.0.0", "t=0 0", "a=control:*"]
    if video is not None:
        out += [f"m=video 0 RTP/AVP {video.pt}", "a=recvonly", *video.lines(), "a=control:trackID=0"]
    if camera_audio is not None:
        out += [f"m=audio 0 RTP/AVP {camera_audio.pt}", "a=recvonly", *camera_audio.lines(), "a=control:trackID=1"]
    if backchannel:
        out += ["m=audio 0 RTP/AVP " + " ".join(str(f.pt) for f in backchannel)]
        for fmt in backchannel:
            out += fmt.lines()
        if ptime_ms:
            out.append(f"a=ptime:{ptime_ms}")
        if maxptime_ms:
            out.append(f"a=maxptime:{maxptime_ms}")
        out += ["a=control:trackID=2", "a=sendonly"]
    return "\r\n".join(out) + "\r\n"


def sdp_media(sdp: str) -> list[dict]:
    """The media sections of an SDP: kind, payload types, direction, control, rtpmap and fmtp by payload type."""
    medias: list[dict] = []
    for raw in sdp.splitlines():
        line = raw.strip()
        if line.startswith("m="):
            parts = line[2:].split()
            medias.append({"kind": parts[0], "pts": [int(p) for p in parts[3:] if p.isdigit()], "direction": None,
                           "control": None, "rtpmap": {}, "fmtp": {}, "ptime": None})
        elif medias and line.startswith("a="):
            key, _, value = line[2:].partition(":")
            media = medias[-1]
            if key in ("sendonly", "recvonly", "sendrecv", "inactive"):
                media["direction"] = key
            elif key == "control":
                media["control"] = value
            elif key == "rtpmap":
                pt, _, rest = value.partition(" ")
                media["rtpmap"][int(pt)] = rest
            elif key == "fmtp":
                pt, _, rest = value.partition(" ")
                media["fmtp"][int(pt)] = rest
            elif key == "ptime":
                media["ptime"] = value
    return medias


def b64(data: bytes) -> str:
    return base64.b64encode(data).decode("ascii")
