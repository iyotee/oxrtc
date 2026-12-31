"""What the oxrtc binary under test serves of RTMP and FLV, asked of the binary itself (F10).

The harness is written before oxrtc's RTMP (F10's server, client and FLV steps land one at a time), and a
session must say "oxrtc has no run, and why" instead of failing every run. So one short-lived instance of the
binary is started and tried as the scenarios will use it:

- `flv`: `/api/stream.flv` is in its OpenAPI description (a test holds that file to the routes both ways);
- `whip-ingest`: `/api/webrtc` takes `dst` (WHIP: the OpenAPI description of the route says so);
- `whip-page`: `GET /webrtc.html?dst=...` is a page that reads `dst` (go2rtc's publish page, which a browser camera
  is published through; PW4);
- `webrtc-pull`: `/api/schemes` lists `webrtc`, the source scheme of a pulled WebRTC peer (F29; pull_keys.py): until it
  does, a pulled scenario has no oxrtc run and the session says why;
- `hass-source`: `/api/schemes` lists `hass`, the source scheme of a Home Assistant camera (N-HASS; hass_keys.py);
- `rtsptoweb-shim`, `rtsptowebrtc-shim`: the OpenAPI description has `/stream/{id}/add` (RTSPtoWeb's API, HASSHM1) and
  `/stream` (the older server's POST, HASSHM2): shim_keys.py;
- `onvif-source`: `/api/schemes` lists `onvif`, the source scheme of an ONVIF camera (F18 OVB; onvif_keys.py);
- `onvif-server`: the OpenAPI description has the route `/onvif/{rest}` (oxrtc as an ONVIF device, OVC3);
- `onvif-discovery`: the OpenAPI description has `/api/onvif` (the discovery client's route, OVD1/OVB);
- `rtmp-ingest`: FFmpeg publishes into a stream with no source over its `rtmp.listen`, and the stream is
  then described on its RTSP port;
- `rtmp-play`: FFmpeg reads one picture of that publication back over RTMP;
- the HLS source (`hls_missing`, hls_keys.py): a stream whose source is an HLS playlist answers a DESCRIBE.

The listener is tried rather than `/api/schemes` alone: the scheme `rtmp` is the pull source's (F10's client
half), which lands apart from the listener.
"""

from __future__ import annotations

import functools
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

import record_keys
from common import Child, binary, wait_until
from families.start import describe_ok, listening
from hls_src.origin import Origin
from servers.base import Camera

STREAM = "probe"
#: The longest the probe waits for the publication to show, or for one picture of it.
WAIT_S = 10.0


def _publisher_argv(ffmpeg: str, url: str) -> list[str]:
    return [ffmpeg, "-hide_banner", "-nostdin", "-loglevel", "error", "-re", "-f", "lavfi",
            "-i", "testsrc2=size=64x64:rate=10", "-t", "30", "-c:v", "libx264", "-preset", "ultrafast",
            "-g", "10", "-pix_fmt", "yuv420p", "-f", "flv", url]


def _reads_a_picture(ffmpeg: str, url: str) -> bool:
    argv = [ffmpeg, "-hide_banner", "-nostdin", "-loglevel", "error", "-rw_timeout", str(int(WAIT_S * 1e6)),
            "-i", url, "-map", "0:v:0", "-frames:v", "1", "-f", "null", "-"]
    try:
        return subprocess.run(argv, capture_output=True, timeout=WAIT_S + 2, check=False).returncode == 0  # noqa: S603
    except (OSError, subprocess.TimeoutExpired):
        return False


#: record.part_ms short enough that a probe of a few seconds sees a segment file appear
#: (F19B1): the segment itself, never a part, is a file of its own (3.2).
_PROBE_RECORD = {**record_keys.DEFAULTS, "part_ms": 100}


def describes_whip(description: bytes) -> bool:
    """Whether the OpenAPI description gives `POST /api/webrtc` a `dst` (the stream a publisher's offer is for)."""
    text = description.decode("utf-8", "replace")
    head, sep, rest = text.partition("\n  /api/webrtc:")
    if not sep:
        return False
    block = rest.split("\n  /", 1)[0]
    return "parameters/dst" in block or "name: dst" in block


def lists_webrtc_source(schemes: bytes) -> bool:
    """Whether `GET /api/schemes` (a JSON list of the schemes a source may have) names `webrtc`."""
    return lists_scheme(schemes, "webrtc")


def lists_scheme(schemes: bytes, scheme: str) -> bool:
    """Whether `GET /api/schemes` names `scheme`."""
    try:
        listed = json.loads(schemes.decode("utf-8", "replace"))
    except ValueError:
        return False
    return isinstance(listed, list) and scheme in listed


def describes_route(description: bytes, route: str) -> bool:
    """Whether the OpenAPI description has a path that starts with `route` (a path line is `  /api/x:` at two spaces)."""
    return any(line.startswith(f"  {route}") and line.rstrip().endswith(":")
               for line in description.decode("utf-8", "replace").splitlines())


