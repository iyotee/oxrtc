#!/usr/bin/env python3
"""hk_camera.py: a HAP-python Camera accessory that streams synthetic media.

Part of the HomeKit test rig (PLAN-F27-HOMEKIT, step HKRTP1). Advertises itself over
mDNS as a pairable HomeKit camera, accepts SetupEndpoints/SelectedStreamConfiguration
from a controller (an iOS device, `hk_controller.py`, or go2rtc paired as a controller)
and streams H.264 video (with the bench's frame code burnt in) and Opus audio (a beep
once a second) to the negotiated SRTP endpoint through FFmpeg.

State (the pairing and long-term keys) is kept in a file under a temp directory given
by --state-dir, never under the repository. The TCP port the HAP server listens on is
reported on stdout as a single JSON line once the driver is up, so a caller script can
read it without parsing logs: {"event": "listening", "port": NNNNN, "pincode": "...",
"name": "..."}.

FFmpeg notes (checked against this PC's FFmpeg 8.0.1-essentials build, which, unlike
the build the plan was written against, does carry libopus): the stream command here
still uses the native experimental "opus" encoder (-c:a opus -strict -2), not libopus,
because HAP-python's own stock FFMPEG_CMD targets avfoundation/libopus and neither
applies on Windows; the native encoder needs no extra negotiation and matches the
plan's documented command line exactly, so the two builds are not a fork in behaviour.
"""

from __future__ import annotations

import argparse
import asyncio
import ipaddress
import json
import logging
import os
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))  # for bench.framecode

from pyhap import camera
from pyhap.accessory import Accessory
from pyhap.accessory_driver import AccessoryDriver
from pyhap.const import CATEGORY_CAMERA
from pyhap.util import generate_pincode

try:
    from bench.framecode import ffmpeg_filter as _framecode_filter
except Exception:  # pragma: no cover - the rig still works without the overlay
    _framecode_filter = None

logger = logging.getLogger("hk_camera")

FFMPEG = os.environ.get("OXRTC_FFMPEG", "ffmpeg")


