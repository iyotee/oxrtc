"""HASRIG1 measurement 6: MediaMTX 1.21.3 has no Home Assistant, hass or RTSPtoWeb route.

    python scripts/hass/measure_mediamtx.py

It starts MediaMTX 1.21.3 with its control API on a free port (every other listener off or on a free port, the MoQ one
off: it would open :8892), asks the routes go2rtc 1.9.15 and Home Assistant's integrations use (the RTSPtoWeb
protocol's /streams, /static, /stream/<id>/add, /stream, go2rtc's /api/hass, /api/streams, /api/webrtc) and a few names
a Home Assistant route could have under /v3, and counts the routes of its API (from its source, refs/mediamtx):
what it answers is printed as one JSON object.
"""

from __future__ import annotations

import json
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

import rig
import yaml
from common import Child, binary, free_port, wait_until

SOURCE = Path(__file__).resolve().parents[3].parent / "refs" / "mediamtx" / "internal" / "api"
ROUTES = ("/streams", "/static", "/stream/x/add", "/stream", "/api/hass", "/api/streams", "/api/webrtc?src=x",
          "/v3/hass", "/v3/homeassistant", "/v3/rtsptoweb", "/v3/config/global/get", "/v3/paths/list", "/v3/info")


def status(url: str, method: str = "GET") -> int | str:
    request = urllib.request.Request(url, data=b"" if method == "POST" else None, method=method)  # noqa: S310 - loopback
    try:
        with urllib.request.urlopen(request, timeout=10) as reply:  # noqa: S310
            return reply.status
    except urllib.error.HTTPError as err:
        return err.code
    except OSError as err:
        return type(err).__name__


def main() -> None:
    ports = {name: free_port() for name in ("api", "rtsp", "rtp", "rtcp", "webrtc", "hls")}
    config = {
        "api": True, "apiAddress": f"127.0.0.1:{ports['api']}", "rtspAddress": f"127.0.0.1:{ports['rtsp']}",
        "rtpAddress": f"127.0.0.1:{ports['rtp']}", "rtcpAddress": f"127.0.0.1:{ports['rtcp']}", "rtmp": False, "srt": False, "moq": False,
        "hls": False, "webrtcAddress": f"127.0.0.1:{ports['webrtc']}", "webrtcLocalUDPAddress": f"127.0.0.1:{rig.free_pair()}",
        "webrtcLocalTCPAddress": "", "rtspTransports": ["tcp"], "logLevel": "info",
        "authInternalUsers": [{"user": "any", "ips": ["127.0.0.1"], "permissions": [{"action": "api"}, {"action": "read"}]}],
        "paths": {"all_others": None},
    }
    rig.WORK.mkdir(parents=True, exist_ok=True)
    path = rig.WORK / "mediamtx.yml"
    path.write_text(yaml.safe_dump(config), encoding="utf-8")
    child = Child("mediamtx", [binary("mediamtx"), str(path)], rig.WORK / "mediamtx.log", cwd=rig.WORK).start()
    out: dict = {}
    try:
        if not wait_until(lambda: status(f"http://127.0.0.1:{ports['api']}/v3/info") == 200, 15):
            sys.exit("MediaMTX did not start: " + child.tail())
        base = f"http://127.0.0.1:{ports['api']}"
        out["statuses_on_the_api_port"] = {route: status(base + route) for route in ROUTES}
        out["post_stream_add"] = status(base + "/stream/x/add", "POST")
        out["version"] = json.loads(urllib.request.urlopen(base + "/v3/info", timeout=5).read())["version"]  # noqa: S310
    finally:
        child.stop()
    routes = set()
    for source in SOURCE.glob("*.go"):
        if not source.name.endswith("_test.go"):
            routes.update(re.findall(r'(?:GET|POST|PATCH|DELETE)\("(/[^"]*)"', source.read_text(encoding="utf-8")))
    out["api_routes_in_source"] = len(routes)
    out["routes_naming_hass_or_rtsptoweb"] = sorted(r for r in routes if re.search(r"hass|home|rtsptoweb", r, re.I))
    print(json.dumps(out, indent=1))
    (rig.WORK / "measure-mediamtx.json").write_text(json.dumps(out, indent=1), encoding="utf-8")


if __name__ == "__main__":
    main()
