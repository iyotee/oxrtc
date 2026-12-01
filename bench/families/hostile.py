"""X01: what a server does under clients that misbehave, and whether a normal viewer is still served.

One camera, one server (the contender), the attacker on 127.0.0.2 and up (clients/hostile.py), a normal viewer on
127.0.0.1: a headless Edge WHEP viewer (first picture, pictures presented, longest gap) and an RTSP reader over TCP
(packets). Phases one after the other (`family.phases`): a baseline with no attack, then idle connections, slow
requests, oversized requests and bursts of valid openings, each with a fresh viewer started `viewer_delay_s` after the
attack took hold. The server tree's memory, CPU, handles and threads are read before, during and after each phase (the
sampler runs the whole run). `record["family"]["phases"][name]` holds a phase's attack, viewer, reader and tree figures;
a phase a server has no listener for says why, and a server that dies ends the phases with the fact written, not an error.

Bounds: every count, byte size, rate and duration is capped in clients/hostile.py; the target is loopback only.
"""

from __future__ import annotations

import threading
import time

from clients import rtsp_swarm
from clients.browser import BrowserProbe, Viewer, analyze_viewer
from families import hostile_attacks as attacks

#: The run may end with its server gone: X01 records it as a row, not as a failed run.
SERVER_MAY_DIE = True
#: A viewer or a reader "kept serving" when it got at least this share of the baseline's pictures or packets.
KEPT_SHARE = 0.8
#: ... and never stood still for this long (ms).
KEPT_GAP_MS = 2500.0


class Hooks:
    def __init__(self) -> None:
        self.event = threading.Event()
        self.wall_ms: float | None = None

    def ready(self, ms: float) -> None:
        if self.wall_ms is None:
            self.wall_ms = ms
            self.event.set()


class AttackThread(threading.Thread):
    def __init__(self, fn, *args) -> None:
        super().__init__(daemon=True)
        self.fn, self.args = fn, args
        self.hooks = Hooks()
        self.result: dict | None = None
        self.error: str | None = None
        self.ended_ms: float | None = None

    def run(self) -> None:
        try:
            self.result = self.fn(*self.args, self.hooks)
        except Exception as err:  # noqa: BLE001 - an attack that failed is a phase's error, not the run's
            self.error = f"{type(err).__name__}: {err}"[:300]
        self.ended_ms = time.time() * 1000
        self.hooks.event.set()


def viewer_figures(raw: dict) -> dict:
    """The normal viewer's figures from the browser probe's answer (pure: tested on made-up probe output)."""
    viewers = raw.get("viewers") or []
    one = viewers[0] if viewers else {}
    figures = analyze_viewer(one, None, 40.0)
    times = [f[0] for f in one.get("frames") or []]
    gaps = [b - a for a, b in zip(times, times[1:])]
    first = figures.get("first_frame_ms") or []
    stats = figures.get("video_stats_last") or {}
    return {
        "frames_presented": len(times), "presented_fps": figures.get("presented_fps"),
        "first_frame_ms": first[0] if first else None, "max_gap_ms": max(gaps) if gaps else None,
        "freezes": sum(1 for g in gaps if g > 1000.0), "dropped": stats.get("framesDropped"),
        "error": raw.get("error") or figures.get("error"),
    }


def kept_viewer(figures: dict, baseline: dict) -> bool:
    """True when the viewer got its first picture and went on at the baseline's pace without standing still."""
    fps, base = figures.get("presented_fps"), baseline.get("presented_fps")
    if figures.get("first_frame_ms") is None or not fps or not base:
        return False
    return fps >= KEPT_SHARE * base and (figures.get("max_gap_ms") or 0) < KEPT_GAP_MS


def kept_reader(figures: dict, baseline: dict) -> bool:
    return bool(figures.get("played")) and figures.get("packets_per_s", 0) >= KEPT_SHARE * (baseline.get("packets_per_s") or 1e9)


def reader_figures(results: list[dict], seconds: float) -> dict:
    one = results[0] if results else {}
    return {"played": bool(one.get("played")), "packets": one.get("packets", 0), "lost": one.get("lost", 0),
            "packets_per_s": one.get("packets", 0) / seconds if seconds else 0.0,
            "first_packet_ms": one.get("first_packet_ms"), "error": one.get("error")}


def tree(window: dict) -> dict:
    keys = ("rss_mb_mean", "rss_mb_max", "private_mb_mean", "cpu_pct_core_mean", "handles_max", "threads_max", "window_s")
    return {k: window.get(k) for k in keys}


