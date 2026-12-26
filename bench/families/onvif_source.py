"""OV01: the server reads `onvif://` sources of the fixture camera (PLAN-F18-ONVIF.md OVD3).

For every size (1, 16, 64 sources by default) a fixture camera and the server under test are started, and the server's
streams are all `onvif://` addresses of that camera (the camera's profile answers with the bench camera server's RTSP
stream, through the fixture's relay). What is measured, in order:

- `idle`: the server's tree with its sources configured and nobody reading (settle, then a window);
- `cold`: every stream asked for at once by a raw RTSP reader, the time from each request to the stream's first keyframe
  (the whole resolution: the SOAP calls, the RTSP dial, the camera's own keyframe interval is the same for everyone), and
  how many SOAP calls and connections the camera counted for it (`calls_per_source`: the camera counts, not the server);
- `reading`: `readers` readers spread over the sources, the tree's CPU and memory over a window;
- `recovery` (when asked): the camera restarts with another set of tokens and its RTSP stream on another port while a
  reader holds the first source; the time until a NEW reader gets a keyframe, and the SOAP calls that took.

A contender whose reading fails says so in `problem`: a source that never produced a picture is a row without a figure
that the table names, never a zero.
"""

from __future__ import annotations

import threading
import time

import onvif_keys
import onvif_run as shared
from clients import rtsp_swarm
from servers.base import Camera

MANAGES_SERVER = True


def _readers(server, count: int, streams: int, window_s: float) -> list[threading.Thread]:
    """`count` RTSP readers spread over the first `streams` streams (round-robin), each batch on a thread of its own."""
    threads = []
    for i in range(1, streams + 1):
        n = count // streams + (1 if i <= count % streams else 0)
        if n:
            stream = server.stream(i)
            threads.append(threading.Thread(
                target=rtsp_swarm.run, args=(server.rtsp_url(stream), "127.0.0.1", server.rtsp_port, n, window_s), daemon=True))
    for t in threads:
        t.start()
    return threads


def measure(run, fx, server, size: int, cfg: dict) -> dict:
    """One size's figures, with the server up and the fixture camera in front of it."""
    cell: dict = {"sources": size}
    time.sleep(shared.seconds(run, cfg["settle_s"], 1.0))
    sampler = shared.tree(server.pid)
    time.sleep(shared.seconds(run, cfg["measure_s"], 3.0))
    cell["idle"] = shared.window(sampler.stop())
    fx.reset()
    streams = [server.stream(i) for i in range(1, size + 1)]
    cold = shared.cold_starts(server.rtsp_port, streams)
    calls = fx.stats()
    cell["cold"] = {"first_frame_ms": shared.spread([c.get("first_frame_ms") for c in cold]),
                    "described_ms": shared.spread([c.get("described_ms") for c in cold]),
                    "soap_calls": calls["total_calls"], "connections": calls["connections"],
                    "calls_per_source": round(calls["total_calls"] / size, 2),
                    "connections_per_source": round(calls["connections"] / size, 2)}
    if all(c.get("first_frame_ms") is None for c in cold):
        cell["problem"] = "no source produced a picture"
        return cell
    window_s = shared.seconds(run, cfg["measure_s"], 4.0) + 3.0
    sampler = shared.tree(server.pid)
    threads = _readers(server, min(int(cfg["readers"]), 64), size, window_s)
    for t in threads:
        t.join(window_s + 30)
    cell["reading"] = {**shared.window(sampler.stop(), skip_s=3.0), "readers": min(int(cfg["readers"]), 64)}
    if cfg["recovery"]:
        cell["recovery"] = recover(run, fx, server, size)
    return cell


def recover(run, fx, server, size: int) -> dict:
    """The camera restarts (new tokens, its RTSP stream on another port) while a reader holds the first source."""
    holder = threading.Thread(target=rtsp_swarm.run, args=(server.rtsp_url(server.stream(1)), "127.0.0.1",
                                                           server.rtsp_port, 1, 40.0), daemon=True)
    holder.start()
    time.sleep(3.0)
    before = fx.stats()
    at = time.time() * 1000
    moved = fx.restart()
    _, keyframe = shared.first_keyframe(server.rtsp_port, server.stream(1), "h264", shared.COLD_TIMEOUT_S)
    after = fx.stats()
    holder.join(45)
    return {"generation": moved["generation"], "recovery_ms": None if keyframe is None else round(keyframe - at, 1),
            "soap_calls": after["total_calls"] - before["total_calls"],
            "connections": after["connections"] - before["connections"]}


def drive(run, server, record) -> None:
    cfg = onvif_keys.settings(run.data)
    base = run.cameras[0]
    sizes: dict[str, dict] = {}
    for n in cfg["sizes"]:
        fx = shared.fixture(run, 1, 1, cfg["auth"])
        s = None
        try:
            cams = [Camera(i, shared.source_url(fx), None) for i in range(1, int(n) + 1)]
            s = run.make_server(cams, name=f"server-{n}")
            s.start({"copy"})
            sizes[str(n)] = measure(run, fx, s, int(n), cfg)
        except Exception as err:  # noqa: BLE001 - one size failing is that size's row, not the others'
            sizes[str(n)] = {"sources": int(n), "problem": f"{type(err).__name__}: {err}"[:300]}
        finally:
            if s is not None:
                s.stop()
            fx.stop()
        time.sleep(1.5)
    record["family"]["sizes"] = sizes
    record["family"]["fixture"] = {"auth": cfg["auth"], "camera_stream": base.main_url.rsplit("/", 1)[-1]}
    if all(c.get("problem") for c in sizes.values()):
        record["family"]["problem"] = "; ".join(f"{n}: {c['problem']}" for n, c in sizes.items())[:500]
