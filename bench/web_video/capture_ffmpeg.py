"""WEB1, part 1b: the packets FFmpeg's own RTP muxer sends for each clip, the baseline the references are compared to.

    python bench/web_video/capture_ffmpeg.py [--only CLIP ...]

`ffmpeg -re -i clip -c copy -strict experimental -f rtp rtp://127.0.0.1:<port>` into a UDP socket of this process: the
packets a camera-side muxer produces before any server touches them (the references' RTSP servers receive the same
packets over TCP from the same muxer). Same corpus format as measure_rtsp.py (file `ffmpeg__<clip>.json`, the SDP is the
muxer's `-sdp_file`), so a test can compare a reference's output to its input packet for packet.
"""

from __future__ import annotations

import argparse
import socket
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))

from clips import MATRIX, by_name  # noqa: E402
from common import Child, binary, free_udp_port  # noqa: E402
from measure_rtsp import DATA, WORK, dump  # noqa: E402
from rtsp_capture import DESCRIPTORS, sdp_media, trim_around_switch, trim_from_keyframe  # noqa: E402


def capture_ffmpeg(clip_name: str, seconds: float) -> dict:
    clip = by_name(clip_name)
    port = free_udp_port()
    workdir = (WORK / "ffmpeg" / clip_name).resolve()
    workdir.mkdir(parents=True, exist_ok=True)
    sdp_file = workdir / "ffmpeg.sdp"
    sdp_file.unlink(missing_ok=True)
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", port))
    sock.settimeout(0.5)
    argv = [binary("ffmpeg"), "-hide_banner", "-loglevel", "warning", "-nostats", "-re", "-i", str(clip.path()),
            "-map", "0:v:0", "-c", "copy", "-strict", "experimental", "-sdp_file", str(sdp_file),
            "-f", "rtp", f"rtp://127.0.0.1:{port}"]
    child = Child("ffmpeg-rtp", argv, workdir / "ffmpeg.log").start()
    out: dict = {"server": "ffmpeg", "clip": clip_name, "capture_seconds": seconds, "packets": []}
    started = time.monotonic()
    try:
        while time.monotonic() - started < seconds:
            try:
                data = sock.recv(65536)
            except TimeoutError:
                continue
            if len(data) < 12:
                continue
            b0, b1 = data[0], data[1]
            seq, ts, ssrc = int.from_bytes(data[2:4], "big"), int.from_bytes(data[4:8], "big"), int.from_bytes(data[8:12], "big")
            header = 12 + 4 * (b0 & 0x0F)
            payload = data[header:]
            enc = _encoding(sdp_file)
            start, key = DESCRIPTORS[enc](payload) if enc in DESCRIPTORS else (False, False)
            out["packets"].append({
                "t_ms": round((time.monotonic() - started) * 1000, 1), "seq": seq, "ts": ts, "ssrc": ssrc,
                "pt": b1 & 0x7F, "marker": bool(b1 & 0x80), "csrc": b0 & 0x0F, "ext": bool(b0 & 0x10),
                "len": len(payload), "frame_start": start, "keyframe": key, "payload": payload.hex(),
            })
    finally:
        child.stop()
        sock.close()
    sdp = sdp_file.read_text(encoding="utf-8") if sdp_file.is_file() else ""
    out["describe"] = {"status": None, "sdp": sdp, "source": "ffmpeg -sdp_file"}
    out["media"] = [{k: v for k, v in m.items() if k != "raw"} for m in sdp_media(sdp)]
    out["encoding"] = _encoding(sdp_file)
    return out


def _encoding(sdp_file: Path) -> str:
    if not sdp_file.is_file():
        return ""
    for line in sdp_file.read_text(encoding="utf-8").splitlines():
        if line.startswith("a=rtpmap:"):
            return line.split(" ", 1)[1].split("/")[0].upper()
    return ""


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--only", nargs="*", default=[])
    parser.add_argument("--full", action="store_true",
                        help="the whole 10 s loop, untrimmed, into bench/results/web_video/ (git-ignored): the "
                             "baseline analyze_corpus.py compares a reference's packets to")
    ns = parser.parse_args()
    DATA.mkdir(parents=True, exist_ok=True)
    for name in ns.only or [c.name for c in MATRIX]:
        if ns.full:
            result = capture_ffmpeg(name, 10.4)
            dump(result, WORK / f"ffmpeg_full__{name}.json")
            print(f"ffmpeg full {name}: packets {len(result['packets'])}", flush=True)
            continue
        switching = "ressw" in name
        seconds = 13.0 if "gop250" in name or switching else 6.0
        raw = capture_ffmpeg(name, seconds)
        result = trim_around_switch(raw, 1.0) if switching else trim_from_keyframe(raw, 2.0)
        dump(result, DATA / f"ffmpeg__{name}.json")
        print(f"ffmpeg {name}: packets {len(result['packets'])} before-key {result.get('packets_before_first_keyframe')} "
              f"{[m['rtpmap'] for m in result.get('media', [])]}", flush=True)


if __name__ == "__main__":
    main()
