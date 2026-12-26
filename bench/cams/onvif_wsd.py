"""WS-Discovery responder of the bench's ONVIF fixture (OV03): N devices answering a Probe the way real cameras do.

A camera joins 239.255.255.250:3702, hears a Probe and answers the sender, by unicast, with a ProbeMatches carrying its
endpoint, its types, its scopes (name and hardware among them) and its XAddrs. The fixture's devices (cams/onvif_camera.py)
answer for themselves, and some of them do what real cameras do that a careless client gets wrong (`odd=True`):

    device 2, 12, ...  two XAddrs, the reachable one first
    device 5, 15, ...  two XAddrs, an unreachable link-local one first
    device 3, 13, ...  the host of its XAddr is 0.0.0.0 (the client has to use the address the answer came from)
    device 4, 14, ...  an IPv6 link-local address first, the reachable IPv4 one second

`expected(device)` is the one URL a client should end up with: `host:port` of the interface the answer came from.
The socket joins the group on ONE interface (`iface`), the Hyper-V address on this PC by default, so that nothing is sent
to or heard from the LAN (D102's courtesy to the owner's network).
"""

from __future__ import annotations

import os
import random
import re
import secrets
import socket
import struct
import threading
import time

import psutil

GROUP = "239.255.255.250"
PORT = 3702
DISCOVERY = "http://schemas.xmlsoap.org/ws/2005/04/discovery"
ADDRESSING = "http://schemas.xmlsoap.org/ws/2004/08/addressing"
TYPES = "dn:NetworkVideoTransmitter tds:Device"
#: A link-local address that nothing answers on: the "wrong" XAddr of a camera that lists two.
UNREACHABLE = "169.254.7.7"
IFACE_ENV = "OXRTC_ONVIF_IFACE"


class NoInterface(RuntimeError):
    pass


def interface_address(wanted: str = "auto") -> str:
    """The IPv4 address discovery is pinned to: `wanted` itself, `OXRTC_ONVIF_IFACE`, or (auto) the Hyper-V one."""
    if wanted != "auto":
        return wanted
    if os.environ.get(IFACE_ENV):
        return os.environ[IFACE_ENV]
    for name, addresses in psutil.net_if_addrs().items():
        if "wsl" in name.lower() or "hyper-v" in name.lower():
            for a in addresses:
                if a.family == socket.AF_INET and not a.address.startswith("169.254."):
                    return a.address
    raise NoInterface(f"no Hyper-V interface found: set {IFACE_ENV} to the address discovery is pinned to")


def xaddrs(index: int, host: str, port: int, odd: bool) -> list[str]:
    """The XAddrs device `index` lists: one reachable address, or the odd ones above (`odd=False`: always one)."""
    path = "/onvif/device_service"
    good = f"http://{host}:{port}{path}"
    kind = index % 10 if odd else 0
    if kind == 2:
        return [good, f"http://{UNREACHABLE}:{port}{path}"]
    if kind == 5:
        return [f"http://{UNREACHABLE}:{port}{path}", good]
    if kind == 3:
        return [f"http://0.0.0.0:{port}{path}"]
    if kind == 4:
        return [f"http://[fe80::1%25eth0]:{port}{path}", good]
    return [good]


def expected(host: str, port: int) -> str:
    """`host:port` of the one address a correct client reaches the device at."""
    return f"{host}:{port}"


def probe_message(message_id: str, types: str = "dn:NetworkVideoTransmitter") -> bytes:
    """A WS-Discovery Probe as ONVIF clients send it (the bench's own prober and the tests use it)."""
    return (f'<?xml version="1.0" encoding="utf-8"?><e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" '
            f'xmlns:w="{ADDRESSING}" xmlns:d="{DISCOVERY}" xmlns:dn="http://www.onvif.org/ver10/network/wsdl">'
            f"<e:Header><w:MessageID>uuid:{message_id}</w:MessageID><w:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</w:To>"
            f"<w:Action>{DISCOVERY}/Probe</w:Action></e:Header><e:Body><d:Probe><d:Types>{types}</d:Types>"
            "<d:Scopes/></d:Probe></e:Body></e:Envelope>").encode()


