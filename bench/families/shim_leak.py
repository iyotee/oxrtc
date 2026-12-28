"""HA02K: the RTSPtoWeb shim's registry under load - its cap, 1000 add and delete cycles, and what is left behind.

oxrtc only (go2rtc's add replaces a stream of that name and has no registry; MediaMTX has no shim). The server starts
with NO stream, `api.rtsp_to_web_max` 200 and a short `api.rtsp_to_web_idle_s` (options of the scenario). Checked:

1. the cap: `fam.streams` adds are accepted, the next one is refused (`429`, the status API.md gives it) and is
   not listed; an ephemeral stream (`POST /stream`, the older protocol) past the cap is refused `503
   too many shim streams`;
2. the leak: `fam.cycles` add-then-delete cycles after a warm-up, the server tree's RSS and open handles before and
   after (psutil), and `/streams` empty at the end;
3. the idle removal: an ephemeral stream is listed in `/api/streams` while its offer's session lives and is gone
   after the idle time.
"""

from __future__ import annotations

import base64
import json
import time
import urllib.error
import urllib.parse
import urllib.request

import psutil

from families import shim_library

MANAGES_SERVER = True
#: Cycles run before the figures are read: the allocator and the connection pool settle.
WARMUP = 100
#: The registry's idle removal while the cap and the cycles are checked: longer than the checks.
LONG_IDLE_S = 600
#: A growth the check calls a leak: past it the run is an error (a margin, written here, not hidden).
LEAK_RSS_MB = 25.0
LEAK_HANDLES = 40


def call(server, method: str, path: str, body: bytes | None = None, content_type: str | None = None,
         timeout: float = 20.0) -> tuple[int, bytes]:
    request = urllib.request.Request(f"http://127.0.0.1:{server.api_port}{path}", data=body, method=method)
    for key, value in server.auth_header().items():
        request.add_header(key, value)
    if content_type:
        request.add_header("Content-Type", content_type)
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:  # noqa: S310 - loopback
            return response.status, response.read()
    except urllib.error.HTTPError as err:
        return err.code, err.read()


def add(server, stream_id: str, url: str) -> int:
    body = {"name": stream_id, "channels": {"0": {"name": "ch1", "url": url}}}
    return call(server, "POST", f"/stream/{stream_id}/add", json.dumps(body).encode(), "application/json")[0]


def delete(server, stream_id: str) -> int:
    return call(server, "GET", f"/stream/{stream_id}/delete")[0]


def listed(server) -> list[str]:
    status, body = call(server, "GET", "/streams")
    return sorted((json.loads(body).get("payload") or {}) if status == 200 else {})


def api_streams(server) -> list[str]:
    status, body = call(server, "GET", "/api/streams")
    return sorted(json.loads(body)) if status == 200 else []


def tree_cost(pid: int) -> dict:
    """RSS (MiB) and open handles (descriptors on Unix) of the server and its children."""
    procs = [psutil.Process(pid)]
    procs += procs[0].children(recursive=True)
    rss = handles = 0
    for proc in procs:
        try:
            rss += proc.memory_info().rss
            handles += proc.num_handles() if hasattr(proc, "num_handles") else proc.num_fds()
        except (psutil.Error, OSError):
            continue
    return {"rss_mb": rss / 1048576, "handles": handles}


def ephemeral(server, camera: str, offer: str) -> tuple[int, bytes]:
    form = urllib.parse.urlencode({"url": camera, "sdp64": base64.b64encode(offer.encode()).decode()}).encode()
    return call(server, "POST", "/stream", form, "application/x-www-form-urlencoded")


