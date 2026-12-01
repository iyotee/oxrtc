"""M01 and M02: MSE through go2rtc's own player, and a progressive MP4 in a <video> - cold, joining, latency, CPU.

A case is a camera (its own profile: H.264 with A-law, with Opus, H.265, H.264 with AAC) and two viewers in
one wave: the first starts cold on a stream nobody reads, the second joins `join_after_ms` later, while the
first plays. Each is a fresh page in headless Edge. For MSE the page is go2rtc's own (www/stream.html?src=&mode=mse,
read from the reference's clone, never copied: OXRTC_GO2RTC_WWW) and its /api/ws goes through the page
server to the server under test; for MP4 it is a <video src=stream.mp4>. First picture = from the page's
load to the first decodable picture; latency from the frame code over the first viewer's last seconds; the
tree's CPU over the case. A server with no such output (MediaMTX) has no run: its cells say why.
"""

from __future__ import annotations

from families import probe

PLAYER = {"mse": "player", "mp4": "mp4"}


def play_cases(run, server, record, kind: str) -> None:
    fam = run.fam
    cases = fam["cases"]
    seconds, join_after = float(fam.get("seconds", 14)), int(fam.get("join_after_ms", 7000))
    plays = []
    for wave, case in enumerate(cases):
        cam = int(case["camera"])
        for role, pre in (("cold", 0), ("join", join_after)):
            spec = probe.play_spec(run, server, kind, PLAYER[kind], f"{case['name']}/{role}", server.stream(cam), wave,
                                   camera=cam, seconds=seconds if role == "cold" else seconds - join_after / 1000,
                                   pre_ms=pre, warmup_ms=int(fam.get("warmup_ms", 8000)) if role == "cold" else 10**9)
            if spec is None:
                raise RuntimeError(f"{server.name} has no {kind} output")
            plays.append(spec)
    answer = probe.run_node(run, probe.HLS_PROBE, {"channel": run.probe_channel(), "plays": plays}, f"{kind}-probe",
                            probe.play_total_seconds(plays) + 20)
    record["family"].update({"ua": answer.get("ua"), "cases": {}})
    if answer.get("error"):
        record["family"]["problem"] = f"{kind} probe: {answer['error']}"
    by_name = {p["name"]: p for p in answer.get("plays", [])}
    for case in cases:
        cold, join = by_name.get(f"{case['name']}/cold", {}), by_name.get(f"{case['name']}/join", {})
        figures = {"cold": probe.keep(cold), "join": probe.keep(join), "expect_sound": bool(case.get("sound"))}
        if cold.get("started_ms") and cold.get("ended_ms"):
            # One viewer alone (from 3 s after its start to the joiner's), then both (to the first one's end).
            figures["cpu"] = run.window(cold["started_ms"], join.get("started_ms") or cold["ended_ms"], skip_s=3.0)
            if join.get("started_ms"):
                figures["cpu_two"] = run.window(join["started_ms"], cold["ended_ms"], skip_s=3.0)
        record["family"]["cases"][case["name"]] = figures
        if cold.get("first_picture_ms") is None:
            record["family"].setdefault("problem", f"case {case['name']}: no picture ({cold.get('failed') or cold.get('errors')})")
