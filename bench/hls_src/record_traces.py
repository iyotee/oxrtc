"""Records live media playlists of the reference servers as traces the Rust
window is replayed against (crates/hls-playlist, N-HLS-SRC HSPL3).

    python bench/hls_src/record_traces.py <out dir> <oxrtc binary> [name ...]

A trace is every distinct media playlist a client polling every 100 ms saw,
each headed by `#@t=<ms>` (`#@delta t=<ms>` for the answer of the same poll
asked with `_HLS_skip=YES`), and `#@restart` where the origin (MediaMTX) was restarted.
FFmpeg 8.0.1 publishes a test picture and a tone over RTSP to the server; the
FFmpeg trace is its own HLS muxer's event playlist. Ports are free ones.
"""
from __future__ import annotations

import http.cookiejar
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from common import free_port  # noqa: E402

FFMPEG = shutil.which("ffmpeg") or "ffmpeg"
BENCH_BIN = Path(__file__).resolve().parents[3].parent / "bench-bin"
MEDIAMTX = BENCH_BIN / "mediamtx-v1.21.3" / "mediamtx.exe"
GO2RTC = BENCH_BIN / "go2rtc-1.9.15" / "go2rtc.exe"

# 10 fps, a keyframe every 2 s, small: the playlists matter, not the pictures.
INPUT = ["-re", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=10", "-re", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"]
CODECS = ["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "20", "-keyint_min", "20",
          "-sc_threshold", "0", "-b:v", "60k", "-c:a", "aac", "-b:a", "32k"]


