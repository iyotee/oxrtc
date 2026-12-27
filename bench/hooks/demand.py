"""The on-demand command of the choreography: wait, then publish into the path it was started for.

    python demand.py <records directory or - > <ffmpeg> <seconds to wait before publishing>   (0 or less: never publish)

MediaMTX starts it with MTX_PATH and RTSP_PORT in its environment. FFmpeg publishes a
synthetic picture over RTSP/TCP and is stopped with this process (the server stops the
command at the end of the demand: a job object on Windows, SIGINT elsewhere).
"""

import os
import subprocess
import sys
import time

started = time.time()

import recorder  # noqa: E402 - the script's own directory is on sys.path


def main() -> int:
    if len(sys.argv) < 4:
        return 2
    records, ffmpeg, delay = sys.argv[1], sys.argv[2], float(sys.argv[3])
    if records != "-":
        recorder.record(records, "runOnDemand", started)
    if delay <= 0:
        time.sleep(3600)
        return 0
    time.sleep(delay)
    url = f"rtsp://127.0.0.1:{os.environ['RTSP_PORT']}/{os.environ['MTX_PATH']}"
    argv = [
        ffmpeg, "-hide_banner", "-loglevel", "error", "-re",
        "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=15",
        "-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "15", "-pix_fmt", "yuv420p",
        "-f", "rtsp", "-rtsp_transport", "tcp", url,
    ]
    return subprocess.call(argv)  # noqa: S603 - an argument vector, no shell


if __name__ == "__main__":
    sys.exit(main())
