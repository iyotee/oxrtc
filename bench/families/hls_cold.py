"""H02: the first HLS picture of a camera nobody reads - twenty readers, each on a camera of its own.

One browser, one hls.js player at a time on camera k (k = 1..N, never read before in the run), the player
started `gap_ms` plus a spread of one group of pictures after the last one ended (the same sequence for every
server: bench/clients/browser.py cycle_delays), held `hold_ms` after its first picture. First picture = from
the player's start (the playlist request) to the first picture presented; a player with none within
`seconds` is a reader without a picture.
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
        play = probe.play_spec(run, server, "hls", "hls", f"r{k + 1}", server.stream(k + 1), wave=k, camera=k + 1,
                               seconds=float(fam.get("seconds", 20)), variant=fam.get("variant", "fmp4"),
                               hold_ms=int(fam.get("hold_ms", 1500)), pre_ms=int(fam.get("gap_ms", 1000)) + delays[k])
        if play is None:
            raise RuntimeError(f"{server.name} has no {fam.get('variant', 'fmp4')} HLS output")
        plays.append(play)
    answer = probe.run_node(run, probe.HLS_PROBE, {"channel": run.probe_channel(), "plays": plays}, "hls-cold",
                            probe.play_total_seconds(plays) + 20)
    record["family"].update({"ua": answer.get("ua"), "readers": [probe.keep(p) for p in answer.get("plays", [])]})
    if answer.get("error"):
        record["family"]["problem"] = f"hls probe: {answer['error']}"
    if not any(p.get("first_picture_ms") is not None for p in answer.get("plays", [])):
        record["family"].setdefault("problem", "no reader showed a picture")
