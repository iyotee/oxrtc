#!/usr/bin/env python3
"""Measures what MediaMTX's `rtspTransport: automatic` does on the reference binary (F13C3, D144).

One MediaMTX (A) serves a test pattern; a second (B) pulls it with its default
transport ("automatic"). Two cases:

  refused     A answers 461 to UDP (rtspTransports: [tcp]).
  blackhole   A serves UDP, but a proxy between B and A rewrites the SETUP's
              client_port to a port nobody reads: the camera's datagrams go
              nowhere, the RTSP connection works.

For each case it prints B's log with the seconds since B started, and, after
the switch, kills the proxied connection to see whether B tries UDP again
(a new gortsplib Client per run) or remembers TCP.

    python scripts/rtsp_auto_measure.py refused|blackhole [seconds]

Environment: OXRTC_MEDIAMTX, OXRTC_FFMPEG (defaults of the bench machine).
"""
import asyncio
import os
import re
import socket
import subprocess
import sys
import tempfile
import time

MTX = os.environ.get("OXRTC_MEDIAMTX", "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe")
FFMPEG = os.environ.get("OXRTC_FFMPEG", "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe")


def free_port(even=False):
    """A port free for TCP and UDP both (MediaMTX wants an even RTP port, with the next one free too)."""
    for _ in range(200):
        t = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        t.bind(("127.0.0.1", 0))
        port = t.getsockname()[1]
        if even and port % 2:
            t.close()
            continue
        u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            u.bind(("127.0.0.1", port))
        except OSError:
            continue
        finally:
            t.close()
            u.close()
        return port
    raise RuntimeError("no free port")


def config(rtsp_port, rtp_port, rtcp_port, transports, path_yaml):
    return (
        "logLevel: debug\napi: no\nmetrics: no\npprof: no\nplayback: no\nrtmp: no\nhls: no\nwebrtc: no\nsrt: no\n"
        f"moq: no\nrtsp: yes\nrtspTransports: {transports}\nrtspAddress: 127.0.0.1:{rtsp_port}\n"
        f"rtpAddress: 127.0.0.1:{rtp_port}\nrtcpAddress: 127.0.0.1:{rtcp_port}\npaths:\n{path_yaml}"
    )


def spawn(args, cwd, log):
    out = open(os.path.join(cwd, log), "wb")
    return subprocess.Popen(args, cwd=cwd, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT)


class Proxy:
    """A TCP proxy that rewrites the SETUP's client_port, and can cut its connections."""

    def __init__(self, listen, target, dead_port):
        self.listen, self.target, self.dead = listen, target, dead_port
        self.conns = []
        self.accepted = 0

    async def pump(self, reader, writer, rewrite):
        try:
            while data := await reader.read(65536):
                if rewrite == "req":
                    data = re.sub(
                        rb"client_port=\d+-\d+", b"client_port=%d-%d" % (self.dead, self.dead + 1), data
                    )
                elif rewrite == "res":
                    data = data.replace(b"%d" % self.target, b"%d" % self.listen)
                writer.write(data)
                await writer.drain()
        except Exception:
            pass
        finally:
            writer.close()

    async def handle(self, reader, writer):
        self.accepted += 1
        up_r, up_w = await asyncio.open_connection("127.0.0.1", self.target)
        self.conns.extend([writer, up_w])
        await asyncio.gather(self.pump(reader, up_w, "req"), self.pump(up_r, writer, "res"))

    def cut(self):
        for w in self.conns:
            w.close()
        self.conns.clear()


async def main(case, seconds):
    work = tempfile.mkdtemp(prefix="oxrtc-auto-")
    a_rtsp, a_rtp = free_port(), free_port(even=True)
    a_rtcp = a_rtp + 1
    b_rtsp, b_rtp = free_port(), free_port(even=True)
    b_rtcp = b_rtp + 1
    dead = free_port()
    transports = "[tcp]" if case == "refused" else "[udp, tcp]"
    adir, bdir = os.path.join(work, "a"), os.path.join(work, "b")
    os.makedirs(adir)
    os.makedirs(bdir)
    open(os.path.join(adir, "a.yml"), "w").write(config(a_rtsp, a_rtp, a_rtcp, transports, "  cam:\n"))
    a = spawn([MTX, "a.yml"], adir, "a.log")
    await asyncio.sleep(1.5)
    cam = spawn(
        [FFMPEG, "-v", "error", "-re", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=25", "-c:v", "libx264",
         "-preset", "ultrafast", "-tune", "zerolatency", "-g", "25", "-pix_fmt", "yuv420p", "-f", "rtsp",
         "-rtsp_transport", "tcp", f"rtsp://127.0.0.1:{a_rtsp}/cam"], adir, "ffmpeg.log")
    await asyncio.sleep(3)
    proxy = None
    source = f"rtsp://127.0.0.1:{a_rtsp}/cam"
    if case == "blackhole":
        proxy = Proxy(free_port(), a_rtsp, dead)
        server = await asyncio.start_server(proxy.handle, "127.0.0.1", proxy.listen)
        source = f"rtsp://127.0.0.1:{proxy.listen}/cam"
    open(os.path.join(bdir, "b.yml"), "w").write(
        config(b_rtsp, b_rtp, b_rtcp, "[udp, tcp]", f"  cam:\n    source: {source}\n    sourceOnDemand: no\n"))
    start = time.time()
    b = spawn([MTX, "b.yml"], bdir, "b.log")
    cut_at = seconds * 0.6
    cut_done = False
    while time.time() - start < seconds:
        await asyncio.sleep(0.5)
        if proxy and not cut_done and time.time() - start > cut_at:
            print(f"--- {time.time() - start:.1f}s: proxy cuts its connections", flush=True)
            proxy.cut()
            cut_done = True
    for p in (b, cam, a):
        p.terminate()
    await asyncio.sleep(0.5)
    print(f"proxy accepted {proxy.accepted if proxy else '-'} connections; work dir {work}")
    print("---- B's log")
    for line in open(os.path.join(bdir, "b.log"), errors="replace"):
        if re.search(r"cam|UDP|TCP|switch|transport|source", line, re.I):
            print(line.rstrip()[:200])


asyncio.run(main(sys.argv[1], float(sys.argv[2]) if len(sys.argv) > 2 else 40))
