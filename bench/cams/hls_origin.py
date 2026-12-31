"""The camera of an HLS-origin scenario (hls_keys.py): the bench camera's media, served as HLS.

One FFmpeg per camera reads the camera's media at real time, looping, as for the other scenarios, and has two
kinds of output from that one reading: the RTSP publications to the camera server (which `calibrate()` reads the
emitter's clock from, as in every scenario) and the HLS packaging. So the frame code's latency is against the same
clock the RTSP scenarios use: the instant the camera emitted the picture, whatever the origin then does with it.

- `mpegts`, `fmp4`: FFmpeg's `hls` muxer writes into a directory of the run, served by `hls_src/origin.py` on a free
  loopback port; the origin logs every request, which is the run's count of what each server asks of it.
- `lowlatency`: a MediaMTX of the bench's own (never the server under test) takes the camera by RTSP and serves
  Low-Latency HLS.
- `variants: 2`: the multivariant playlist is written here (FFmpeg cannot name a bandwidth for a copied stream).
- `encrypted`: AES-128 segments with the key file beside them.
"""

from __future__ import annotations

import secrets
import shutil
import sys
import time
import urllib.request
from dataclasses import dataclass, field
from http.cookiejar import CookieJar
from pathlib import Path
from urllib.parse import urljoin

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from cams.media import Profile  # noqa: E402
from cams.mtx_server import MediamtxCameraServer  # noqa: E402
from cams.publisher import Publisher  # noqa: E402
from common import Child, binary, free_port, wait_until  # noqa: E402
from hls_src.origin import Origin  # noqa: E402
from hls_src.summary import summarize, window  # noqa: E402

#: The renditions of `variants: 2`, best first: (name, the media file's video track, bandwidth, width, height).
RENDITIONS = ("main", "sub")


def playlist_name(spec: dict, rendition: str) -> str:
    """The media playlist of a rendition (`index.m3u8` when there is only one)."""
    return "index.m3u8" if spec["variants"] == 1 else f"{rendition}.m3u8"


def master_playlist(profile: Profile) -> str:
    """The multivariant playlist of `variants: 2`: the camera's main stream, then its substream."""
    lines = ["#EXTM3U", "#EXT-X-VERSION:6", "#EXT-X-INDEPENDENT-SEGMENTS"]
    for name, rate, width, height in (("main", profile.bitrate, profile.width, profile.height),
                                      ("sub", profile.sub_bitrate, profile.sub_width, profile.sub_height)):
        bandwidth = int(Profile(bitrate=rate).bits_per_second() * 1.1) + 64_000
        lines += [f"#EXT-X-STREAM-INF:BANDWIDTH={bandwidth},RESOLUTION={width}x{height}", f"{name}.m3u8"]
    return "\n".join(lines) + "\n"


def hls_outputs(spec: dict, profile: Profile, folder: Path) -> list[str]:
    """The FFmpeg arguments after the input for the file packaging (mpegts, fmp4) of one camera, written into
    `folder` (the process's working directory: FFmpeg puts an fMP4 init segment there, whatever the path)."""
    out: list[str] = []
    renditions = RENDITIONS[: spec["variants"]]
    for track, rendition in enumerate(renditions):
        prefix = "seg" if spec["variants"] == 1 else rendition
        out += ["-map", f"0:v:{track}"]
        if spec["audio"]:
            out += ["-map", "0:a:0?"]
        out += ["-c", "copy", "-f", "hls", "-hls_time", str(spec["segment_s"]), "-hls_list_size", str(spec["window"]),
                # segments kept beyond the list, so that a reader that starts at the oldest one (go2rtc) still gets it
                "-hls_delete_threshold", "3",
                "-hls_flags", "delete_segments+independent_segments+temp_file"]
        if spec["segment"] == "fmp4":
            if profile.codec == "h265":
                out += ["-tag:v", "hvc1"]
            out += ["-hls_segment_type", "fmp4", "-hls_fmp4_init_filename", f"{prefix}_init.mp4",
                    "-hls_segment_filename", f"{prefix}_%05d.m4s"]
        else:
            out += ["-bsf:v", "h264_mp4toannexb" if profile.codec == "h264" else "hevc_mp4toannexb",
                    "-hls_segment_filename", f"{prefix}_%05d.ts"]
        if spec["encrypted"]:
            out += ["-hls_key_info_file", "keyinfo"]
        out.append((folder / playlist_name(spec, rendition)).as_posix())
    return out


