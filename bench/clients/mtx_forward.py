"""MediaMTX 1.21.3 as a WHIP CLIENT: its `forward:` feature republishes a path to another server's WHIP route.

A second, independent, real WHIP implementation next to the browsers' (clients/whip_publisher.mjs): pion's, in Go,
which sends a trickled (partial) offer when the server's OPTIONS answer advertises it, takes the answer's `Link`
headers and holds the session until the path ends (internal/forward/webrtc, internal/protocols/whip/client.go).
Here the path `fwd` of a MediaMTX is fed by one FFmpeg (H.264 baseline without B-frames, a key frame each second, and
Opus: both tracks, as FFmpeg 8's own muxer demands) over RTSP, and its `forward:` entry is `whip://<server>/<route>`.

    python bench/clients/mtx_forward.py --to go2rtc            # self-test: 10 s forwarded, then read back
    python bench/clients/mtx_forward.py --to mediamtx
    python bench/clients/mtx_forward.py --to oxrtc --seconds 20

The destination is any adapter of bench/servers (`go2rtc`, `mediamtx`, `oxrtc`) started with an empty stream `fwd`
that takes a publisher, on free ports; it is read back by FFmpeg over its RTSP port (ffprobe counts the decoded
frames of each track). The result is printed as JSON; the exit code is 0 only when the picture and the sound came
back. `OXRTC_MEDIAMTX`, `OXRTC_GO2RTC`, `OXRTC_BIN` name the binaries as everywhere in the bench.
"""

from __future__ import annotations

import argparse
import importlib
import json
import re
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from common import Child, binary, free_port, free_udp_port, wait_until  # noqa: E402

#: The path of the forwarding MediaMTX, and the stream the destination is told to expect.
PATH = "fwd"
#: What the picture and the sound of the feed are: the audio is Opus at 48 kHz in two channels (an RTSP publication
#: of it is what a MediaMTX path turns into a WebRTC Opus track).
FEED = ["-re", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
        "-c:v", "libx264", "-profile:v", "baseline", "-bf", "0", "-g", "25", "-pix_fmt", "yuv420p", "-preset", "veryfast",
        "-tune", "zerolatency", "-b:v", "600k", "-c:a", "libopus", "-ar", "48000", "-ac", "2", "-b:a", "32k"]


def _quoted(arg: str) -> str:
    """One argument of a `runOnInit` line: in double quotes when a command line would split it."""
    return arg if arg and not any(c in arg for c in " \t'(),*;&|<>^%") else f'"{arg}"'


@dataclass
class Forwarder:
    """The forwarding MediaMTX: RTSP in (the feed), WHIP out (`dest`), nothing else listening."""

    workdir: Path
    dest: str
    bearer: str = ""
    api_port: int = field(default_factory=free_port)
    rtsp_port: int = field(default_factory=free_port)
    rtp_port: int = field(default_factory=free_udp_port)
    rtcp_port: int = field(default_factory=free_udp_port)
    child: Child | None = None

    def feed_command(self, ffmpeg: str) -> str:
        argv = [Path(ffmpeg).as_posix(), "-hide_banner", "-loglevel", "error", *FEED, "-f", "rtsp", "-rtsp_transport", "tcp",
                f"rtsp://127.0.0.1:{self.rtsp_port}/$MTX_PATH"]
        return " ".join(_quoted(a) for a in argv)

    def config(self, ffmpeg: str) -> dict:
        entry: dict = {"dest": self.dest}
        if self.bearer:
            entry["whipBearerToken"] = self.bearer
        return {
            "logLevel": "debug", "logDestinations": ["stdout"], "authMethod": "internal",
            "authInternalUsers": [{"user": "any", "pass": "", "ips": ["127.0.0.1/32"],
                                   "permissions": [{"action": "publish"}, {"action": "read"}, {"action": "api"}]}],
            "api": True, "apiAddress": f"127.0.0.1:{self.api_port}",
            "metrics": False, "pprof": False, "playback": False,
            "rtsp": True, "rtspTransports": ["tcp"], "rtspEncryption": "no", "rtspAddress": f"127.0.0.1:{self.rtsp_port}",
            "rtpAddress": f"127.0.0.1:{self.rtp_port}", "rtcpAddress": f"127.0.0.1:{self.rtcp_port}",
            "rtmp": False, "hls": False, "srt": False, "moq": False, "webrtc": False,
            "paths": {PATH: {"runOnInit": self.feed_command(ffmpeg), "runOnInitRestart": True, "forward": [entry]}},
        }

    def start(self, ffmpeg: str) -> "Forwarder":
        exe = binary("mediamtx")
        if exe is None:
            raise FileNotFoundError("mediamtx not found (set OXRTC_MEDIAMTX)")
        self.workdir.mkdir(parents=True, exist_ok=True)
        path = self.workdir / "forwarder.yml"
        path.write_text(yaml.safe_dump(self.config(ffmpeg), sort_keys=False), encoding="utf-8")
        self.child = Child("forwarder", [exe, str(path)], self.workdir / "forwarder.log", cwd=self.workdir).start()
        if not wait_until(lambda: _get(f"http://127.0.0.1:{self.api_port}/v3/paths/list") is not None, 15):
            raise RuntimeError(f"the forwarding MediaMTX did not come up:\n{self.child.tail()}")
        return self

    def dests(self) -> list[dict]:
        """The forward destinations as MediaMTX's API reports them (state, last error, bytes sent)."""
        body = _get(f"http://127.0.0.1:{self.api_port}/v3/paths/forward-dests/list?path={PATH}")
        return (json.loads(body).get("items") or []) if body else []

    def stop(self) -> None:
        if self.child is not None:
            self.child.stop()