def is_publish_page(status: int, body: bytes) -> bool:
    """Whether `GET /webrtc.html` answered with a page that reads the `dst` query (a browser camera's page)."""
    return status == 200 and b"dst" in body


@functools.lru_cache(maxsize=4)
def missing(server_cls) -> dict[str, str]:
    """feature -> why this binary has no run of a scenario that needs it (empty: it has them all)."""
    workdir = Path(tempfile.mkdtemp(prefix="oxrtc-probe-"))
    server = server_cls(workdir, [], rtmp=True, ingest={STREAM: "rtmp"}, record=_PROBE_RECORD)
    publisher = None
    try:
        server.start({"copy"})
        out: dict[str, str] = {}
        status, description = server.request("GET", f"http://127.0.0.1:{server.api_port}/api/openapi.yaml")
        if status != 200 or b"/api/stream.flv:" not in description:
            out["flv"] = "this oxrtc binary has no /api/stream.flv yet"
        if not describes_whip(description):
            out["whip-ingest"] = "this oxrtc binary has no WHIP yet (/api/webrtc has no dst in its OpenAPI description)"
        page = server.request("GET", f"http://127.0.0.1:{server.api_port}/webrtc.html?dst={STREAM}")
        if not is_publish_page(*page):
            out["whip-page"] = "this oxrtc binary serves no publish page yet (/webrtc.html does not read dst)"
        status, schemes = server.request("GET", f"http://127.0.0.1:{server.api_port}/api/schemes")
        if status != 200 or not lists_webrtc_source(schemes):
            out["webrtc-pull"] = "this oxrtc binary has no WebRTC source yet (/api/schemes does not list webrtc)"
        if status != 200 or not lists_scheme(schemes, "hass"):
            out["hass-source"] = "this oxrtc binary has no Home Assistant source yet (/api/schemes does not list hass)"
        if not describes_route(description, "/stream/{id}/add"):
            out["rtsptoweb-shim"] = "this oxrtc binary has no RTSPtoWeb shim yet (no /stream/{id}/add route in its OpenAPI description)"
        if not describes_route(description, "/stream:"):
            out["rtsptowebrtc-shim"] = "this oxrtc binary has no RTSPtoWebRTC POST /stream yet (no /stream route in its OpenAPI description)"
        if status != 200 or not lists_scheme(schemes, "onvif"):
            out["onvif-source"] = "this oxrtc binary has no ONVIF source yet (/api/schemes does not list onvif)"
        if not describes_route(description, "/onvif/"):
            out["onvif-server"] = "this oxrtc binary is no ONVIF device yet (no /onvif/ route in its OpenAPI description)"
        if not describes_route(description, "/api/onvif"):
            out["onvif-discovery"] = "this oxrtc binary has no ONVIF discovery yet (no /api/onvif route in its OpenAPI description)"
        if not listening(server.rtmp_port):
            why = "this oxrtc binary opens no RTMP listener (rtmp.listen is not served yet)"
            return {**out, "rtmp-ingest": why, "rtmp-play": why, "record": why,
                    "playback": "this oxrtc binary opens no RTMP listener, so there is nothing to record"}
        ffmpeg = binary("ffmpeg") or "ffmpeg"
        publisher = Child("probe-publisher", _publisher_argv(ffmpeg, server.rtmp_url(STREAM)),
                          workdir / "publisher.log").start()
        wait_until(lambda: describe_ok(server.rtsp_port, STREAM, 2.0) or not publisher.alive(), WAIT_S)
        if not describe_ok(server.rtsp_port, STREAM, 2.0):
            why = "this oxrtc binary does not take an RTMP publication"
            return {**out, "rtmp-ingest": why, "rtmp-play": f"{why}, so its RTMP play could not be tried",
                    "record": f"{why}, so recording it could not be tried",
                    "playback": f"{why}, so recording it could not be tried"}
        if not _reads_a_picture(ffmpeg, server.rtmp_url(STREAM)):
            out["rtmp-play"] = "this oxrtc binary does not serve a stream over RTMP"
        if not wait_until(lambda: _has_segment(server.record_dir()), WAIT_S):
            why = "this oxrtc binary does not write record: yet (crates/record is not wired into App::config, W2)"
            out["record"] = why
            out["playback"] = f"{why}, so there is nothing to read back"
        elif server.request("GET", f"http://127.0.0.1:{server.playback_port}/list?path={STREAM}")[0] == 0:
            out["playback"] = "this oxrtc binary opens no playback.listen yet (P3)"
        return out
    except (OSError, RuntimeError) as err:
        why = f"the oxrtc probe failed: {type(err).__name__}: {str(err).splitlines()[0][:200]}"
        return dict.fromkeys(("flv", "rtmp-ingest", "rtmp-play", "record", "playback", "whip-ingest", "whip-page",
                              "webrtc-pull", "hass-source", "rtsptoweb-shim", "rtsptowebrtc-shim", "onvif-source", "onvif-server", "onvif-discovery"), why)
    finally:
        if publisher is not None:
            publisher.stop()
        server.stop()
        shutil.rmtree(workdir, ignore_errors=True)


