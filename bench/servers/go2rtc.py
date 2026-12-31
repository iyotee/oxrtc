"""go2rtc 1.9.15 - the reference: openIVR runs it in production today.

Configured the way openIVR configures it (docs/COMPATIBILITY.md): one stream
per camera pulling the camera's main RTSP over TCP, one for its substream, and
for a transcoding viewer an `ffmpeg:` stream on top of the copy stream. WHEP is
`POST /api/webrtc?src=<stream>` with the SDP offer as the body; a preload is
`PUT /api/preload?src=<stream>`.

With `layout: real` (RC1-RC4) the same streams are written for the owner's real
cameras: `camera_N_src` is the source line of openIVR's own config, verbatim,
and there is no substream (his cameras have none configured).

With `layout: openivr` (B07), the streams are the ones openIVR's
go2rtc_manager.py writes (openivr_streams), copied from its
`recording_sources()` and `derived_sources()` without the de-duplicated sound
source (an openIVR service, absent when it is not running).
"""

from __future__ import annotations

import time

import yaml

import bitrate
from servers.base import Server

#: openIVR's app/services/streaming/patience.py.
CAMERA_STALL_SECONDS = 15
RELAY_STALL_SECONDS = 20

#: openIVR's app/services/streaming/media_server_manager.py (held to it by
#: tests/test_layout.py): the H.264 encode of every transcode, and since
#: 2026-11-22 the live transcode's template, `h264/live`, the same encode with a
#: scale that keeps the camera's own size up to 1920x1080's pixel count and
#: shrinks above it with the camera's shape (it said `#width=1920#height=1080`,
#: which enlarged a small webcam to 1080p).
H264_ENCODE = (
    "-codec:v libx264 -g:v 30 -preset:v superfast "
    "-tune:v zerolatency -profile:v baseline -level:v 5.1 "
    "-pix_fmt:v yuv420p -fps_mode:v passthrough"
)
LIVE_PIXEL_BUDGET = 1920 * 1080
LIVE_H264 = "h264/live"
LIVE_SCALE = (
    f"scale='if(gt(iw*ih,{LIVE_PIXEL_BUDGET}),"
    f"trunc(iw*sqrt({LIVE_PIXEL_BUDGET}/(iw*ih))/2)*2,trunc(iw/2)*2)':-2"
)
LIVE_TEMPLATE = f'{H264_ENCODE} -vf "{LIVE_SCALE}"'


def openivr_streams(index: int, main_url: str, sub_url: str, rtsp_port: int,
                    kbps: int | None = None) -> dict[str, list[str]]:
    """openIVR's streams for camera `index`, as its go2rtc_manager.py writes them.

    `kbps`: the bench's equal bitrate for the live transcode (bitrate.py), written
    as go2rtc's `#bitrate=`; None writes openIVR's line as it is."""
    name = f"camera_{index}"
    src = f"{name}_src"
    video = f"rtsp://127.0.0.1:{rtsp_port}/{src}?video#timeout={RELAY_STALL_SECONDS}"
    return {
        src: [f"{main_url}#timeout={CAMERA_STALL_SECONDS}"],
        f"{name}_sub": [f"{sub_url}#timeout={CAMERA_STALL_SECONDS}"],
        f"{name}_rec": [
            video,
            f"ffmpeg:rtsp://127.0.0.1:{rtsp_port}/{src}#audio=opus#timeout={RELAY_STALL_SECONDS}",
        ],
        name: [
            video,
            f"ffmpeg:{src}#video={LIVE_H264}{bitrate.fragment(kbps)}#timeout={RELAY_STALL_SECONDS}",
            f"rtsp://127.0.0.1:{rtsp_port}/{name}_rec?audio=opus#timeout={RELAY_STALL_SECONDS}",
        ],
    }


def real_streams(index: int, source_line: str, rtsp_port: int, kbps: int | None = None) -> dict[str, list[str]]:
    """openIVR's streams for a REAL camera: its `camera_N_src` line, then the derived ones.

    The derived streams are `openivr_streams`' own (one implementation); only
    the camera and its absent substream differ.
    """
    streams = openivr_streams(index, "", "", rtsp_port, kbps)
    streams[f"camera_{index}_src"] = [source_line]
    del streams[f"camera_{index}_sub"]
    return streams