def _get(url: str) -> bytes | None:
    try:
        with urllib.request.urlopen(url, timeout=2) as resp:  # noqa: S310 - loopback
            return resp.read()
    except (urllib.error.URLError, OSError):
        return None


def whip_exchange(log: str) -> list[str]:
    """The HTTP exchange of the WHIP client, from the forwarding MediaMTX's debug log: `METHOD /path -> status`,
    in order (OPTIONS, the POST of the offer, the PATCHes of a trickle, the DELETE at the end), the ids of
    sessions replaced by `<id>` so that two runs compare."""
    lines: list[str] = []
    pending: list[str] = []
    for text in log.splitlines():
        if "[WHIP dest" not in text:
            continue
        sent = re.search(r"\[c->s\] (OPTIONS|POST|PATCH|DELETE) (\S+) HTTP/", text)
        if sent:
            pending.append(f"{sent.group(1)} {re.sub(r'/[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}', '/<id>', sent.group(2))}")
            continue
        got = re.search(r"\[s->c\] HTTP/1\.[01] (\d{3})", text)
        if got and pending:
            lines.append(f"{pending.pop(0)} -> {got.group(1)}")
    return lines


def read_back(url: str, seconds: float) -> dict:
    """Read `url` (RTSP over TCP) for `seconds` and say what came: the codec and the decoded frames of each track."""
    ffprobe = binary("ffprobe") or "ffprobe"
    argv = [ffprobe, "-v", "error", "-rtsp_transport", "tcp", "-count_frames", "-read_intervals", f"%+{seconds:g}", "-show_entries",
            "stream=codec_type,codec_name,nb_read_frames", "-of", "json", url]
    try:
        out = subprocess.run(argv, capture_output=True, timeout=seconds + 25, check=False)  # noqa: S603 - argument vector
    except subprocess.TimeoutExpired:
        return {"video": None, "audio": None, "error": "ffprobe timed out"}
    try:
        streams = json.loads(out.stdout.decode("utf-8", "replace") or "{}").get("streams") or []
    except ValueError:
        streams = []
    found: dict = {"video": None, "audio": None, "error": out.stderr.decode("utf-8", "replace").strip()[:300] or None}
    for s in streams:
        found[s.get("codec_type")] = {"codec": s.get("codec_name"), "frames": int(s.get("nb_read_frames") or 0)}
    return found


def verdict(back: dict, seconds: float) -> dict:
    """What came back is good when the picture is H.264 and has about a frame for each 25th of a second read
    (a third of them is enough: the read begins at the first key frame), and the sound is Opus and present."""
    video, audio = back.get("video"), back.get("audio")
    wanted = int(seconds * 25 / 3)
    return {"picture": bool(video and video["codec"] == "h264" and video["frames"] >= wanted),
            "sound": bool(audio and audio["codec"] == "opus" and audio["frames"] > 0)}


def start_destination(kind: str, workdir: Path):
    """The destination server `kind` of bench/servers, started on free ports with an empty stream `fwd`."""
    adapter = importlib.import_module(f"servers.{kind}").ADAPTER
    server = adapter(workdir=workdir, cameras=[], ingest={PATH: "whip"})
    if not server.available():
        raise FileNotFoundError(f"{kind}: binary {adapter.binary_name} not found")
    server.start(set())
    if not wait_until(server.publish_ready, 60):
        tail = server.child.tail()
        server.stop()
        raise RuntimeError(f"{kind}'s WHIP route did not answer:\n{tail}")
    return server


def run(kind: str, seconds: float, workdir: Path) -> dict:
    """Forward the feed to the destination `kind` and read it back; the record says every figure."""
    ffmpeg = binary("ffmpeg")
    if ffmpeg is None:
        raise FileNotFoundError("ffmpeg not found (set OXRTC_FFMPEG)")
    server = start_destination(kind, workdir / kind)
    forwarder = None
    record: dict = {"destination": kind, "destination_version": server.version(), "seconds": seconds}
    try:
        url = server.publish_url(PATH)
        if url is None:
            raise RuntimeError(f"{kind} has no WHIP route")
        forwarder = Forwarder(workdir / "forwarder", url.replace("http://", "whip://", 1), bearer=server.password or "")
        t0 = time.monotonic()
        forwarder.start(ffmpeg)
        rtsp = server.rtsp_url(PATH)
        # The destination serves its RTSP once the forward is connected and has sent a picture: poll until it does.
        wait_until(lambda: read_back(rtsp, 1.0)["video"] is not None, 40, interval=1.0)
        record["first_read_s"] = round(time.monotonic() - t0, 2)
        back = read_back(rtsp, seconds)
        record.update(back=back, verdict=verdict(back, seconds), forward_dests=forwarder.dests())
    finally:
        if forwarder is not None:
            forwarder.stop()
            log = (forwarder.workdir / "forwarder.log").read_text(encoding="utf-8", errors="replace")
            record["whip_exchange"] = whip_exchange(log)
            record["forwarder_log_tail"] = log[-1200:]
        server.stop()
    return record


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--to", required=True, choices=["go2rtc", "mediamtx", "oxrtc"], help="the destination server")
    parser.add_argument("--seconds", type=float, default=10.0, help="how long it is read back (default 10)")
    parser.add_argument("--workdir", type=Path, help="default: a new temporary folder")
    args = parser.parse_args(argv)
    workdir = args.workdir or Path(tempfile.mkdtemp(prefix="mtx-forward-"))
    record = run(args.to, args.seconds, workdir)
    record["workdir"] = str(workdir)
    print(json.dumps(record, indent=2))
    return 0 if all(record.get("verdict", {}).values()) and record.get("verdict") else 1


if __name__ == "__main__":
    sys.exit(main())