def publish(url: str) -> subprocess.Popen:
    return subprocess.Popen([FFMPEG, "-hide_banner", "-loglevel", "error", *INPUT, *CODECS,
                             "-f", "rtsp", "-rtsp_transport", "tcp", url],
                            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def stop(proc: subprocess.Popen | None) -> None:
    if proc and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(5)
        except subprocess.TimeoutExpired:
            proc.kill()


def ended(playlist: str) -> str:
    """With the final line break the next marker needs."""
    return playlist if playlist.endswith("\n") else playlist + "\n"


class Client:
    def __init__(self) -> None:
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def get(self, url: str) -> tuple[str, str] | None:
        try:
            with self.opener.open(url, timeout=5) as answer:
                return answer.read().decode("utf-8", "replace"), answer.geturl()
        except Exception:  # noqa: BLE001 - not there yet, or between two publishers
            return None


def media_url(client: Client, url: str, deadline: float) -> str:
    """The media playlist behind `url`, once it lists media."""
    while time.monotonic() < deadline:
        got = client.get(url)
        if got and got[0].startswith("#EXTM3U"):
            text, base = got
            lines = text.splitlines()
            if "#EXT-X-STREAM-INF" not in text:
                return base
            variant = next(lines[i + 1] for i, line in enumerate(lines) if line.startswith("#EXT-X-STREAM-INF"))
            url = urllib.parse.urljoin(base, variant)
            continue
        time.sleep(0.2)
    raise RuntimeError(f"no playlist at {url}")


def record(client: Client, master: str, seconds: float, delta: bool, restart=None, fetch: bool = False) -> str:
    url = media_url(client, master, time.monotonic() + 30)
    out, last, last_delta = [], None, None
    started = time.monotonic()
    restarted = False
    while (now := time.monotonic() - started) < seconds:
        if restart and not restarted and now > seconds / 2:
            restart()
            restarted = True
            out.append("#@restart\n")
            time.sleep(1.0)
            client = Client()
            url = media_url(client, master, time.monotonic() + 30)
            continue
        got = client.get(url)
        if got and got[0].startswith("#EXTM3U") and got[0] != last:
            last = got[0]
            ms = int(now * 1000)
            out.append(f"#@t={ms}\n{ended(last)}")
            if fetch:
                # go2rtc cuts the next segment only when the last one is read.
                listed = [line for line in last.splitlines() if line and not line.startswith("#")]
                if listed:
                    client.get(urllib.parse.urljoin(url, listed[-1]))
            if delta and "CAN-SKIP-UNTIL" in last:
                sep = "&" if "?" in url else "?"
                short = client.get(f"{url}{sep}_HLS_skip=YES")
                if short and "#EXT-X-SKIP" in short[0] and short[0] != last_delta:
                    last_delta = short[0]
                    out.append(f"#@delta t={ms}\n{ended(last_delta)}")
        time.sleep(0.1)
    return "".join(out)


def mediamtx(work: Path, variant: str) -> str:
    rtsp, hls = free_port(), free_port()
    (work / "m.yml").write_text(
        f"logLevel: error\nrtsp: yes\nrtspTransports: [tcp]\nrtspAddress: 127.0.0.1:{rtsp}\nrtmp: no\nwebrtc: no\n"
        f"srt: no\nhls: yes\nhlsAddress: 127.0.0.1:{hls}\nhlsVariant: {variant}\nhlsSegmentCount: 7\n"
        "hlsSegmentDuration: 2s\nhlsPartDuration: 500ms\nmoq: no\npaths:\n  cam:\n", encoding="utf-8")
    url = f"rtsp://127.0.0.1:{rtsp}/cam"

    def start() -> list[subprocess.Popen]:
        server = subprocess.Popen([str(MEDIAMTX), str(work / "m.yml")], stdout=(work / "m.log").open("a"),
                                  stderr=subprocess.STDOUT, cwd=work)
        time.sleep(1.0)
        return [server, publish(url)]

    running = start()

    def restart() -> None:
        # The origin itself restarts: its muxer and numbering start over.
        for proc in reversed(running):
            stop(proc)
        running[:] = start()

    try:
        return record(Client(), f"http://127.0.0.1:{hls}/cam/index.m3u8", 32.0, variant != "mpegts",
                      restart=restart)
    finally:
        for proc in reversed(running):
            stop(proc)


def gateway(work: Path, binary: Path, query: str, oxrtc: bool, seconds: float) -> str:
    api, rtsp, webrtc = free_port(), free_port(), free_port()
    (work / "g.yaml").write_text(
        f"api:\n  listen: \"127.0.0.1:{api}\"\n  allow_unauthenticated: true\nrtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n  publish: streams\n"
        f"webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\nstreams:\n  cam:\n", encoding="utf-8")
    server = subprocess.Popen([str(binary), "-config" if not oxrtc else "-c", str(work / "g.yaml")],
                              stdout=(work / "g.log").open("w"), stderr=subprocess.STDOUT, cwd=work)
    time.sleep(1.5)
    publisher = publish(f"rtsp://127.0.0.1:{rtsp}/cam")
    time.sleep(3.0)
    try:
        return record(Client(), f"http://127.0.0.1:{api}/api/stream.m3u8?src=cam{query}", seconds, False,
                      fetch=not oxrtc)
    finally:
        stop(publisher)
        stop(server)


def ffmpeg_event(work: Path) -> str:
    playlist = work / "event.m3u8"
    proc = subprocess.Popen([FFMPEG, "-hide_banner", "-loglevel", "error", *INPUT, *CODECS, "-t", "16",
                             "-f", "hls", "-hls_time", "2", "-hls_playlist_type", "event",
                             "-hls_segment_type", "fmp4", "-hls_flags", "independent_segments+program_date_time",
                             str(playlist)], cwd=work, stdin=subprocess.DEVNULL)
    out, last, started = [], None, time.monotonic()
    while True:
        done = proc.poll() is not None
        try:
            text = playlist.read_text(encoding="utf-8")
        except OSError:
            text = None
        if text and text.startswith("#EXTM3U") and text != last:
            last = text
            out.append(f"#@t={int((time.monotonic() - started) * 1000)}\n{ended(text)}")
        if done:
            break
        time.sleep(0.1)
    return "".join(out)


def main() -> int:
    out, oxrtc = Path(sys.argv[1]), Path(sys.argv[2]).resolve()
    out.mkdir(parents=True, exist_ok=True)
    runs = {
        "mediamtx-ll-fmp4": lambda w: mediamtx(w, "lowLatency"),
        "mediamtx-mpegts": lambda w: mediamtx(w, "mpegts"),
        "oxrtc-ll-fmp4": lambda w: gateway(w, oxrtc, "&mp4", True, 6.0),
        "go2rtc-ts": lambda w: gateway(w, GO2RTC, "", False, 12.0),
        "ffmpeg-event": ffmpeg_event,
    }
    for name in sys.argv[3:] or runs:
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as work:
            text = runs[name](Path(work))
        (out / f"{name}.trace").write_text(text, encoding="utf-8", newline="\n")
        print(name, text.count("#@t="), "playlists", text.count("#@delta"), "deltas", len(text), "bytes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
