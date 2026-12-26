"""OV03: discovery by WS-Discovery on the fixture's devices (PLAN-F18-ONVIF.md OVD3).

`devices` fixture devices (1, 10, 50 by default) answer Probes on ONE interface, the Hyper-V one (cams/onvif_wsd.py): the
owner's cameras are on his LAN and no Probe of this bench goes there. The server under test is asked what it found
(`GET /api/onvif`, the route both go2rtc and oxrtc have): the time to the answer, and what the answer got right - the devices
found at an address a client can reach, the entries with a made-up or unusable address (go2rtc keeps one address of the
list, and a camera that lists two gets the wrong one), the devices missing, the duplicates, and how many entries were not
the fixture's (counted, never printed). go2rtc listens for a fixed 5 s; oxrtc answers when the devices have stopped
answering.

The responder row is oxrtc's alone (go2rtc and MediaMTX answer no Probe: measured, go2rtc holds no socket on port 3702):
a Probe is sent to the group at `flood.rate` a second for `flood.seconds`, the answers counted by the message they relate to,
the server tree's CPU over it. A binary that answers no Probe says so in a `unsupported` field, never a zero.
"""

from __future__ import annotations

import socket
import threading
import time
import uuid

import onvif_keys
import onvif_run as shared
from cams import onvif_wsd as wsd
from clients import onvif_probe
from servers.base import Camera

MANAGES_SERVER = True
ASK_TIMEOUT_S = 60.0
RESPONDER_WAIT_S = 3.0


def ask(server) -> dict:
    """GET /api/onvif, timed (clients/onvif_probe.py): the status, the answer's milliseconds and its body."""
    user, password = getattr(server, "username", None), getattr(server, "password", None)
    return onvif_probe.ask(server.onvif_discovery_url(), f"{user}:{password}" if user else None, ASK_TIMEOUT_S)


def size_cell(run, n: int, iface: str, cfg: dict) -> dict:
    from cams.onvif_camera import Fixture, Quirks

    fx = Fixture(n, 1, quirks=Quirks(auth=cfg["auth"]), host=iface, rtsp_target=("127.0.0.1", run.cam_server.rtsp_port),
                 rtsp_path="cam1_main").start()
    responder = wsd.Responder(fx.devices, iface).start()
    server = None
    try:
        server = run.make_server([Camera(1, run.cameras[0].main_url, None)], name=f"server-{n}", onvif_iface=iface)
        server.start({"copy"})
        got = ask(server)
        found = shared.discovered(got["body"]) if got["status"] == 200 else []
        verdict = shared.judge(found, iface, [d.port for d in fx.devices])
        cell = {"devices": n, "status": got["status"], "answer_ms": got["ms"], "probes_heard": responder.probes,
                "answers_sent": responder.answers, **verdict}
        if got["status"] != 200:
            cell["problem"] = f"GET /api/onvif answered {got['status']}"
        elif not responder.probes:
            cell["problem"] = "the fixture heard no Probe: the contender probed elsewhere than the pinned interface"
        return cell
    finally:
        if server is not None:
            server.stop()
        responder.stop()
        fx.stop()


def flood(iface: str, seconds: float, rate: float, wait_s: float) -> dict:
    """Probes at `rate` a second for `seconds` to the group from `iface`; the answers that relate to one of ours."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind((iface, 0))
    sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(iface))
    sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 1)
    sock.settimeout(0.2)
    ours = uuid.uuid4().hex[:12]
    sent = answers = 0
    stop = threading.Event()

    def listen() -> None:
        nonlocal answers
        while not stop.is_set():
            try:
                data, _ = sock.recvfrom(65535)
            except (TimeoutError, OSError):
                continue
            if f"uuid:{ours}".encode() in data:
                answers += 1

    reader = threading.Thread(target=listen, daemon=True)
    reader.start()
    began = time.monotonic()
    try:
        while time.monotonic() - began < seconds:
            sock.sendto(wsd.probe_message(f"{ours}-{sent}"), (wsd.GROUP, wsd.PORT))
            sent += 1
            time.sleep(max(0.0, began + sent / rate - time.monotonic()))
        time.sleep(wait_s)
    finally:
        stop.set()
        reader.join(2)
        sock.close()
    return {"probes_sent": sent, "answers": answers, "seconds": round(time.monotonic() - began, 2),
            "answers_per_s": round(answers / seconds, 1)}


def responder_cell(run, iface: str, cfg: dict) -> dict:
    """oxrtc's responder: answers to a Probe, then under a flood. Not oxrtc's alone? Then it is the reference's reason."""
    if run.server_cls.name != "oxrtc":
        return {"unsupported": f"{run.server_cls.name} has no WS-Discovery responder (measured: no socket on port 3702)"}
    from common import free_port

    server = run.make_server([Camera(1, run.cameras[0].main_url, None)], name="server-responder", onvif_iface=iface,
                             onvif_responder=free_port())
    server.start({"copy"})
    try:
        first = flood(iface, 0.5, 2.0, RESPONDER_WAIT_S)
        if not first["answers"]:
            return {"unsupported": "this oxrtc binary answers no Probe yet (onvif.discovery is not served)"}
        sampler = shared.tree(server.pid)
        out = flood(iface, shared.seconds(run, cfg["flood"]["seconds"], 3.0), float(cfg["flood"]["rate"]), RESPONDER_WAIT_S)
        out["probe_answer_ratio"] = round(out["answers"] / max(1, out["probes_sent"]), 3)
        return {**out, **shared.window(sampler.stop(), skip_s=1.0), "alive": bool(server.child and server.child.alive())}
    finally:
        server.stop()


def drive(run, server, record) -> None:
    cfg = onvif_keys.settings(run.data)
    try:
        iface = wsd.interface_address()
    except wsd.NoInterface as err:
        record["family"]["problem"] = f"{err}"
        return
    sizes: dict[str, dict] = {}
    for n in cfg["devices"]:
        try:
            sizes[str(n)] = size_cell(run, int(n), iface, cfg)
        except Exception as err:  # noqa: BLE001 - one size failing is that size's row
            sizes[str(n)] = {"devices": int(n), "problem": f"{type(err).__name__}: {err}"[:300]}
        time.sleep(1.5)
    record["family"]["sizes"] = sizes
    try:
        record["family"]["responder"] = responder_cell(run, iface, cfg)
    except Exception as err:  # noqa: BLE001
        record["family"]["responder"] = {"problem": f"{type(err).__name__}: {err}"[:300]}
    record["family"]["interface"] = "the Hyper-V interface (nothing is probed on the LAN)"
    if all(c.get("problem") for c in sizes.values()):
        record["family"]["problem"] = "; ".join(f"{n}: {c['problem']}" for n, c in sizes.items())[:500]
