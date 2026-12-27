"""WEB1, part 3: what each reference does with VP8, VP9 and AV1 for MSE, stream.mp4, HLS, snapshots and recording.

    python bench/web_video/measure_media.py [--only CLIP ...] [--what hls mse mp4 record frame]

MediaMTX 1.21.3 (no MSE, no stream.mp4): HLS in its three variants (`lowLatency`, `fmp4`, `mpegts`): the master and
media playlists, the CODECS string, the init segment's box tree, the first segment run through ffprobe; the recorder
(fMP4), run through ffprobe; the paths API's track list.
go2rtc 1.9.15 (no HLS fMP4 for these codecs): `/api/ws` with an `mse` message offering every codec string, `/api/stream.mp4`,
`/api/stream.m3u8`, `/api/frame.jpeg`, `/api/streams`: the status and the error text.

Results: crates/depacketize/tests/data/web_video/media/<server>__<clip>.json, playlists beside them in hls/.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))

from clips import by_name  # noqa: E402
from common import REPO, binary  # noqa: E402
from mp4_boxes import boxes, find, sample_entries  # noqa: E402
from refs import RefServer  # noqa: E402
from ws_min import WebSocket  # noqa: E402

DATA = REPO / "crates" / "depacketize" / "tests" / "data" / "web_video" / "media"
WORK = HERE.parent / "results" / "web_video"
#: The codec strings a page offers: go2rtc's video-rtc.js list is H.264, H.265, AAC, FLAC, Opus; these add the three.
MSE_OFFER = "avc1.640029,hvc1.1.6.L153.B0,mp4a.40.2,opus,vp8,vp09.00.10.08,vp09.02.10.10,av01.0.04M.08"
DEFAULT_CLIPS = ["vp8_rt_640x360", "vp9_p0_640x360", "vp9_p2_640x360", "vp9_ressw_640x360_1280x720", "av1_640x360"]


def get(url: str, limit: int = 4096, timeout: float = 10.0) -> dict:
    """A GET: status, content type, the first `limit` bytes (as text when they are), the time taken."""
    started = time.monotonic()
    try:
        with urllib.request.urlopen(url, timeout=timeout) as resp:  # noqa: S310 - loopback
            body = resp.read(limit)
            return {"status": resp.status, "type": resp.headers.get("Content-Type"), "body": body,
                    "ms": round((time.monotonic() - started) * 1000)}
    except urllib.error.HTTPError as exc:
        return {"status": exc.code, "type": exc.headers.get("Content-Type"), "body": exc.read(limit),
                "ms": round((time.monotonic() - started) * 1000)}
    except (OSError, TimeoutError) as exc:
        return {"status": None, "error": str(exc)[:200], "body": b"", "ms": round((time.monotonic() - started) * 1000)}


def text(resp: dict) -> str | None:
    body = resp.get("body") or b""
    return body.decode("utf-8", "replace")[:600] if body else None


def probe_file(path: Path) -> dict:
    proc = subprocess.run(  # noqa: S603
        [binary("ffprobe"), "-v", "error", "-show_entries",
         "stream=index,codec_name,profile,width,height,pix_fmt,level,codec_tag_string", "-of", "json", str(path)],
        capture_output=True, text=True, timeout=60,
    )
    try:
        return {"streams": json.loads(proc.stdout or "{}").get("streams"), "stderr": proc.stderr.strip()[:300]}
    except json.JSONDecodeError:
        return {"streams": None, "stderr": (proc.stderr or proc.stdout)[:300]}


def count_frames(path: Path) -> int | None:
    """Pictures FFmpeg decodes from a file (`-f null`): the proof that a segment is a stream a decoder takes."""
    proc = subprocess.run(  # noqa: S603
        [binary("ffmpeg"), "-hide_banner", "-nostats", "-v", "error", "-i", str(path), "-map", "0:v:0",
         "-f", "null", "-", "-progress", "pipe:1"],
        capture_output=True, text=True, timeout=120,
    )
    frames = re.findall(r"^frame=(\d+)", proc.stdout, re.MULTILINE)
    return int(frames[-1]) if frames else None


def mediamtx_hls(clip_name: str, variant: str, out_dir: Path) -> dict:
    clip = by_name(clip_name)
    result: dict = {"variant": variant}
    with RefServer("mediamtx", WORK / "media" / "mediamtx" / f"{clip_name}-{variant}",
                   extra={"hlsVariant": variant, "hlsSegmentDuration": "1s", "hlsPartDuration": "200ms"}) as server:
        server.publish(clip)
        server.wait_ready()
        result["paths_api"] = json.loads(get(f"http://127.0.0.1:{server.api_port}/v3/paths/get/cam")["body"] or b"{}")
        result["paths_api"] = {k: result["paths_api"].get(k) for k in ("ready", "tracks", "tracks2")}
        base = f"http://127.0.0.1:{server.hls_port}/cam/"
        master = {}
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            master = get(base + "index.m3u8")
            if master["status"] == 200:
                break
            time.sleep(0.5)
        result["master"] = {"status": master["status"], "text": text(master)}
        stem = f"mediamtx__{clip_name}__{variant}"
        out_dir.mkdir(parents=True, exist_ok=True)
        if master["status"] != 200:
            return result
        master_text = master["body"].decode()
        (out_dir / f"{stem}.master.m3u8").write_text(master_text, encoding="utf-8")
        result["codecs"] = re.findall(r'CODECS="([^"]*)"', master_text)
        media_uri = next((ln for ln in master_text.splitlines() if ln and not ln.startswith("#")), None)
        if media_uri is None:
            return result
        time.sleep(3.0)  # a few segments
        media = get(base + media_uri, 65536)
        result["media"] = {"status": media["status"]}
        if media["status"] != 200:
            result["media"]["text"] = text(media)
            return result
        media_text = media["body"].decode()
        (out_dir / f"{stem}.media.m3u8").write_text(media_text, encoding="utf-8")
        init_uri = re.search(r'#EXT-X-MAP:URI="([^"]+)"', media_text)
        seg_uri = next((ln for ln in media_text.splitlines() if ln and not ln.startswith("#")), None)
        result["media"]["target_duration"] = (re.search(r"#EXT-X-TARGETDURATION:(\d+)", media_text) or [None, None])[1]
        result["media"]["has_parts"] = "#EXT-X-PART:" in media_text
        result["media"]["version"] = (re.search(r"#EXT-X-VERSION:(\d+)", media_text) or [None, None])[1]
        if init_uri:
            init = get(base + init_uri.group(1), 1 << 20)
            result["init"] = {"status": init["status"], "bytes": len(init["body"])}
            if init["status"] == 200:
                tree = boxes(init["body"])
                result["init"]["sample_entries"] = sample_entries(tree)
                (out_dir / f"{stem}.init.mp4").write_bytes(init["body"])
        segments = [ln for ln in media_text.splitlines() if ln and not ln.startswith("#")]
        header = init["body"] if init_uri and init["status"] == 200 else b""
        # the first segment and, if the playlist has one, the second: the first is cut where the muxer was started
        # (mid-GOP for a reader that arrives late), the second starts where a segment boundary falls
        for label, uri in (("segment", seg_uri), ("segment2", segments[1] if len(segments) > 1 else None)):
            if not uri:
                continue
            seg = get(base + uri, 4 << 20)
            result[label] = {"status": seg["status"], "bytes": len(seg["body"])}
            if seg["status"] == 200:
                path = WORK / "media" / "mediamtx" / f"{clip_name}-{variant}" / f"{label}.bin"
                path.write_bytes(header + seg["body"])
                result[label]["ffprobe"] = probe_file(path)
                result[label]["frames_decoded"] = count_frames(path)
    return result


def mediamtx_record(clip_name: str) -> dict:
    clip = by_name(clip_name)
    result: dict = {}
    rec_dir = (WORK / "media" / "mediamtx" / f"{clip_name}-record").resolve()
    extra = {"paths": {"cam": {"record": True}}, "recordFormat": "fmp4", "recordPartDuration": "1s",
             "recordPath": str(rec_dir / "rec" / "%path" / "%Y-%m-%d_%H-%M-%S-%f")}
    with RefServer("mediamtx", rec_dir, extra=extra) as server:
        server.publish(clip)
        server.wait_ready()
        time.sleep(6)
        server.stop_publishers()
        time.sleep(1.5)
    files = sorted((rec_dir / "rec").rglob("*.mp4"))
    result["files"] = [f.name for f in files]
    if files:
        data = files[0].read_bytes()
        result["bytes"] = len(data)
        result["sample_entries"] = sample_entries(boxes(data))
        result["ffprobe"] = probe_file(files[0])
    return result


def go2rtc_probe(clip_name: str, what: set[str]) -> dict:
    clip = by_name(clip_name)
    result: dict = {}
    ffmpeg = binary("ffmpeg")
    with RefServer("go2rtc", WORK / "media" / "go2rtc" / clip_name,
                   extra={"ffmpeg": {"bin": ffmpeg}} if ffmpeg else {}) as server:
        server.publish(clip)
        server.wait_ready()
        api = f"http://127.0.0.1:{server.http_port}/api"
        info = json.loads(get(f"{api}/streams?src=cam", 1 << 16)["body"] or b"{}")
        result["streams_api"] = info.get("producers")
        time.sleep(1.5)  # go2rtc's first WebSocket right after a producer appeared has answered nothing
        if "mse" in what:
            ws = WebSocket(f"ws://127.0.0.1:{server.http_port}/api/ws?src=cam")
            ws.send_text(json.dumps({"type": "mse", "value": MSE_OFFER}))
            msgs = ws.messages(4.0)
            ws.close()
            result["mse"] = [{"kind": k, "at_s": round(t, 2), "text": p.decode("utf-8", "replace")[:300]
                              if k == "text" else None, "bytes": len(p)} for k, p, t in msgs][:12]
            ws = WebSocket(f"ws://127.0.0.1:{server.http_port}/api/ws?src=cam")
            ws.send_text(json.dumps({"type": "mse", "value": "vp09.00.10.08,av01.0.04M.08,vp8"}))
            msgs = ws.messages(4.0)
            ws.close()
            result["mse_only_these_three"] = [{"kind": k, "at_s": round(t, 2), "text": p.decode("utf-8", "replace")[:300]
                                               if k == "text" else None, "bytes": len(p)} for k, p, t in msgs][:12]
        if "mp4" in what:
            for name, url in (("stream_mp4", f"{api}/stream.mp4?src=cam"),
                              ("stream_mp4_codecs", f"{api}/stream.mp4?src=cam&mp4=flac,opus,vp9,av1,vp8")):
                r = get(url, 2048, 8.0)
                result[name] = {"status": r["status"], "type": r.get("type"), "text": text(r), "ms": r["ms"],
                                "error": r.get("error")}
        if "hls" in what:
            r = get(f"{api}/stream.m3u8?src=cam", 4096, 8.0)
            result["stream_m3u8"] = {"status": r["status"], "text": text(r), "ms": r["ms"], "error": r.get("error")}
        if "frame" in what:
            r = get(f"{api}/frame.jpeg?src=cam", 1 << 20, 20.0)
            result["frame_jpeg"] = {"status": r["status"], "type": r.get("type"), "bytes": len(r["body"]),
                                    "text": None if (r.get("type") or "").startswith("image") else text(r),
                                    "ms": r["ms"], "error": r.get("error")}
    return result


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--only", nargs="*", default=DEFAULT_CLIPS)
    parser.add_argument("--what", nargs="*", default=["hls", "mse", "mp4", "frame", "record"])
    ns = parser.parse_args()
    what = set(ns.what)
    DATA.mkdir(parents=True, exist_ok=True)
    hls_dir = DATA / "hls"
    for name in ns.only:
        if what & {"hls", "record"}:
            mtx: dict = {}
            if "hls" in what:
                for variant in ("lowLatency", "fmp4", "mpegts"):
                    try:
                        mtx[variant] = mediamtx_hls(name, variant, hls_dir)
                    except Exception as exc:  # noqa: BLE001 - a failed run is a finding
                        mtx[variant] = {"error": str(exc)[:400]}
                    r = mtx[variant]
                    print(f"mediamtx hls {variant:10} {name}: master {r.get('master', {}).get('status')} "
                          f"codecs {r.get('codecs')} {r.get('error', '')}", flush=True)
            if "record" in what:
                try:
                    mtx["record"] = mediamtx_record(name)
                except Exception as exc:  # noqa: BLE001
                    mtx["record"] = {"error": str(exc)[:400]}
                print(f"mediamtx record {name}: {mtx['record'].get('files')} {mtx['record'].get('error', '')}", flush=True)
            (DATA / f"mediamtx__{name}.json").write_text(json.dumps(mtx, indent=1, default=str), encoding="utf-8")
        if what & {"mse", "mp4", "hls", "frame"}:
            try:
                g = go2rtc_probe(name, what)
            except Exception as exc:  # noqa: BLE001
                g = {"error": str(exc)[:400]}
            (DATA / f"go2rtc__{name}.json").write_text(json.dumps(g, indent=1, default=str), encoding="utf-8")
            print(f"go2rtc {name}: {json.dumps(g, default=str)[:500]}", flush=True)


if __name__ == "__main__":
    main()
