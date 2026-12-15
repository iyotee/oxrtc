"""HASRIG1 measurement 7: the real conversations of Home Assistant, recorded as fixtures for HASAPI1 to 5.

    python scripts/hass/record_fixtures.py [--out crates/hass/tests/fixtures]

With the rig up, each conversation below is sent through wsl/ha_ws.py to the REAL Home Assistant and written as
`real_<name>.json` with every token replaced (ha_ws.py's docstring says how). Afterwards the output is scanned for the
long-lived token, the entity access tokens the rig's states show and any `?token=` value: a hit stops the run before
anything is copied. The offer is offer.sdp: the shape of a browser's (video H.264, audio, a data channel), fixed.
"""

from __future__ import annotations

import argparse
import json
import re
import shutil
import sys
from pathlib import Path

import rig

HERE = Path(__file__).resolve().parent
# git may check the file out with LF endings (core.autocrlf): an SDP is CRLF on the wire.
OFFER = (HERE / "offer.sdp").read_text(encoding="utf-8").replace("\r\n", "\n").replace("\n", "\r\n")
LOOKUPS = ("camera.cam1", "camera.probe", "camera.cam2", "camera.nothere")


def conversations() -> dict[str, list[dict]]:
    capabilities = [{"name": f"capabilities {e}", "send": {"type": "camera/capabilities", "entity_id": e}, "wait": 1} for e in LOOKUPS]
    config = [{"name": f"get_client_config {e}", "send": {"type": "camera/webrtc/get_client_config", "entity_id": e}, "wait": 1} for e in LOOKUPS]
    offer = lambda e, wait: {"name": f"offer {e}", "send": {"type": "camera/webrtc/offer", "entity_id": e, "offer": OFFER}, "wait": wait}  # noqa: E731
    candidate = {"type": "camera/webrtc/candidate", "entity_id": "camera.probe", "session_id": "{session_id}",
                 "candidate": {"candidate": "candidate:1 1 udp 2113937151 192.0.2.1 54321 typ host generation 0", "sdpMid": "0", "sdpMLineIndex": 0}}
    return {
        "capabilities": capabilities,
        "client_config": config,
        "offer_native": [
            offer("camera.probe", 4),
            {"name": "candidate camera.probe", "send": candidate, "wait": 1},
            offer("camera.nothere", 1),
            {"name": "offer unknown entity, a bad body", "send": {"type": "camera/webrtc/offer", "entity_id": "camera.probe", "offer": 7}, "wait": 1},
        ],
        "offer_provider": [offer("camera.cam1", 6)],
        "camera_stream": [
            {"name": "camera/stream hls cam1", "send": {"type": "camera/stream", "entity_id": "camera.cam1", "format": "hls"}, "wait": 3},
            {"name": "camera/stream cam2", "send": {"type": "camera/stream", "entity_id": "camera.cam2", "format": "hls"}, "wait": 3},
            {"name": "camera/stream missing", "send": {"type": "camera/stream", "entity_id": "camera.nothere", "format": "hls"}, "wait": 1},
        ],
        "subscribe_entities": [
            {"name": "subscribe_entities cameras", "send": {"type": "subscribe_entities", "include": {"domains": ["camera"]}}, "wait": 2},
            {"name": "subscribe_entities one entity", "send": {"type": "subscribe_entities", "entity_ids": ["camera.cam1"]}, "wait": 2},
            {"name": "missing entity in a subscription", "send": {"type": "subscribe_entities", "entity_ids": ["camera.nothere"]}, "wait": 2},
        ],
    }


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", default=str(HERE.parents[1] / "crates" / "hass" / "tests" / "fixtures"))
    args = parser.parse_args()
    work = rig.WORK / "fixtures"
    work.mkdir(parents=True, exist_ok=True)
    token = json.loads(rig.TOKEN.read_text(encoding="utf-8"))["long_lived"]
    for name, steps in conversations().items():
        script = work / f"script_{name}.json"
        script.write_text(json.dumps(steps), encoding="utf-8")
        print(name, end=" ")
        rig.wsl_run(argparse.Namespace(tool="ha_ws.py", rest=[str(script), str(work / f"real_{name}.json")], entity="camera.cam1"))
    leaks = []
    secrets_seen = {token}
    for path in work.glob("real_*.json"):
        text = path.read_text(encoding="utf-8")
        secrets_seen |= set(re.findall(r"token=([0-9a-f]{20,})", text))
        if any(s in text for s in secrets_seen if s) or re.search(r"[?&]token=(?!<)", text):
            leaks.append(path.name)
    if leaks:
        sys.exit(f"a secret is still in {leaks}: nothing copied")
    Path(args.out).mkdir(parents=True, exist_ok=True)
    for path in sorted(work.glob("real_*.json")):
        shutil.copyfile(path, Path(args.out) / path.name)
        print("copied", path.name, path.stat().st_size, "bytes")


if __name__ == "__main__":
    main()
