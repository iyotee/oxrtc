"""WEB3: the packets FFmpeg's RTP muxer makes of each elementary stream of the corpus, whole.

    python bench/web_video/rtp_from_es.py [--only CLIP ...]

`ffmpeg -re -i es/<clip>.ivf -c copy -strict experimental -f rtp rtp://127.0.0.1:<port>` into a UDP socket of this
process, for every IVF of `crates/depacketize/tests/data/web_video/es/` (the same bytes the parsers of WEB2 are proven
on). The packets go to `rtp/<clip>.rtp`: a sequence of (length as 16 bits, big endian, then one whole RTP packet), the
packets in arrival order and none left out, which `crates/depacketize/tests/web_video_rtp.rs` depacketizes and compares,
picture by picture, with the IVF's frames. A clip FFmpeg cannot packetize (it refuses a profile or a layout) is listed
and left out; a clip with a gap in its sequence numbers is not written (a lost packet would make the corpus lie).
"""

from __future__ import annotations

import argparse
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

from common import binary, free_udp_port  # noqa: E402

DATA = HERE.parents[1] / "crates" / "depacketize" / "tests" / "data" / "web_video"


def capture(clip: Path) -> list[bytes] | None:
    port = free_udp_port()
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 8 << 20)
    sock.bind(("127.0.0.1", port))
    sock.settimeout(0.5)
    argv = [binary("ffmpeg"), "-hide_banner", "-loglevel", "error", "-nostats", "-re", "-i", str(clip), "-map", "0:v:0",
            "-c", "copy", "-strict", "experimental", "-f", "rtp", f"rtp://127.0.0.1:{port}"]
    packets: list[bytes] = []
    done = threading.Event()

    def receive() -> None:
        idle = 0.0
        while True:
            try:
                data = sock.recv(65536)
            except TimeoutError:
                idle += 0.5
                if done.is_set() and idle >= 1.0:
                    return
                continue
            idle = 0.0
            packets.append(data)

    reader = threading.Thread(target=receive, daemon=True)
    reader.start()
    started = time.monotonic()
    child = subprocess.run(argv, capture_output=True, text=True, check=False, timeout=120)  # noqa: S603
    done.set()
    reader.join(10)
    sock.close()
    if child.returncode != 0:
        print(f"  ffmpeg refused {clip.name}: {child.stderr.strip().splitlines()[-1:]}", flush=True)
        return None
    print(f"  {clip.name}: {len(packets)} packets in {time.monotonic() - started:.1f} s", flush=True)
    return packets


def gapless(packets: list[bytes]) -> bool:
    seqs = [int.from_bytes(p[2:4], "big") for p in packets]
    return all((b - a) % 65536 == 1 for a, b in zip(seqs, seqs[1:]))


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--only", nargs="*", default=[])
    ns = parser.parse_args()
    out = DATA / "rtp"
    out.mkdir(parents=True, exist_ok=True)
    for clip in sorted((DATA / "es").glob("*.ivf")):
        if ns.only and clip.stem not in ns.only:
            continue
        packets = capture(clip)
        if packets is None:
            continue
        if not gapless(packets):
            print(f"  {clip.name}: a packet was lost on the way, not written", flush=True)
            continue
        with open(out / f"{clip.stem}.rtp", "wb") as handle:
            for packet in packets:
                handle.write(len(packet).to_bytes(2, "big") + packet)


if __name__ == "__main__":
    main()
