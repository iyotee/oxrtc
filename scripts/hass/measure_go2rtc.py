"""HASRIG1 measurements 1 to 4: what go2rtc 1.9.15 does with a Home Assistant of today. Needs the rig up (start.sh).

    python scripts/hass/measure_go2rtc.py [--out <file.json>]

It starts a go2rtc 1.9.15 of its own (a free port, its config in the rig's work folder) whose `hass.config` is a COPY of
the rig's real .storage with two made-up entries added (a generic camera whose stream_source holds a password and a
HomeKit entry with a private key: nothing comes from a real device), then measures:

  1  hass://<rig>?entity_id=camera.probe (a native WebRTC camera) and camera.cam1 (a generic RTSP camera) and a missing
     entity: the stream's error, the time to fail, the answer Home Assistant gave (its log);
  2  GET /api/hass: what `location` echoes;
  3  GET /api/streams after the dials: whether the long-lived token is in it;
  4  the RTSPtoWeb shim's routes (GET /streams, /static, /stream/<id>/info, POST .../add, .../delete, .../edit, POST /stream).

Every figure is printed and written to the JSON file; the token is searched for, never printed.
"""

from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

import rig
import yaml
from common import Child, binary, free_port, wait_until

SECRET_PASSWORD = "s3cret-made-up"
SECRET_KEY = "ab" * 32


def fetch(url: str, method: str = "GET", body: bytes | None = None, headers: dict | None = None, timeout: float = 20) -> dict:
    request = urllib.request.Request(url, data=body, method=method, headers=headers or {})  # noqa: S310 - loopback
    started = time.monotonic()
    try:
        with urllib.request.urlopen(request, timeout=timeout) as reply:  # noqa: S310
            return {"status": reply.status, "body": reply.read().decode("utf-8", "replace")[:600], "ms": round((time.monotonic() - started) * 1000)}
    except urllib.error.HTTPError as err:
        return {"status": err.code, "body": err.read().decode("utf-8", "replace")[:600], "ms": round((time.monotonic() - started) * 1000)}
    except OSError as err:
        return {"status": None, "error": f"{type(err).__name__}: {str(err)[:120]}", "ms": round((time.monotonic() - started) * 1000)}


def _secs(stamp: str) -> float:
    hours, minutes, seconds = stamp.split(":")
    return int(hours) * 3600 + int(minutes) * 60 + float(seconds)


