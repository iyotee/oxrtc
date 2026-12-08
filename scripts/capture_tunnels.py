#!/usr/bin/env python3
"""Captures the bytes of the RTSP tunnels of the reference clients and servers (F13T1).

What it records, all on 127.0.0.1 with free ports, into the folder given as the
first argument (one file per connection and direction, plus a text summary):

* FFmpeg 8.0.1 `-rtsp_transport http` (the QuickTime tunnel) reading from a
  MediaMTX 1.21.3, through a recording TCP proxy: FFmpeg's GET and POST heads
  and base64 body, MediaMTX's answers;
* a MediaMTX 1.21.3 whose `source:` is `rtsp+ws://` and another whose source is
  `rtsp+http://`, pulling from a first MediaMTX through the proxy: gortsplib's
  client dialects;
* raw GET Upgrade probes to MediaMTX's and go2rtc's RTSP ports: what each
  accepts and answers;
* go2rtc 1.9.15 pulling with `#transport=ws://` through the proxy.

The binaries are the reference ones (a `bench-bin` folder beside the
repository, as the bench's); nothing here opens a camera.

    python scripts/capture_tunnels.py <out dir>
"""

from __future__ import annotations

import base64
import hashlib
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

BIN = Path(__file__).resolve().parents[2] / "bench-bin"
MEDIAMTX = BIN / "mediamtx-v1.21.3/mediamtx.exe"
GO2RTC = BIN / "go2rtc-1.9.15/go2rtc.exe"
FFMPEG_DIR = Path("C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin")
FFMPEG = FFMPEG_DIR / "ffmpeg.exe"
FFPROBE = FFMPEG_DIR / "ffprobe.exe"

OFF = ("api", "metrics", "pprof", "playback", "rtmp", "hls", "webrtc", "srt", "moq")


def free_port() -> int:
    """A port free for TCP and UDP right now."""
    for _ in range(200):
        with socket.socket() as t, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as u:
            t.bind(("127.0.0.1", 0))
            port = t.getsockname()[1]
            try:
                u.bind(("127.0.0.1", port))
            except OSError:
                continue
            return port
    raise RuntimeError("no free port")


class Proxy:
    """A recording TCP proxy: every connection's two directions go to files."""

    def __init__(self, label: str, target: int, out: Path) -> None:
        self.label, self.target, self.out = label, target, out
        self.sock = socket.socket()
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(16)
        self.port = self.sock.getsockname()[1]
        self.count = 0
        self.stop = False
        self.threads: list[threading.Thread] = []
        threading.Thread(target=self._accept, daemon=True).start()

    def _accept(self) -> None:
        while not self.stop:
            try:
                client, _ = self.sock.accept()
            except OSError:
                return
            self.count += 1
            n = self.count
            upstream = socket.create_connection(("127.0.0.1", self.target))
            for src, dst, name in ((client, upstream, "c2s"), (upstream, client, "s2c")):
                path = self.out / f"{self.label}-conn{n}.{name}.bin"
                t = threading.Thread(target=self._pipe, args=(src, dst, path), daemon=True)
                t.start()
                self.threads.append(t)

    @staticmethod
    def _pipe(src: socket.socket, dst: socket.socket, path: Path) -> None:
        with open(path, "wb") as f:
            while True:
                try:
                    data = src.recv(65536)
                except OSError:
                    break
                if not data:
                    break
                f.write(data)
                f.flush()
                try:
                    dst.sendall(data)
                except OSError:
                    break
        for s in (src, dst):
            try:
                s.shutdown(socket.SHUT_WR)
            except OSError:
                pass

    def close(self) -> None:
        self.stop = True
        self.sock.close()


def mediamtx_config(path: Path, rtsp_port: int, paths: dict) -> None:
    lines = [f"{k}: no" for k in OFF]
    lines += [
        "rtsp: yes",
        "rtspTransports: [tcp]",
        f"rtspAddress: 127.0.0.1:{rtsp_port}",
        "logLevel: debug",
        "paths:",
    ]
    for name, opts in paths.items():
        lines.append(f"  {name}:")
        for k, v in opts.items():
            lines.append(f"    {k}: {v}")
    path.write_text("\n".join(lines) + "\n")


