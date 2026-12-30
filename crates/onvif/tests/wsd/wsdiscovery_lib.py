"""The real-path proof of OVA4: WSDiscovery 2.1.2, the library Home Assistant's
ONVIF config flow searches with (`ThreadedWSDiscovery.searchServices`), against
`oxrtc_onvif::wsd`.

    python wsdiscovery_lib.py make  <fixtures dir>   the library writes the six messages
                                                     and the match vectors the Rust tests read
    python wsdiscovery_lib.py check <seeds dir>      the library reads what oxrtc writes
                                                     (every built_v10_*.xml seed)

`pip install WSDiscovery==2.1.2` (it brings click and ifaddr). Never run on
the network: nothing here opens a socket.
"""

import sys
from pathlib import Path

from wsdiscovery.actions.bye import constructBye
from wsdiscovery.actions.hello import constructHello
from wsdiscovery.actions.probe import constructProbe
from wsdiscovery.actions.probematch import constructProbeMatch
from wsdiscovery.actions.resolve import constructResolve
from wsdiscovery.actions.resolvematch import constructResolveMatch
from wsdiscovery.message import createSOAPMessage, parseSOAPMessage
from wsdiscovery.qname import QName
from wsdiscovery.scope import Scope
from wsdiscovery.service import Service
from wsdiscovery.util import matchScope

NS_DN = "http://www.onvif.org/ver10/network/wsdl"
NS_TDS = "http://www.onvif.org/ver10/device/wsdl"
EPR = "urn:uuid:2419d68a-2dd2-21b2-a205-c056e3aabbcc"
SCOPES = [
    "onvif://www.onvif.org/type/video_encoder",
    "onvif://www.onvif.org/name/Front%20Door",
    "onvif://www.onvif.org/hardware/IPC-1",
    "onvif://www.onvif.org/Profile/S",
]
XADDRS = ["http://192.168.1.64/onvif/device_service", "http://[fe80::1%25eth0]:80/onvif/device_service"]
STRCMP0 = "http://schemas.xmlsoap.org/ws/2005/04/discovery/strcmp0"


def service():
    types = [QName(NS_DN, "NetworkVideoTransmitter", "dn"), QName(NS_TDS, "Device", "tds")]
    svc = Service(types, [Scope(s) for s in SCOPES], list(XADDRS), EPR, 1700000000)
    svc.setMetadataVersion(7)
    return svc


def make(out: Path) -> None:
    out.mkdir(parents=True, exist_ok=True)
    svc = service()
    request = constructProbe(
        [QName(NS_DN, "NetworkVideoTransmitter", "dn")],
        [Scope("onvif://www.onvif.org/Profile", STRCMP0)],
    )
    messages = {
        "probe_types_scopes": request,
        "probe_empty": constructProbe([], []),
        "hello": constructHello(svc),
        "bye": constructBye(svc),
        "resolve": constructResolve(EPR),
        "probematches": constructProbeMatch([svc, svc], request.getMessageId()),
        "resolvematches": constructResolveMatch(svc, request.getMessageId()),
    }
    for name, env in messages.items():
        (out / f"{name}.xml").write_text(createSOAPMessage(env), encoding="utf-8", newline="\n")
    # Match vectors: by | probe scope | target scope | library | library with both lower-cased.
    probes = [
        "onvif://www.onvif.org", "onvif://www.onvif.org/", "onvif://www.onvif.org/name", "onvif://www.onvif.org/name/",
        "onvif://www.onvif.org/name/Front%20Door", "onvif://www.onvif.org/name/Front", "onvif://www.onvif.org/Profile",
        "onvif://www.onvif.org/Profile/S", "onvif://www.onvif.org/profile/s", "onvif://www.onvif.org/Prof",
        "ONVIF://WWW.ONVIF.ORG/name", "onvif://other.org/name", "http://www.onvif.org/name", "http://h/a/b", "http://h/a/bc",
    ]
    targets = SCOPES + ["http://h/a/b/c", "http://h/a/b", "http://h/a/b/", "onvif://www.onvif.org/Profile/Streaming"]
    lines = []
    for by_name, by in (("default", ""), ("strcmp0", STRCMP0)):
        for p in probes:
            for t in targets:
                lib = matchScope(p, t, by)
                folded = matchScope(p.lower(), t.lower(), by)
                lines.append(f"{by_name}|{p}|{t}|{int(lib)}|{int(folded)}")
    (out / "match_vectors.txt").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {len(messages)} messages and {len(lines)} match vectors to {out}")


