"""AUD1 for FLAC: the fixtures (.flac, .mp4, .flv, an HLS fMP4 playlist) and what the references do with them.

    python bench/audio_refs/flac.py

FLAC has no RTP payload format and FFmpeg's RTP muxer refuses it, so a camera cannot send it over RTSP: the only
ways in are FLV (enhanced RTMP's 'fLaC'), MP4 and HLS fMP4 files or sources, and a reference's own PCM-to-FLAC
packing. Each way in is offered to each reference in real time, from FFmpeg acting as the publisher or as the
listening server, and what the reference then shows (its view of the stream, RTSP, FFmpeg's reading of it, MP4,
MSE, HLS, RTMP, a browser) is recorded in the same shape as run.py's.
"""

from __future__ import annotations

import http.server
import json
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from audio_refs import formats, listen, refs, rtsp_tap, signal  # noqa: E402
from audio_refs.run import FIXTURES  # noqa: E402
from common import REPO, Child, binary, free_port, wait_until  # noqa: E402

#: (name, bits, rate, channels, seconds): a 16-bit mono clip, and a 24-bit stereo one cut short.
CLIPS = (("s16-16000-1", 16, 16000, 1, 2.0), ("s24-48000-2", 24, 48000, 2, 0.5))


def make_fixtures(work: Path) -> dict:
    """The four containers of each clip, kept in FIXTURES/flac, and what ffprobe finds in each."""
    ffmpeg, out = binary("ffmpeg"), FIXTURES / "flac"
    out.mkdir(parents=True, exist_ok=True)
    report: dict = {}
    for name, bits, rate, ch, seconds in CLIPS:
        x = signal.signal(rate, ch)
        pcm = signal.to_s24le(x) if bits == 24 else signal.to_s16le(x)
        raw = work / f"{name}.pcm"
        raw.write_bytes(pcm)
        src = ["-f", "s24le" if bits == 24 else "s16le", "-ar", str(rate), "-ac", str(ch), "-i", str(raw), "-t", str(seconds)]
        enc = ["-c:a", "flac", "-sample_fmt", "s32" if bits == 24 else "s16"]
        jobs = {
            f"{name}.flac": [*enc, "-f", "flac"],
            f"{name}.mp4": [*enc, "-f", "mp4", "-movflags", "+frag_keyframe+empty_moov+default_base_moof"],
            f"{name}.flv": [*enc, "-f", "flv"],
        }
        for file, args in jobs.items():
            subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *src, *args, str(out / file)],  # noqa: S603
                           check=True, stdin=subprocess.DEVNULL)
            report[file] = formats.probe_audio(str(out / file))
        hls = out / f"{name}-hls"
        shutil.rmtree(hls, ignore_errors=True)
        hls.mkdir()
        # run from the playlist's folder: FFmpeg writes the init segment relative to its working directory
        subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *src, *enc, "-f", "hls",  # noqa: S603
                        "-hls_segment_type", "fmp4", "-hls_time", "1", "-hls_playlist_type", "vod",
                        "-hls_fmp4_init_filename", "init.mp4", "-hls_segment_filename", "seg%d.m4s",
                        "index.m3u8"], check=True, stdin=subprocess.DEVNULL, cwd=hls)
        report[f"{name}-hls/index.m3u8"] = formats.probe_audio(str(hls / "index.m3u8"))
    return report


def serve_dir(directory: Path) -> tuple[http.server.ThreadingHTTPServer, int]:
    """A static file server on a free port (the live HLS the listening FFmpeg writes is served from here)."""
    handler = type("Quiet", (http.server.SimpleHTTPRequestHandler,),
                   {"log_message": lambda *a: None, "directory": str(directory),
                    "__init__": lambda self, *a, **k: http.server.SimpleHTTPRequestHandler.__init__(self, *a, directory=str(directory), **k)})
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, server.server_address[1]


def feeder(argv_tail: list[str], work: Path, name: str, flac: Path, cwd: Path | None = None) -> Child:
    ffmpeg = binary("ffmpeg")
    argv = [ffmpeg, "-hide_banner", "-loglevel", "warning", "-nostats", "-re", "-stream_loop", "-1", "-i", str(flac),
            "-c:a", "flac", *argv_tail]
    return Child(name, argv, work / f"{name}.log", cwd=cwd).start()


def view(ref, name: str, work: Path, do_listen: bool = True) -> dict:
    """What a reference shows of the stream `name` (the shapes of run.py's result)."""
    out: dict = {}
    out["server_view"] = ref.tracks(name) if ref.name == "mediamtx" else ref.producers(name)
    tap = rtsp_tap.tap("127.0.0.1", ref.rtsp_port, name, 1.5)
    out["rtsp"] = {"describe": tap.describe_status, "setup": tap.setup_status, "play": tap.play_status,
                   "sdp": tap.sdp, "packets": len(tap.packets), "error": tap.error}
    out["ffprobe_rtsp"] = formats.probe_audio(ref.rtsp_url(name), rtsp=True)
    if ref.name == "go2rtc":
        out["outputs"] = formats.go2rtc_outputs(ref, name, work / "formats", f"flac-{ref.name}-{name}")
    else:
        out["outputs"] = formats.mediamtx_outputs(ref, name, work / "formats", f"flac-{ref.name}-{name}")
    if do_listen:
        v = listen.listen(ref, name, 5, work / "listen", f"flac-{ref.name}-{name}")
        out["edge"] = {k: val for k, val in v.items() if k not in ("answer", "offerCodecs", "beeps")}
        out["edge"]["beep_count"] = len(v.get("beeps") or [])
    return out