def _free_udp_port() -> int:
    """Probe a free UDP port the same way the FFmpeg -f rtp output will bind one."""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("0.0.0.0", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def _free_tcp_port() -> int:
    """Probe a free TCP port.

    HAP-python's ``AccessoryDriver`` never writes the OS-assigned port back into
    ``state.port`` after an actual ``0``-port bind (checked in
    ``pyhap/accessory_driver.py async_start``, which passes ``self._addr_port`` to
    ``loop.create_server`` and never reads the result back): its own mDNS TXT record
    and the port this script reports would both be wrong. So "port 0" from this
    script's own command line is honoured by probing a free port ourselves and
    handing AccessoryDriver that concrete number, never a literal ``0``.
    """
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(("0.0.0.0", 0))
    port = s.getsockname()[1]
    s.close()
    return port


class RigCamera(camera.Camera):
    """A Camera accessory whose video and audio come from FFmpeg test sources."""

    def __init__(self, driver: AccessoryDriver, name: str, *, motion_every: float | None, max_streams: int) -> None:
        options = {
            "video": {
                "codec": {
                    "profiles": [camera.VIDEO_CODEC_PARAM_PROFILE_ID_TYPES["MAIN"]],
                    "levels": [camera.VIDEO_CODEC_PARAM_LEVEL_TYPES["TYPE3_1"]],
                },
                "resolutions": [
                    [1280, 720, 30],
                    [640, 480, 30],
                    [320, 240, 15],
                ],
            },
            "audio": {
                "codecs": [
                    {"type": "OPUS", "samplerate": 16},
                    {"type": "OPUS", "samplerate": 24},
                ],
            },
            "srtp": True,
            "address": "127.0.0.1",
        }
        super().__init__(options, driver, name)
        self.category = CATEGORY_CAMERA
        self.max_streams = max_streams
        self._motion_every = motion_every
        self._motion_task: asyncio.Task | None = None
        if motion_every:
            motion = self.get_service("MotionSensor")
            if motion is not None:
                self._motion_char = motion.get_characteristic("StatusActive")
            else:
                self._motion_char = None

    # -- streaming -----------------------------------------------------

    def _video_filter(self) -> str:
        base = "format=yuv420p"
        if _framecode_filter is not None:
            return f"{base},{_framecode_filter()}"
        return base

    def _build_cmd(self, stream_config: dict[str, Any]) -> list[str]:
        width = stream_config["width"]
        height = stream_config["height"]
        fps = stream_config["fps"]
        a_rate_khz = stream_config.get("a_sample_rate", 16)
        a_channels = stream_config.get("a_channel", 1)
        cmd = [
            FFMPEG,
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "warning",
            "-re",
            "-f",
            "lavfi",
            "-i",
            f"testsrc2=size={width}x{height}:rate={fps}",
            "-f",
            "lavfi",
            "-i",
            f"sine=frequency=1000:sample_rate={a_rate_khz * 1000}:beep_factor=4",
            "-map",
            "0:v",
            "-vcodec",
            "libx264",
            "-profile:v",
            "main",
            "-level:v",
            "3.1",
            "-pix_fmt",
            "yuv420p",
            "-vf",
            self._video_filter(),
            "-r",
            str(fps),
            "-tune",
            "zerolatency",
            "-bf",
            "0",
            "-b:v",
            f"{stream_config['v_max_bitrate']}k",
            "-bufsize",
            f"{stream_config['v_max_bitrate']}k",
            "-payload_type",
            str(stream_config["v_payload_type"]),
            "-ssrc",
            str(stream_config["v_ssrc"]),
            "-f",
            "rtp",
            "-srtp_out_suite",
            "AES_CM_128_HMAC_SHA1_80",
            "-srtp_out_params",
            stream_config["v_srtp_key"],
            (
                f"srtp://{stream_config['address']}:{stream_config['v_port']}"
                f"?rtcpport={stream_config['v_port']}&localrtcpport={stream_config['v_port']}"
                f"&pkt_size={stream_config.get('v_max_mtu', 1378)}"
            ),
            "-map",
            "1:a",
            "-c:a",
            "opus",
            "-strict",
            "-2",
            "-ar",
            str(a_rate_khz * 1000),
            "-ac",
            str(a_channels),
            "-application",
            "lowdelay",
            "-frame_duration",
            "20",
            "-payload_type",
            str(stream_config["a_payload_type"]),
            "-ssrc",
            str(stream_config["a_ssrc"]),
            "-f",
            "rtp",
            "-srtp_out_suite",
            "AES_CM_128_HMAC_SHA1_80",
            "-srtp_out_params",
            stream_config["a_srtp_key"],
            (
                f"srtp://{stream_config['address']}:{stream_config['a_port']}"
                f"?rtcpport={stream_config['a_port']}&localrtcpport={stream_config['a_port']}"
            ),
        ]
        return cmd

    async def start_stream(self, session_info: dict[str, Any], stream_config: dict[str, Any]) -> bool:
        if len(self.sessions) >= self.max_streams:
            logger.warning("refusing session %s: max_streams=%d reached", session_info["id"], self.max_streams)
            return False
        cmd = self._build_cmd(stream_config)
        logger.info("start_stream[%s]: %s", session_info["id"], " ".join(cmd))
        try:
            process = await asyncio.create_subprocess_exec(
                *cmd, stdout=asyncio.subprocess.DEVNULL, stderr=asyncio.subprocess.PIPE
            )
        except Exception as exc:  # noqa: BLE001 - report, do not crash the session
            logger.error("start_stream[%s]: failed to launch ffmpeg: %s", session_info["id"], exc)
            return False
        session_info["process"] = process
        return True

    async def stop_stream(self, session_info: dict[str, Any]) -> None:
        process: subprocess.Popen | None = session_info.get("process")
        if process is None:
            return
        try:
            process.terminate()
            await asyncio.wait_for(process.wait(), timeout=5)
        except (ProcessLookupError, asyncio.TimeoutError):
            try:
                process.kill()
            except ProcessLookupError:
                pass

    def get_snapshot(self, image_size: dict[str, Any]) -> bytes:
        width = image_size.get("image-width", 640)
        height = image_size.get("image-height", 480)
        cmd = [
            FFMPEG,
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "warning",
            "-f",
            "lavfi",
            "-i",
            f"testsrc2=size={width}x{height}",
            "-vf",
            self._video_filter(),
            "-frames:v",
            "1",
            "-f",
            "mjpeg",
            "-",
        ]
        result = subprocess.run(cmd, capture_output=True, timeout=10, check=False)
        if result.returncode != 0:
            logger.error("get_snapshot: ffmpeg exited %d: %s", result.returncode, result.stderr.decode(errors="replace"))
            return b""
        return result.stdout

    # -- motion sensor ---------------------------------------------------

    async def run(self) -> None:
        if self._motion_every and getattr(self, "_motion_char", None) is not None:
            self._motion_task = asyncio.ensure_future(self._motion_loop())

    async def _motion_loop(self) -> None:
        state = False
        while True:
            await asyncio.sleep(self._motion_every)
            state = not state
            self._motion_char.set_value(state)


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--name", default="oxrtc-proof-cam")
    p.add_argument("--pin", default=None, help="xxx-xx-xxx; a random one is generated if omitted")
    p.add_argument("--state-dir", default=None, help="defaults to a fresh temp directory")
    p.add_argument("--port", type=int, default=0)
    p.add_argument("--interface", default=None, help="local address to bind and advertise on")
    p.add_argument("--motion-every", type=float, default=None, help="seconds between MotionSensor toggles")
    p.add_argument("--max-streams", type=int, default=1)
    p.add_argument("--no-advertise", action="store_true")
    args = p.parse_args()

    logging.basicConfig(level=logging.WARNING, stream=sys.stderr)

    state_dir = Path(args.state_dir) if args.state_dir else Path(tempfile.mkdtemp(prefix="hk_camera_"))
    state_dir.mkdir(parents=True, exist_ok=True)
    persist_file = state_dir / "accessory.state"

    pincode = args.pin.encode() if args.pin else generate_pincode()
    actual_port = args.port if args.port else _free_tcp_port()

    driver = AccessoryDriver(
        address=args.interface,
        listen_address=args.interface,
        advertised_address=args.interface,
        port=actual_port,
        persist_file=str(persist_file),
        pincode=pincode,
        advertise=not args.no_advertise,
    )
    acc = RigCamera(driver, args.name, motion_every=args.motion_every, max_streams=args.max_streams)
    driver.add_accessory(accessory=acc)

    print(
        json.dumps(
            {
                "event": "listening",
                "port": actual_port,
                "pincode": pincode.decode(),
                "name": args.name,
                "state_dir": str(state_dir),
            }
        ),
        flush=True,
    )

    driver.start()


if __name__ == "__main__":
    main()
