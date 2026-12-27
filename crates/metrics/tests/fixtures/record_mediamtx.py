"""Records MediaMTX 1.21.3's /metrics with FFmpeg as publisher and readers.

usage: record_fixture.py OUTDIR  (all ports free, own PIDs only)
"""
import os, socket, subprocess, sys, time, urllib.request, pathlib, re

out = pathlib.Path(sys.argv[1]); out.mkdir(parents=True, exist_ok=True)
MTX = r"K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe"
FF = r"C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe"

def free(udp_too=True):
    for _ in range(200):
        s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close()
        if not udp_too: return p
        u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            u.bind(("127.0.0.1", p)); u.close(); return p
        except OSError:
            u.close()
    raise SystemExit("no port")

P = {k: free() for k in ["metrics", "rtsp", "rtmp", "hls", "srt", "webrtc", "api", "rtp", "rtcp", "ice"]}
cfg = out / "mediamtx.yml"
cfg.write_text(f"""
logLevel: warn
metrics: yes
metricsAddress: 127.0.0.1:{P['metrics']}
api: yes
apiAddress: 127.0.0.1:{P['api']}
rtsp: yes
rtspAddress: 127.0.0.1:{P['rtsp']}
rtpAddress: 127.0.0.1:{P['rtp']}
rtcpAddress: 127.0.0.1:{P['rtcp']}
rtmp: yes
rtmpAddress: 127.0.0.1:{P['rtmp']}
hls: yes
hlsAddress: 127.0.0.1:{P['hls']}
srt: yes
srtAddress: 127.0.0.1:{P['srt']}
webrtc: yes
webrtcAddress: 127.0.0.1:{P['webrtc']}
webrtcLocalUDPAddress: 127.0.0.1:{P['ice']}
webrtcLocalTCPAddress: ''
pprof: no
authInternalUsers:
  - user: any
    pass:
    ips: []
    permissions:
      - action: publish
      - action: read
      - action: playback
      - action: api
      - action: metrics
paths:
  all_others:
""")

procs = []
def spawn(args, log):
    f = open(out / log, "wb")
    p = subprocess.Popen(args, stdout=f, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    procs.append(p); return p

def get(path):
    with urllib.request.urlopen(f"http://127.0.0.1:{P['metrics']}{path}", timeout=5) as r:
        return r.read().decode()

try:
    spawn([MTX, str(cfg)], "mediamtx.log")
    for _ in range(60):
        try:
            get("/metrics"); break
        except Exception:
            time.sleep(0.25)
    (out / "scrape-empty.txt").write_text(get("/metrics"), newline="\n")
    (out / "scrape-empty-forward.txt").write_text(get("/metrics?type=forward_dests"), newline="\n")
    (out / "scrape-empty-filter-path.txt").write_text(get("/metrics?path=nope"), newline="\n")

    spawn([FF, "-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=15",
           "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
           "-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "15", "-pix_fmt", "yuv420p",
           "-c:a", "aac", "-b:a", "64k", "-f", "rtsp", "-rtsp_transport", "tcp",
           f"rtsp://127.0.0.1:{P['rtsp']}/cam"], "pub.log")
    for _ in range(80):
        if 'paths{name="cam"' in get('/metrics'): break
        time.sleep(0.25)
    time.sleep(2)
    readers = {
        "rtsp": [FF, "-hide_banner", "-loglevel", "error", "-rtsp_transport", "tcp", "-i", f"rtsp://127.0.0.1:{P['rtsp']}/cam", "-t", "40", "-f", "null", "-"],
        "rtmp": [FF, "-hide_banner", "-loglevel", "error", "-i", f"rtmp://127.0.0.1:{P['rtmp']}/cam", "-t", "40", "-f", "null", "-"],
        "srt": [FF, "-hide_banner", "-loglevel", "error", "-i", f"srt://127.0.0.1:{P['srt']}?streamid=read:cam", "-t", "40", "-f", "null", "-"],
    }
    for k, a in readers.items():
        spawn(a, f"read-{k}.log")
    # HLS: an FFmpeg reader of the playlist (creates a muxer and a session)
    spawn([FF, "-hide_banner", "-loglevel", "error", "-i", f"http://127.0.0.1:{P['hls']}/cam/index.m3u8", "-t", "40", "-f", "null", "-"], "read-hls.log")
    time.sleep(12)
    full = get("/metrics")
    (out / "scrape-full.txt").write_text(full, newline="\n")
    ids = {}
    for key, pat in [("rtsp_session", r'rtsp_sessions\{[^}]*id="([^"]+)"'), ("rtmp_conn", r'rtmp_conns\{[^}]*id="([^"]+)"'),
                     ("srt_conn", r'srt_conns\{[^}]*id="([^"]+)"'), ("hls_session", r'hls_sessions\{[^}]*id="([^"]+)"'),
                     ("hls_muxer", r'hls_muxers\{name="([^"]+)"')]:
        m = re.search(pat, full)
        if m: ids[key] = m.group(1)
    (out / "ids.txt").write_text(repr(ids))
    for name, q in [("type-paths", "?type=paths"), ("type-rtsp-sessions", "?type=rtsp_sessions"), ("path-cam", "?path=cam"),
                    ("type-forward", "?type=forward_dests"), ("type-bogus", "?type=bogus"), ("type-hls-sessions", "?type=hls_sessions")]:
        (out / f"scrape-q-{name}.txt").write_text(get("/metrics" + q), newline="\n")
    for k, v in ids.items():
        (out / f"scrape-q-{k}.txt").write_text(get(f"/metrics?{k}={v}"), newline="\n")
    # a filter that matches nothing, per kind
    (out / "scrape-q-rtsp_session-nomatch.txt").write_text(get("/metrics?rtsp_session=nomatch"), newline="\n")
    # headers
    with urllib.request.urlopen(f"http://127.0.0.1:{P['metrics']}/metrics", timeout=5) as r:
        (out / "headers.txt").write_text(f"{r.status}\n" + "".join(f"{k}: {v}\n" for k, v in r.headers.items()))
    req = urllib.request.Request(f"http://127.0.0.1:{P['metrics']}/metrics", headers={"Accept-Encoding": "gzip"})
    with urllib.request.urlopen(req, timeout=5) as r:
        (out / "headers-gzip.txt").write_text(f"{r.status}\n" + "".join(f"{k}: {v}\n" for k, v in r.headers.items()))
finally:
    for p in procs:
        try: p.terminate()
        except Exception: pass
    time.sleep(1)
    for p in procs:
        try: p.kill()
        except Exception: pass
print("done", sorted(os.listdir(out)))
