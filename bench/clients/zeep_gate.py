"""The correctness gate's reader: onvif-zeep-async 4.3.0's strict deserializer on sampled answers (OV02).

Run with the interpreter that has `onvif-zeep-async` (OXRTC_ZEEP_PYTHON), never the bench's own:

    python zeep_gate.py <samples dir> [<media2.wsdl>]

Each sample is named `<service>__<Operation>.<n>.resp.xml` (clients/onvif_client.py); the service is device, media or media2.
A missing required element, an element out of its WSDL sequence or an unknown one is a failure: it is the reader Home
Assistant's ONVIF integration is built on. Media2's WSDL is ONVIF's own file (https://www.onvif.org/ver20/media/wsdl/media.wsdl);
without it the media2 samples are counted as skipped, never as read. The last line printed is the JSON verdict.
"""
import glob
import json
import os
import sys

import onvif
from lxml import etree
from zeep import Client
from zeep.settings import Settings

WSDL_DIR = os.path.join(os.path.dirname(onvif.__file__), "wsdl")
BINDINGS = {
    "device": ("devicemgmt.wsdl", "{http://www.onvif.org/ver10/device/wsdl}DeviceBinding"),
    "media": ("media.wsdl", "{http://www.onvif.org/ver10/media/wsdl}MediaBinding"),
    "media2": (None, "{http://www.onvif.org/ver20/media/wsdl}Media2Binding"),
}


def main(directory, media2_wsdl):
    bindings = {}

    def binding(name):  # built on first use: Media2's WSDL is fetched, and only when a sample needs it
        if name not in bindings:
            wsdl, qname = BINDINGS[name]
            path = media2_wsdl if name == "media2" else os.path.join(WSDL_DIR, wsdl)
            bindings[name] = Client(path, settings=Settings(strict=True)).wsdl.bindings[qname] if path else None
        return bindings[name]

    checked = failed = skipped = 0
    failures = []
    for path in sorted(glob.glob(os.path.join(directory, "*.resp.xml"))):
        service, rest = os.path.basename(path).split("__", 1)
        operation = rest.split(".", 1)[0]
        if service not in BINDINGS or binding(service) is None:
            skipped += 1
            continue
        checked += 1
        try:
            binding(service).get(operation).output.deserialize(etree.parse(path).getroot())
        except Exception as exc:  # noqa: BLE001 - the verdict is the point
            failed += 1
            failures.append(f"{service}.{operation}: {type(exc).__name__}: {str(exc)[:160]}")
    print(json.dumps({"checked": checked, "failed": failed, "skipped": skipped, "failures": failures[:10]}))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else None))