def parse_probe(data: bytes) -> dict | None:
    """{message_id, types, scopes} of a Probe, or None for anything else (a Resolve, a Hello, noise)."""
    text = data.decode("utf-8", "replace")
    if not re.search(r"<(\w+:)?Probe[\s>/]", text) or "MessageID" not in text:
        return None
    msg = re.search(r"<(?:\w+:)?MessageID>([^<]+)<", text)
    types = re.search(r"<(?:\w+:)?Types[^>]*>([^<]*)<", text)
    scopes = re.search(r"<(?:\w+:)?Scopes[^>]*>([^<]*)<", text)
    return {"message_id": msg.group(1).strip() if msg else "",
            "types": (types.group(1).split() if types else []), "scopes": (scopes.group(1).split() if scopes else [])}


def matches(probe: dict, device) -> bool:
    """The default rule of WS-Discovery: every asked type is one of the device's, every asked scope a prefix of one of its."""
    local = {t.split(":")[-1] for t in probe["types"]}
    if local and not local <= {"NetworkVideoTransmitter", "Device"}:
        return False
    return all(any(item.lower().startswith(want.lower().rstrip("/")) for item in device.scopes()) for want in probe["scopes"])


def probe_matches(device, relates_to: str, urls: list[str], instance: int, number: int) -> bytes:
    scopes = " ".join(device.scopes())
    return (f'<?xml version="1.0" encoding="utf-8"?><s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" '
            f'xmlns:a="{ADDRESSING}" xmlns:d="{DISCOVERY}" xmlns:dn="http://www.onvif.org/ver10/network/wsdl" '
            'xmlns:tds="http://www.onvif.org/ver10/device/wsdl"><s:Header>'
            f"<a:MessageID>uuid:{secrets.token_hex(4)}-0000-4000-8000-{secrets.token_hex(6)}</a:MessageID>"
            f"<a:RelatesTo>{relates_to}</a:RelatesTo>"
            f"<a:To>{ADDRESSING}/role/anonymous</a:To><a:Action>{DISCOVERY}/ProbeMatches</a:Action>"
            f'<d:AppSequence InstanceId="{instance}" MessageNumber="{number}"/></s:Header><s:Body><d:ProbeMatches>'
            f"<d:ProbeMatch><a:EndpointReference><a:Address>{device.uuid}</a:Address></a:EndpointReference>"
            f"<d:Types>{TYPES}</d:Types><d:Scopes>{scopes}</d:Scopes><d:XAddrs>{' '.join(urls)}</d:XAddrs>"
            "<d:MetadataVersion>1</d:MetadataVersion></d:ProbeMatch></d:ProbeMatches></s:Body></s:Envelope>").encode()


class Responder:
    """Answers Probes for `devices` on the interface `iface` until stopped. Counts what it hears and what it answers."""

    def __init__(self, devices: list, iface: str, odd: bool = True, jitter_ms: float = 250.0, port: int = PORT):
        self.devices, self.iface, self.odd, self.jitter_ms, self.port = devices, iface, odd, jitter_ms, port
        self.sock: socket.socket | None = None
        self.thread: threading.Thread | None = None
        self.probes = self.answers = 0
        self._stop = threading.Event()
        self._instance = int(time.time())
        self._number = 0

    def urls(self, device) -> list[str]:
        return xaddrs(device.index, self.iface, device.port, self.odd)

    def start(self) -> "Responder":
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        sock.bind(("", self.port))
        membership = struct.pack("4s4s", socket.inet_aton(GROUP), socket.inet_aton(self.iface))
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, membership)
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(self.iface))
        sock.settimeout(0.2)
        self.sock = sock
        self.thread = threading.Thread(target=self._loop, daemon=True, name="onvif-wsd")
        self.thread.start()
        return self

    def stop(self) -> None:
        self._stop.set()
        if self.thread:
            self.thread.join(timeout=5)
        if self.sock:
            self.sock.close()

    def _loop(self) -> None:
        assert self.sock is not None
        while not self._stop.is_set():
            try:
                data, sender = self.sock.recvfrom(65535)
            except (TimeoutError, socket.timeout):
                continue
            except OSError:
                return
            probe = parse_probe(data)
            if probe is None:
                continue
            self.probes += 1
            for device in self.devices:
                if matches(probe, device):
                    delay = random.uniform(0, self.jitter_ms) / 1000
                    threading.Timer(delay, self._answer, args=(device, probe, sender)).start()

    def _answer(self, device, probe: dict, sender: tuple[str, int]) -> None:
        if self._stop.is_set() or self.sock is None:
            return
        self._number += 1
        message = probe_matches(device, probe["message_id"], self.urls(device), self._instance, self._number)
        try:
            self.sock.sendto(message, sender)
            self.answers += 1
        except OSError:
            pass