def storage_copy(work: Path) -> Path:
    """The rig's .storage with two made-up entries added; the folder go2rtc's `hass.config` points at."""
    target = work / "g2-hass-config"
    shutil.rmtree(target, ignore_errors=True)
    (target / ".storage").mkdir(parents=True)
    raw = rig.wsl("cat /root/hass-lane/ha-config/.storage/core.config_entries")
    data = json.loads(raw)
    data["data"]["entries"] += [
        {"domain": "generic", "title": "made-up-with-password", "data": {}, "options": {"stream_source": f"rtsp://admin:{SECRET_PASSWORD}@192.0.2.10:554/h264"}},
        {"domain": "homekit_controller", "title": "made-up-homekit", "options": {},
         "data": {"iOSPairingId": "11:22:33:44:55:66", "iOSDeviceLTSK": SECRET_KEY, "iOSDeviceLTPK": "cd" * 32,
                  "AccessoryPairingID": "AA:BB:CC:DD:EE:FF", "AccessoryLTPK": "ef" * 32, "AccessoryIP": "192.0.2.20", "AccessoryPort": 55000}},
    ]
    (target / ".storage" / "core.config_entries").write_text(json.dumps(data), encoding="utf-8")
    return target


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", default=str(rig.WORK / "measure-go2rtc.json"))
    args = parser.parse_args()
    state = json.loads(rig.STATE.read_text(encoding="utf-8"))
    token = json.loads(rig.TOKEN.read_text(encoding="utf-8"))["long_lived"]
    api, rtsp = free_port(), free_port()
    base = f"hass://127.0.0.1:{state['ha_port']}?token={token}&entity_id="
    config = {
        "api": {"listen": f"127.0.0.1:{api}"}, "rtsp": {"listen": f"127.0.0.1:{rtsp}"}, "webrtc": {"listen": f"127.0.0.1:{rig.free_pair()}"},
        "srtp": {"listen": ""}, "log": {"level": "debug"}, "hass": {"config": str(storage_copy(rig.WORK))},
        "streams": {"ha_probe": base + "camera.probe", "ha_cam1": base + "camera.127_0_0_1", "ha_missing": base + "camera.nothere"},
    }
    path = rig.WORK / "g2-reference.yaml"
    path.write_text(yaml.safe_dump(config), encoding="utf-8")
    log = rig.WORK / "g2-reference.log"
    child = Child("g2-reference", [binary("go2rtc"), "-config", str(path)], log, cwd=rig.WORK).start()
    result: dict = {"go2rtc": subprocess.run([binary("go2rtc"), "-v"], capture_output=True, text=True, check=False).stdout.strip()[:80]}
    try:
        assert wait_until(lambda: rig.http_ok(f"http://127.0.0.1:{api}/api"), 15), "go2rtc did not start"
        # go2rtc opens its API and RTSP listeners BEFORE its hass module registers the scheme: a dial in between fails with
        # "unsupported scheme" (seen on 2026-12-14). The module is up when /api/hass answers.
        assert wait_until(lambda: fetch(f"http://127.0.0.1:{api}/api/hass")["status"] == 200, 15), "go2rtc's hass module did not load"
        ffprobe = binary("ffprobe")
        dials = {}
        for name in ("ha_probe", "ha_cam1", "ha_missing"):
            started = time.monotonic()
            probe = subprocess.run([ffprobe, "-v", "error", "-rw_timeout", "15000000", "-show_entries", "stream=codec_name", "-of", "csv=p=0",
                                    f"rtsp://127.0.0.1:{rtsp}/{name}"], capture_output=True, text=True, timeout=40, check=False)
            dials[name] = {"ffprobe_exit": probe.returncode, "ffprobe_out": (probe.stdout + probe.stderr).strip()[:200],
                           "seconds": round(time.monotonic() - started, 2)}
        result["1_dials"] = dials
        info = fetch(f"http://127.0.0.1:{api}/api/streams")
        result["3_streams_has_token"] = token in info["body"] or token in json.dumps(fetch(f"http://127.0.0.1:{api}/api/streams?src=ha_probe"))
        result["3_streams_excerpt"] = info["body"].replace(token, "<token>")[:400]
        listing = fetch(f"http://127.0.0.1:{api}/api/hass")
        body = listing["body"]
        result["2_hass"] = {"status": listing["status"], "echoes_password": SECRET_PASSWORD in body, "echoes_homekit_key": SECRET_KEY in body,
                            "excerpt": body.replace(SECRET_PASSWORD, "<pw>").replace(SECRET_KEY, "<key>")[:500]}
        url = f"http://127.0.0.1:{api}"
        shim = {}
        add = json.dumps({"name": "shim1", "channels": {"0": {"url": f"rtsp://127.0.0.1:{state['camera_rtsp_port']}/cam1_main"}}}).encode()
        for label, args_ in (("GET /static", ("/static",)), ("GET /streams", ("/streams",)), ("POST /stream/shim1/add", ("/stream/shim1/add", "POST", add)),
                             ("GET /stream/shim1/info", ("/stream/shim1/info",)), ("POST /stream/shim1/edit", ("/stream/shim1/edit", "POST", add)),
                             ("POST /stream/shim1/delete", ("/stream/shim1/delete", "POST", b"")),
                             ("POST /stream (RTSPtoWebRTC)", ("/stream", "POST", b"url=rtsp%3A%2F%2F127.0.0.1%3A1%2Fx&sdp64=AAAA",
                                                              {"Content-Type": "application/x-www-form-urlencoded"})),
                             ("POST /stream/ (the 307's target)", ("/stream/", "POST", b"url=rtsp%3A%2F%2F127.0.0.1%3A1%2Fx&sdp64=AAAA",
                                                                   {"Content-Type": "application/x-www-form-urlencoded"}))):
            shim[label] = fetch(url + args_[0], *args_[1:])
        result["4_shim"] = shim
    finally:
        child.stop()
    lines = log.read_text(encoding="utf-8", errors="replace").splitlines() if log.exists() else []
    result["1_go2rtc_log"] = [line.replace(token, "<token>")[:240] for line in lines if "hass" in line.lower() or "ha_" in line][:25]
    stamps: dict[str, dict] = {}
    for line in lines:
        for kind, key in (("new consumer", "start"), ("error=", "fail")):
            if kind in line and "stream=" in line:
                stamps.setdefault(line.rsplit("stream=", 1)[1].strip(), {})[key] = line.split()[0]
    result["1_time_to_fail_ms"] = {name: round((_secs(v["fail"]) - _secs(v["start"])) * 1000) for name, v in stamps.items() if len(v) == 2}
    result["1_ha_log"] = [line[:240] for line in rig.wsl("grep -i -E 'web_rtc_offer|unknown_command|Unknown command|camera/' /root/hass-lane/ha.log | tail -8", check=False).splitlines()]
    Path(args.out).write_text(json.dumps(result, indent=1), encoding="utf-8")
    print(json.dumps(result, indent=1))


if __name__ == "__main__":
    sys.exit(main())
