"""The scenario key of one shaped viewer: `netem` (R03; scenario.py).

    netem: {viewer, delay_ms, loss_pct, jitter_ms, rate_kbit}

Exactly one WebRTC viewer of the scenario - `viewer`, its 1-based place among the scenario's WebRTC viewers in
the order `Run._viewers` builds them - is run in the lab's network namespace (bench/netem/lab.sh), behind a veth
pair that carries `delay_ms` of delay (and `jitter_ms` of jitter around it), `loss_pct` of random loss and, when
given, a `rate_kbit` cap, both ways. Every other viewer of the run stays on the machine's own loopback and is
not shaped. The lab exists on Linux only; elsewhere a scenario with this key is `needs-linux` and is skipped.

`delay_ms` and `loss_pct` are required: a netem scenario that shapes nothing would measure nothing. The bounds
keep a typo from making a run that cannot finish (a 30 s delay) or a link that carries nothing (100 % loss).
"""

from __future__ import annotations

KEYS = frozenset({"netem"})
_ALLOWED = {"viewer", "delay_ms", "loss_pct", "jitter_ms", "rate_kbit"}
#: The bounds of each figure (inclusive): the most a lab link is asked to do.
MAX_DELAY_MS = 2000
MAX_JITTER_MS = 500
MAX_LOSS_PCT = 30.0
MIN_RATE_KBIT = 64
MAX_RATE_KBIT = 1_000_000


def _number(spec: dict, key: str, low: float, high: float, error, integer: bool = False) -> float:
    value = spec[key]
    kind = (int,) if integer else (int, float)
    if isinstance(value, bool) or not isinstance(value, kind) or not low <= value <= high:
        raise error(f"netem.{key} must be {'an integer' if integer else 'a number'} in {low}..{high}")
    return value


def validate(data: dict, viewers: int, error) -> None:
    """Check `netem` against the scenario; `viewers` is how many WebRTC viewers the scenario has."""
    if "netem" not in data:
        return
    spec = data["netem"]
    if not isinstance(spec, dict):
        raise error("netem is a mapping")
    unknown = set(spec) - _ALLOWED
    if unknown:
        raise error(f"unknown netem keys {sorted(unknown)}")
    for key in ("delay_ms", "loss_pct"):
        if key not in spec:
            raise error(f"netem.{key} is required")
    _number(spec, "delay_ms", 0, MAX_DELAY_MS, error, integer=True)
    _number(spec, "loss_pct", 0, MAX_LOSS_PCT, error)
    if "jitter_ms" in spec:
        _number(spec, "jitter_ms", 0, MAX_JITTER_MS, error, integer=True)
    if "rate_kbit" in spec:
        _number(spec, "rate_kbit", MIN_RATE_KBIT, MAX_RATE_KBIT, error, integer=True)
    if not spec["delay_ms"] and not spec["loss_pct"] and not spec.get("rate_kbit"):
        raise error("netem shapes nothing: give a delay, a loss or a rate")
    if not viewers:
        raise error("netem shapes one WebRTC viewer: the scenario has none")
    picked = spec.get("viewer", 1)
    if isinstance(picked, bool) or not isinstance(picked, int) or not 1 <= picked <= viewers:
        raise error(f"netem.viewer must be 1..{viewers} (the scenario's WebRTC viewers)")
    if viewers < 2:
        raise error("netem needs a second WebRTC viewer: the others are what stays unshaped")


def spec(data: dict) -> dict | None:
    """The scenario's `netem`, with its defaults filled in, or None."""
    raw = data.get("netem")
    if raw is None:
        return None
    return {"viewer": 1, "jitter_ms": 0, "rate_kbit": None, **raw}

