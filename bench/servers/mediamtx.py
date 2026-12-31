"""MediaMTX - the general-purpose contender.

Run against MediaMTX v1.21.3 (2026-11-15): every key below exists in that
version's sample mediamtx.yml, and all eleven ready scenarios ran. The runner
skips this contender while its binary is absent (OXRTC_MEDIAMTX).

Differences reported, not hidden (docs/BENCHMARKS.md):
- MediaMTX does not transcode: a transcoding viewer reads a path whose
  `runOnDemand` starts FFmpeg reading the copy path and publishing back - how
  an NVR would deploy it. Those FFmpeg processes are children of MediaMTX, so
  the tree sampler counts them.
- MediaMTX runs `runOnDemand` through its own command splitter (and a shell on
  Unix); the bench writes no user input into it.
- No preload API: a preload is an RTSP reader holding the path (clients/preload.py).
- WHEP lives on its own HTTP listener: `POST /<path>/whep`.
- When a source drops, MediaMTX closes the WebRTC sessions reading it
  ("[WebRTC] [session ...] closed: terminated"); go2rtc and oxrtc keep them
  open and resume. R01 and R02 therefore use a viewer that reconnects as
  openIVR's live view does, and MediaMTX's recovery includes that backoff.

With `layout: real` (RC1-RC4: the owner's real cameras) MediaMTX gets the
equivalent of openIVR's streams through its own means, never go2rtc's:
- `camera_N_src`: an RTSP source is a native `source:` path (on demand); an
  HTTP(S) MJPEG webcam is something MediaMTX cannot read (it has no HTTP/MJPEG
  source), so its path is published by an FFmpeg `runOnDemand` that copies the
  JPEG frames into RTSP - one more hop that go2rtc and oxrtc do not have -, each
  picture dated when it arrives (`-use_wallclock_as_timestamps`, as go2rtc and
  oxrtc date them: undated, FFmpeg stamped them 1/25 s apart);
- `camera_N_rec`: for an RTSP camera a `runOnDemand` FFmpeg, the camera's video
  copied, its sound to Opus (go2rtc's `ffmpeg:...#audio=opus`); for a webcam,
  which has no sound, `camera_N_src` read back as a `source:` (no FFmpeg, as
  go2rtc and oxrtc run none);
- `camera_N`: `runOnDemand` FFmpeg, video to H.264 with openIVR's own live
  template (its encoder arguments and its scale: the camera's size up to 1080p's
  pixel count), sound to Opus (go2rtc's `ffmpeg:...#video=h264/live`).
- there is no preload API: openIVR's hold of `camera_N_rec` is an RTSP reader.

With `layout: openivr` (B07: ten synthetic H.265 cameras with A-law sound over RTSP, the
streams openIVR's go2rtc_manager.py writes) MediaMTX gets the same four paths as
for a real RTSP camera - `camera_N_src` native, `camera_N_rec` an FFmpeg copy of the
video with the sound to Opus (`runOnDemand`), `camera_N` an FFmpeg H.264 transcode
at 1080p's pixel budget with the sound to Opus (`runOnDemand`) - and `camera_N_sub`,
the camera's substream, as a native `source:` path of its own (the AI's frame grabber
reads it). Round 2 skipped MediaMTX in B07 ("cannot express the layout"); it can,
with its own means, as RC1-RC5 already do.

Every listener is pinned to a free 127.0.0.1 port (the WebRTC UDP port to a
free port on every interface, as for go2rtc) and every protocol the bench does
not use is off: MediaMTX's defaults (8554, 8000, 8189, 1935, 8888, 8890)
include ports the owner's NVR uses on this machine.
"""

from __future__ import annotations

import shlex
from dataclasses import dataclass, field
from pathlib import Path

import yaml

import bitrate
from common import binary, free_port, free_udp_port
from servers.base import Server
from servers.go2rtc import LIVE_TEMPLATE


#: How long MediaMTX waits for an on-demand source or command to publish. openIVR waits
#: 30 s for a camera and go2rtc answers a slow one after 28 s; MediaMTX's default is 10 s,
#: which the owner's one-picture-a-second webcam does not meet (RC1 smoke, 2026-11-17).
START_TIMEOUT = "30s"


def _quoted(arg: str) -> str:
    """One argument of a `runOnDemand` line: in double quotes when it holds what a
    command line would split or read (the live scale's commas, parentheses and quotes)."""
    if arg and not any(c in arg for c in " \t'(),*;&|<>^%"):
        return arg
    return f'"{arg}"'


