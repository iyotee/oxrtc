"""M03: the first MSE picture of a camera nobody reads - twenty readers, each on a camera of its own.

H02's sequence on go2rtc's own player (stream.html?src=&mode=mse, /api/ws): a fresh page in headless Edge on
camera k (never read before in the run), started `gap_ms` plus a spread of one group of pictures after the last
one ended, held `hold_ms` after its first picture. The cameras alternate H.264 with A-law (the sound made FLAC)
and H.264 with Opus, so each kind has ten starts a run: M01's cold figure of six starts a case is a keyframe's
phase (a second of uniform luck) and the CI of six cannot show a difference of a quarter of a second. First
picture = from the page's load to the first picture decoded.
"""

from __future__ import annotations

from clients.browser import cycle_delays
from families import probe


def drive(run, server, record) -> None:
    fam = run.fam
    readers = int(fam.get("readers", run.count))
    delays = cycle_delays(readers, int(fam.get("spread_ms", 1000)))
    plays = []
    for k in range(readers):
        play = probe.play_spec(run, server, "mse", "player", f"r{k + 1}", server.stream(k + 1), wave=k, camera=k + 1,
                               seconds=float(fam.get("seconds", 20)), hold_ms=int(fam.get("hold_ms", 1500)),
                               pre_ms=int(fam.get("gap_ms", 1000)) + delays[k], warmup_ms=10**9)
        if play is None:
            raise RuntimeError(f"{server.name} has no mse output")
        plays.append(play)
    answer = probe.run_node(run, probe.HLS_PROBE, {"channel": run.probe_channel(), "plays": plays}, "mse-cold",
                            probe.play_total_seconds(plays) + 20)
    kinds = fam.get("sounds", ["flac", "opus"])
    record["family"].update({"ua": answer.get("ua"), "readers": [
        {**probe.keep(p), "sound": kinds[i % len(kinds)]} for i, p in enumerate(answer.get("plays", []))]})
    if answer.get("error"):
        record["family"]["problem"] = f"mse probe: {answer['error']}"
    if not any(p.get("first_picture_ms") is not None for p in answer.get("plays", [])):
        record["family"].setdefault("problem", "no reader showed a picture")
