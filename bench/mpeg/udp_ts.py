"""Sends an MPEG-TS file to a UDP port in a loop, paced, with no demuxer in between.

    python bench/mpeg/udp_ts.py FILE PORT [BYTES_PER_SECOND]

FFmpeg 8.0.1 cannot read a transport stream whose metadata is stream type 0x15 (the synchronous KLV of ST 1402:
"Could not find codec parameters ... unknown codec"), so that clip cannot go through `ffmpeg -c copy`. The bytes of
the file are what a camera's muxer would send; MediaMTX 1.21.3 reads them as its `udp+mpegts://` source.
"""

from __future__ import annotations

import socket
import sys
import time
from pathlib import Path

DATAGRAM = 7 * 188


def send(path: Path, port: int, rate: int = 250_000, loops: int | None = None) -> int:
    """Sends the file `loops` times (None: for ever); the number of datagrams sent."""
    data = path.read_bytes()
    if len(data) < 188:
        return 0
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sent = 0
    started = time.monotonic()
    done = 0
    while loops is None or done < loops:
        for offset in range(0, len(data) - len(data) % 188, DATAGRAM):
            sock.sendto(data[offset:offset + DATAGRAM], ("127.0.0.1", port))
            sent += 1
            wait = started + sent * DATAGRAM / rate - time.monotonic()
            if wait > 0:
                time.sleep(wait)
        done += 1
    return sent


if __name__ == "__main__":
    send(Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]) if len(sys.argv) > 3 else 250_000)
