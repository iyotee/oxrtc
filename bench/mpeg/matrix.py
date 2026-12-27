"""MPG1's matrix: for each codec, what MediaMTX 1.21.3 and go2rtc 1.9.15 do with it, measured on the binaries.

    python bench/mpeg/matrix.py [--only mp3_cbr_44k_st,ac3_st] [--work DIR] [--no-browser]

One feed at a time (FFmpeg camera -> MediaMTX -> go2rtc, see stack.py), every probe on both servers:

  camera   the RTP FFmpeg's muxer sends (SDP, 2 s of packets), before any server
  rtsp     the DESCRIBE answer and 2 s of packets each server gives a reader; ffprobe and a decode of the URL
  http     go2rtc's stream.mp4 .ts .flv .aac and both HLS forms, MediaMTX's HLS and RTMP, each read by ffprobe
  record   MediaMTX's recorder (fMP4 here, MPEG-TS with --hls-variant mpegts) read back by ffprobe
  browser  headless Edge: WebRTC (WHEP), MSE, hls.js, <video src=stream.mp4> (browser.py)

Results go to <work>/results/<feed>.json; `docs.py` turns the set into the tables of docs/COMPATIBILITY.md.
"""

from __future__ import annotations

import argparse
import json
import sys
import threading
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from mpeg import clips, probes, rtsp_tap  # noqa: E402
from mpeg.stack import PATH, Feed, Stack  # noqa: E402

MEDIA = clips.OUT
WORK = BENCH.parent.parent / "mpg1-work"

#: The feeds: (name, file, transport, rtpflags). AC-3, E-AC-3 and KLV have no RTP payloader in FFmpeg 8.0.1.
FEEDS: list[Feed] = [
    *(Feed(c.name, MEDIA / f"{c.name}.mkv", "rtsp", "latm" if c.name.startswith("aac") else "") for c in clips.CLIPS
      if c.codec not in ("ac3", "eac3")),
    # E-AC-3 has no feed: FFmpeg 8.0.1's MPEG-TS muxer refuses it ("frame size not set", measured on a copied stream, on
    # the Matroska copy and on the encoder's own output) and its RTP muxer has no payloader; eac3_refusal.py records
    # what MediaMTX does when E-AC-3 is pushed over RTMP instead
    *(Feed(c.name, MEDIA / f"{c.name}.mkv", "ts") for c in clips.CLIPS if c.codec == "ac3"),
    Feed("klv_async", MEDIA / "klv_async.ts", "ts"),
    Feed("klv_sync", MEDIA / "klv_sync.ts", "tsraw")  # FFmpeg cannot copy stream type 0x15,
]
BY_NAME = {f.name: f for f in FEEDS}


def _step(out: dict, key: str, fn) -> None:  # noqa: ANN001
    try:
        out[key] = fn()
    except Exception as err:  # noqa: BLE001 - a failed probe is a result
        out[key] = {"error": f"{type(err).__name__}: {err}"[:300]}


def _tap(url: str, seconds: float = 2.0) -> dict:
    result = rtsp_tap.tap(url, seconds)
    summary = rtsp_tap.summarize(result)
    summary["sdp"] = result["sdp"]
    summary["describe_headers"] = result.get("describe_headers", {})
    return summary | {"_packets": result["packets"]}


def _playlist(url: str) -> dict:
    head = probes.http_head(url, read=4000)
    text = head["body"].decode("utf-8", "replace")
    return {"status": head["status"], "type": head["type"], "text": text[:1500]}


