"""What a speaker camera heard: every RTP packet of every talk, with its arrival time.

A packet carries TWO stamps taken in the same callback: `t_ns`
(`time.perf_counter_ns()`, monotonic, what all intervals are computed from)
and `wall_ns` (`time.time_ns()`, what a request's time on another clock is
compared with). Over TCP a chunk of several packets gets one stamp: the
socket's own granularity, which the analysis says (speaker_analysis.py).

The log is bounded: `MAX_PACKETS` packets per capture, the rest counted in
`dropped`.
"""

from __future__ import annotations

import base64
import json
import time
from dataclasses import dataclass, field
from pathlib import Path

MAX_PACKETS = 1_000_000
MAX_RTCP = 10_000
MAX_EVENTS = 10_000


@dataclass
class Packet:
    t_ns: int
    wall_ns: int
    seq: int
    ts: int
    ssrc: int
    marker: bool
    pt: int
    payload: bytes

    def to_dict(self) -> dict:
        return {"t": self.t_ns, "w": self.wall_ns, "seq": self.seq, "ts": self.ts, "ssrc": self.ssrc,
                "m": int(self.marker), "pt": self.pt, "p": base64.b64encode(self.payload).decode("ascii")}

    @classmethod
    def from_dict(cls, d: dict) -> "Packet":
        return cls(d["t"], d["w"], d["seq"], d["ts"], d["ssrc"], bool(d["m"]), d["pt"], base64.b64decode(d["p"]))


def parse_rtp(data: bytes) -> tuple[int, int, int, int, bool, int, bytes] | None:
    """`(version, seq, ts, ssrc, marker, pt, payload)` of an RTP packet, or None when it is not one."""
    if len(data) < 12 or data[0] >> 6 != 2:
        return None
    csrc = data[0] & 0x0F
    offset = 12 + 4 * csrc
    if data[0] & 0x10:  # extension
        if len(data) < offset + 4:
            return None
        offset += 4 + 4 * int.from_bytes(data[offset + 2 : offset + 4], "big")
    end = len(data)
    if data[0] & 0x20:  # padding
        end -= data[-1]
    if offset > end:
        return None
    return (2, int.from_bytes(data[2:4], "big"), int.from_bytes(data[4:8], "big"), int.from_bytes(data[8:12], "big"),
            bool(data[1] & 0x80), data[1] & 0x7F, data[offset:end])


@dataclass
class Talk:
    """One client's talk: from the SETUP of the backchannel to the end of the connection or session."""

    index: int
    session: str
    transport: str  # tcp | udp
    format: dict  # the offered formats of the line, as dicts, and `chosen` once a packet names a payload type
    peer: str
    setup_t_ns: int
    setup_wall_ns: int
    play_t_ns: int | None = None
    play_wall_ns: int | None = None
    end_t_ns: int | None = None
    end_wall_ns: int | None = None
    end_reason: str | None = None
    packets: list[Packet] = field(default_factory=list)
    rtcp: list[dict] = field(default_factory=list)
    counts: dict = field(default_factory=lambda: {"malformed": 0, "foreign_source": 0, "off_profile": 0, "dropped": 0,
                                                  "unknown_pt": 0})

    def add_packet(self, packet: Packet) -> bool:
        if len(self.packets) >= MAX_PACKETS:
            self.counts["dropped"] += 1
            return False
        self.packets.append(packet)
        return True

    def add_rtcp(self, t_ns: int, wall_ns: int, data: bytes) -> None:
        if len(self.rtcp) >= MAX_RTCP or len(data) < 8:
            return
        entry = {"t": t_ns, "w": wall_ns, "len": len(data), "pt": data[1]}
        if data[1] == 200 and len(data) >= 28:  # a sender report: SSRC, NTP, RTP timestamp, counts
            entry |= {"ssrc": int.from_bytes(data[4:8], "big"), "ntp": int.from_bytes(data[8:16], "big"),
                      "rtp_ts": int.from_bytes(data[16:20], "big"), "packets": int.from_bytes(data[20:24], "big"),
                      "octets": int.from_bytes(data[24:28], "big")}
        self.rtcp.append(entry)

    def to_dict(self) -> dict:
        return {"index": self.index, "session": self.session, "transport": self.transport, "format": self.format,
                "peer": self.peer, "setup_t_ns": self.setup_t_ns, "setup_wall_ns": self.setup_wall_ns,
                "play_t_ns": self.play_t_ns, "play_wall_ns": self.play_wall_ns, "end_t_ns": self.end_t_ns,
                "end_wall_ns": self.end_wall_ns, "end_reason": self.end_reason, "counts": self.counts,
                "rtcp": self.rtcp, "packets": [p.to_dict() for p in self.packets]}

    @classmethod
    def from_dict(cls, d: dict) -> "Talk":
        talk = cls(d["index"], d["session"], d["transport"], d["format"], d["peer"], d["setup_t_ns"], d["setup_wall_ns"],
                   d["play_t_ns"], d["play_wall_ns"], d["end_t_ns"], d["end_wall_ns"], d["end_reason"])
        talk.counts, talk.rtcp = d["counts"], d["rtcp"]
        talk.packets = [Packet.from_dict(p) for p in d["packets"]]
        return talk


@dataclass
class Capture:
    """Everything the fixture recorded since it started (or since `reset`)."""

    config: dict = field(default_factory=dict)
    talks: list[Talk] = field(default_factory=list)
    events: list[dict] = field(default_factory=list)
    clock: dict = field(default_factory=lambda: {"perf_ns": time.perf_counter_ns(), "wall_ns": time.time_ns()})

    def event(self, what: str, **detail) -> dict:
        entry = {"t": time.perf_counter_ns(), "w": time.time_ns(), "what": what, **detail}
        if len(self.events) < MAX_EVENTS:
            self.events.append(entry)
        return entry

    def to_dict(self) -> dict:
        return {"fixture": "speaker", "version": 1, "config": self.config, "clock": self.clock,
                "events": self.events, "talks": [t.to_dict() for t in self.talks]}

    def write(self, path: Path | str) -> None:
        target = Path(path)
        target.parent.mkdir(parents=True, exist_ok=True)
        partial = target.with_suffix(target.suffix + ".part")
        partial.write_text(json.dumps(self.to_dict()), encoding="utf-8")
        partial.replace(target)

    @classmethod
    def read(cls, path: Path | str) -> "Capture":
        d = json.loads(Path(path).read_text(encoding="utf-8"))
        cap = cls(d["config"], [Talk.from_dict(t) for t in d["talks"]], d["events"], d["clock"])
        return cap
