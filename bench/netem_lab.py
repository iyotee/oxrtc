"""The harness piece of R03: one WebRTC viewer behind netem, the others not (NT2).

bench/netem/lab.sh builds the lab (a namespace, a veth pair, netem on both ends: bench/netem/README.md). This
module is what the runner (run.py) calls to use it:

- `Lab` brings the lab up, shapes it with the scenario's `netem` figures, hands out the command prefix that runs
  one process inside the viewer's namespace, and takes everything down again. It calls `lab.sh` and nothing else:
  there is no `tc`, `ip` or `nft` command in this module, so whatever it shapes is what lab.sh shapes, the two
  `oxn-` ends of one veth pair on 10.77.0.0/30.
- `split()` sorts a run's viewers into the one that lives in the namespace and the rest, which stay where the
  run is (the machine's loopback, not shaped).
- `check_target()` refuses a URL that is neither the lab's server address nor loopback: a shaped viewer can only
  ever be pointed at the lab.
- `merge()` puts the two probes' answers back in the order the viewers were built.

The servers under test listen for the viewer on every address while a lab run lasts and offer the lab's server
address (10.77.0.1) as a WebRTC candidate besides loopback (servers/base.py `viewer_host`): the viewer in the
namespace reaches them across the veth pair, the viewers outside reach the same address over the local route,
which no qdisc sits on.
"""

from __future__ import annotations

import ipaddress
import os
import platform
import subprocess
from collections.abc import Callable, Sequence
from pathlib import Path
from urllib.parse import urlsplit

LAB_SH = Path(__file__).resolve().parent / "netem" / "lab.sh"
#: The lab's addresses and network (lab.sh: ADDR_S, ADDR_V, PREFIX), the only non-loopback ones a shaped viewer may reach.
SERVER_ADDR = "10.77.0.1"
VIEWER_ADDR = "10.77.0.2"
LAB_NET = ipaddress.ip_network("10.77.0.0/30")
#: What a shaped viewer's probe is run as: Chromium refuses to start as root without it, and the lab needs root.
NO_SANDBOX = True


class LabError(RuntimeError):
    pass


def netem_args(spec: dict) -> list[str]:
    """The arguments `lab.sh shape` passes to `tc ... netem`, built from a validated `netem` mapping.

    Only these words are ever produced: `delay`, `loss` and `rate`, each with a number and a unit. The device is
    not among them - lab.sh names the two lab ends itself - so no scenario file can aim the shaping elsewhere.
    """
    out: list[str] = []
    delay, jitter = int(spec.get("delay_ms") or 0), int(spec.get("jitter_ms") or 0)
    if delay or jitter:
        out += ["delay", f"{delay}ms"] + ([f"{jitter}ms"] if jitter else [])
    loss = float(spec.get("loss_pct") or 0)
    if loss:
        out += ["loss", f"{loss:g}%"]
    rate = spec.get("rate_kbit")
    if rate:
        out += ["rate", f"{int(rate)}kbit"]
    if not out:
        raise LabError("netem shapes nothing")
    return out


def is_lab_or_loopback(host: str) -> bool:
    """True for the lab's own addresses and for loopback; False for anything else, names included."""
    try:
        address = ipaddress.ip_address(host.strip("[]"))
    except ValueError:
        return False
    return address.is_loopback or address in LAB_NET


def check_target(url: str) -> str:
    """The URL, when its host is loopback or in the lab network; LabError otherwise."""
    host = urlsplit(url).hostname or ""
    if not is_lab_or_loopback(host):
        raise LabError(f"{url}: {host!r} is neither loopback nor the lab network {LAB_NET}")
    return url


def split(viewers: Sequence, spec: dict) -> tuple[list, list]:
    """(the shaped viewers, the others): the scenario's `viewer`-th (1-based) is shaped, no other."""
    index = int(spec.get("viewer", 1)) - 1
    if not 0 <= index < len(viewers):
        raise LabError(f"netem.viewer {index + 1} is not one of the {len(viewers)} viewers")
    return [viewers[index]], [v for i, v in enumerate(viewers) if i != index]


