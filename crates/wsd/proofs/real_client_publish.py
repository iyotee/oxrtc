"""Real-client proof of the WS-Discovery Probe client (F18 OVD1, D102).

Publishes one ONVIF-typed service with the `WSDiscovery` 2.1.2 library (the
one Home Assistant's ONVIF config flow uses), on ONE interface only: the
library otherwise joins and announces on every interface, the owner's LAN
included. Run it in the WSL1 distribution (it shares the host's network
stack), once the venv holds the library:

    uv venv wsd-venv && uv pip install --python wsd-venv/bin/python WSDiscovery==2.1.2
    wsd-venv/bin/python real_client_publish.py 172.26.112.1 25

and, once it prints "published", from the host:

    cargo run -p oxrtc-wsd --example probe -- 172.26.112.1 4000

It must list the device with BOTH of its XAddrs, the `0.0.0.0` one rewritten to
the publisher's address. (Probe only after "published": a Probe heard
before `publishService` is answered with an empty `ProbeMatches`.) `WSDiscovery`'s answer to a Probe for several types it does not
all advertise is also an empty `ProbeMatches`: why the client asks for no type.
"""
import ipaddress
import sys
import time

import wsdiscovery.threaded as th
from wsdiscovery import QName, Scope
from wsdiscovery.publishing import ThreadedWSPublishing

iface = ipaddress.ip_address(sys.argv[1])
seconds = int(sys.argv[2]) if len(sys.argv) > 2 else 20


def only_that_interface(version):
    return [iface] if version == 2 and iface.version == 4 else []


th._getNetworkAddrs = only_that_interface

wsd = ThreadedWSPublishing(capture=None)
wsd.start()
types = [QName("http://www.onvif.org/ver10/network/wsdl", "NetworkVideoTransmitter")]
scopes = [
    Scope("onvif://www.onvif.org/type/video_encoder"),
    Scope("onvif://www.onvif.org/name/RealClientCam"),
    Scope("onvif://www.onvif.org/hardware/WSD-2.1.2"),
]
wsd.publishService(types=types, scopes=scopes, xAddrs=["http://198.51.100.20:8080/onvif/device_service", "http://0.0.0.0:8081/onvif/device_service"])
print("published on", iface, flush=True)
time.sleep(seconds)
wsd.stop()
