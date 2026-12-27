"""What the WHIP tests share: a scenario, a WHIP group, an adapter."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from servers.base import Camera  # noqa: E402

CLIENTS = Path(__file__).resolve().parents[1] / "clients"
PROFILE = {"codec": "h264", "width": 1280, "height": 720, "fps": "25", "gop": 25, "audio": "opus"}


def data(**keys) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 30,
           "cameras": {"count": 3, "profile": dict(PROFILE)}}
    out.update(keys)
    return out


def whip(**group) -> list[dict]:
    return [{"protocol": "whip", "cameras": "all", "audio": "opus", **group}]


def adapter(cls, **kw):
    cameras = [Camera(1, "rtsp://c/main", "rtsp://c/sub")]
    return cls(Path("x"), cameras, **kw)


