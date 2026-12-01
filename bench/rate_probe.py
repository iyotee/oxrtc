"""One camera's transcode, read for its timing: the rate the encoder was told and the bits it sent.

`python bench/rate_probe.py 12 --mode cold` starts oxrtc as RC4 gives it the owner's camera 12 (openIVR's own
live template, the bench's imposed rate), then reads `camera_12` over RTSP for `--seconds` through FFmpeg's
`trace_headers` bitstream filter and reports the SPS's `time_scale` / `num_units_in_tick` (the pictures a second
the encoder believed it was given), the pictures and bytes it received, and so the bitrate. `cold` asks for the
transcode at once, as RC4's viewers do; `warm` holds the camera's source open for `--hold` seconds first (an
RTSP reader of `camera_N_src`), as a recorder does. P1 BENCHFIX item 7: it settles whether a webcam's or an
ESP32's transcode is told its true rate, or whether the equal-bitrate rule is leaving rows out for another reason.
Nothing the probe prints names a camera's address or a credential.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import bitrate  # noqa: E402
import real  # noqa: E402
from common import RESULTS, binary  # noqa: E402
from servers.base import Camera  # noqa: E402

SPS_TICK = re.compile(r"num_units_in_tick\s+[01 ]+=\s*(\d+)")
SPS_SCALE = re.compile(r"time_scale\s+[01 ]+=\s*(\d+)")
PICTURE = re.compile(r"^\[trace_headers[^\]]*\]\s+Slice Header", re.MULTILINE)


def sps_rates(trace: str) -> list[float]:
    """The pictures a second each SPS of `trace` announces (time_scale / (2 x num_units_in_tick)), in order."""
    ticks = [int(m) for m in SPS_TICK.findall(trace)]
    scales = [int(m) for m in SPS_SCALE.findall(trace)]
    return [s / (2 * t) for t, s in zip(ticks, scales) if t > 0]


def kbps(byte_count: int, seconds: float) -> float:
    """The bitrate of `byte_count` bytes over `seconds`, in kbit/s (0 for no time)."""
    return byte_count * 8 / 1000 / seconds if seconds > 0 else 0.0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("camera", type=int)
    parser.add_argument("--mode", choices=("cold", "warm"), default="cold")
    parser.add_argument("--seconds", type=float, default=40.0)
    parser.add_argument("--hold", type=float, default=20.0)
    ns = parser.parse_args(argv)
    config = real.load_config()
    cams = real.load_cameras([ns.camera], config, absent=[])
    if not cams or not cams[0].reachable():
        print(f"camera_{ns.camera} does not answer a TCP connect", file=sys.stderr)
        return 2
    from servers.oxrtc import Oxrtc

    work = RESULTS / f"probe-camera_{ns.camera}-{ns.mode}-{int(time.time())}"
    server = Oxrtc(work, [Camera(c.id, c.line, "") for c in cams], layout="real",
                   h264_template=real.ffmpeg_h264_template(config), live_template=real.ffmpeg_live_template(config),
                   transcode_kbps=bitrate.real([c.id for c in cams]))
    ffmpeg = binary("ffmpeg")
    held = None
    try:
        server.start({"copy"})
        if ns.mode == "warm":
            held = subprocess.Popen([ffmpeg, "-v", "error", "-rtsp_transport", "tcp", "-i",
                                     server.rtsp_url(f"camera_{ns.camera}_src"), "-map", "0:v:0", "-c", "copy",
                                     "-f", "null", "-"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            time.sleep(ns.hold)
        url = server.rtsp_url(server.stream(ns.camera, "copy"))
        cmd = [ffmpeg, "-hide_banner", "-loglevel", "debug", "-rtsp_transport", "tcp", "-i", url, "-map", "0:v:0",
               "-c", "copy", "-bsf:v", "trace_headers", "-t", str(ns.seconds), "-f", "null", "-"]
        start = time.monotonic()
        done = subprocess.run(cmd, capture_output=True, text=True, timeout=ns.seconds + 90, check=False)
        trace = done.stderr
        sizes = [int(m) for m in re.findall(r"Output #0.*?video:(\d+)", trace, re.S)] or [0]
        rates = sps_rates(trace)
        size_kib = re.findall(r"video:(\d+)KiB", trace)
        total = int(size_kib[-1]) * 1024 if size_kib else sizes[0]
        pictures = len(PICTURE.findall(trace))
        print(f"camera_{ns.camera} {ns.mode}: {pictures} pictures, {total} bytes in {ns.seconds:g} s "
              f"= {kbps(total, ns.seconds):.0f} kbit/s (imposed {(bitrate.real([ns.camera]) or {}).get(ns.camera, 'nothing')}); "
              f"SPS pictures a second told: {sorted(set(round(r, 3) for r in rates))}; "
              f"wall {time.monotonic() - start:.1f} s")
    finally:
        if held is not None:
            held.terminate()
        server.stop()
    return 0


if __name__ == "__main__":
    sys.exit(main())
