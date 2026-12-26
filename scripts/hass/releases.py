"""HASRIG1 measurement 5: which Home Assistant releases still ship rtsp_to_webrtc and speak camera/web_rtc_offer.

    python scripts/hass/releases.py --list                      the last patch of each month with its upload date
    python scripts/hass/releases.py 2024.10.4 2025.6.3 ...     download each wheel, read it, delete it

For each version: the wheel from PyPI (its sha256 checked against PyPI's own JSON), the components list (is
`rtsp_to_webrtc` there), and in components/camera/__init__.py and webrtc.py the three commands that matter:
`camera/web_rtc_offer` (the legacy one go2rtc 1.9.15 sends), `camera/webrtc/offer` (the current one) and
`frontend_stream_type` (singular: the state attribute go2rtc 1.9.15 reads to find the cameras). The wheel is read in memory from a
temporary file in the system temp folder and removed at once.
"""

from __future__ import annotations

import hashlib
import json
import re
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

INDEX = "https://pypi.org/pypi/homeassistant/json"


def releases() -> dict[str, list[dict]]:
    with urllib.request.urlopen(INDEX, timeout=60) as reply:  # noqa: S310 - the package index
        return json.load(reply)["releases"]


def last_patches(index: dict[str, list[dict]]) -> list[tuple[str, str]]:
    best: dict[str, tuple[tuple[int, ...], str, str]] = {}
    for version, files in index.items():
        if not re.fullmatch(r"\d{4}\.\d{1,2}\.\d+", version) or not files:
            continue
        key = tuple(int(part) for part in version.split("."))
        month = f"{key[0]}.{key[1]}"
        if month not in best or key > best[month][0]:
            best[month] = (key, version, files[0]["upload_time"][:10])
    return [(v, d) for _, v, d in sorted(best.values())]


def inspect(version: str, index: dict[str, list[dict]]) -> dict:
    wheel = next(f for f in index[version] if f["filename"].endswith(".whl"))
    with tempfile.TemporaryDirectory(prefix="ha-wheel-") as folder:
        path = Path(folder) / wheel["filename"]
        with urllib.request.urlopen(wheel["url"], timeout=300) as reply, path.open("wb") as out:  # noqa: S310
            digest = hashlib.sha256()
            while chunk := reply.read(1 << 20):
                digest.update(chunk)
                out.write(chunk)
        if digest.hexdigest() != wheel["digests"]["sha256"]:
            raise RuntimeError(f"{version}: the wheel's sha256 differs from the index's")
        with zipfile.ZipFile(path) as archive:
            names = archive.namelist()
            components = sorted({n.split("/")[2] for n in names if n.startswith("homeassistant/components/") and n.count("/") >= 3})
            camera = "".join(
                archive.read(n).decode("utf-8", "replace") for n in names
                if n.startswith("homeassistant/components/camera/") and n.endswith(".py")
            )
    return {
        "version": version,
        "uploaded": wheel["upload_time"][:10],
        "components": len(components),
        "rtsp_to_webrtc": "rtsp_to_webrtc" in components,
        "go2rtc_integration": "go2rtc" in components,
        "camera/web_rtc_offer": "camera/web_rtc_offer" in camera,
        "camera/webrtc/offer": "camera/webrtc/offer" in camera,
        "frontend_stream_type": re.search(r"frontend_stream_type(?!s)", camera) is not None,
        "camera/capabilities": "camera/capabilities" in camera,
    }


def main() -> None:
    index = releases()
    if sys.argv[1:] == ["--list"]:
        for version, date in last_patches(index):
            print(version, date)
        return
    for version in sys.argv[1:]:
        print(json.dumps(inspect(version, index)), flush=True)


if __name__ == "__main__":
    main()
