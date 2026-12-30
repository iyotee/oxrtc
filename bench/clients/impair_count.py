"""What the impairment relay (udp_impair.py) counts: what a datagram is, and the tally of one direction."""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass, field


def kind(data: bytes) -> str:
    """What a datagram is, by its first bytes (RFC 7983 demultiplexing)."""
    if not data:
        return "other"
    first = data[0]
    if first <= 3 and len(data) >= 20:
        return "stun"
    if 20 <= first <= 63:
        return "dtls"
    if 128 <= first <= 191 and len(data) >= 12:
        return "rtcp" if 192 <= data[1] <= 223 else "rtp"
    return "other"


def rtp_ssrc(data: bytes) -> int:
    return int.from_bytes(data[8:12], "big")


def rtp_seq(data: bytes) -> int:
    return int.from_bytes(data[2:4], "big")


@dataclass
class Tally:
    """What happened to the datagrams of one direction."""

    seen: int = 0
    delivered: int = 0
    duplicated: int = 0
    reordered: int = 0
    held: int = 0  # RTP that arrived while the relay held the media (Relay.hold), neither counted as lost nor sent
    bytes: int = 0
    dropped: Counter = field(default_factory=Counter)  # "<kind>:<why>" -> datagrams
    kinds: Counter = field(default_factory=Counter)  # what arrived, by kind
    ssrc_seen: Counter = field(default_factory=Counter)
    ssrc_dropped: Counter = field(default_factory=Counter)
    #: The RTP sequence numbers each SSRC was sent, kept only when the relay is asked to (`track_seqs`: the proof of
    #: the tool against a client's own counts, which needs to know which lost packets were repaired later).
    sent_seqs: dict = field(default_factory=dict)
    delivered_kinds: Counter = field(default_factory=Counter)  # what was sent on, by kind

    def as_dict(self) -> dict:
        return {"seen": self.seen, "delivered": self.delivered, "duplicated": self.duplicated,
                "reordered": self.reordered, "held": self.held, "delivered_kinds": dict(self.delivered_kinds), "bytes": self.bytes, "dropped": dict(self.dropped),
                "dropped_total": sum(self.dropped.values()), "kinds": dict(self.kinds),
                "ssrc": {str(s): {"seen": n, "dropped": self.ssrc_dropped.get(s, 0)} for s, n in self.ssrc_seen.items()}}


def merge(tallies: list[dict]) -> dict:
    """The sum of the `Tally.as_dict` of several sessions."""
    out = Tally()
    ssrc: dict[str, dict] = {}
    for t in tallies:
        for name in ("seen", "delivered", "duplicated", "reordered", "held", "bytes"):
            setattr(out, name, getattr(out, name) + t[name])
        out.dropped.update(t["dropped"])
        out.kinds.update(t["kinds"])
        out.delivered_kinds.update(t["delivered_kinds"])
        for s, v in t["ssrc"].items():
            cur = ssrc.setdefault(s, {"seen": 0, "dropped": 0})
            cur["seen"] += v["seen"]
            cur["dropped"] += v["dropped"]
    merged = out.as_dict()
    merged["ssrc"] = ssrc
    return merged
