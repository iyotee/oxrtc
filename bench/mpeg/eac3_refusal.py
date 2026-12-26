"""E-AC-3 on MediaMTX 1.21.3: what a publisher gets when it pushes enhanced RTMP ('ec-3') into a path.

    python bench/mpeg/eac3_refusal.py [--work DIR]      # writes <work>/results/eac3_refusal.json

FFmpeg 8.0.1 cannot feed E-AC-3 through the other doors: its MPEG-TS muxer refuses the stream ("frame size not
set", measured on a copied stream, on the Matroska copy and on the encoder's own output) and its RTP muxer has no
payloader. FLV can carry it (FourCC 'ec-3'), so this is the one door left, and the answer is MediaMTX's log line.
go2rtc 1.9.15 has no E-AC-3 anywhere in its sources (searched: no match for eac3, e-ac-3 or ec-3).
"""

from __future__ import annotations

import argparse
import json
import sys
import urllib.request
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from common import Child, binary, free_port, wait_until  # noqa: E402
from mpeg import clips  # noqa: E402
from mpeg.stack import MEDIAMTX  # noqa: E402

WORK = Path(__file__).resolve().parent.parent.parent.parent / "mpg1-work"


def run(work: Path) -> dict:
    work.mkdir(parents=True, exist_ok=True)
    api, rtmp = free_port(), free_port()
    config = {
        "logLevel": "debug", "api": True, "apiAddress": f"127.0.0.1:{api}", "rtsp": False, "rtmp": True,
        "rtmpAddress": f"127.0.0.1:{rtmp}", "hls": False, "webrtc": False, "srt": False, "metrics": False,
        "pprof": False, "playback": False, "paths": {"cam": {}},
    }
    (work / "eac3.yml").write_text(yaml.safe_dump(config), encoding="utf-8")
    server = Child("mediamtx", [str(MEDIAMTX), str(work / "eac3.yml")], work / "eac3-mediamtx.log").start()
    feeder = None
    try:
        if not wait_until(lambda: _get(f"http://127.0.0.1:{api}/v3/paths/list") is not None, 60):
            return {"error": "MediaMTX did not answer"}
        source = clips.OUT / "eac3_st.eac3"
        feeder = Child("ffmpeg", [binary("ffmpeg") or "ffmpeg", "-hide_banner", "-loglevel", "warning", "-re", "-i", str(source),
                                  "-c:a", "eac3", "-f", "flv", f"rtmp://127.0.0.1:{rtmp}/cam"], work / "eac3-feed.log").start()
        wait_until(lambda: any("closed" in line for line in _lines(work / "eac3-mediamtx.log")), 20)
        body = _get(f"http://127.0.0.1:{api}/v3/paths/get/cam")
        path = json.loads(body) if body else {}
        notes = [line.split("] ", 1)[-1].strip() for line in _lines(work / "eac3-mediamtx.log") if "[RTMP] [conn" in line]
        return {"mediamtx": {"rtmp_publish": {"ready": path.get("ready"), "tracks": path.get("tracks"), "log": notes[-3:]}},
                "ffmpeg_ts_mux": "refused: frame size not set"}
    finally:
        if feeder:
            feeder.stop()
        server.stop()


def _get(url: str) -> bytes | None:
    try:
        with urllib.request.urlopen(url, timeout=3) as response:  # noqa: S310 - loopback
            return response.read()
    except OSError:
        return None


def _lines(path: Path) -> list[str]:
    return path.read_text(encoding="utf-8", errors="replace").splitlines() if path.is_file() else []


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--work", type=Path, default=WORK)
    ns = parser.parse_args()
    result = run(ns.work)
    (ns.work / "results").mkdir(parents=True, exist_ok=True)
    (ns.work / "results" / "eac3_refusal.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    print(json.dumps(result, indent=1))


if __name__ == "__main__":
    main()
