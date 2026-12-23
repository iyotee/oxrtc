"""Real-client proof of the responder's Hello and Bye (F18 OVD2, D164).

Listens as the `WSDiscovery` 2.1.2 library does (on ONE interface only), with
the Hello and Bye callbacks of Home Assistant's own dependency, and prints
what it heard. Start this FIRST, then the responder with `hello` on, a few
seconds later (a Hello sent before the client joined is gone):

    python real_client_hello.py 172.26.112.1 10 &
    sleep 3; cargo run -p oxrtc-wsd --example respond -- 172.26.112.1 3 hello
"""
import ipaddress, socket, sys, time
import wsdiscovery.service as svc, wsdiscovery.threaded as th
from wsdiscovery.discovery import ThreadedWSDiscovery
iface = ipaddress.ip_address(sys.argv[1])
f = lambda v: [iface] if v in (2, socket.AF_INET) and iface.version == 4 else []
th._getNetworkAddrs = f; svc._getNetworkAddrs = f
heard=[]; byes=[]
wsd = ThreadedWSDiscovery(ttl=4)
wsd.setRemoteServiceHelloCallback(lambda s: heard.append((s.getEPR(), s.getXAddrs(), s.getMetadataVersion())))
wsd.setRemoteServiceByeCallback(lambda e: byes.append(e))
wsd.start()
time.sleep(float(sys.argv[2]))
for h in heard: print("HELLO-HEARD", h)
for b in byes: print("BYE-HEARD", b)
print(len(heard), "hello,", len(byes), "bye")
wsd.stop()
