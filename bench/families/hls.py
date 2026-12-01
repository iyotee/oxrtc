"""H01: HLS in a player, against go2rtc and MediaMTX - latency by frame code, mean and P95, first picture, CPU.

hls.js 1.7.4 (lowLatencyMode) plays each variant of the server's HLS in headless Edge for `seconds`; the
variants are `fmp4` (go2rtc's `&mp4`, oxrtc's Low-Latency fMP4, MediaMTX's Low-Latency HLS: each server's own
player format), `ts` (MPEG-TS: go2rtc and oxrtc) and `dash` (dash.js 5.3.0; oxrtc alone serves it). One
variant at a time against a camera nobody else reads, the picture's code read every 100 ms against the
camera's clock, the first 8 s left out. The server tree's CPU and memory are taken over each variant's play.
"""

from __future__ import annotations

from families import probe


def drive(run, server, record) -> None:
    fam = run.fam
    stream = server.stream(1)
    plays, unsupported = [], {}
    for wave, variant in enumerate(fam.get("variants", ["fmp4"])):
        play = probe.play_spec(run, server, "hls", "dash" if variant == "dash" else "hls", variant, stream, wave,
                               seconds=run.duration, variant=variant, warmup_ms=int(fam.get("warmup_ms", 8000)))
        if play is None:
            unsupported[variant] = server.unsupported.get("hls", f"{server.name} has no {variant} HLS output")
        else:
            plays.append(play)
    answer = probe.run_node(run, probe.HLS_PROBE, {"channel": run.probe_channel(), "plays": plays}, "hls-probe",
                            probe.play_total_seconds(plays) + 20)
    record["family"].update({"unsupported": unsupported, "ua": answer.get("ua"), "variants": {}})
    if answer.get("error"):
        record["family"]["problem"] = f"hls probe: {answer['error']}"
    for play in answer.get("plays", []):
        figures = probe.keep(play)
        figures["cpu"] = probe.cpu_of(run, play, skip_s=float(fam.get("warmup_ms", 8000)) / 1000)
        record["family"]["variants"][play["name"]] = figures
    primary = record["family"]["variants"].get(fam.get("primary", "fmp4"), {})
    if not primary or primary.get("failed") or primary.get("first_picture_ms") is None:
        record["family"].setdefault("problem", f"the {fam.get('primary', 'fmp4')} player showed no picture: "
                                               f"{primary.get('failed') or primary.get('errors')}")
