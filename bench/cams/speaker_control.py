"""The speaker camera as a process: its control port and its command line.

Bench drivers start the fixture as a child process (common.Child) and need to
read what it recorded without stopping it. `--control` (on by default) opens
a small HTTP server on 127.0.0.1 (port from the OS):

    GET  /status          the configuration, the RTSP port, the number of talks and packets
    GET  /capture         the whole capture (JSON)
    POST /mark?label=x    an event with the fixture's two clocks: "the request was made now"
    POST /flush           write capture.json and the WAV files of --out now; the names written
    POST /reset           forget the talks and events recorded so far
    POST /stop            stop the fixture (it flushes first)

The first line the process prints is one JSON object: `{"event": "ready",
"rtsp_port": ..., "control_port": ..., "url": ...}`.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import sys
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from cams.speaker import Camera  # noqa: E402
from cams.speaker_capture import Capture  # noqa: E402
from cams.speaker_config import BACKCHANNEL_MODES, PROFILES, SpeakerConfig, add_arguments, from_namespace  # noqa: E402
from cams.speaker_formats import FORMATS  # noqa: E402
from common import FORBIDDEN_PORTS  # noqa: E402


def _http(status: int, body: object) -> bytes:
    raw = json.dumps(body).encode("utf-8")
    head = (f"HTTP/1.1 {status} {'OK' if status == 200 else 'Error'}\r\nContent-Type: application/json\r\n"
            f"Content-Length: {len(raw)}\r\nConnection: close\r\n\r\n")
    return head.encode("latin-1") + raw


class Control:
    def __init__(self, cam: Camera, stop: asyncio.Event):
        self.cam, self.stop = cam, stop

    async def handle(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            line = await asyncio.wait_for(reader.readline(), 5)
            while (await asyncio.wait_for(reader.readline(), 5)) not in (b"\r\n", b"\n", b""):
                pass
            method, target, *_ = line.decode("latin-1").split(" ")
            url = urlsplit(target)
            writer.write(await self.route(method, url.path, parse_qs(url.query)))
            await writer.drain()
        except (asyncio.TimeoutError, ValueError, ConnectionError):
            pass
        finally:
            writer.close()

    async def route(self, method: str, path: str, query: dict) -> bytes:
        cam = self.cam
        if (method, path) == ("GET", "/status"):
            talks = cam.capture.talks
            return _http(200, {"rtsp_port": cam.port, "config": cam.config.to_dict(), "talks": len(talks),
                               "packets": [len(t.packets) for t in talks], "sessions": len(cam.sessions),
                               "refused_connections": cam.refused_connections,
                               "video_packets": cam.video.packets if cam.video else 0})
        if (method, path) == ("GET", "/capture"):
            return _http(200, cam.capture.to_dict())
        if (method, path) == ("POST", "/mark"):
            return _http(200, cam.capture.event("mark", label=(query.get("label") or [""])[0][:100]))
        if (method, path) == ("POST", "/flush"):
            return _http(200, {"written": await asyncio.to_thread(cam.flush)})
        if (method, path) == ("POST", "/reset"):
            cam.capture.talks.clear()
            cam.capture.events.clear()
            cam.capture.clock = Capture().clock
            return _http(200, {"reset": True})
        if (method, path) == ("POST", "/stop"):
            self.stop.set()
            return _http(200, {"stopping": True})
        return _http(404, {"error": "no such route"})


async def serve(config: SpeakerConfig, workdir: Path) -> None:
    cam = Camera(config, workdir)
    await cam.start()
    stop = asyncio.Event()
    control = Control(cam, stop)
    server = None
    for _ in range(20):
        server = await asyncio.start_server(control.handle, "127.0.0.1", 0)
        if server.sockets[0].getsockname()[1] not in FORBIDDEN_PORTS:
            break
        server.close()
    port = server.sockets[0].getsockname()[1]
    print(json.dumps({"event": "ready", "rtsp_port": cam.port, "control_port": port, "url": cam.url(),
                      "out_dir": config.out_dir}), flush=True)
    try:
        await stop.wait()
    finally:
        server.close()
        await cam.stop()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="An ONVIF Profile T speaker camera for the bench: records what is played to it.",
        epilog=("formats: " + ", ".join(FORMATS) + ". backchannel modes: "
                + "; ".join(f"{k}: {v}" for k, v in BACKCHANNEL_MODES.items())
                + ". profiles: " + "; ".join(f"{k}: {v}" for k, v in PROFILES.items())))
    add_arguments(parser)
    parser.add_argument("--workdir", default=None, help="where the video feed's files go (default: a temporary folder)")
    ns = parser.parse_args(argv)
    config = from_namespace(ns)
    import tempfile

    with tempfile.TemporaryDirectory(prefix="speaker-") as tmp:
        try:
            asyncio.run(serve(config, Path(ns.workdir or tmp)))
        except KeyboardInterrupt:
            pass
    return 0
