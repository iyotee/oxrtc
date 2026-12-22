"""The part of a run (run.py) for a scenario whose camera is a Home Assistant camera (hass_keys.py).

What changes against a run that reads its cameras over RTSP:

- the camera server is the one a pulled scenario has (WebRTC listener on the PC's LAN address, pull_run.py): it is
  the stand-in's PROVIDER, the place its offers are forwarded to, as Home Assistant's go2rtc integration does;
- a stand-in Home Assistant (crates/hass/examples/fake_ha.rs) is started in front of it, ONE PER CONTENDER AND RUN so
  that nothing is shared: its token is the run's own, and it is stopped with the run;
- the contender's stream is `hass://127.0.0.1:<stand-in>?entity_id=camera.cam1&token=<token>` (the source line
  is the adapter's: `hass_source`), and the stand-in and the camera server are processes of their own, so the server
  under test's CPU and RSS (the sampler follows its process tree) never count them;
- the run says what it did (`record["hass"]`): the protocol, the mode, the stand-in, and why it is an emulation.

Everything else (the camera's publisher, calibration, the contender, the viewers, the sampler) is the run's own.
"""

from __future__ import annotations

import secrets
from pathlib import Path

import hass_keys
from common import Child, binary, wait_until
from servers.base import Camera

#: How long the stand-in may take to print its address.
START_S = 15.0
#: Said in the table beside every run against the emulated legacy protocol.
LEGACY_NOTE = "Home Assistant up to 2024.10 emulated: no current Home Assistant speaks go2rtc's protocol"


class StandInMissing(FileNotFoundError):
    """The stand-in binary is not built."""


def argv(exe: list[str], token: str, protocol: str, provider: str, stream: str) -> list[str]:
    """The stand-in's command line: the token the run uses, the protocol it behaves as, and the camera server it
    forwards the offers to (`--provider` is the camera server's base address, `--stream` the stream asked of it)."""
    out = [*exe, "--token", token, "--provider", provider, "--stream", stream]
    if protocol == "legacy":
        out.append("--legacy")
    return out


def parse_address(log: str) -> tuple[str, str] | None:
    """`(url, token)` from the stand-in's first lines (`url=http://127.0.0.1:PORT`, `token=...`), or None yet."""
    found: dict[str, str] = {}
    for line in log.splitlines():
        key, sep, value = line.strip().partition("=")
        if sep and key in ("url", "token"):
            found[key] = value
    return (found["url"], found["token"]) if len(found) == 2 else None


def host_port(url: str) -> str:
    """`127.0.0.1:PORT` of the stand-in's `url=` line (`ws://` or `http://`): what `hass://` is followed by."""
    return url.split("://", 1)[-1].split("/", 1)[0]


class StandIn:
    """The stand-in Home Assistant of one run, as a process the bench started and stops."""

    def __init__(self, workdir: Path, protocol: str, provider: str, stream: str,
                 exe: str | list[str] | None = None):
        self.workdir, self.protocol, self.provider, self.stream = workdir, protocol, provider, stream
        found = exe or binary("fake_ha")  # a list is a launcher with its arguments (a test's stub)
        self.exe = None if found is None else [found] if isinstance(found, str) else list(found)
        self.token = "bench-" + secrets.token_urlsafe(12)
        self.child: Child | None = None
        self.address: str | None = None

    def start(self) -> "StandIn":
        if self.exe is None:
            raise StandInMissing("the stand-in Home Assistant is not built (cargo build --release --examples "
                                 "-p oxrtc-hass --features fake; OXRTC_FAKE_HA names it)")
        self.workdir.mkdir(parents=True, exist_ok=True)
        self.child = Child("stand-in", argv(self.exe, self.token, self.protocol, self.provider, self.stream),
                           self.workdir / "stand-in.log", cwd=self.workdir, stdin_pipe=True).start()
        child = self.child
        got = wait_until(lambda: parse_address(child.tail(40)) is not None or not child.alive(), START_S, 0.1)
        parsed = parse_address(child.tail(40)) if got else None
        if parsed is None:
            tail = child.tail(10)
            child.stop()
            raise RuntimeError(f"the stand-in Home Assistant did not print its address:\n{tail}")
        self.address = host_port(parsed[0])
        self.token = parsed[1]
        return self

    def source(self) -> str:
        """The `hass://` address of the stand-in's camera (no fragment: the adapter adds its own)."""
        return f"hass://{self.address}?entity_id={hass_keys.ENTITY}&token={self.token}"

    def stop(self) -> None:
        if self.child is not None:
            self.child.stop()


def cameras(data: dict, server_cls, stand_in: StandIn) -> list[Camera]:
    """The contender's camera: its own spelling of the stand-in's camera."""
    return [Camera(1, server_cls.hass_source(stand_in.source(), hass_keys.mode(data)), None)]


def facts(data: dict, stand_in: StandIn, camera_server_kind: str) -> dict:
    """The run's `hass` record: the protocol, the mode, who was Home Assistant, and what that is not."""
    legacy = hass_keys.protocol(data) == "legacy"
    return {
        "protocol": hass_keys.protocol(data),
        "mode": hass_keys.mode(data),
        "stand_in": "crates/hass/examples/fake_ha.rs",
        "provider": camera_server_kind,
        "entity": hass_keys.ENTITY,
        "emulation": LEGACY_NOTE if legacy else "a stand-in speaking the protocol of Home Assistant 2026.11.3 "
                                                 "(recorded conversations: crates/hass/tests/fixtures)",
    }