def run_feed(feed: Feed, work: Path, hls_variant: str, browser: bool) -> dict:
    out: dict = {"feed": feed.name, "transport": feed.transport, "hls_variant": hls_variant}
    stack = Stack(work / f"{feed.name}-{hls_variant}", hls_variant=hls_variant, with_go2rtc=hls_variant == "lowLatency")
    camera_dir = work / "camera"
    if feed.transport == "rtsp" and hls_variant == "lowLatency":
        _step(out, "camera", lambda: probes.camera_rtp(feed.source, camera_dir, 2.0, feed.rtpflags))
        out["_camera_packets"] = out.get("camera", {}).pop("packets", [])
    try:
        try:
            stack.start(feed)
        except RuntimeError as err:  # the server refused the feed: that is the result
            out["start_error"] = str(err)[:300]
            out["log_notes"] = stack.log_notes()
            return out
        out["mediamtx_path"] = stack.mediamtx_path()
        mtx = out.setdefault("mediamtx", {})
        _step(mtx, "rtsp", lambda: _tap(stack.mtx_rtsp_url()))
        out["_mtx_packets"] = mtx.get("rtsp", {}).pop("_packets", [])
        _step(mtx, "ffprobe_rtsp", lambda: probes.ffprobe_url(stack.mtx_rtsp_url()))
        _step(mtx, "decode_rtsp", lambda: probes.decode_url(stack.mtx_rtsp_url()))
        _step(mtx, "rtmp", lambda: probes.ffprobe_url(f"rtmp://127.0.0.1:{stack.ports['mtx_rtmp']}/{PATH}"))
        hls = f"http://127.0.0.1:{stack.ports['mtx_hls']}/{PATH}/index.m3u8"
        _step(mtx, f"hls_playlist_{hls_variant}", lambda: _playlist(hls))
        _step(mtx, f"hls_ffprobe_{hls_variant}", lambda: probes.ffprobe_url(hls))
        _step(mtx, f"recording_{hls_variant}", lambda: stack.read_recording(probes.ffprobe_url))
        if hls_variant == "lowLatency":
            g = out.setdefault("go2rtc", {})
            keeper = threading.Thread(target=rtsp_tap.tap, args=(stack.go2rtc_rtsp_url(), 8.0), daemon=True)
            keeper.start()
            _step(g, "rtsp", lambda: _tap(stack.go2rtc_rtsp_url()))
            out["_g2_packets"] = g.get("rtsp", {}).pop("_packets", [])
            out["go2rtc_streams"] = stack.go2rtc_streams()
            keeper.join(timeout=12)
            _step(g, "ffprobe_rtsp", lambda: probes.ffprobe_url(stack.go2rtc_rtsp_url()))
            _step(g, "decode_rtsp", lambda: probes.decode_url(stack.go2rtc_rtsp_url()))
            for kind in ("stream.mp4", "stream.ts", "stream.flv", "stream.aac"):
                url = stack.go2rtc_api(f"/api/{kind}?src={PATH}")
                _step(g, kind, lambda url=url: probes.ffprobe_url(url, "-read_intervals", "%+3"))
            for label, query in (("hls_mp4", "&mp4"), ("hls_ts", "")):
                url = stack.go2rtc_api(f"/api/stream.m3u8?src={PATH}{query}")
                _step(g, label, lambda url=url: {"playlist": _playlist(url), "ffprobe": probes.ffprobe_url(url)})
            _step(g, "frame_mp4", lambda: {k: v for k, v in probes.http_head(stack.go2rtc_api(f"/api/frame.mp4?src={PATH}"), read=16).items() if k != "body"})
        if browser:
            from mpeg import browser as browser_probes

            _step(out, f"browser_{hls_variant}", lambda: browser_probes.run(stack, feed, work / "browser"))
    finally:
        stack.stop()
    out["log_notes"] = stack.log_notes()
    return out


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--only", default="")
    parser.add_argument("--work", type=Path, default=WORK)
    parser.add_argument("--no-browser", action="store_true")
    parser.add_argument("--variants", default="lowLatency,mpegts")
    parser.add_argument("--support", action="store_true", help="only the browser's codec support table")
    ns = parser.parse_args()
    if ns.support:
        from mpeg import browser as browser_probes

        (ns.work / "results").mkdir(parents=True, exist_ok=True)
        table = browser_probes.support_table(ns.work / "browser")
        (ns.work / "results" / "support.json").write_text(json.dumps(table, indent=1), encoding="utf-8")
        print(json.dumps(table, indent=1))
        return
    clips.build_klv()
    for clip in clips.CLIPS:
        clips.build(clip)
    names = [n for n in ns.only.split(",") if n] or [f.name for f in FEEDS]
    (ns.work / "results").mkdir(parents=True, exist_ok=True)
    for name in names:
        merged: dict = {}
        for variant in ns.variants.split(","):
            got = run_feed(BY_NAME[name], ns.work, variant, not ns.no_browser)
            for key, value in got.items():
                if key in merged and isinstance(value, dict) and isinstance(merged[key], dict):
                    merged[key].update(value)
                else:
                    merged.setdefault(key, value)
        packets = {k: merged.pop(k) for k in [k for k in merged if k.startswith("_")]}
        (ns.work / "results" / f"{name}.json").write_text(json.dumps(merged, indent=1, default=str), encoding="utf-8")
        for key, value in packets.items():
            (ns.work / "results" / f"{name}{key}.json").write_text(json.dumps(rtsp_tap.corpus({"sdp": "", "packets": value}, key, name)), encoding="utf-8")
        print(name, "done", flush=True)


if __name__ == "__main__":
    main()