def start(args: list, log: Path, cwd: Path | None = None) -> subprocess.Popen:
    return subprocess.Popen([str(a) for a in args], stdout=open(log, "wb"), stderr=subprocess.STDOUT, cwd=cwd)


def probe(port: int, request: bytes, wait: float = 1.0) -> bytes:
    """What a server answers to raw bytes (the connection is left to time out)."""
    with socket.create_connection(("127.0.0.1", port), timeout=3) as s:
        s.sendall(request)
        return read_for(s, wait)


def read_for(s: socket.socket, wait: float) -> bytes:
    """What arrives on a socket within a time."""
    s.settimeout(wait)
    data = b""
    end = time.time() + wait
    while time.time() < end:
        try:
            chunk = s.recv(65536)
        except OSError:
            break
        if not chunk:
            break
        data += chunk
    return data


def masked(first: int, payload: bytes) -> bytes:
    """One client frame (a short payload), masked with a zero key."""
    return bytes([first, 0x80 | len(payload), 0, 0, 0, 0]) + payload


def probe_after_upgrade(port: int, head: bytes, frame: bytes) -> bytes:
    """What a server answers to a frame sent after its 101."""
    with socket.create_connection(("127.0.0.1", port), timeout=3) as s:
        s.sendall(head)
        answer = b""
        while b"\r\n\r\n" not in answer:
            answer += s.recv(4096)
        s.sendall(frame)
        return read_for(s, 1.0)


def upgrade(path: str, extra: str = "", method: str = "GET", version: str = "13") -> bytes:
    return (
        f"{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n"
        f"Sec-WebSocket-Version: {version}\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{extra}\r\n"
    ).encode()


def http_head(method: str, cookie: str, extra: str = "", version: str = "1.1") -> bytes:
    return (
        f"{method} /cam HTTP/{version}\r\nHost: 127.0.0.1\r\nx-sessioncookie: {cookie}\r\n"
        f"Accept: application/x-rtsp-tunnelled\r\n{extra}\r\n"
    ).encode()