def _rtsp_publisher_argv(ffmpeg: str, url: str) -> list[str]:
    return [ffmpeg, "-hide_banner", "-nostdin", "-loglevel", "error", "-re", "-f", "lavfi",
            "-i", "testsrc2=size=64x64:rate=10", "-t", "30", "-c:v", "libx264", "-preset", "ultrafast",
            "-g", "10", "-pix_fmt", "yuv420p", "-f", "rtsp", "-rtsp_transport", "tcp", url]


@functools.lru_cache(maxsize=4)
def record_missing(server_cls) -> dict[str, str]:
    """`record` and `playback` of this binary, asked over RTSP (F19B2): a camera published into the server by FFmpeg
    must leave a segment on disk (`record`), and `playback.listen` must answer `/list` (`playback`). The RTMP probe
    above cannot say it for a binary with no RTMP listener, which is a binary that may record all the same."""
    workdir = Path(tempfile.mkdtemp(prefix="oxrtc-probe-rec-"))
    server = server_cls(workdir, [], options={"rtsp_publish": "any"}, record=_PROBE_RECORD)
    publisher = None
    try:
        server.start({"copy"})
        ffmpeg = binary("ffmpeg") or "ffmpeg"
        publisher = Child("probe-publisher", _rtsp_publisher_argv(ffmpeg, f"rtsp://127.0.0.1:{server.rtsp_port}/{STREAM}"),
                          workdir / "publisher.log").start()
        if not wait_until(lambda: _has_segment(server.record_dir()), WAIT_S):
            why = "this oxrtc binary writes no recording for a stream published over RTSP (record: not wired, W3)"
            return {"record": why, "playback": f"{why}, so there is nothing to read back"}
        if server.request("GET", f"http://127.0.0.1:{server.playback_port}/list?path={STREAM}")[0] == 0:
            return {"playback": "this oxrtc binary opens no playback.listen yet (P3)"}
        return {}
    except (OSError, RuntimeError) as err:
        why = f"the oxrtc record probe failed: {type(err).__name__}: {str(err).splitlines()[0][:200]}"
        return {"record": why, "playback": why}
    finally:
        if publisher is not None:
            publisher.stop()
        server.stop()
        shutil.rmtree(workdir, ignore_errors=True)


def _hls_vod_argv(ffmpeg: str, segment: str, encrypted: bool) -> list[str]:
    """A short VOD playlist of a tiny picture, written into the working directory."""
    argv = [ffmpeg, "-hide_banner", "-nostdin", "-loglevel", "error", "-f", "lavfi", "-i",
            "testsrc2=size=64x64:rate=10", "-t", "20", "-c:v", "libx264", "-preset", "ultrafast", "-g", "10",
            "-pix_fmt", "yuv420p", "-f", "hls", "-hls_time", "1", "-hls_list_size", "0"]
    if segment != "mpegts":
        argv += ["-hls_segment_type", "fmp4"]
    if encrypted:
        argv += ["-hls_key_info_file", "keyinfo"]
    return [*argv, "index.m3u8"]


@functools.lru_cache(maxsize=8)
def hls_missing(server_cls, segment: str, encrypted: bool) -> str | None:
    """Why this binary does not read an HLS playlist of this kind as a source of its own (N-HLS-SRC), or None: a
    stream whose source is the playlist's address must answer a DESCRIBE. The `http` scheme is the Motion JPEG
    webcam's too, so the binary is tried and not asked for its schemes."""
    workdir = Path(tempfile.mkdtemp(prefix="oxrtc-probe-hls-"))
    server = origin = None
    try:
        folder = workdir / "www"
        folder.mkdir()
        if encrypted:
            (folder / "key.bin").write_bytes(b"0123456789abcdef")
            (folder / "keyinfo").write_text("key.bin\nkey.bin\n", encoding="ascii")
        subprocess.run(_hls_vod_argv(binary("ffmpeg") or "ffmpeg", segment, encrypted), cwd=folder,  # noqa: S603
                       check=True, capture_output=True, timeout=60)
        origin = Origin(root=folder).start()
        server = server_cls(workdir / "server", [Camera(1, f"{origin.url}/index.m3u8", None)])
        server.start({"copy"})
        if wait_until(lambda: describe_ok(server.rtsp_port, server.stream(1), 5.0), WAIT_S):
            return None
        kind = f"{'AES-128 ' if encrypted else ''}{segment}"
        return f"this oxrtc binary does not read a {kind} HLS playlist natively yet (no DESCRIBE answer of its stream)"
    except (OSError, RuntimeError, subprocess.SubprocessError) as err:
        return f"the oxrtc HLS probe failed: {type(err).__name__}: {str(err).splitlines()[0][:200]}"
    finally:
        if server is not None:
            server.stop()
        if origin is not None:
            origin.stop()
        shutil.rmtree(workdir, ignore_errors=True)


def _has_segment(record_dir: Path) -> bool:
    """A recorded segment (any file) exists anywhere under `record_dir` yet."""
    return record_dir.is_dir() and any(record_dir.rglob("*.*"))
