"""What each reference makes of an audio-only stream on its other outputs (AUD1): MP4, MSE, HLS, FLV, TS, RTMP.

Each probe answers with a small dict: the HTTP status or exit status, the codec FFmpeg's ffprobe finds in what came
back, and the first line of an error. Nothing here judges; run.py keeps the dicts as they are and COMPATIBILITY.md
reads them.
"""

from __future__ import annotations

import json
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from common import binary, contain  # noqa: E402

from . import signal

HERE = Path(__file__).resolve().parent


def run_tool(argv: list[str], timeout: float) -> tuple[int | None, bytes, bytes]:
    """(exit code or None on timeout, stdout, stderr) of one tool, contained so that a stuck one dies with us."""
    proc = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,  # noqa: S603
                            stderr=subprocess.PIPE)
    handle = contain(proc)
    try:
        out, err = proc.communicate(timeout=timeout)
        return proc.returncode, out, err
    except subprocess.TimeoutExpired:
        proc.kill()
        out, err = proc.communicate()
        return None, out, err
    finally:
        if handle is not None:
            handle.close()


def probe_audio(target: str, rtsp: bool = False, timeout: float = 15.0) -> dict:
    """ffprobe's first audio stream of `target` (a URL or a file): codec, rate, channels, bits, or an error."""
    ffprobe = binary("ffprobe")
    if ffprobe is None:
        return {"error": "ffprobe not found"}
    argv = [ffprobe, "-v", "error", "-select_streams", "a:0", "-show_entries",
            "stream=codec_name,codec_tag_string,sample_rate,channels,bits_per_sample,bits_per_raw_sample,sample_fmt",
            "-of", "json"]
    if rtsp:
        argv += ["-rtsp_transport", "tcp"]
    code, out, err = run_tool(argv + [target], timeout)
    if code is None:
        return {"error": "ffprobe timed out"}
    try:
        streams = json.loads(out.decode("utf-8") or "{}").get("streams") or []
    except ValueError:
        streams = []
    if streams:
        return streams[0]
    return {"error": (err.decode("utf-8", "replace").strip().splitlines() or ["no audio stream"])[-1][:200]}


def decode_beeps(target: str, rate: int, channels: int, rtsp: bool = False, seconds: float = 3.0) -> dict:
    """Decodes `seconds` of `target` to 16-bit PCM and finds the beep onsets in it (what a reader of the relay hears)."""
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        return {"error": "ffmpeg not found"}
    argv = [ffmpeg, "-hide_banner", "-loglevel", "error", "-nostats"]
    if rtsp:
        argv += ["-rtsp_transport", "tcp"]
    argv += ["-i", target, "-t", str(seconds), "-f", "s16le", "-ar", str(rate), "-ac", str(channels), "pipe:1"]
    code, out, err = run_tool(argv, seconds + 12)
    if not out:
        return {"samples": 0, "error": (err.decode("utf-8", "replace").strip().splitlines() or ["no output"])[-1][:200]}
    onsets = signal.beep_onsets(out, rate, channels)
    return {"samples": len(out) // (2 * channels), "beeps": len(onsets), "peak": _peak(out)}


def _peak(pcm: bytes) -> float:
    import numpy as np

    return round(float(np.abs(np.frombuffer(pcm, dtype="<i2")).max()) / 32768.0, 3)


def http_fetch(url: str, to: Path | None = None, limit: int = 400_000, timeout: float = 8.0) -> dict:
    """GET `url`: status, content type, bytes read (at most `limit`, or until `timeout`); the body is written to `to`."""
    result: dict = {}
    try:
        with urllib.request.urlopen(url, timeout=timeout) as resp:  # noqa: S310 - loopback
            result["status"] = resp.status
            result["content_type"] = resp.headers.get("Content-Type")
            data = b""
            try:
                while len(data) < limit:
                    chunk = resp.read(min(65536, limit - len(data)))
                    if not chunk:
                        break
                    data += chunk
            except (TimeoutError, OSError):
                pass
    except urllib.error.HTTPError as err:
        result["status"] = err.code
        data = err.read()[:300]
        result["error"] = data.decode("utf-8", "replace").strip()[:200]
        return result
    except (OSError, TimeoutError) as err:
        return {"error": f"{type(err).__name__}: {err}"}
    result["bytes"] = len(data)
    if to is not None and data:
        to.parent.mkdir(parents=True, exist_ok=True)
        to.write_bytes(data)
    elif data and result["status"] == 200 and (result.get("content_type") or "").startswith("text"):
        result["text"] = data.decode("utf-8", "replace")[:600]
    return result


def mse_session(ws_url: str, workdir: Path, label: str, codecs: str | None = None) -> dict:
    node = binary("node")
    if node is None:
        return {"error": "node not found"}
    workdir.mkdir(parents=True, exist_ok=True)
    out = workdir / f"mse-{label}.json"
    out.unlink(missing_ok=True)
    argv = [node, str(HERE / "mse_probe.mjs"), ws_url, str(out)] + ([codecs] if codecs else [])
    run_tool(argv, 20)
    if not out.exists():
        return {"error": "probe wrote nothing"}
    return json.loads(out.read_text(encoding="utf-8"))


def go2rtc_outputs(ref, path: str, workdir: Path, label: str) -> dict:
    """go2rtc's HTTP consumers of one stream: MP4 (plain and `mp4=flac`), HLS, FLV, TS, AAC, and its MSE and MP4 sockets."""
    base = f"http://127.0.0.1:{ref.api_port}/api"
    out: dict = {}
    for name, url, saved in (
        ("stream.mp4", f"{base}/stream.mp4?src={path}&duration=3", "mp4"),
        ("stream.mp4?mp4=flac", f"{base}/stream.mp4?src={path}&mp4=flac&duration=3", "mp4"),
        ("stream.flv", f"{base}/stream.flv?src={path}", "flv"),
        ("stream.ts", f"{base}/stream.ts?src={path}", "ts"),
        ("stream.aac", f"{base}/stream.aac?src={path}", "aac"),
    ):
        file = workdir / f"{label}-{name.replace('?', '_').replace('=', '-')}.{saved}"
        entry = http_fetch(url, file, limit=200_000, timeout=7)
        if file.exists():
            entry["ffprobe"] = probe_audio(str(file))
            file.unlink(missing_ok=True)
        out[name] = entry
    out["stream.m3u8?mp4"] = http_fetch(f"{base}/stream.m3u8?src={path}&mp4", limit=4000, timeout=7)
    out["ws mse"] = mse_session(f"ws://127.0.0.1:{ref.api_port}/api/ws?src={path}", workdir, label + "-mse")
    out["ws mse flac,opus,aac"] = mse_session(f"ws://127.0.0.1:{ref.api_port}/api/ws?src={path}", workdir,
                                              label + "-mse2", "mp4a.40.2,flac,opus")
    return out


def mediamtx_outputs(ref, path: str, workdir: Path, label: str) -> dict:
    """MediaMTX's other readers of one path: RTMP (read by FFmpeg) and HLS (playlist, then the media FFmpeg finds)."""
    out: dict = {}
    out["rtmp"] = probe_audio(f"rtmp://127.0.0.1:{ref.rtmp_port}/{path}", timeout=12)
    hls = f"http://127.0.0.1:{ref.hls_port}/{path}/index.m3u8"
    entry = http_fetch(hls, limit=8000, timeout=12)
    if entry.get("status") == 200:
        entry["ffprobe"] = probe_audio(hls, timeout=15)
    out["hls"] = entry
    return out
