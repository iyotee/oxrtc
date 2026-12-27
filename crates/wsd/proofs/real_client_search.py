"""Real-client proof of the WS-Discovery responder (F18 OVD2, D164).

Runs the call Home Assistant's ONVIF config flow makes (config_flow.py, lines
59-76): the `WSDiscovery` 2.1.2 library's `ThreadedWSDiscovery(ttl=4)`
`searchServices()`, on ONE interface only (the library otherwise joins and
probes on every interface, the owner's LAN included), and prints what it
found as `endpoint<TAB>types<TAB>xaddrs<TAB>scopes`.

    python -m venv wsd-venv && wsd-venv/Scripts/python -m pip install WSDiscovery==2.1.2
    cargo run -p oxrtc-wsd --example respond -- 172.18.160.1 30 &
    wsd-venv/Scripts/python real_client_search.py 172.18.160.1 4

The first argument is the interface address, the second the search time in
seconds. Needs nothing but the library.
"""
import ipaddress
import socket
import sys

import wsdiscovery.service as svc
import wsdiscovery.threaded as th
from wsdiscovery.discovery import ThreadedWSDiscovery

iface = ipaddress.ip_address(sys.argv[1])
seconds = int(sys.argv[2]) if len(sys.argv) > 2 else 4


def only_that_interface(version):
    return [iface] if version in (2, socket.AF_INET) and iface.version == 4 else []


th._getNetworkAddrs = only_that_interface
svc._getNetworkAddrs = only_that_interface

wsd = ThreadedWSDiscovery(ttl=4)
wsd.start()
services = wsd.searchServices(timeout=seconds)
for service in services:
    print(
        "\t".join(
            [
                service.getEPR(),
                " ".join(f"{t.getNamespace()}#{t.getLocalname()}" for t in service.getTypes()),
                " ".join(service.getXAddrs()),
                " ".join(s.getValue() for s in service.getScopes()),
            ]
        )
    )
print(f"{len(services)} service(s)", file=sys.stderr)
wsd.stop()