def prepare_folder(spec: dict, profile: Profile, folder: Path) -> None:
    """A clean directory for one camera's segments, with the key and the multivariant playlist it needs."""
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    if spec["encrypted"]:
        (folder / "key.bin").write_bytes(secrets.token_bytes(16))
        # line 1: the key's URI in the playlist; line 2: the file FFmpeg reads (relative to its working directory)
        (folder / "keyinfo").write_text("key.bin\nkey.bin\n", encoding="ascii")
    if spec["variants"] == 2:
        (folder / "index.m3u8").write_text(master_playlist(profile), encoding="utf-8")


def listed_segments(text: str) -> int:
    """How many real segments a media playlist lists (an EXT-X-GAP one, MediaMTX's padding, is none)."""
    count = 0
    gap = False
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("#EXT-X-GAP"):
            gap = True
        elif line and not line.startswith("#"):
            count += 0 if gap else 1
            gap = False
    return count


@dataclass
class HlsPackager(MediamtxCameraServer):
    """The MediaMTX that makes the camera's Low-Latency HLS: RTSP in, HLS out, everything else off."""

    spec: dict = field(default_factory=dict)
    hls_port: int = field(default_factory=free_port)

    def config(self) -> dict:
        config = super().config()
        config.update({
            "webrtc": False,
            "hls": True,
            "hlsAddress": f"127.0.0.1:{self.hls_port}",
            "hlsEncryption": False,
            "hlsVariant": "lowLatency",
            "hlsAlwaysRemux": True,
            "hlsSegmentCount": self.spec["window"],
            "hlsSegmentDuration": f"{self.spec['segment_s']}s",
            "hlsPartDuration": f"{self.spec['part_ms']}ms",
        })
        config["paths"] = {f"cam{i}": {} for i in range(1, self.cameras + 1)}
        return config

    def playlist_url(self, camera: int) -> str:
        return f"http://127.0.0.1:{self.hls_port}/cam{camera}/index.m3u8"


@dataclass
class HlsPublisher(Publisher):
    """Camera `index`'s one FFmpeg: the camera server's publications and the HLS packaging of the same reading."""

    spec: dict = field(default_factory=dict)
    folder: Path = Path(".")
    packager: HlsPackager | None = None

    def argv(self, ffmpeg: str) -> list[str]:
        argv = super().argv(ffmpeg)
        if self.packager is None:
            return argv + hls_outputs(self.spec, self.profile, self.folder)
        annexb = "h264_mp4toannexb" if self.profile.codec == "h264" else "hevc_mp4toannexb"
        audio = ["-map", "0:a:0?"] if self.spec["audio"] else []
        return argv + ["-map", "0:v:0", *audio, "-c", "copy", "-bsf:v", annexb, "-f", "rtsp", "-rtsp_transport", "tcp",
                       self.packager.url(f"cam{self.index}")]

    def start(self) -> "HlsPublisher":
        ffmpeg = binary("ffmpeg")
        if ffmpeg is None:
            raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG)")
        if self.packager is None:
            prepare_folder(self.spec, self.profile, self.folder)
        self.child = Child(f"cam{self.index}", self.argv(ffmpeg), self.workdir / f"cam{self.index}.log",
                           cwd=self.folder if self.packager is None else None).start()
        self.started_wall_ms = time.time() * 1000
        return self

    def wait_ready(self, timeout: float = 20) -> None:
        """The publications are live and the playlist lists a full window: a live origin has run before anyone
        reads it (a server that starts at its oldest segment has a whole window to be behind)."""
        super().wait_ready(timeout)
        limit = self.spec["window"] * self.spec["segment_s"] + 30
        if not wait_until(self._window_full, limit):
            tail = self.child.tail() if self.child else ""
            raise RuntimeError(f"camera {self.index}'s HLS playlist never held a full window:\n{tail}")

    def _window_full(self) -> bool:
        if self.packager is None:
            return all((self.folder / playlist_name(self.spec, r)).is_file()
                       and listed_segments((self.folder / playlist_name(self.spec, r)).read_text(encoding="utf-8"))
                       >= self.spec["window"] for r in RENDITIONS[: self.spec["variants"]])
        return listed_segments(media_playlist(self.packager.playlist_url(self.index))) >= self.spec["window"]


