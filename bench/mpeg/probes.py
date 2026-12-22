"""MPG1's non-browser probes: what ffprobe and ffmpeg make of a URL, and the camera's own RTP as FFmpeg sends it.

Every function returns a JSON-able dict and never raises on a refusal: a server that answers 404 or a stream
FFmpeg cannot open is a result ("error" with the tail of FFmpeg's own message), not a failure of the harness.
"""

from __future__ import annotations

import base64
import json
import re
import socket
import subprocess
import time
from pathlib import Path

from common import Child, binary, free_udp_port

ENTRIES = "stream=index,codec_type,codec_name,codec_tag_string,profile,width,height,pix_fmt,sample_rate,channels,channel_layout,r_frame_rate,bit_rate"


def _tail(text: bytes | str, size: int = 400) -> str:
    text = text.decode("utf-8", "replace") if isinstance(text, bytes) else text
    return " | ".join(line.strip() for line in text.strip().splitlines()[-4:])[-size:]


def ffprobe_url(url: str, *args: str, timeout: float = 25.0, count: bool = False) -> dict:
    """The streams ffprobe finds at `url` (RTSP over TCP when it is an rtsp:// address)."""
    argv = [binary("ffprobe") or "ffprobe", "-v", "error", "-analyzeduration", "3000000", "-probesize", "2000000"]
    if url.startswith("rtsp://"):
        argv += ["-rtsp_transport", "tcp"]
    entries = ENTRIES + (",nb_read_packets,duration" if count else "")
    argv += [*args, *(["-count_packets"] if count else []), "-show_entries", entries, "-of", "json", url]
    try:
        done = subprocess.run(argv, capture_output=True, timeout=timeout)  # noqa: S603
    except subprocess.TimeoutExpired:
        return {"error": f"ffprobe timed out after {timeout:.0f} s"}
    try:
        streams = json.loads(done.stdout or b"{}").get("streams", [])
    except json.JSONDecodeError:
        streams = []
    out: dict = {"streams": [{k: v for k, v in s.items() if v not in (None, "N/A", "unknown", "0/0")} for s in streams]}
    if done.returncode or not streams:
        out["error"] = _tail(done.stderr) or "no stream"
    return out


def decode_url(url: str, seconds: float = 2.5, timeout: float = 30.0) -> dict:
    """Decode `seconds` of `url` with FFmpeg into the null muxer: the frames and samples it makes, or why not."""
    argv = [binary("ffmpeg") or "ffmpeg", "-hide_banner", "-nostdin", "-v", "warning", "-stats"]
    if url.startswith("rtsp://"):
        argv += ["-rtsp_transport", "tcp"]
    argv += ["-i", url, "-t", f"{seconds}", "-f", "null", "-"]
    try:
        done = subprocess.run(argv, capture_output=True, timeout=timeout)  # noqa: S603
    except subprocess.TimeoutExpired:
        return {"error": f"ffmpeg timed out after {timeout:.0f} s"}
    text = done.stderr.decode("utf-8", "replace")
    lines = text.replace("\r", "\n").splitlines()
    stats = [line for line in lines if "time=" in line and "speed=" in line]
    frames = re.search(r"frame=\s*(\d+)", stats[-1]) if stats else None
    clock = re.search(r"time=([\d:.]+)", stats[-1]) if stats else None
    frames, clock = (int(frames.group(1)) if frames else 0), (clock.group(1) if clock else "")
    warnings = [line.strip() for line in lines if line.strip() and line not in stats][:6]
    return {"exit": done.returncode, "frames": frames, "time": clock, "messages": warnings}


def http_head(url: str, timeout: float = 8.0, read: int = 0) -> dict:
    """Status, content type and the first `read` bytes of a URL (urllib; loopback only)."""
    import urllib.error
    import urllib.request

    try:
        with urllib.request.urlopen(url, timeout=timeout) as response:  # noqa: S310 - loopback
            body = response.read(read) if read else b""
            return {"status": response.status, "type": response.headers.get("content-type", ""), "body": body}
    except urllib.error.HTTPError as err:
        return {"status": err.code, "type": err.headers.get("content-type", ""), "body": err.read(300)}
    except OSError as err:
        return {"status": 0, "type": "", "body": str(err).encode()}


def camera_rtp(clip: Path, workdir: Path, seconds: float = 2.0, rtpflags: str = "") -> dict:
    """The camera's own RTP: FFmpeg's RTP muxer sends `clip` (-c copy, real time) to a UDP socket of ours.

    Returns the SDP FFmpeg writes (`-sdp_file`) and every packet of `seconds`, before any server touches them.
    """
    port = free_udp_port()
    sdp_file = workdir / f"{clip.stem}.camera.sdp"
    workdir.mkdir(parents=True, exist_ok=True)
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", port))
    sock.settimeout(0.3)
    argv = [binary("ffmpeg") or "ffmpeg", "-hide_banner", "-loglevel", "error", "-re", "-i", str(clip), "-t", f"{seconds}",
            "-c", "copy", *(["-rtpflags", rtpflags] if rtpflags else []), "-f", "rtp", "-sdp_file", str(sdp_file), f"rtp://127.0.0.1:{port}"]
    child = Child("camera_rtp", argv, workdir / f"{clip.stem}.camera.log").start()
    packets: list[dict] = []
    start = time.monotonic()
    try:
        while time.monotonic() - start < seconds + 6:
            try:
                data, _ = sock.recvfrom(65536)
            except TimeoutError:
                if not child.alive():
                    break
                continue
            # RTCP shares the port only when muxed (rtcp-mux): sender reports start 0x80 0xC8 (pt 200..204)
            if len(data) >= 12 and not (200 <= data[1] <= 204):
                packets.append({"track": 0, "t_ms": round((time.monotonic() - start) * 1000, 1), "data": data})
    finally:
        child.stop()
        sock.close()
    sdp = sdp_file.read_text(encoding="utf-8", errors="replace") if sdp_file.is_file() else ""
    return {"sdp": sdp, "packets": packets, "tail": child.tail(4)}


def packets_json(packets: list[dict]) -> list[dict]:
    return [{"track": p["track"], "t_ms": p["t_ms"], "data": base64.b64encode(p["data"]).decode()} for p in packets]