@dataclass
class Mediamtx(Server):
    webrtc_http_port: int = field(default_factory=free_port)
    rtp_port: int = field(default_factory=free_udp_port)
    rtcp_port: int = field(default_factory=free_udp_port)
    hls_port: int = field(default_factory=free_port)

    name = "mediamtx"
    binary_name = "mediamtx"
    tested = True
    provenance = "MediaMTX v1.21.3, run 2026-11-15"

    layouts = frozenset({"plain", "openivr", "real"})
    always_mode = "alwaysAvailable: the camera's path as a static source, on demand off, its tracks from the camera's profile"
    without = {"flv": "MediaMTX has no HTTP-FLV"}

    def rtmp_url(self, stream: str) -> str | None:
        return f"rtmp://127.0.0.1:{self.rtmp_port}/{stream}"

    @classmethod
    def shim_unsupported(cls, protocol: str) -> str | None:
        return "unsupported by the reference: no RTSPtoWeb shim in MediaMTX 1.21.3 (no such route: 404 on /streams and /stream/<id>/add)"

    @classmethod
    def hass_unsupported(cls, protocol: str, mode: str) -> str | None:
        return "unsupported by the reference: MediaMTX 1.21.3 has no Home Assistant source (D126: no hass, supervisor or ingress in its tree)"

    @classmethod
    def pull_unsupported(cls, dialect: str, upstream: str) -> str | None:
        if dialect == "ws":
            return ("unsupported by the reference: MediaMTX 1.21.3 has no WebSocket dialect (its WebRTC source is WHEP only; "
                    "measured 2026-12-14: `source: ws://...` and `source: webrtc:...` are refused as 'invalid source')")
        return None

    @classmethod
    def pull_source(cls, dialect: str, upstream: str, port: int, stream: str, host: str = "127.0.0.1") -> str:
        """MediaMTX's `whep://` source: the go2rtc route `/api/webrtc?src=` or MediaMTX's own `/<path>/whep`."""
        if upstream == "mediamtx":
            return f"whep://{host}:{port}/{stream}/whep"
        return f"whep://{host}:{port}/api/webrtc?src={stream}"

    unsupported = {
        "onvif": "unsupported by the reference: MediaMTX 1.21.3 has no ONVIF (no source, no device, no discovery)",
        "talk": "unsupported by the reference: MediaMTX 1.21.3 has no two-way audio (its RTSP source skips the camera's back "
                "channel media: staticsources/rtsp/source.go; no route plays a sound on a camera; no microphone line on its WebRTC)",
        "mse": "MediaMTX has no MSE output (go2rtc's /api/ws is not a MediaMTX route)",
        "mp4": "MediaMTX serves no progressive MP4 of a live stream",
        "mjpeg": "MediaMTX has no Motion JPEG output",
        "jpeg": "MediaMTX has no snapshot route",
    }

    def output_origin(self, kind: str) -> str:
        return f"http://127.0.0.1:{self.hls_port}" if kind == "hls" else super().output_origin(kind)

    def output_path(self, kind: str, stream: str, variant: str = "") -> str | None:
        # One HLS variant a server (hlsVariant): the Low-Latency one, MediaMTX's own player's. Its
        # MPEG-TS and plain fMP4 variants are the same muxer with other settings, not run beside it.
        if kind == "hls" and variant in ("", "fmp4"):
            return f"/{stream}/index.m3u8"
        return None

    def _ffmpeg_publish(self, inputs: list[str], codec_args: list[str]) -> str:
        """An FFmpeg command line that reads `inputs` and publishes to its own MediaMTX path."""
        ffmpeg = Path(binary("ffmpeg") or "ffmpeg").as_posix()
        argv = [ffmpeg, "-hide_banner", "-loglevel", "error", *inputs, *codec_args, "-f", "rtsp",
                "-rtsp_transport", "tcp", f"rtsp://127.0.0.1:{self.rtsp_port}/$MTX_PATH"]
        return " ".join(_quoted(arg) for arg in argv)

    def real_paths(self) -> dict[str, dict]:
        """The paths of `layout: real` and `layout: openivr`; see the module docstring."""
        # openIVR's live template (go2rtc's `#video=h264/live`): its encode and its
        # scale, which keeps the camera's own size up to 1080p's pixel count.
        live = shlex.split(self.live_template or LIVE_TEMPLATE)
        opus = ["-c:a", "libopus", "-b:a", "32k", "-ac", "1"]
        paths: dict[str, dict] = {}
        for cam in self.cameras:
            name = f"camera_{cam.index}"
            src, rec = f"{name}_src", f"{name}_rec"
            url = cam.main_url.split("#", 1)[0]
            if url.startswith("rtsp"):
                paths[src] = {"source": url, "rtspTransport": "tcp", "sourceOnDemand": True,
                              "sourceOnDemandStartTimeout": START_TIMEOUT}
                if self.layout == "openivr" and cam.sub_url:
                    paths[f"{name}_sub"] = {"source": cam.sub_url.split("#", 1)[0], "rtspTransport": "tcp",
                                            "sourceOnDemand": True, "sourceOnDemandStartTimeout": START_TIMEOUT}
            else:
                # A short probe: a webcam sending one picture a second would otherwise
                # make FFmpeg wait several pictures before it publishes the first.
                # Each picture dated when it arrives, as go2rtc and oxrtc date a
                # webcam's: a Motion JPEG stream carries no dates, and FFmpeg's demuxer
                # stamped them 1/25 s apart - the recorder read 25 pictures a second of
                # a webcam that sends 30, and a one-a-second webcam's 300 s took 7500 s
                # of its clock (W6).
                paths[src] = {
                    "runOnDemand": self._ffmpeg_publish(
                        ["-use_wallclock_as_timestamps", "1", "-analyzeduration", "1000000", "-probesize", "500000",
                         "-i", url], ["-an", "-c:v", "copy"]),
                    "runOnDemandRestart": True,
                    "runOnDemandStartTimeout": START_TIMEOUT,
                }
            local = ["-rtsp_transport", "tcp", "-i", f"rtsp://127.0.0.1:{self.rtsp_port}/{src}"]
            if url.startswith("rtsp"):
                # The camera's picture relayed, its sound to Opus: an FFmpeg, as the
                # sound is go2rtc's and was oxrtc's before W5.
                paths[rec] = {
                    "runOnDemand": self._ffmpeg_publish(local, ["-map", "0:v", "-c:v", "copy", "-map", "0:a?", *opus]),
                    "runOnDemandRestart": True,
                    "runOnDemandStartTimeout": START_TIMEOUT,
                }
            else:
                # A webcam has no sound: its recorder's stream is the picture relayed,
                # MediaMTX's own path read back, with no FFmpeg (go2rtc and oxrtc run
                # none for it either; an FFmpeg that only copied cost MediaMTX a process
                # per webcam, W6).
                paths[rec] = {"source": f"rtsp://127.0.0.1:{self.rtsp_port}/{src}", "rtspTransport": "tcp",
                              "sourceOnDemand": True, "sourceOnDemandStartTimeout": START_TIMEOUT}
            paths[name] = {
                "runOnDemand": self._ffmpeg_publish(
                    local, ["-map", "0:v", *live, *bitrate.ffmpeg_args(self.kbps(cam.index)), "-map", "0:a?", *opus]),
                "runOnDemandRestart": True,
                "runOnDemandStartTimeout": START_TIMEOUT,
            }
        return paths

    @classmethod
    def hls_unsupported(cls, spec: dict) -> str | None:
        return None  # its HLS source (gohlslib) is tried on every origin: what it cannot read is the run's own result

    def paths(self, wants: set[str]) -> dict[str, dict]:
        if self.layout in ("real", "openivr"):
            return self.real_paths()
        ffmpeg = binary("ffmpeg") or "ffmpeg"
        paths: dict[str, dict] = {}
        for cam in self.cameras:
            copy = self.stream(cam.index)
            for name, url in ((copy, cam.main_url), (self.stream(cam.index, sub=True), cam.sub_url)):
                if url:
                    # `rtspTransport` is the RTSP source's; a WHEP one (`whep://`) has none
                    # A recorded path keeps its source open (F19B2): MediaMTX's recorder is not a reader, and
                    # a source started on demand would never start for it - recording on demand records nothing.
                    paths[name] = {"source": url, "sourceOnDemand": not self.record,
                                   **({} if url.startswith(("whep", "http")) else {"rtspTransport": "tcp"}),
                                   # the camera's own stream only, as every contender records it (the substream is
                                   # a second, smaller copy of the same picture: not what the FFmpeg writer takes)
                                   **({"record": False} if self.record and name != copy else {})}
            for want in sorted(wants - {"copy"}):
                if want != "h264":
                    raise ValueError(f"mediamtx adapter: no transcode recipe for {want!r}")
                paths[self.stream(cam.index, want)] = {
                    "runOnDemand": (
                        f"{Path(ffmpeg).as_posix()} -hide_banner -loglevel error -rtsp_transport tcp"
                        f" -i rtsp://127.0.0.1:{self.rtsp_port}/{copy} -an -c:v libx264"
                        " -preset superfast -tune zerolatency -profile:v baseline -g 30 -bf 0"
                        # One picture out per picture in, as openIVR's encode (H264_ENCODE).
                        # Without it FFmpeg encodes at the rate it guessed from the input,
                        # and repeated pictures: in B03 (bench round 1, 2026-11-23) 3 or 4
                        # of MediaMTX's 10 viewers presented 22-27 pictures a second of a
                        # camera that sends 14.3, which read as MediaMTX's frames presented
                        # won (17.0 a second against 14.1) and cost its FFmpegs the extra
                        # encodes.
                        " -fps_mode:v passthrough"
                        # The bench's equal bitrate (bitrate.py), as go2rtc's #bitrate= writes it.
                        + "".join(f" {arg}" for arg in bitrate.ffmpeg_args(self.kbps(cam.index)))
                        + f" -f rtsp -rtsp_transport tcp rtsp://127.0.0.1:{self.rtsp_port}/$MTX_PATH"
                    ),
                    "runOnDemandRestart": True,
                }
        if self.ingest:
            # A published stream has no source path of its own: MediaMTX's catch-all takes the publisher
            # (and the camera's substream is not pulled either). One that stays available while its
            # publisher is away (AA05) is a path of its own, with no source, for `alwaysAvailable`.
            kept = set(self.always["streams"]) if self.always else set()
            for name in self.ingest:
                paths.pop(name, None)
                paths.pop(f"{name}_sub", None)
                if name in kept:
                    paths[name] = {}
            paths["all_others"] = {}
        self._always(paths)
        return paths

    def _always(self, paths: dict[str, dict]) -> None:
        """`alwaysAvailable` on the paths a scenario's `always:` names (F24B1): MediaMTX refuses it beside
        `sourceOnDemand`, so the source is connected all the time; its tracks are the camera's profile's (a source
        whose tracks differ from the declared ones is refused: measured, PLAN-F24-ALWAYS.md 2.1) or, with a file, the
        clip's (`alwaysAvailableFile` excludes the track list)."""
        if not self.always:
            return
        for name in self.always["streams"]:
            path = paths.get(name)
            if path is None:
                raise ValueError(f"mediamtx adapter: always-available stream {name!r} is not one of the paths")
            path.pop("sourceOnDemand", None)
            path["alwaysAvailable"] = True
            if self.always["file"]:
                path["alwaysAvailableFile"] = Path(self.always["file"]).as_posix()
            else:
                path["alwaysAvailableTracks"] = [dict(t) for t in self.always["tracks"]]

    def _record_defaults(self) -> dict:
        """`pathDefaults.record*` (F19B1): the run's `record:` applied to every path (mediamtx.yml's
        own key names, held to by docs/COMPATIBILITY.md's "From MediaMTX" table)."""
        rec = self.record
        template = str((self.record_dir() / "%path/%Y-%m-%d_%H-%M-%S-%f_%z").as_posix())
        if rec is None:  # playback of a tree built ahead of the run (REC2): where to read it, nothing is recorded
            return {"recordPath": template}
        return {
            "record": True,
            "recordPath": template,
            "recordFormat": rec["format"],
            "recordPartDuration": f"{rec['part_ms']}ms",
            "recordSegmentDuration": f"{rec['segment_s']}s",
            "recordDeleteAfter": f"{rec['delete_after_s']}s",
        }

    def config(self, wants: set[str]) -> dict:
        return {
            "logLevel": "info",
            "logDestinations": ["stdout"],
            "authMethod": "internal",
            "authInternalUsers": [
                # X01's attacker speaks from 127.0.0.2 and up (options: allow_ips): the same access as the viewer's
                {"user": "any", "pass": "",
                 "ips": [self.options.get("allow_ips", "127.0.0.1/32"), *(["10.77.0.0/30"] if self.in_lab else [])],
                 "permissions": [{"action": "publish"}, {"action": "read"}, {"action": "api"}, {"action": "playback"}]},
            ],
            "api": True,
            "apiAddress": f"127.0.0.1:{self.api_port}",
            "metrics": False,
            "pprof": False,
            "playback": False,
            "rtsp": True,
            "rtspTransports": ["tcp"],
            "rtspEncryption": "no",
            "rtspAddress": f"127.0.0.1:{self.rtsp_port}",
            "rtpAddress": f"127.0.0.1:{self.rtp_port}",
            "rtcpAddress": f"127.0.0.1:{self.rtcp_port}",
            "rtmp": self.rtmp,
            **({"rtmpAddress": f"127.0.0.1:{self.rtmp_port}", "rtmpEncryption": "no"} if self.rtmp else {}),
            "hls": bool(self.outputs),
            "srt": False,
            # MediaMTX 1.21 listens for MoQ on :8892 and :8893 by default, and a lane's own MoQ server
            # may hold them: the bench does not read over MoQ, and a listener that cannot bind stops it.
            "moq": False,
            **({"hlsAddress": f"127.0.0.1:{self.hls_port}", "hlsVariant": "lowLatency"} if self.outputs else {}),
            "webrtc": True,
            "webrtcAddress": f"{'0.0.0.0' if self.in_lab else '127.0.0.1'}:{self.webrtc_http_port}",
            # every interface, as for go2rtc (servers/go2rtc.py says why)
            "webrtcLocalUDPAddress": f":{self.webrtc_port}",
            "webrtcLocalTCPAddress": "",
            "webrtcIPsFromInterfaces": True,
            "webrtcAdditionalHosts": ["127.0.0.1", *([self.viewer_host] if self.in_lab else [])],
            # No STUN, as for go2rtc: a public STUN server is not the server's speed.
            "webrtcICEServers2": [],
            "playback": bool(self.record or self.playback),
            **({"playbackAddress": f"127.0.0.1:{self.playback_port}"} if self.record or self.playback else {}),
            **({"pathDefaults": self._record_defaults()} if self.record or self.playback else {}),
            "paths": self.paths(wants),
        }

    def config_name(self) -> str:
        return "mediamtx.yml"

    def config_text(self, wants: set[str]) -> str:
        return yaml.safe_dump(self.config(wants), sort_keys=False)

    def argv(self, config: Path) -> list[str]:
        return [self.binary_path() or self.binary_name, str(config)]

    def health_url(self) -> str:
        return f"http://127.0.0.1:{self.api_port}/v3/paths/list"

    def whep_url(self, stream: str) -> str:
        return f"http://{self.viewer_host}:{self.webrtc_http_port}/{stream}/whep"

    def publish_url(self, stream: str) -> str | None:
        """WHIP: `POST /<path>/whip` on the WebRTC listener, a path that `all_others` takes (the bench's ingest paths)."""
        return f"http://127.0.0.1:{self.webrtc_http_port}/{stream}/whip"

    def publish_page(self, stream: str) -> dict | None:
        """MediaMTX's own page: devices, codec and bitrate to choose, a button to press."""
        return {"driver": "mediamtx", "url": f"http://127.0.0.1:{self.webrtc_http_port}/{stream}/publish"}

    def publish_ready(self) -> bool:
        return self.healthy() and self.request("OPTIONS", self.publish_url("x") or "")[0] in (200, 204)

    hostile_unsupported = {
        "ice_tcp": "MediaMTX's WebRTC ICE-TCP listener is off unless webrtcLocalTCPAddress is set (the bench leaves it off)",
        "ws": "MediaMTX has no WebSocket route",
    }

    def hostile_listeners(self) -> dict[str, int | None]:
        # the HTTP listener a viewer's WHEP offer goes to is the WebRTC one; the control API is another listener
        return {"http": self.webrtc_http_port, "rtsp": self.rtsp_port, "ice_tcp": None}

    def version(self) -> str | None:
        from common import binary_version

        return binary_version(self.binary_path(), ["--version"])

    def describe(self) -> dict:
        facts = super().describe()
        facts["ports"].update(webrtc_http=self.webrtc_http_port, rtp=self.rtp_port, rtcp=self.rtcp_port,
                              hls=self.hls_port if self.outputs else None)
        return facts


ADAPTER = Mediamtx