def record_go2rtc_frames(out: Path, work: Path, note, procs: list) -> None:
    """A recorder that answers go2rtc's upgrade and keeps the frames it then sends."""
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen(4)
    port = listener.getsockname()[1]
    api, rtsp = free_port(), free_port()
    (work / "go2rtc-rec.yaml").write_text(
        f"api:\n  listen: 127.0.0.1:{api}\nrtsp:\n  listen: 127.0.0.1:{rtsp}\nwebrtc:\n  listen: ''\n"
        f"srtp:\n  listen: ''\nstreams:\n  cam: rtsp://127.0.0.1:{port}/cam#transport=ws://127.0.0.1:{port}/rtsp-over-websocket\n"
    )
    g = start([GO2RTC, "-config", work / "go2rtc-rec.yaml"], out / "go2rtc-rec.log")
    procs.append(g)
    time.sleep(1.5)
    reader = start(
        [FFPROBE, "-v", "error", "-rtsp_transport", "tcp", f"rtsp://127.0.0.1:{rtsp}/cam"], out / "go2rtc-rec-reader.log"
    )
    procs.append(reader)
    listener.settimeout(10)
    conn, _ = listener.accept()
    request = b""
    while b"\r\n\r\n" not in request:
        request += conn.recv(4096)
    key = next(
        line.split(b":", 1)[1].strip() for line in request.split(b"\r\n") if line.lower().startswith(b"sec-websocket-key")
    )
    accept = base64.b64encode(hashlib.sha1(key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest())
    conn.sendall(
        b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: "
        + accept
        + b"\r\n\r\n"
    )
    frames = read_for(conn, 2.0)
    (out / "go2rtc-client-ws.request.bin").write_bytes(request)
    (out / "go2rtc-client-ws.frames.bin").write_bytes(frames)
    note(f"go2rtc frames after the upgrade: {frames[:40]!r} ({len(frames)} bytes)")
    conn.close()
    listener.close()


def main() -> None:
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    work = out / "work"
    work.mkdir(exist_ok=True)
    procs: list[subprocess.Popen] = []
    summary: list[str] = []

    def note(text: str) -> None:
        print(text)
        summary.append(text)

    try:
        pa = free_port()
        mediamtx_config(work / "a.yml", pa, {"cam": {}})
        procs.append(start([MEDIAMTX, work / "a.yml"], out / "mtx-a.log"))
        time.sleep(1.5)
        pub = start(
            [FFMPEG, "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=15",
             "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=8000", "-c:v", "libx264",
             "-preset", "ultrafast", "-tune", "zerolatency", "-g", "15", "-c:a", "pcm_alaw", "-ar", "8000",
             "-ac", "1", "-f", "rtsp", "-rtsp_transport", "tcp", f"rtsp://127.0.0.1:{pa}/cam"],
            out / "publisher.log",
        )
        procs.append(pub)
        time.sleep(2.0)

        # 1. FFmpeg's QuickTime tunnel, through the proxy.
        px = Proxy("ffmpeg-http", pa, out)
        r = subprocess.run(
            [FFPROBE, "-v", "error", "-rtsp_transport", "http", "-count_packets", "-show_entries",
             "stream=codec_name,nb_read_packets", "-of", "compact", "-read_intervals", "%+2",
             f"rtsp://127.0.0.1:{px.port}/cam"],
            capture_output=True, text=True, timeout=30,
        )
        note(f"ffprobe http tunnel through the proxy: rc={r.returncode} {r.stdout.strip()} {r.stderr.strip()[:200]}")
        px.close()

        # 2. Raw upgrade probes to MediaMTX.
        probes = {
            "bare": upgrade("/cam"),
            "protocol-binary": upgrade("/cam", "Sec-WebSocket-Protocol: binary\r\n"),
            "protocol-onvif": upgrade("/cam", "Sec-WebSocket-Protocol: rtsp.onvif.org\r\n"),
            "protocol-two": upgrade("/cam", "Sec-WebSocket-Protocol: rtsp.onvif.org, binary\r\n"),
            "protocol-unknown": upgrade("/cam", "Sec-WebSocket-Protocol: nonsense\r\n"),
            "origin": upgrade("/cam", "Origin: http://evil.example\r\n"),
            "version-8": upgrade("/cam", version="8"),
            "post": upgrade("/cam", method="POST"),
            "root": upgrade("/"),
            "plain-get": b"GET /cam HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            "onvif-origin": upgrade("/cam", "Sec-WebSocket-Protocol: rtsp.onvif.org\r\nOrigin: http://evil.example\r\n"),
            "http-get-no-accept": b"GET /cam HTTP/1.1\r\nHost: 127.0.0.1\r\nx-sessioncookie: abc\r\n\r\n",
            "http-get-origin": http_head("GET", "abc", "Origin: http://evil.example\r\n"),
            "http-get-long-cookie": http_head("GET", "a" * 300),
            "http-post-alone": http_head("POST", "nobody", "Content-Length: 32767\r\n"),
            "http-get-1.0": http_head("GET", "abc", version="1.0"),
        }
        for name, req in probes.items():
            began = time.time()
            ans = probe(pa, req, 12.0 if name == "http-post-alone" else 1.0)
            (out / f"mtx-probe-{name}.bin").write_bytes(ans)
            note(f"mediamtx probe {name} ({time.time() - began:.1f} s): {ans[:240]!r}")

        # 2b. Frames sent once the upgrade is answered: what the server does with each.
        options = b"OPTIONS rtsp://127.0.0.1/cam RTSP/1.0\r\nCSeq: 1\r\n\r\n"
        frames = {
            "ping": masked(0x89, b"hi"),
            "close": masked(0x88, (1000).to_bytes(2, "big")),
            "unmasked": bytes([0x82, len(options)]) + options,
            "text": masked(0x81, options),
            "binary": masked(0x82, options),
            "fragmented": masked(0x02, options[:10]) + masked(0x89, b"mid") + masked(0x80, options[10:]),
            "two-requests-one-frame": masked(0x82, options + options.replace(b"CSeq: 1", b"CSeq: 2")),
        }
        for name, frame in frames.items():
            head = upgrade("/cam", "Sec-WebSocket-Protocol: rtsp.onvif.org\r\n")
            ans = probe_after_upgrade(pa, head, frame)
            (out / f"mtx-frame-{name}.bin").write_bytes(ans)
            note(f"mediamtx frame {name}: {ans[:160]!r}")

        # 3. MediaMTX's clients: rtsp+ws and rtsp+http, each through a proxy to the first one.
        for scheme in ("rtsp+ws", "rtsp+http"):
            tag = scheme.replace("+", "-")
            px = Proxy(f"mtx-client-{tag}", pa, out)
            pb = free_port()
            mediamtx_config(work / f"b-{tag}.yml", pb, {"pulled": {"source": f"{scheme}://127.0.0.1:{px.port}/cam"}})
            b = start([MEDIAMTX, work / f"b-{tag}.yml"], out / f"mtx-b-{tag}.log")
            procs.append(b)
            time.sleep(1.5)
            r = subprocess.run(
                [FFPROBE, "-v", "error", "-rtsp_transport", "tcp", "-count_packets", "-show_entries",
                 "stream=codec_name,nb_read_packets", "-of", "compact", "-read_intervals", "%+2",
                 f"rtsp://127.0.0.1:{pb}/pulled"],
                capture_output=True, text=True, timeout=30,
            )
            note(f"mediamtx source {scheme}: rc={r.returncode} {r.stdout.strip()} {r.stderr.strip()[:200]}")
            b.terminate()
            b.wait(timeout=10)
            px.close()

        # 4. go2rtc: raw probes and its own client through the proxy.
        g_api, g_rtsp = free_port(), free_port()
        px = Proxy("go2rtc-client-ws", pa, out)
        (work / "go2rtc.yaml").write_text(
            f"api:\n  listen: 127.0.0.1:{g_api}\nrtsp:\n  listen: 127.0.0.1:{g_rtsp}\nwebrtc:\n  listen: ''\n"
            f"srtp:\n  listen: ''\nstreams:\n  cam: rtsp://127.0.0.1:{pa}/cam#transport=ws://127.0.0.1:{px.port}/cam\n"
            f"log:\n  level: trace\n"
        )
        g = start([GO2RTC, "-config", work / "go2rtc.yaml"], out / "go2rtc.log")
        procs.append(g)
        for _ in range(100):
            time.sleep(0.2)
            try:
                socket.create_connection(("127.0.0.1", g_rtsp), timeout=1).close()
                break
            except OSError:
                pass
        for name in ("bare", "protocol-binary", "plain-get"):
            ans = probe(g_rtsp, probes[name].replace(b"/cam", b"/cam"))
            note(f"go2rtc rtsp port probe {name}: {ans[:200]!r}")
        r = subprocess.run(
            [FFPROBE, "-v", "error", "-rtsp_transport", "tcp", "-count_packets", "-show_entries",
             "stream=codec_name,nb_read_packets", "-of", "compact", "-read_intervals", "%+2",
             f"rtsp://127.0.0.1:{g_rtsp}/cam"],
            capture_output=True, text=True, timeout=30,
        )
        note(f"go2rtc #transport=ws:// pulling from MediaMTX: rc={r.returncode} {r.stdout.strip()} {r.stderr.strip()[:200]}")
        px.close()

        # 5. go2rtc's frames: MediaMTX refuses its handshake, so a recorder answers it.
        record_go2rtc_frames(out, work, note, procs)
    finally:
        for p in procs:
            if p.poll() is None:
                p.terminate()
        for p in procs:
            try:
                p.wait(timeout=10)
            except subprocess.TimeoutExpired:
                p.kill()
        (out / "summary.txt").write_text("\n".join(summary) + "\n")


if __name__ == "__main__":
    main()
