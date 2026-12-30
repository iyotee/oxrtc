"""What an impaired link does to one datagram (WQ3, PLAN-F29-WEBRTCSRC.md): loss, burst loss, duplication, delay with
jitter, reordering and a rate limit, all drawn from one seeded generator, so a run that lost three packets lost the
same three the next time. No socket, no clock: `Link.plan` says when (if at all) each datagram leaves, so the
model is tested without a network (the relay that applies it is udp_impair.py).

Windows has no netem; this is the part of netem the pulled-camera scenario (WR04) needs, written for a pair that
speaks both ways (a WebRTC pair: the media goes one way, the feedback the other).
"""

from __future__ import annotations

import random
from dataclasses import dataclass, field

#: The packets a link keeps in flight (delayed, reordered or waiting for the rate): beyond it the datagram is
#: dropped, as a router's queue does ("relay buffer 1000 packets" of the plan).
BUFFER = 1000


@dataclass(frozen=True)
class Impairment:
    """What a link does, per direction. Fractions are 0..1, times are milliseconds, the rate is kilobits a second."""

    loss: float = 0.0
    #: Mean length of a loss burst (Gilbert-Elliott): 1 is uniform loss, 5 is losses that come five at a time on
    #: average, the whole loss rate staying `loss`.
    burst: float = 1.0
    duplicate: float = 0.0
    #: Fraction of the datagrams held back `reorder_ms` more than the others, so that the next ones overtake them.
    reorder: float = 0.0
    reorder_ms: float = 20.0
    delay_ms: float = 0.0
    jitter_ms: float = 0.0
    rate_kbps: float = 0.0
    seed: int = 1
    buffer: int = BUFFER

    def check(self) -> Impairment:
        """Itself, or a ValueError naming what is out of range."""
        for name in ("loss", "duplicate", "reorder"):
            if not 0.0 <= getattr(self, name) < 1.0:
                raise ValueError(f"{name} is a fraction in [0, 1): {getattr(self, name)}")
        if self.burst < 1.0:
            raise ValueError(f"burst is a mean length of 1 or more: {self.burst}")
        for name in ("reorder_ms", "delay_ms", "jitter_ms", "rate_kbps"):
            if getattr(self, name) < 0:
                raise ValueError(f"{name} is not negative: {getattr(self, name)}")
        if not 1 <= self.buffer <= 100_000:
            raise ValueError(f"buffer is 1..100000 packets: {self.buffer}")
        return self

    @property
    def active(self) -> bool:
        """True when this does anything to a datagram."""
        return bool(self.loss or self.duplicate or self.reorder or self.delay_ms or self.jitter_ms or self.rate_kbps)


#: Why a datagram did not leave.
LOST, OVERFLOW = "lost", "overflow"


@dataclass
class Plan:
    """What happens to one datagram: the times (seconds, from the clock the caller reads) it leaves at (one, two
    for a duplicate), or why it never does."""

    leaves: list[float] = field(default_factory=list)
    dropped: str | None = None
    reordered: bool = False


class Link:
    """One direction of an impaired path. `plan(now, size)` is called once per datagram, in arrival order."""

    def __init__(self, spec: Impairment, direction: int = 0) -> None:
        self.spec = spec.check()
        # One generator a direction: the two directions' draws never depend on each other's traffic.
        self._rng = random.Random(spec.seed * 2 + direction)
        self._bad = False  # Gilbert-Elliott state: True while a burst is running
        self._free_at = 0.0  # when the rate limit lets the next datagram start
        self._departures: list[float] = []  # leave times of the datagrams still in flight, ascending

    def _lost(self) -> bool:
        s = self.spec
        if not s.loss:
            return False
        if s.burst <= 1.0:
            return self._rng.random() < s.loss
        leave = 1.0 / s.burst  # chance a running burst ends at each datagram
        enter = s.loss * leave / (1.0 - s.loss)  # the chance that keeps the long-run rate at `loss`
        self._bad = (self._rng.random() >= leave) if self._bad else (self._rng.random() < enter)
        return self._bad

    def _in_flight(self, now: float) -> int:
        while self._departures and self._departures[0] <= now:
            self._departures.pop(0)
        return len(self._departures)

    def plan(self, now: float, size: int) -> Plan:
        s = self.spec
        if self._lost():
            return Plan(dropped=LOST)
        if self._in_flight(now) >= s.buffer:
            return Plan(dropped=OVERFLOW)
        start = now
        if s.rate_kbps:
            start = max(now, self._free_at)
            self._free_at = start + size * 8.0 / (s.rate_kbps * 1000.0)
        due = start + (s.delay_ms + (self._rng.uniform(-s.jitter_ms, s.jitter_ms) if s.jitter_ms else 0.0)) / 1000.0
        held = bool(s.reorder) and self._rng.random() < s.reorder
        if held:
            due += s.reorder_ms / 1000.0
        due = max(due, now)
        leaves = [due]
        if s.duplicate and self._rng.random() < s.duplicate:
            leaves.append(due + 0.001)
        for t in leaves:
            self._departures.append(t)
        self._departures.sort()
        return Plan(leaves=leaves, reordered=held)
