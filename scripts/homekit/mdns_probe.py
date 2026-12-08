#!/usr/bin/env python3
"""mdns_probe.py: browse, register and resolve HAP (_hap._tcp.local.) mDNS services.

Part of the HomeKit test rig (PLAN-F27-HOMEKIT, step HKRTP1): a small, dependency-light
tool to see what a HomeKit accessory or controller announces on this PC, restricted to
one network interface so the rig never leaks onto a real LAN.

Modes:
    browse    - listen for _hap._tcp.local. services for a given duration, print each one.
    register  - publish a fake HAP service (for testing a controller's discovery alone).
    resolve   - resolve one service name to its address, port and TXT record.

All modes take --interface to bind zeroconf to a single local address (the Hyper-V
loopback-adjacent interface on this PC, never the real LAN one) and print NDJSON (one
JSON object per line) so a caller script can consume the output without screen-scraping.
"""

from __future__ import annotations

import argparse
import ipaddress
import json
import socket
import sys
import time

from zeroconf import IPVersion, ServiceInfo, ServiceStateChange, Zeroconf
from zeroconf import ServiceBrowser

HAP_SERVICE_TYPE = "_hap._tcp.local."


def _emit(obj: dict) -> None:
    print(json.dumps(obj, default=str), flush=True)


def _iface_ip(interface: str | None) -> list[str]:
    """Resolve --interface (an IP or an interface name) to the list zeroconf wants.

    Accepts a dotted IPv4 address directly; anything else is looked up with getaddrinfo
    against this host's own name so a caller can pass a short name instead of an IP.
    """
    if not interface:
        return ["0.0.0.0"]
    try:
        ipaddress.ip_address(interface)
        return [interface]
    except ValueError:
        pass
    for family, _, _, _, sockaddr in socket.getaddrinfo(socket.gethostname(), None):
        if family == socket.AF_INET and sockaddr[0].startswith(interface):
            return [sockaddr[0]]
    raise SystemExit(f"mdns_probe: cannot resolve --interface {interface!r} to a local IPv4 address")


def cmd_browse(args: argparse.Namespace) -> None:
    ifaces = _iface_ip(args.interface)
    zc = Zeroconf(interfaces=ifaces, ip_version=IPVersion.V4Only)
    seen: dict[str, dict] = {}

    def on_change(zeroconf: Zeroconf, service_type: str, name: str, state_change: ServiceStateChange) -> None:
        if state_change is ServiceStateChange.Removed:
            seen.pop(name, None)
            _emit({"event": "removed", "name": name})
            return
        info = zeroconf.get_service_info(service_type, name, timeout=3000)
        if info is None:
            return
        addrs = [socket.inet_ntoa(a) for a in info.addresses]
        txt = {
            k.decode("utf-8", "replace"): (v.decode("utf-8", "replace") if isinstance(v, bytes) else v)
            for k, v in (info.properties or {}).items()
        }
        rec = {
            "event": "found" if name not in seen else "updated",
            "name": name,
            "server": info.server,
            "addresses": addrs,
            "port": info.port,
            "txt": txt,
        }
        seen[name] = rec
        _emit(rec)

    browser = ServiceBrowser(zc, [HAP_SERVICE_TYPE], handlers=[on_change])
    try:
        time.sleep(args.duration)
    finally:
        browser.cancel()
        zc.close()
    _emit({"event": "done", "found": list(seen.values())})


def cmd_register(args: argparse.Namespace) -> None:
    ifaces = _iface_ip(args.interface)
    ip = ifaces[0]
    zc = Zeroconf(interfaces=ifaces, ip_version=IPVersion.V4Only)
    txt = {
        "c#": str(args.config_number),
        "ff": "0",
        "id": args.device_id,
        "md": args.model,
        "pv": "1.1",
        "s#": "1",
        "sf": "1" if args.unpaired else "0",
        "ci": "2",
    }
    info = ServiceInfo(
        HAP_SERVICE_TYPE,
        f"{args.name}.{HAP_SERVICE_TYPE}",
        addresses=[socket.inet_aton(ip)],
        port=args.port,
        properties=txt,
        server=f"{args.name.replace(' ', '-')}.local.",
    )
    zc.register_service(info)
    _emit({"event": "registered", "name": args.name, "address": ip, "port": args.port, "txt": txt})
    try:
        time.sleep(args.duration)
    finally:
        zc.unregister_service(info)
        zc.close()


def cmd_resolve(args: argparse.Namespace) -> None:
    ifaces = _iface_ip(args.interface)
    zc = Zeroconf(interfaces=ifaces, ip_version=IPVersion.V4Only)
    try:
        info = zc.get_service_info(HAP_SERVICE_TYPE, f"{args.name}.{HAP_SERVICE_TYPE}", timeout=args.duration * 1000)
        if info is None:
            _emit({"event": "not-found", "name": args.name})
            sys.exit(1)
        addrs = [socket.inet_ntoa(a) for a in info.addresses]
        txt = {
            k.decode("utf-8", "replace"): (v.decode("utf-8", "replace") if isinstance(v, bytes) else v)
            for k, v in (info.properties or {}).items()
        }
        _emit({"event": "resolved", "name": args.name, "addresses": addrs, "port": info.port, "txt": txt})
    finally:
        zc.close()


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--interface", default=None, help="local IPv4 address (or name prefix) to bind zeroconf to")
    sub = p.add_subparsers(dest="mode", required=True)

    b = sub.add_parser("browse", help="listen for _hap._tcp.local. services")
    b.add_argument("--duration", type=float, default=5.0)
    b.set_defaults(func=cmd_browse)

    r = sub.add_parser("register", help="publish a fake HAP service")
    r.add_argument("--name", required=True)
    r.add_argument("--port", type=int, required=True)
    r.add_argument("--device-id", required=True, help="the HAP 'id' TXT field (AA:BB:CC:DD:EE:FF form)")
    r.add_argument("--model", default="oxrtc-proof-rig")
    r.add_argument("--config-number", type=int, default=1)
    r.add_argument("--unpaired", action="store_true")
    r.add_argument("--duration", type=float, default=10.0)
    r.set_defaults(func=cmd_register)

    s = sub.add_parser("resolve", help="resolve one service name")
    s.add_argument("--name", required=True)
    s.add_argument("--duration", type=float, default=5.0)
    s.set_defaults(func=cmd_resolve)

    args = p.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
