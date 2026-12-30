"""Writes the PTZ, imaging and events requests Home Assistant 2026.11.3's ONVIF
integration makes, serialized by onvif-zeep-async 4.3.0's own WSDL-driven
library (F18 OVA5): the arguments are the ones of its device.py
(`async_perform_ptz`, `async_run_aux_command`, `async_set_imaging_settings`,
`GetPresets`) and event_manager.py (pull point), so the messages are what a
device will really receive. `tests/zeep_requests.rs` reads them.

    python make_ha_requests.py <output dir>
"""
import datetime as dt
import os
import sys

import onvif
from lxml import etree
from zeep import Client
from zeep.settings import Settings

WSDL = os.path.join(os.path.dirname(onvif.__file__), "wsdl")
EVENTS = "{http://www.onvif.org/ver10/events/wsdl}"
SERVICES = {
    "ptz": ("ptz.wsdl", "{http://www.onvif.org/ver20/ptz/wsdl}PTZBinding"),
    "imaging": ("imaging.wsdl", "{http://www.onvif.org/ver20/imaging/wsdl}ImagingBinding"),
    "events": ("events.wsdl", EVENTS + "EventBinding"),
    "pullpoint": ("events.wsdl", EVENTS + "PullPointSubscriptionBinding"),
    "subscription": ("events.wsdl", EVENTS + "SubscriptionManagerBinding"),
}
PAIR = {"PanTilt": {"x": 0.5, "y": -0.5}, "Zoom": {"x": 0.25}}
SPEED = {"PanTilt": {"x": 0.5, "y": 0.5}, "Zoom": {"x": 0.5}}
CALLS = [
    ("ptz", "ContinuousMove", {"ProfileToken": "p1", "Velocity": PAIR}),
    ("ptz", "Stop", {"ProfileToken": "p1", "PanTilt": True, "Zoom": False}),
    ("ptz", "RelativeMove", {"ProfileToken": "p1", "Translation": PAIR, "Speed": SPEED}),
    ("ptz", "AbsoluteMove", {"ProfileToken": "p1", "Position": PAIR, "Speed": SPEED}),
    ("ptz", "GotoPreset", {"ProfileToken": "p1", "PresetToken": "2", "Speed": SPEED}),
    ("ptz", "GetPresets", {"ProfileToken": "p1"}),
    ("ptz", "SendAuxiliaryCommand", {"ProfileToken": "p1", "AuxiliaryData": "tt:Wiper|On"}),
    ("imaging", "SetImagingSettings", {"VideoSourceToken": "v1", "ImagingSettings": {"IrCutFilter": "ON"}}),
    (
        "imaging",
        "SetImagingSettings_levels",
        {
            "VideoSourceToken": "v1",
            "ImagingSettings": {"Brightness": 55.0, "Focus": {"AutoFocusMode": "AUTO"}},
            "ForcePersistence": True,
        },
    ),
    ("events", "CreatePullPointSubscription", {"InitialTerminationTime": "PT600S"}),
    ("pullpoint", "PullMessages", {"Timeout": dt.timedelta(seconds=60), "MessageLimit": 100}),
    ("pullpoint", "SetSynchronizationPoint", {}),
    ("subscription", "Renew", {"TerminationTime": "PT600S"}),
    ("subscription", "Unsubscribe", {}),
]


def main(directory):
    os.makedirs(directory, exist_ok=True)
    clients = {}
    for service, (wsdl, binding) in SERVICES.items():
        client = Client(os.path.join(WSDL, wsdl), settings=Settings(strict=True))
        clients[service] = (client, client.create_service(binding, "http://device.invalid/onvif"))
    for service, label, arguments in CALLS:
        client, proxy = clients[service]
        envelope = client.create_message(proxy, label.split("_")[0], **arguments)
        name = f"{service}__{label}.xml"
        with open(os.path.join(directory, name), "wb") as out:
            out.write(etree.tostring(envelope, pretty_print=True))
        print("wrote", name)


if __name__ == "__main__":
    main(sys.argv[1])