def mediamtx_ways(work: Path, flac: Path, http_port: int) -> dict:
    extra = {"hls_src": {"source": f"http://127.0.0.1:{http_port}/index.m3u8"}}
    ref = refs.Mediamtx(work / "mtx", ["rtmp_in"], extra=extra).start()
    out: dict = {}
    try:
        pub = feeder(["-c", "copy", "-f", "flv", f"rtmp://127.0.0.1:{ref.rtmp_port}/rtmp_in"], work, "feed-rtmp-mtx", flac)
        try:
            wait_until(lambda: ref.ready("rtmp_in") or not pub.alive(), 10)
            out["publish over RTMP (FLV, 'fLaC')"] = {"accepted": ref.ready("rtmp_in"), "publisher_log": pub.tail(4),
                                                         **(view(ref, "rtmp_in", work) if ref.ready("rtmp_in") else {})}
        finally:
            pub.stop()
        wait_until(lambda: ref.ready("hls_src"), 12)
        out["pull an HLS fMP4 source"] = {"accepted": ref.ready("hls_src"),
                                          **(view(ref, "hls_src", work) if ref.ready("hls_src") else {})}
        log = (work / "mtx" / "mediamtx.log").read_text(encoding="utf-8", errors="replace").splitlines()
        out["server_log"] = [ln[-240:] for ln in log if "hls_src" in ln or "rtmp_in" in ln][-8:]
    finally:
        ref.stop()
    return out


def go2rtc_ways(work: Path, flac: Path, http_port: int) -> dict:
    flv_port, rtmp_port = free_port(), free_port()
    extra = {
        "flv_http": f"http://127.0.0.1:{flv_port}/x.flv",
        "rtmp_pull": f"rtmp://127.0.0.1:{rtmp_port}/live/x",
        "hls_pull": f"http://127.0.0.1:{http_port}/index.m3u8",
        "ffmpeg_flac_copy": f"ffmpeg:{flac}#audio=copy",
        "ffmpeg_flac_source": f"ffmpeg:{flac}",
    }
    ref = refs.Go2rtc(work / "g2", [], extra=extra)
    feeds = [
        feeder(["-c", "copy", "-f", "flv", "-listen", "1", f"http://127.0.0.1:{flv_port}/x.flv"], work, "feed-flv", flac),
        feeder(["-c", "copy", "-f", "flv", "-listen", "1", f"rtmp://127.0.0.1:{rtmp_port}/live/x"], work, "feed-rtmp-g2", flac),
    ]
    time.sleep(1.5)  # the listening FFmpegs are up before go2rtc's producers dial
    ref.start()
    out: dict = {}
    try:
        for name in extra:
            # a go2rtc producer dials only when a consumer asks: the first RTSP DESCRIBE starts it
            first = rtsp_tap.tap("127.0.0.1", ref.rtsp_port, name, 0.5, want_packets=False)
            wait_until(lambda n=name: ref.ready(n), 6)
            entry = {"accepted": ref.ready(name), "first_describe": first.describe_status, "first_sdp": first.sdp,
                     "producers": ref.producers(name)}
            if entry["accepted"]:
                entry.update(view(ref, name, work))
            out[name] = entry
        log = (work / "g2" / "go2rtc.log").read_text(encoding="utf-8", errors="replace").splitlines()
        out["server_log"] = [ln[-240:] for ln in log if "ERR" in ln or "WRN" in ln or "flv" in ln or "rtmp" in ln][-14:]
    finally:
        ref.stop()
        for feed in feeds:
            feed.stop()
    return out


def main() -> int:
    work = REPO.parent / "codeccdaud-work" / "aud1" / "flac"
    work.mkdir(parents=True, exist_ok=True)
    report: dict = {"fixtures": make_fixtures(work)}
    flac = FIXTURES / "flac" / "s16-16000-1.flac"
    live = work / "live-hls"
    shutil.rmtree(live, ignore_errors=True)
    live.mkdir()
    server, http_port = serve_dir(live)
    hls_feed = feeder(["-f", "hls", "-hls_segment_type", "fmp4", "-hls_time", "1", "-hls_list_size", "5",
                       "-hls_flags", "delete_segments+independent_segments",
                       "-hls_fmp4_init_filename", "init.mp4", "index.m3u8"], work, "feed-hls", flac, cwd=live)
    try:
        wait_until(lambda: (live / "index.m3u8").exists(), 8)
        time.sleep(2)
        report["mediamtx"] = mediamtx_ways(work, flac, http_port)
        report["go2rtc"] = go2rtc_ways(work, flac, http_port)
    finally:
        hls_feed.stop()
        server.shutdown()
    (work / "flac-results.json").write_text(json.dumps(report, indent=1), encoding="utf-8")
    print(f"written {work / 'flac-results.json'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