def drive(run, server, record) -> None:
    fam = run.fam
    out: dict = {"cap": {}, "cycles": {}, "ephemeral": {}}
    record["family"].update(out)
    workdir = run.dir / "shim"
    workdir.mkdir(parents=True, exist_ok=True)
    offer = shim_library.make_offer(workdir).read_text(encoding="utf-8")
    camera = run.cameras[0].main_url
    # The cap and the cycles run with a long idle time (adding 200 streams takes longer than the short one the
    # idle removal is checked with: a stream nobody offered to is removed after it), the idle removal on a server of its own.
    s = run.make_server([], name="server", rtsp_to_web_idle_s=LONG_IDLE_S)
    s.start({"copy"})
    problems: list[str] = []
    try:
        cap = int(fam.get("streams", 200))
        accepted = [i for i in range(cap) if add(s, f"cap_{i:04d}", camera) == 200]
        over_status = add(s, "cap_over", camera)
        eph_status, eph_body = ephemeral(s, camera + "?over=1", offer)
        out["cap"] = {"asked": cap, "accepted": len(accepted), "listed": len(listed(s)), "over_status": over_status,
                      "over_listed": "cap_over" in listed(s), "ephemeral_over_status": eph_status,
                      "ephemeral_over_text": eph_body.decode("utf-8", "replace")[:80],
                      "in_api_streams": len([n for n in api_streams(s) if n.startswith("cap_")])}
        if len(accepted) != cap or over_status != 429 or out["cap"]["over_listed"] or eph_status != 503:
            problems.append(f"the cap: {out['cap']}")
        for i in accepted:
            delete(s, f"cap_{i:04d}")
        out["cap"]["left_after_delete"] = len(listed(s))
        cycles = int(fam.get("cycles", 1000))
        for i in range(WARMUP):
            add(s, "cycle", camera)
            delete(s, "cycle")
        before = tree_cost(s.pid)
        began = time.monotonic()
        failed = 0
        for i in range(cycles):
            failed += add(s, "cycle", camera) != 200
            failed += delete(s, "cycle") != 200
        elapsed = time.monotonic() - began
        after = tree_cost(s.pid)
        out["cycles"] = {"count": cycles, "failed_calls": failed, "ms_per_cycle": round(1000 * elapsed / cycles, 2),
                         "rss_mb_before": round(before["rss_mb"], 1), "rss_mb_after": round(after["rss_mb"], 1),
                         "rss_growth_mb": round(after["rss_mb"] - before["rss_mb"], 1),
                         "handles_before": before["handles"], "handles_after": after["handles"],
                         "handles_growth": after["handles"] - before["handles"],
                         "left_in_shim": len(listed(s)), "left_in_hub": len(api_streams(s)),
                         "margin": {"rss_mb": LEAK_RSS_MB, "handles": LEAK_HANDLES}}
        if failed or out["cycles"]["left_in_shim"] or out["cycles"]["left_in_hub"]:
            problems.append(f"cycles left a stream or failed: {out['cycles']}")
        if out["cycles"]["rss_growth_mb"] > LEAK_RSS_MB or out["cycles"]["handles_growth"] > LEAK_HANDLES:
            problems.append(f"the server grew over {cycles} cycles: {out['cycles']}")
    finally:
        s.stop()
    s = run.make_server([], name="server-idle")
    s.start({"copy"})
    try:
        idle = float(s.options.get("rtsp_to_web_idle_s") or 120)
        status, body = ephemeral(s, camera + "?idle=1", offer)
        name = next((n for n in api_streams(s) if n.startswith("rtspw_")), None)
        gone_at = None
        if status == 200 and name:
            waited = time.monotonic()
            while time.monotonic() - waited < idle * 1.5 + 60:
                if name not in api_streams(s):
                    gone_at = round(time.monotonic() - waited, 1)
                    break
                time.sleep(0.5)
        out["ephemeral"] = {"status": status, "name_listed": bool(name), "idle_s": idle, "gone_after_s": gone_at}
        if status != 200 or not name or gone_at is None:
            problems.append(f"the ephemeral stream: {out['ephemeral']} {body[:80]!r}")
    finally:
        s.stop()
    record["family"].update(out)
    if problems:
        record["family"]["problem"] = "; ".join(problems)[:1500]