def media_playlist(master_url: str) -> str:
    """The first media playlist a multivariant URL names (itself when it is one), "" while there is none."""
    opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(CookieJar()))
    try:
        with opener.open(master_url, timeout=5) as resp:  # noqa: S310 - loopback
            text, final = resp.read().decode("utf-8"), resp.url
        if "#EXT-X-STREAM-INF" not in text:
            return text
        uri = next(line for line in text.splitlines() if line.strip() and not line.startswith("#"))
        with opener.open(urljoin(final, uri.strip()), timeout=15) as resp:  # noqa: S310 - loopback
            return resp.read().decode("utf-8")
    except (OSError, StopIteration, UnicodeDecodeError):
        return ""


class HlsOrigin:
    """The HLS side of a run: the origin of every camera's playlist and the publishers that feed it."""

    def __init__(self, spec: dict, workdir: Path, cameras: int) -> None:
        self.spec = spec
        self.workdir = workdir
        self.cameras = cameras
        self.origin: Origin | None = None
        self.packager: HlsPackager | None = None

    def start(self) -> "HlsOrigin":
        self.workdir.mkdir(parents=True, exist_ok=True)
        if self.spec["segment"] == "lowlatency":
            self.packager = HlsPackager(self.workdir / "packager", self.cameras, spec=self.spec)
            self.packager.start()
        else:
            # Origin's defaults are a well-behaved origin: ranges, ETags, gzip of a playlist on request, keep-alive.
            self.origin = Origin(root=self.workdir / "www", log_path=self.workdir / "origin-requests.jsonl").start()
        return self

    def url(self, camera: int) -> str:
        """The playlist a server under test is told to read."""
        if self.packager is not None:
            return self.packager.playlist_url(camera)
        assert self.origin is not None
        return f"{self.origin.url}/cam{camera}/index.m3u8"

    def publisher(self, camera: int, media: Path, profile: Profile, cam_server, workdir: Path) -> HlsPublisher:
        return HlsPublisher(camera, media, profile, cam_server, workdir, spec=self.spec,
                            folder=self.workdir / "www" / f"cam{camera}", packager=self.packager)

    def now(self) -> float:
        """The origin's own clock (seconds), to cut the request log to the measured window."""
        return self.origin.age() if self.origin is not None else 0.0

    def facts(self, start: float, end: float) -> dict:
        """What goes into the run's record: the origin, and what the server asked of it during the window (the
        low-latency packager logs no request: HSPR4's counting proxy does that for it)."""
        out: dict = {"kind": "hls", **self.spec, "packager": "mediamtx" if self.packager is not None else "ffmpeg"}
        if self.origin is not None:
            out["requests"] = summarize(window(list(self.origin.log), start, end))
        return out

    def stop(self) -> None:
        if self.origin is not None:
            self.origin.stop()
        if self.packager is not None:
            self.packager.stop()
        shutil.rmtree(self.workdir / "www", ignore_errors=True)

