"""The keys of a fault (`faults:` of a scenario file) beyond R01's {at_s, cameras, down_s}.

    target    camera (default) | upstream
              camera    the cameras' publishers are stopped for `down_s`, then started again (R01, R02)
              upstream  the camera server itself is stopped with them, then started again on the same ports and
                        the publishers after it: the pull's connection is lost, not only its media (WR05, WR08;
                        a pulled scenario's camera server is the contenders' upstream)
    every_s, times
              the fault is repeated `times` times, `every_s` apart (WR08: an upstream restart every 10 minutes
              for 24 h is 144 faults, not 144 lines). Expanded when the file is loaded: every consumer of a
              scenario (the run, the tables, the tests) reads the flat list.
"""

from __future__ import annotations

TARGETS = ("camera", "upstream")
KEYS = frozenset({"at_s", "cameras", "down_s", "target", "every_s", "times"})
#: The most faults one file may expand to (a 24 h soak with a restart every 10 minutes is 144).
MAX_FAULTS = 1000


def target(fault: dict) -> str:
    """What a fault stops: the cameras' publishers (`camera`) or the camera server too (`upstream`)."""
    return fault.get("target", "camera")


def expand(faults: list | None, error=ValueError) -> list | None:
    """The flat list of faults: a fault with `times` becomes `times` faults `every_s` apart (the keys `every_s` and
    `times` are dropped from the copies). Anything that is not a well-formed fault is left for `validate`; `error` builds the exception of a bad repeat."""
    if not faults:
        return faults
    out: list = []
    for fault in faults:
        if not isinstance(fault, dict) or ("times" not in fault and "every_s" not in fault):
            out.append(fault)
            continue
        times, every = fault.get("times"), fault.get("every_s")
        if (isinstance(times, bool) or not isinstance(times, int) or not 1 <= times <= MAX_FAULTS
                or isinstance(every, bool) or not isinstance(every, (int, float)) or every <= 0
                or not isinstance(fault.get("at_s"), (int, float)) or not isinstance(fault.get("down_s"), (int, float))):
            raise error(f"a repeated fault has at_s, down_s, times (1..{MAX_FAULTS}) and every_s > 0 together")
        if fault["down_s"] >= every:
            raise error("a repeated fault is back before its next one starts (down_s < every_s)")
        base = {k: v for k, v in fault.items() if k not in ("every_s", "times")}
        out.extend({**base, "at_s": fault["at_s"] + i * every} for i in range(times))
    return out


def validate(fault: dict, pulled: bool, error) -> None:
    """Check one (expanded) fault; `error` builds the exception to raise."""
    if not isinstance(fault, dict) or set(fault) - KEYS:
        raise error(f"a fault is a mapping of {sorted(KEYS)}")
    if target(fault) not in TARGETS:
        raise error(f"a fault's target is one of {list(TARGETS)}")
    if target(fault) == "upstream" and not pulled:
        raise error("a fault on the upstream belongs to a pulled scenario (camera_source: whep or ws)")