def full(q):
    return "{" + q.getNamespace() + "}" + q.getLocalname()


def check(seeds: Path) -> int:
    failures = []
    files = sorted(seeds.glob("built_v10_*.xml"))
    for path in files:
        env = parseSOAPMessage(path.read_bytes(), "oxrtc")
        name = path.stem
        if env is None:
            failures.append(f"{name}: the library did not read it")
            continue
        wanted_action = {
            "probe": "Probe", "hello": "Hello", "bye": "Bye", "resolve": "Resolve",
            "probematches": "ProbeMatches", "resolvematches": "ResolveMatches",
        }[name.removeprefix("built_v10_")]
        if not env.getAction().endswith("/" + wanted_action):
            failures.append(f"{name}: action {env.getAction()}")
        if not env.getMessageId().startswith("urn:uuid:"):
            failures.append(f"{name}: message id {env.getMessageId()}")
        if wanted_action == "Probe":
            if [full(t) for t in env.getTypes()] != ["{" + NS_DN + "}NetworkVideoTransmitter"]:
                failures.append(f"{name}: types {env.getTypes()}")
            if [s.getValue() for s in env.getScopes()] != ["onvif://www.onvif.org/Profile", "ldap:///o=Acme"]:
                failures.append(f"{name}: scopes {env.getScopes()}")
            if not all(s.getMatchBy().endswith("/ldap") for s in env.getScopes()):
                failures.append(f"{name}: MatchBy {[s.getMatchBy() for s in env.getScopes()]}")
            continue
        if wanted_action == "Resolve":
            if env.getEPR() != EPR:
                failures.append(f"{name}: epr {env.getEPR()}")
            continue
        if wanted_action in ("Hello", "Bye"):
            matches = [env]
        else:
            matches = env.getProbeResolveMatches()
            if env.getRelatesTo() != "urn:uuid:01010101-0101-4101-8101-010101010101":
                failures.append(f"{name}: relates to {env.getRelatesTo()}")
            if len(matches) != (2 if wanted_action == "ProbeMatches" else 1):
                failures.append(f"{name}: {len(matches)} matches")
        for m in matches:
            if m.getEPR() != EPR:
                failures.append(f"{name}: epr {m.getEPR()}")
            if wanted_action != "Bye":
                if [full(t) for t in m.getTypes()] != ["{" + NS_DN + "}NetworkVideoTransmitter", "{" + NS_TDS + "}Device"]:
                    failures.append(f"{name}: types {[full(t) for t in m.getTypes()]}")
                if [s.getValue() for s in m.getScopes()] != [s.replace("%20", " ") for s in SCOPES]:
                    failures.append(f"{name}: scopes {[s.getValue() for s in m.getScopes()]}")
                if list(m.getXAddrs()) != XADDRS:
                    failures.append(f"{name}: xaddrs {m.getXAddrs()}")
                if str(m.getMetadataVersion()) != "7":
                    failures.append(f"{name}: metadata version {m.getMetadataVersion()}")
        if wanted_action != "Probe" and env.getInstanceId() != "1700000000":
            failures.append(f"{name}: instance id {env.getInstanceId()}")
    for f in failures:
        print("FAIL", f)
    print(f"{len(files)} files read by WSDiscovery 2.1.2, {len(failures)} failures")
    return 1 if failures or not files else 0


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in ("make", "check"):
        sys.exit(__doc__)
    path = Path(sys.argv[2])
    if sys.argv[1] == "make":
        make(path)
    else:
        sys.exit(check(path))
