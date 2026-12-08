#!/usr/bin/env python3
"""mdns_sniff.py: a raw mDNS (UDP 5353) listener that writes each packet to a hex file.

Part of the HomeKit test rig (PLAN-F27-HOMEKIT, step HKRTP1). Unlike mdns_probe.py
(which parses _hap._tcp.local. records through zeroconf), this is a dumb capture tool:
it joins the mDNS multicast group on one interface and dumps every datagram it sees,
verbatim, as a hex-encoded line plus a little JSON header (source, length, time), so a
test that needs the exact bytes of a real exchange (go2rtc's mDNS announcement, an
HAP-python response) does not depend on zeroconf's own parsing being right.

Always bound to one interface (--interface, never a real LAN address) with
SO_REUSEADDR so it can run next to mdns_probe.py or a real stack without contending
for the socket.
"""

from __future__ import annotations

import argparse
import json
import socket
import struct
import time
from pathlib import Path

MDNS_GROUP = "224.0.0.251"
MDNS_PORT = 5353


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--interface", required=True, help="local IPv4 address to join the mDNS group on")
    p.add_argument("--duration", type=float, default=10.0)
    p.add_argument("--out", required=True, help="output file, one JSON line per packet")
    args = p.parse_args()

    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)

    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind(("", MDNS_PORT))
    group_bin = socket.inet_aton(MDNS_GROUP)
    iface_bin = socket.inet_aton(args.interface)
    mreq = struct.pack("4s4s", group_bin, iface_bin)
    sock.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, mreq)
    sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, iface_bin)
    sock.settimeout(0.5)

    deadline = time.monotonic() + args.duration
    count = 0
    with out_path.open("w", encoding="ascii") as fh:
        while time.monotonic() < deadline:
            try:
                data, addr = sock.recvfrom(65535)
            except socket.timeout:
                continue
            record = {
                "t": time.time(),
                "src": addr[0],
                "port": addr[1],
                "len": len(data),
                "hex": data.hex(),
            }
            fh.write(json.dumps(record) + "\n")
            count += 1
    sock.close()
    print(json.dumps({"event": "done", "packets": count, "out": str(out_path)}))


if __name__ == "__main__":
    main()
