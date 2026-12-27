"""MPG1's browser step: headless Edge plays one feed from both servers over every path they offer.

Plays (clients/codec_probe.mjs), all at once, each in its own browser context behind its own proxy:

  go2rtc     WebRTC (WHEP), MSE with go2rtc's own player's codec list, MSE naming no codec, hls.js on the fMP4 and
             the MPEG-TS playlists, <video src=stream.mp4>
  MediaMTX   WebRTC (WHEP), hls.js on its HLS (the variant of this MediaMTX: lowLatency, or mpegts)

`support_table()` asks the browser once what it can decode: MediaSource.isTypeSupported for every MPEG string
of the plan, canPlayType, WebCodecs and the WebRTC receiver's codec list.
"""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

from common import binary
from mpeg.stack import PATH, Feed, Stack

PROBE = Path(__file__).resolve().parent.parent / "clients" / "codec_probe.mjs"
SECONDS = 10


def _node(job: dict, workdir: Path, name: str, timeout: float) -> dict:
    workdir.mkdir(parents=True, exist_ok=True)
    job_file, out_file = workdir / f"{name}.job.json", workdir / f"{name}.out.json"
    job_file.write_text(json.dumps(job), encoding="utf-8")
    out_file.unlink(missing_ok=True)
    done = subprocess.run([binary("node") or "node", str(PROBE), str(job_file), str(out_file)],  # noqa: S603
                          capture_output=True, timeout=timeout, env={**os.environ})
    if not out_file.is_file():
        return {"error": "the probe wrote nothing: " + done.stderr.decode("utf-8", "replace")[-300:]}
    return json.loads(out_file.read_text(encoding="utf-8"))


def run(stack: Stack, feed: Feed, workdir: Path) -> dict:
    g, m = f"http://127.0.0.1:{stack.ports['g_api']}", f"http://127.0.0.1:{stack.ports['mtx_whep']}"
    h = f"http://127.0.0.1:{stack.ports['mtx_hls']}"
    plays: list[dict] = []
    if stack.with_go2rtc:
        plays += [
            {"name": "go2rtc webrtc", "kind": "whep", "upstream": g, "path": f"/api/webrtc?src={PATH}"},
            {"name": "go2rtc mse (player list)", "kind": "mse", "upstream": g, "path": f"/api/ws?src={PATH}", "mse": "std"},
            {"name": "go2rtc mse (no codec named)", "kind": "mse", "upstream": g, "path": f"/api/ws?src={PATH}", "mse": "all"},
            {"name": "go2rtc hls fmp4", "kind": "hls", "upstream": g, "path": f"/api/stream.m3u8?src={PATH}&mp4"},
            {"name": "go2rtc hls ts", "kind": "hls", "upstream": g, "path": f"/api/stream.m3u8?src={PATH}"},
            {"name": "go2rtc stream.mp4", "kind": "mp4", "upstream": g, "path": f"/api/stream.mp4?src={PATH}"},
            {"name": "mediamtx webrtc", "kind": "whep", "upstream": m, "path": f"/{PATH}/whep"},
        ]
    plays.append({"name": f"mediamtx hls ({stack.hls_variant})", "kind": "hls", "upstream": h, "path": f"/{PATH}/index.m3u8"})
    for p in plays:
        p["seconds"] = SECONDS
    result = _node({"plays": plays}, workdir, f"{feed.name}-{stack.hls_variant}", SECONDS * 3 + 60)
    return {p["name"]: {k: v for k, v in p.items() if k not in ("name", "path")} for p in result.get("plays", [])} | (
        {"error": result["error"]} if result.get("error") else {})


def support_table(workdir: Path) -> dict:
    result = _node({"support": True, "plays": []}, workdir, "support", 90)
    return {"ua": result.get("ua"), **(result.get("support") or {}), **({"error": result["error"]} if result.get("error") else {})}