class Go2rtc(Server):
    name = "go2rtc"
    binary_name = "go2rtc"
    tested = True
    provenance = "go2rtc README (1.9.x) and openIVR's go2rtc_manager.py; run on this machine"
    layouts = frozenset({"plain", "openivr", "real", "hass"})
    #: RTMP in and out (`rtmp.listen`, off by default) and `/api/stream.flv`.
    without = {
        "record": "go2rtc has no recorder (F19B1): its row is the FFmpeg-copy contender's (servers/ffmpeg_seg.py)",
        "playback": "go2rtc has no recorder, so nothing to read back",
    }

    def rtmp_url(self, stream: str) -> str | None:
        return f"rtmp://127.0.0.1:{self.rtmp_port}/{stream}"

    @classmethod
    def pull_unsupported(cls, dialect: str, upstream: str) -> str | None:
        return None  # `webrtc:` reads WHEP from either camera server and its own WebSocket dialect from go2rtc's

    @classmethod
    def pull_source(cls, dialect: str, upstream: str, port: int, stream: str, host: str = "127.0.0.1") -> str:
        """go2rtc's `webrtc:` source (oxrtc's too): WHEP at `/api/webrtc?src=` of a go2rtc, `/<path>/whep` of a
        MediaMTX; the WebSocket dialect at `/api/ws?src=`."""
        if upstream == "mediamtx":
            return f"webrtc:http://{host}:{port}/{stream}/whep"
        if dialect == "ws":
            return f"webrtc:ws://{host}:{port}/api/ws?src={stream}"
        return f"webrtc:http://{host}:{port}/api/webrtc?src={stream}"

    @classmethod
    def hass_unsupported(cls, protocol: str, mode: str) -> str | None:
        if mode != "webrtc":
            return "unsupported by the reference: no such mode in go2rtc 1.9.15 (a hass:// source is WebRTC only)"
        if protocol != "legacy":
            return ("unsupported by the reference: go2rtc 1.9.15's hass:// speaks only camera/web_rtc_offer, a command "
                    "no Home Assistant since 2024.11 has (D126: measured against 2026.11.3, it fails)")
        return None

    #: HA02K checks oxrtc's shim registry (its cap, its idle removal): go2rtc has none, its add replaces a stream.
    unsupported = {"shim_leak": "unsupported by the reference: go2rtc 1.9.15's RTSPtoWeb add has no registry or cap "
                                "(it replaces the stream of that name), so there is no cap or leak to check"}

    @classmethod
    def shim_unsupported(cls, protocol: str) -> str | None:
        if protocol == "rtsptowebrtc":
            return ("unsupported by the reference: go2rtc 1.9.15 does not serve the older RTSPtoWebRTC server's POST /stream "
                    "(it answers 307 to /stream/ and then 400, measured 2026-12-22: D125)")
        return None

    @staticmethod
    def source_line(url: str) -> str:
        """A camera's source line: an RTSP address gets go2rtc's `#timeout`; a `webrtc:` or `hass:` one, or an HLS
        playlist, is written as is."""
        if url.startswith(("webrtc:", "hass:", "onvif:")) or url.split("?", 1)[0].endswith(".m3u8"):
            return url
        return f"{url}#timeout=15"

    @classmethod
    def hls_unsupported(cls, spec: dict) -> str | None:
        """go2rtc 1.9.15's own HLS reader (internal/hls, pkg/hls: COMPATIBILITY.md, 'HLS as a source on the
        references'): MPEG-TS segments only, no key."""
        if spec["segment"] != "mpegts":
            return ("unsupported by the reference: go2rtc 1.9.15's HLS reader hands every segment to its MPEG-TS "
                    "probe (fMP4 and Low-Latency segments are refused: 'mpegts: wrong sync byte')")
        if spec["encrypted"]:
            return "unsupported by the reference: go2rtc 1.9.15's HLS reader has no EXT-X-KEY handling"
        return None

    # -- ONVIF (onvif_keys.py): go2rtc 1.9.15 has the source, the device on its API port and a discovery client; oxrtc
    # answers the same URLs (D1) and adds a responder.
    def onvif_device_url(self) -> str:
        """The device service address: go2rtc answers every sub-URL of /onvif/, oxrtc the standard paths."""
        return f"http://127.0.0.1:{self.api_port}/onvif/device_service"

    def onvif_discovery_url(self) -> str:
        """`GET` lists the devices that answered a WS-Discovery Probe: {"sources": [{name, url, info}]}."""
        return f"http://127.0.0.1:{self.api_port}/api/onvif"

    def flv_url(self, stream: str) -> str | None:
        return f"http://127.0.0.1:{self.api_port}/api/stream.flv?src={stream}"

    def streams(self, wants: set[str]) -> dict[str, list[str]]:
        streams: dict[str, list[str]] = {}
        if self.layout == "real":
            for cam in self.cameras:
                streams.update(real_streams(cam.index, cam.main_url, self.rtsp_port, self.kbps(cam.index)))
            return streams
        if self.layout == "openivr":
            for cam in self.cameras:
                streams.update(openivr_streams(cam.index, cam.main_url, cam.sub_url, self.rtsp_port,
                                               self.kbps(cam.index)))
            return streams
        for cam in self.cameras:
            copy = self.stream(cam.index)
            # `plain_source`: the address as it is (the two-way audio scenarios): go2rtc 1.9.15 answers "can't find consumer" to
            # a play on a stream whose RTSP source carries `#timeout=` (measured, TW01 smoke 2026-12-30: 200 without it).
            streams[copy] = [cam.main_url if self.options.get("plain_source") else self.source_line(cam.main_url)]
            if cam.sub_url:
                streams[self.stream(cam.index, sub=True)] = [self.source_line(cam.sub_url)]
            for want in sorted(wants - {"copy"}):
                rate = bitrate.fragment(self.kbps(cam.index))
                streams[self.stream(cam.index, want)] = [f"ffmpeg:{copy}#video={want}{rate}"]
            if self.outputs and self.mjpeg_needs_source:
                # go2rtc answers stream.mjpeg of an H.264 stream with an empty 200 (measured, 1.9.15): its
                # documented way to a Motion JPEG from such a camera is a stream that transcodes it.
                streams[f"{copy}_mjpeg"] = [f"ffmpeg:{copy}#video=mjpeg"]
        for name in self.ingest:
            # A stream with no source takes a publisher (go2rtc's `cam:` with nothing after it, and
            # oxrtc's D80). The camera is published only: its substream is not pulled either.
            streams[name] = None
            streams.pop(f"{name}_sub", None)
        return streams

    def config(self, wants: set[str]) -> dict:
        config = {
            # In the netem lab the API (the WHEP route) also answers on the lab's address: every address.
            "api": {"listen": f"{'0.0.0.0' if self.in_lab else '127.0.0.1'}:{self.api_port}"},
            "rtsp": {"listen": f"127.0.0.1:{self.rtsp_port}"},
            # No STUN: go2rtc's default ice_servers (a public STUN server) make it
            # gather a server-reflexive candidate before answering - 5 s measured
            # on every WHEP POST on loopback, which is not the server's speed.
            # The WebRTC port listens on every interface, as openIVR deploys it:
            # bound to 127.0.0.1 alone, ICE never completed (go2rtc 1.9.15 with
            # Edge 157, loopback candidates offered on both sides, 2026-11-14).
            "webrtc": {"listen": f":{self.webrtc_port}", "candidates": [f"127.0.0.1:{self.webrtc_port}",
                                                   *([f"{self.viewer_host}:{self.webrtc_port}"] if self.in_lab else [])],
                       "ice_servers": []},
            "srtp": {"listen": ""},
            "log": {"level": "info"},
            "streams": self.streams(wants),
        }
        if self.rtmp:
            config["rtmp"] = {"listen": f"127.0.0.1:{self.rtmp_port}"}
        from common import binary

        ffmpeg = binary("ffmpeg")
        if ffmpeg:
            config["ffmpeg"] = {"bin": ffmpeg}
        if self.layout in ("real", "openivr"):
            # openIVR writes both templates into its server's `ffmpeg:` section; the
            # real layout takes them from its config, B07 from the copy above.
            templates = config.setdefault("ffmpeg", {})
            templates["h264"] = self.h264_template or H264_ENCODE
            templates[LIVE_H264] = self.live_template or LIVE_TEMPLATE
        return config

    def config_text(self, wants: set[str]) -> str:
        return yaml.safe_dump(self.config(wants), sort_keys=False)

    def whep_url(self, stream: str) -> str:
        return f"http://{self.viewer_host}:{self.api_port}/api/webrtc?src={stream}"

    def publish_url(self, stream: str) -> str | None:
        """WHIP: `POST /api/webrtc?dst=<stream>` (go2rtc's; oxrtc answers the same URL). The stream has no source."""
        return f"http://127.0.0.1:{self.api_port}/api/webrtc?dst={stream}"

    def publish_page(self, stream: str) -> dict | None:
        """go2rtc's webrtc.html with the query that starts it: the stream to publish and the devices to publish."""
        return {"driver": "go2rtc", "url": f"http://127.0.0.1:{self.api_port}/webrtc.html?dst={stream}&media=camera+microphone"}

    def publish_ready(self) -> bool:
        """`/api/webrtc` is registered when go2rtc's WebRTC listener opens, after its API: its TCP port answers then."""
        import socket

        if not self.healthy():
            return False
        try:
            with socket.create_connection(("127.0.0.1", self.webrtc_port), timeout=0.5):
                return True
        except OSError:
            return False

    def hostile_listeners(self) -> dict[str, int | None]:
        # `webrtc.listen` is one number for UDP and for ICE-TCP (go2rtc's README: "address of the WebRTC TCP and UDP listener")
        return {**super().hostile_listeners(), "ice_tcp": self.webrtc_port}

    # -- two-way audio (talk_keys.py): a sound played on a camera's speaker. oxrtc answers go2rtc's own calls (F12C2), so
    # one spelling serves both; the differences are the probe link go2rtc needs first and oxrtc's own stop.
    def talk_prepare(self, stream: str) -> None:
        """go2rtc dials the camera for its probe link before a play: its own documented page does that (`microphone`).
        Its API answers before every module has registered its schemes (the `ffmpeg:` one comes after WebRTC's listener,
        seconds later on a busy machine: 'unsupported scheme'): wait for that first, so that no play of a run pays for it."""
        from common import wait_until

        wait_until(self.publish_ready, 30, 0.25)
        time.sleep(1.0)
        self.request("GET", f"http://127.0.0.1:{self.api_port}/api/streams?src={stream}&video=all&audio=all&microphone",
                     timeout=20)

    def talk_start(self, stream: str, spelling: str, kind: str, value: str, codec: str = "pcma") -> tuple[int, bytes]:
        """Play `value` (a file path or a URL) on `stream`'s speaker; `spelling` is go2rtc's `streams` call
        (`POST /api/streams?dst=&src=ffmpeg:<input>#audio=<codec>#input=<file|live>`) or its `ffmpeg` one
        (`POST /api/ffmpeg?dst=&file=|live=`). Returns the status and the body (status 0: no answer)."""
        from urllib.parse import quote

        base = f"http://127.0.0.1:{self.api_port}"
        if spelling == "ffmpeg":
            return self.request("POST", f"{base}/api/ffmpeg?dst={stream}&{kind}={quote(value, safe='')}", timeout=60)
        # `#input=file` plays a file at its own rate; a live URL has none: go2rtc 1.9.15 refuses `#input=live` ("Unable to
        # choose an output format", measured) and picks the input by the URL's scheme, which oxrtc does as well.
        src = f"ffmpeg:{value}#audio={codec}" + ("#input=file" if kind == "file" else "")
        for _ in range(40):  # 'unsupported scheme' while the modules register: asked again, as a client would
            status, body = self.request("POST", f"{base}/api/streams?dst={stream}&src={quote(src, safe='')}", timeout=60)
            if b"unsupported scheme" not in body:
                break
            time.sleep(0.25)
        return status, body

    def talk_stop(self, stream: str) -> tuple[int, bytes]:
        """Stop what plays on `stream`'s speaker: go2rtc's call, an empty `src`."""
        return self.request("POST", f"http://127.0.0.1:{self.api_port}/api/streams?dst={stream}&src=", timeout=20)

    def ws_path(self, stream: str) -> str | None:
        return f"/api/ws?src={stream}"

    def output_path(self, kind: str, stream: str, variant: str = "") -> str | None:
        """go2rtc's outputs (and oxrtc's, which answers the same URLs, D1)."""
        if kind == "hls":
            return {"fmp4": f"/api/stream.m3u8?src={stream}&mp4", "ts": f"/api/stream.m3u8?src={stream}",
                    "dash": f"/api/stream.mpd?src={stream}" if self.serves_dash else None}[variant or "fmp4"]
        mjpeg = f"{stream}_mjpeg" if self.mjpeg_needs_source else stream
        return {"mse": f"/stream.html?src={stream}&mode=mse", "mp4": f"/api/stream.mp4?src={stream}",
                "mjpeg": f"/api/stream.mjpeg?src={mjpeg}", "jpeg": f"/api/frame.jpeg?src={stream}"}.get(kind)

    #: oxrtc serves DASH; go2rtc does not (nor does MediaMTX).
    serves_dash = False
    #: go2rtc needs a stream of its own that transcodes the camera to Motion JPEG; oxrtc encodes one itself.
    mjpeg_needs_source = True

    def supports_preload_api(self) -> bool:
        return True

    def preload(self, stream: str, query: str = "") -> int:
        url = f"http://127.0.0.1:{self.api_port}/api/preload?src={stream}" + (f"&{query}" if query else "")
        # openIVR waits 90 s (HOLD_TIMEOUT_SECONDS): go2rtc may dial every source first.
        return self.request("PUT", url, timeout=90)[0]


ADAPTER = Go2rtc
