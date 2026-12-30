"""Reads every file of tests/fixtures/oxrtc_built/ with onvif-zeep-async 4.3.0's
own WSDL-driven deserializer, the reader Home Assistant's ONVIF integration is
built on (F18 OVA3). Strict: a missing required element, an element out of its
WSDL sequence or one the schema does not know is an error.

    python check_with_zeep.py <fixtures dir> <media2.wsdl>

`media2.wsdl` is ONVIF's own file, https://www.onvif.org/ver20/media/wsdl/media.wsdl
(onvif-zeep-async ships Device and Media only); it is not kept in this repository.
Run once with the kept fixtures; CI needs no Python (the Rust test
`built_fixtures` pins the fixtures to the builders).
"""
import glob
import os
import sys

import onvif
from lxml import etree
from zeep import Client
from zeep.settings import Settings

WSDL_DIR = os.path.join(os.path.dirname(onvif.__file__), "wsdl")
EVENTS = "{http://www.onvif.org/ver10/events/wsdl}"
SERVICES = {
    "device": (os.path.join(WSDL_DIR, "devicemgmt.wsdl"), "{http://www.onvif.org/ver10/device/wsdl}DeviceBinding"),
    "media": (os.path.join(WSDL_DIR, "media.wsdl"), "{http://www.onvif.org/ver10/media/wsdl}MediaBinding"),
    "media2": (sys.argv[2], "{http://www.onvif.org/ver20/media/wsdl}Media2Binding"),
    "ptz": (os.path.join(WSDL_DIR, "ptz.wsdl"), "{http://www.onvif.org/ver20/ptz/wsdl}PTZBinding"),
    "imaging": (os.path.join(WSDL_DIR, "imaging.wsdl"), "{http://www.onvif.org/ver20/imaging/wsdl}ImagingBinding"),
    "events": (os.path.join(WSDL_DIR, "events.wsdl"), EVENTS + "EventBinding"),
    "pullpoint": (os.path.join(WSDL_DIR, "events.wsdl"), EVENTS + "PullPointSubscriptionBinding"),
    "subscription": (os.path.join(WSDL_DIR, "events.wsdl"), EVENTS + "SubscriptionManagerBinding"),
    "producer": (os.path.join(WSDL_DIR, "events.wsdl"), EVENTS + "NotificationProducerBinding"),
    "consumer": (os.path.join(WSDL_DIR, "events.wsdl"), EVENTS + "NotificationConsumerBinding"),
}


def main(directory):
    bindings = {}
    for name, (wsdl, binding) in SERVICES.items():
        client = Client(wsdl, settings=Settings(strict=True))
        bindings[name] = client.wsdl.bindings[binding]
    failures = 0
    files = sorted(glob.glob(os.path.join(directory, "*.xml")))
    for path in files:
        base = os.path.basename(path)[:-4]
        stem, kind = base.rsplit(".", 1)
        service, op_name = stem.split("__", 1)
        operation = bindings[service].get(op_name)
        message = operation.input if kind == "req" else operation.output
        if message is None:  # a one-way operation (Notify) has no answer
            print("skip ", base)
            continue
        try:
            envelope = etree.parse(path).getroot()
            message.deserialize(envelope)
            print("ok   ", base)
        except Exception as exc:  # noqa: BLE001 - the report is the point
            failures += 1
            print("FAIL ", base, "->", type(exc).__name__, str(exc)[:300])
    print(f"{len(files) - failures} ok, {failures} failed, {len(files)} files")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