def merge(order: Sequence[str], *raws: dict) -> dict:
    """One probe answer from several: the first's fields, `viewers` of all in `order` (the viewers' labels),
    `consoleErrors` joined, and the errors of all of them kept (a failed probe must not hide behind another)."""
    if not raws:
        return {}
    viewers = {v.get("label"): v for raw in raws for v in raw.get("viewers") or []}
    errors = [str(raw["error"]) for raw in raws if raw.get("error")]
    merged = dict(raws[0])
    merged["viewers"] = [viewers[label] for label in order if label in viewers]
    merged["consoleErrors"] = [e for raw in raws for e in raw.get("consoleErrors") or []][:50]
    merged["error"] = "; ".join(errors) if errors else None
    return merged


def unavailable(system: Callable[[], str] = platform.system, euid: Callable[[], int] | None = None) -> str | None:
    """Why the lab cannot run here, or None."""
    if system() != "Linux":
        return "the netem lab runs on Linux only (WSL2 Debian is the reference: bench/netem/README.md)"
    geteuid = euid or getattr(os, "geteuid", lambda: -1)
    if geteuid() != 0:
        return "the netem lab needs root (run the bench inside `wsl.exe -d Debian -u root`)"
    return None


class Lab:
    """The lab for the length of one run: `with Lab(spec) as lab:`; every call goes through lab.sh."""

    def __init__(self, spec: dict, run: Callable[..., subprocess.CompletedProcess] = subprocess.run):
        self.spec = spec
        self.args = netem_args(spec)
        self._run = run
        self.up = False

    def sh(self, *args: str) -> str:
        done = self._run(["bash", str(LAB_SH), *args], capture_output=True, text=True, timeout=60, check=False)
        if done.returncode != 0:
            raise LabError(f"lab.sh {' '.join(args[:1])}: {(done.stderr or done.stdout or '').strip()[-400:]}")
        return done.stdout

    def start(self) -> Lab:
        if (why := unavailable()) is not None:
            raise LabError(why)
        self.sh("check")
        self.up = True  # from here `down` has something to take away, a half made `up` included
        try:
            self.sh("up")
            self.sh("shape", *self.args)
        except BaseException:
            self.stop()  # a lab that is half up, or up but not shaped, is left behind by nobody
            raise
        return self

    def wrap(self, argv: Sequence[str]) -> list[str]:
        """`argv` as a command that runs inside the viewer's namespace."""
        if not self.up:
            raise LabError("the lab is not up")
        return ["bash", str(LAB_SH), "run", *argv]

    def stop(self) -> None:
        """Take the lab down; idempotent, and it never raises: a run's cleanup must reach its next line."""
        was, self.up = self.up, False
        if was:
            try:
                self.sh("down")
            except (LabError, OSError, subprocess.SubprocessError):
                pass

    def facts(self) -> dict:
        return {"args": self.args, "server_addr": SERVER_ADDR, "viewer_addr": VIEWER_ADDR, "net": str(LAB_NET),
                "both_ways": True, **{k: v for k, v in self.spec.items() if v is not None}}

    def __enter__(self) -> Lab:
        return self.start()

    def __exit__(self, *exc) -> None:
        self.stop()


class ProbePair:
    """The shaped viewer's browser and the others' browser, one object for the runner: both are waited for and
    stopped, and their answers are merged in the order the viewers were built (`merge`)."""

    def __init__(self, probes: Sequence, order: Sequence[str]):
        self.probes = list(probes)
        self.order = list(order)

    def start(self) -> ProbePair:
        started = []
        try:
            for probe in self.probes:
                probe.start()
                started.append(probe)
        except BaseException:
            for probe in started:  # the runner never gets this pair, so nothing else would stop them
                probe.stop()
            raise
        return self

    def wait(self, grace: float = 60) -> dict:
        return merge(self.order, *(probe.wait(grace=grace) for probe in self.probes))

    def stop(self) -> None:
        for probe in self.probes:
            probe.stop()
