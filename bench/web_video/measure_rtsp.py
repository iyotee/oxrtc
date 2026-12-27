"""WEB1, part 1: what each reference serves over RTSP for every clip, kept as the corpus.

    python bench/web_video/measure_rtsp.py [--only CLIP ...] [--servers mediamtx go2rtc] [--out DIR]

For every (server, clip): the server is started with only that stream, FFmpeg publishes the clip over RTSP TCP, a
reader takes the DESCRIBE answer and 2 s of RTP packets from the first keyframe (rtsp_capture.py), and ffprobe lists
the tracks. One JSON per pair lands in `crates/depacketize/tests/data/web_video/<server>__<clip>.json`: the SDP, the
packets (one per line), the ffprobe track list and the time to the first keyframe from joining.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))

from clips import MATRIX, by_name  # noqa: E402
from common import REPO, binary  # noqa: E402
from refs import RefServer  # noqa: E402
from rtsp_capture import capture, trim_around_switch, trim_from_keyframe  # noqa: E402

DATA = REPO / "crates" / "depacketize" / "tests" / "data" / "web_video"
WORK = HERE.parent / "results" / "web_video"
CORPUS_SECONDS = 2.0


def ffprobe(url: str) -> dict:
    exe = binary("ffprobe")
    proc = subprocess.run(  # noqa: S603
        [exe, "-v", "error", "-rtsp_transport", "tcp", "-show_streams", "-of", "json", url],
        capture_output=True, text=True, timeout=60,
    )
    keep = ("index", "codec_name", "profile", "codec_type", "width", "height", "coded_width", "coded_height",
            "pix_fmt", "level", "color_range", "r_frame_rate", "avg_frame_rate", "time_base", "extradata_size")
    try:
        streams = json.loads(proc.stdout or "{}").get("streams", [])
        return {"streams": [{k: s[k] for k in keep if k in s} for s in streams], "stderr": proc.stderr.strip()[:400]}
    except json.JSONDecodeError:
        return {"streams": None, "stderr": (proc.stderr or proc.stdout).strip()[:400]}


def dump(result: dict, path: Path) -> None:
    """Indented header, one packet per line: a corpus a diff and a reader can follow."""
    packets = result["packets"]
    head = json.dumps({k: v for k, v in result.items() if k != "packets"}, indent=1)
    lines = ",\n".join(" " + json.dumps(p, separators=(",", ":")) for p in packets)
    path.write_text(head[:-2] + ',\n "packets": [\n' + lines + "\n ]\n}\n", encoding="utf-8")


def measure(kind: str, clip_name: str, out_dir: Path) -> dict:
    clip = by_name(clip_name)
    switching = "ressw" in clip_name
    seconds = 13.0 if "gop250" in clip_name or switching else 6.0
    with RefServer(kind, WORK / kind / clip_name) as server:
        server.publish(clip)
        server.wait_ready()
        result = capture(server.rtsp_url(), seconds)
        result["ffprobe"] = ffprobe(server.rtsp_url())
    result["server"] = kind
    result["clip"] = clip_name
    result["capture_seconds"] = seconds
    # a clip that changes size keeps the window around the change (one second of the new size), not the first 2 s
    result = trim_around_switch(result, 1.0) if switching else trim_from_keyframe(result, CORPUS_SECONDS)
    out_dir.mkdir(parents=True, exist_ok=True)
    dump(result, out_dir / f"{kind}__{clip_name}.json")
    return result


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--only", nargs="*", default=[])
    parser.add_argument("--servers", nargs="*", default=["mediamtx", "go2rtc"])
    parser.add_argument("--out", type=Path, default=DATA)
    ns = parser.parse_args()
    names = ns.only or [c.name for c in MATRIX]
    for name in names:
        for kind in ns.servers:
            try:
                r = measure(kind, name, ns.out)
            except Exception as exc:  # noqa: BLE001 - a failed pair is a finding, kept and printed
                print(f"{kind:9} {name}: FAILED {str(exc)[:300]}")
                continue
            sdp = r["describe"]["sdp"].replace("\r", "")
            media = [ln for ln in sdp.split("\n") if ln.startswith(("m=", "a=rtpmap", "a=fmtp"))]
            print(f"{kind:9} {name}: describe {r['describe']['status']} packets {len(r['packets'])} "
                  f"before-key {r.get('packets_before_first_keyframe')} key@{r.get('first_keyframe_ms')} ms | "
                  + " | ".join(media))


if __name__ == "__main__":
    main()