def normal_clients(run, server, spec: dict, viewer_s: float) -> tuple[dict, dict]:
    """A fresh browser viewer and an RTSP reader, side by side, for `viewer_s` seconds."""
    holder: dict = {}
    reader = threading.Thread(target=lambda: holder.update(
        r=rtsp_swarm.run(server.rtsp_url(server.stream(1)), "127.0.0.1", server.rtsp_port, 1, viewer_s)), daemon=True)
    reader.start()
    viewer = Viewer(label="cam1", url=server.whep_url(server.stream(1)), headers=server.auth_header(),
                    reference_width=run.profiles[0].width, decode=False)
    probe = BrowserProbe(run.dir / "clients" / spec["name"], "/".join(server.whep_url("x").split("/", 3)[:3]), [viewer],
                         viewer_s, channel=run.probe_channel()).start()
    try:
        raw = probe.wait(grace=45)
    finally:
        probe.stop()
    reader.join(timeout=viewer_s + 30)
    return viewer_figures(raw), reader_figures(holder.get("r") or [], viewer_s)


def run_phase(run, server, spec: dict, scale: float, baseline: dict | None) -> dict:
    fam = run.fam
    out: dict = {"name": spec["name"], "kind": spec["kind"]}
    listeners = spec.get("listeners") or ([spec["listener"]] if spec.get("listener") else [])
    ports, why = attacks.listener_ports(server, listeners)
    if spec.get("what") == "ws_message" and server.ws_path(server.stream(1)) is None:
        why = server.hostile_unsupported.get("ws", "no WebSocket route")
    if why:
        out["unsupported"] = why
        return out
    ports.setdefault("http", server.hostile_listeners().get("http"))
    ports.setdefault("rtsp", server.hostile_listeners().get("rtsp"))
    viewer_s = max(8.0, float(spec.get("viewer_s", fam.get("viewer_s", 15))) * scale)
    delay = max(2.0, float(spec.get("viewer_delay_s", fam.get("viewer_delay_s", 4))) * scale)
    time.sleep(float(fam.get("pause_s", 4)))
    now = time.time() * 1000
    out["before"] = tree(run.window(now - 4000, now))
    attack = None
    if spec["kind"] != "baseline":
        fn = {"hold": lambda *a: attacks.attack_hold(spec, {k: ports[k] for k in listeners}, scale, a[-1]),
              "slow": lambda *a: attacks.attack_hold(spec, {k: ports[k] for k in listeners}, scale, a[-1]),
              "oversize": lambda *a: attacks.attack_oversize(spec, server, ports, scale, a[-1]),
              "burst_whep": lambda *a: attacks.attack_burst(spec, server, ports, scale, a[-1]),
              "burst_rtsp": lambda *a: attacks.attack_burst(spec, server, ports, scale, a[-1])}[spec["kind"]]
        attack = AttackThread(fn)
        attack.start()
        attack.hooks.event.wait(timeout=90)
    start_ms = (attack.hooks.wall_ms if attack and attack.hooks.wall_ms else time.time() * 1000)
    if spec.get("viewer", True):
        time.sleep(delay)
        viewer, reader = normal_clients(run, server, spec, viewer_s)
        viewer["window_s"] = viewer_s
        out["viewer"], out["reader"] = viewer, reader
        if baseline:
            out["viewer"]["kept"] = kept_viewer(viewer, baseline.get("viewer") or {})
            out["reader"]["kept"] = kept_reader(reader, baseline.get("reader") or {})
    if attack is not None:
        attack.join(timeout=float(spec.get("hold_s", spec.get("seconds", 60))) + 120)
        out["attack"] = attack.result
        if attack.error:
            out["attack_error"] = attack.error
    end_ms = (attack.ended_ms if attack and attack.ended_ms else time.time() * 1000)
    out["during"] = tree(run.window(start_ms, max(end_ms, start_ms + 3000), skip_s=1.0))
    time.sleep(float(spec.get("settle_s", fam.get("settle_s", 6))))
    now = time.time() * 1000
    out["after"] = tree(run.window(now - 4000, now))
    out["alive"] = bool(server.child and server.child.alive())
    out["responds"] = bool(out["alive"] and server.healthy())
    return out


def drive(run, server, record) -> None:
    fam = run.fam
    scale = max(0.05, min(1.0, run.duration / float(run.data["duration_s"])))
    done: dict[str, dict] = {}
    record["family"]["phases"] = done
    record["family"]["scale"] = scale
    baseline = None
    gone = None
    for spec in fam["phases"]:
        if gone:
            done[spec["name"]] = {"name": spec["name"], "kind": spec["kind"], "skipped": f"the server was gone after {gone}"}
            continue
        try:
            result = run_phase(run, server, spec, scale, baseline)
        except Exception as err:  # noqa: BLE001 - a phase that failed is written down, the next one runs
            result = {"name": spec["name"], "kind": spec["kind"], "error": f"{type(err).__name__}: {err}"[:300]}
        done[spec["name"]] = result
        if spec["kind"] == "baseline":
            baseline = result
            if not (result.get("viewer") or {}).get("presented_fps"):
                record["family"]["problem"] = f"the baseline viewer showed nothing: {result.get('viewer')}"
                return
        if result.get("alive") is False:
            gone = spec["name"]
    record["family"]["server_gone_after"] = gone
