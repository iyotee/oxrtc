"""A speaker camera: an RTSP server that is an ONVIF Profile T camera with a backchannel.

What a server under test plays "to a camera" ends here. The fixture offers
H.264 video (a real FFmpeg, see speaker_video.py) and, to a client that sends
`Require: www.onvif.org/ver20/backchannel` (ONVIF Streaming Specification
5.3.2.2), an `a=sendonly` audio line; it records every RTP packet that comes
back on that line with the time it arrived (speaker_capture.py), and writes a
JSON log and a WAV file of each talk (speaker_wav.py). The faults of real
cameras are settings (speaker_config.py): 551 to the Require, 453 to the
backchannel's SETUP, a doorbell's packet profile, a camera that stops reading
or closes in the middle of a talk. Analysis: bench/speaker_analysis.py.

    cam = SpeakerCamera(SpeakerConfig(formats="pcma,pcmu")).start()
    ... a client talks to cam.url ...
    cam.stop()          # cam.capture.talks[0].packets, cam.render_wav(...)

From a shell: `python bench/cams/speaker.py --out DIR [--formats ...]` prints
one JSON line (ports, URL) and serves until a POST /stop on its control port.
Listens on 127.0.0.1 only, every port from the OS (port 0). No dependency.
"""

from __future__ import annotations

import asyncio
import re
import secrets
import sys
import threading
import time
from dataclasses import asdict
from pathlib import Path
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from cams.speaker_capture import Capture, Talk  # noqa: E402
from cams.speaker_config import SpeakerConfig  # noqa: E402
from cams.speaker_formats import Format, build_sdp, parse_formats  # noqa: E402
from cams.speaker_rtsp import Authenticator, Request, frame, response  # noqa: E402
from cams.speaker_media import MediaMixin  # noqa: E402
from cams.speaker_session import Connection, Session, Track  # noqa: E402
from cams.speaker_video import VideoFeed  # noqa: E402
from common import FORBIDDEN_PORTS, binary  # noqa: E402

ONVIF = "www.onvif.org/ver20/backchannel"
PUBLIC = "OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN, GET_PARAMETER, SET_PARAMETER"
VIDEO, CAMERA_AUDIO, BACKCHANNEL = 0, 1, 2
TRACK_RE = re.compile(r"trackID=(\d+)$")
_SPEC_NUMBER = re.compile(r"(\d+)(?:-(\d+))?")


class Camera(MediaMixin):
    """The fixture's server, inside an event loop."""

    def __init__(self, config: SpeakerConfig, workdir: Path):
        self.config = config.validate()
        self.workdir = workdir
        self.formats: list[Format] = parse_formats(config.formats)
        self.camera_audio: Format | None = parse_formats(config.camera_audio)[0] if config.camera_audio else None
        self.capture = Capture(config=config.to_dict())
        self.auth = Authenticator(config.user, config.password, config.auth, qop=config.digest_qop) if config.user else None
        self.video = VideoFeed(workdir, config.ffmpeg or binary("ffmpeg")) if config.video else None
        self.connections: set[Connection] = set()
        self.sessions: dict[str, Session] = {}
        self.server: asyncio.base_events.Server | None = None
        self.port = 0
        self._watch: asyncio.Task | None = None
        self._flushing = threading.Lock()
        self.refused_connections = 0

    # -- life ----------------------------------------------------------------

    async def start(self) -> None:
        loop = asyncio.get_running_loop()
        for _ in range(20):
            server = await loop.create_server(lambda: Connection(self), "127.0.0.1", 0, reuse_address=False)
            port = server.sockets[0].getsockname()[1]
            if port not in FORBIDDEN_PORTS:
                self.server, self.port = server, port
                break
            server.close()
        else:
            raise RuntimeError("the OS gave only the owner's ports")
        self._watch = asyncio.create_task(self._watch_sessions())
        self.capture.event("listening", port=self.port)

    async def stop(self) -> None:
        if self._watch is not None:
            self._watch.cancel()
        if self.server is not None:
            self.server.close()
        for conn in list(self.connections):
            conn.transport.abort()
        for session in list(self.sessions.values()):
            self.end_session(session, "fixture stopped")
        if self.video is not None:
            self.video.stop()
        await asyncio.to_thread(self.flush)

    async def _watch_sessions(self) -> None:
        interval = max(0.05, min(0.5, self.config.session_timeout_s / 4))
        while True:
            await asyncio.sleep(interval)
            now = time.monotonic()
            for session in list(self.sessions.values()):
                if now - session.last_activity > self.config.session_timeout_s:
                    self.end_session(session, "timeout")
                    session.conn.transport.close()

    def url(self, user: str | None = None, password: str | None = None) -> str:
        auth = f"{user}:{password}@" if user else ""
        return f"rtsp://{auth}127.0.0.1:{self.port}/{self.config.path}"

    # -- the protocol --------------------------------------------------------

    def offers_backchannel(self, request: Request) -> bool:
        mode = self.config.backchannel
        asked = ONVIF in [f.strip() for f in request.headers.get("require", "").split(",")]
        return mode == "always" or (mode == "onvif" and asked)

    async def handle(self, conn: Connection, req: Request) -> bytes:
        cseq = req.cseq
        if req.method == "OPTIONS":
            return response(200, cseq, [("Public", PUBLIC)])
        if self.auth is not None and not self.auth.check(req):
            self.capture.event("unauthorized", method=req.method, had_credential="authorization" in req.headers)
            return response(401, cseq, self.auth.challenges())
        handler = {"DESCRIBE": self.describe, "SETUP": self.setup, "PLAY": self.play, "TEARDOWN": self.teardown,
                   "GET_PARAMETER": self.keepalive, "SET_PARAMETER": self.keepalive}.get(req.method)
        if handler is None:
            return response(501, cseq)
        if conn.session is not None:
            conn.session.last_activity = time.monotonic()
        return await handler(conn, req)

    def _path_ok(self, req: Request) -> bool:
        return urlsplit(req.url).path.strip("/").split("/trackID=")[0] == self.config.path

    async def describe(self, conn: Connection, req: Request) -> bytes:
        cseq = req.cseq
        if not self._path_ok(req):
            return response(404, cseq)
        requires = [f.strip() for f in req.headers.get("require", "").split(",") if f.strip()]
        unknown = [f for f in requires if f != ONVIF]
        if unknown or (ONVIF in requires and self.config.backchannel == "551"):
            self.capture.event("describe_551", require=requires)
            return response(551, cseq, [("Unsupported", ", ".join(unknown or [ONVIF]))])
        video = None
        if self.video is not None:
            try:
                video = await self.video.start()
            except (OSError, RuntimeError) as err:
                self.capture.event("video_failed", error=str(err)[:300])
                return response(500, cseq)
        backchannel = self.formats if self.offers_backchannel(req) else None
        c = self.config
        sdp = build_sdp(session_id=secrets.randbelow(2**31), base="", video=video, backchannel=backchannel,
                        camera_audio=self.camera_audio, ptime_ms=(128 if c.profile == "reolink" else c.ptime_ms),
                        maxptime_ms=(128 if c.profile == "reolink" else None))
        self.capture.event("describe", require=requires, backchannel=backchannel is not None)
        base = f"rtsp://127.0.0.1:{self.port}/{c.path}/"
        return response(200, cseq, [("Content-Type", "application/sdp"), ("Content-Base", base)], sdp)

    async def setup(self, conn: Connection, req: Request) -> bytes:
        cseq = req.cseq
        if not self._path_ok(req):
            return response(404, cseq)
        match = TRACK_RE.search(urlsplit(req.url).path)
        index = int(match.group(1)) if match else -1
        kind = {VIDEO: "video" if self.video is not None else None,
                CAMERA_AUDIO: "camera_audio" if self.camera_audio else None,
                BACKCHANNEL: "backchannel" if self.config.backchannel in ("onvif", "always") else None}.get(index)
        if kind is None:
            return response(404, cseq)
        want = req.headers.get("session")
        if want and (conn.session is None or want.split(";")[0] != conn.session.id):
            return response(454, cseq)
        c = self.config
        if kind == "backchannel":
            if c.setup_audio_status:
                self.capture.event("setup_refused", status=c.setup_audio_status)
                return response(c.setup_audio_status, cseq)
            if c.single_backchannel and any(s.talk is not None and s is not conn.session for s in self.sessions.values()):
                self.capture.event("setup_refused", status=453, why="a backchannel is already open")
                return response(453, cseq)
        spec = self._pick_transport(req.headers.get("transport", ""))
        if spec is None:
            return response(461, cseq)
        session = conn.session or Session(secrets.token_hex(4), conn)
        if index in session.tracks:
            return response(459, cseq)
        track = Track(index, kind, spec["transport"])
        if spec["transport"] == "tcp":
            rtp, rtcp = spec["interleaved"]
            if any(rtp in (t.rtp_ch, t.rtcp_ch) or rtcp in (t.rtp_ch, t.rtcp_ch) for t in session.tracks.values()):
                return response(400, cseq)
            track.rtp_ch, track.rtcp_ch = rtp, rtcp
            reply = f"RTP/AVP/TCP;unicast;interleaved={rtp}-{rtcp}"
        else:
            track.client_host = conn.peer[0]
            track.client_ports = spec["client_port"]
            try:
                server_ports = await self._udp_pair(session, track)
            except OSError:
                return response(500, cseq)
            reply = (f"RTP/AVP;unicast;client_port={track.client_ports[0]}-{track.client_ports[1]};"
                     f"server_port={server_ports[0]}-{server_ports[1]}")
        if conn.session is None:
            conn.session = session
            self.sessions[session.id] = session
            self.capture.event("session", id=session.id, peer=conn.peer[0])
        session.tracks[index] = track
        if kind == "backchannel":
            self._open_talk(session, track)
        return response(200, cseq, [("Transport", reply), ("Session", f"{session.id};timeout={int(c.session_timeout_s)}")])

    def _pick_transport(self, header: str) -> dict | None:
        allowed = self.config.transports.split(",")
        for option in header.split(","):
            parts = [p.strip() for p in option.split(";")]
            proto = parts[0].upper()
            args = {k.lower(): v for k, _, v in (p.partition("=") for p in parts[1:])}
            if "multicast" in args or "multicast" in (p.lower() for p in parts):
                continue
            if proto in ("RTP/AVP/TCP",) or (proto == "RTP/AVP" and "interleaved" in args and "client_port" not in args):
                m = _SPEC_NUMBER.fullmatch(args.get("interleaved", ""))
                if "tcp" in allowed and m:
                    first = int(m.group(1))
                    return {"transport": "tcp", "interleaved": (first, int(m.group(2) or first + 1))}
            elif proto in ("RTP/AVP", "RTP/AVP/UDP"):
                m = _SPEC_NUMBER.fullmatch(args.get("client_port", ""))
                if "udp" in allowed and m:
                    first = int(m.group(1))
                    return {"transport": "udp", "client_port": (first, int(m.group(2) or first + 1))}
        return None

    async def _udp_pair(self, session: Session, track: Track) -> tuple[int, int]:
        loop = asyncio.get_running_loop()
        for _ in range(30):
            rtp, _ = await loop.create_datagram_endpoint(lambda: track.protocol(self, session, False), local_addr=("127.0.0.1", 0))
            port = rtp.get_extra_info("sockname")[1]
            try:
                if port in FORBIDDEN_PORTS or port + 1 in FORBIDDEN_PORTS:
                    raise OSError("forbidden")
                rtcp, _ = await loop.create_datagram_endpoint(lambda: track.protocol(self, session, True),
                                                              local_addr=("127.0.0.1", port + 1))
            except OSError:
                rtp.close()
                continue
            track.udp_rtp, track.udp_rtcp = rtp, rtcp
            return port, port + 1
        raise OSError("no UDP port pair")

    def _open_talk(self, session: Session, track: Track) -> None:
        now = (time.perf_counter_ns(), time.time_ns())
        if len(self.capture.talks) >= self.config.max_talks:
            self.capture.event("talk_not_recorded", why="max_talks")
        talk = Talk(len(self.capture.talks), session.id, track.transport,
                    {"offered": [asdict(f) for f in self.formats], "profile": self.config.profile},
                    session.conn.peer[0], *now)
        if len(self.capture.talks) < self.config.max_talks:
            self.capture.talks.append(talk)
        session.talk = talk
        self.capture.event("talk_setup", talk=talk.index, transport=track.transport)

    async def play(self, conn: Connection, req: Request) -> bytes:
        session = conn.session
        if session is None or req.headers.get("session", "").split(";")[0] != session.id:
            return response(454, req.cseq)
        if not session.tracks:
            return response(455, req.cseq)
        session.playing = True
        if session.talk is not None:
            session.talk.play_t_ns, session.talk.play_wall_ns = time.perf_counter_ns(), time.time_ns()
        video = session.tracks.get(VIDEO)
        if video is not None and self.video is not None:
            session.video_sub = self._video_sender(conn, video)
            self.video.subscribers.add(session.video_sub)
        self.capture.event("play", session=session.id)
        return response(200, req.cseq, [("Session", f"{session.id};timeout={int(self.config.session_timeout_s)}"),
                                        ("Range", "npt=0.000-")])

    def _video_sender(self, conn: Connection, track: Track):
        def send(data: bytes) -> None:
            if conn.transport.is_closing():
                return
            if track.transport == "tcp":
                if conn.transport.get_write_buffer_size() > 256 * 1024:
                    return  # a client that does not read its video loses it, the buffer stays bounded
                conn.transport.write(frame(track.rtp_ch, data))
            elif track.udp_rtp is not None:
                track.udp_rtp.sendto(data, (track.client_host, track.client_ports[0]))
        return send

    async def teardown(self, conn: Connection, req: Request) -> bytes:
        session = conn.session
        if session is None or req.headers.get("session", "").split(";")[0] != session.id:
            return response(454, req.cseq)
        self.end_session(session, "teardown")
        return response(200, req.cseq, [("Session", session.id)])

    async def keepalive(self, conn: Connection, req: Request) -> bytes:
        headers = [("Session", conn.session.id)] if conn.session is not None else []
        return response(200, req.cseq, headers)

    # -- files ---------------------------------------------------------------

    def flush(self) -> list[str]:
        """Write capture.json and one WAV per talk into out_dir; the names written."""
        if not self.config.out_dir:
            return []
        from cams.speaker_wav import chosen_format, render

        with self._flushing:
            out = Path(self.config.out_dir)
            out.mkdir(parents=True, exist_ok=True)
            names = ["capture.json"]
            self.capture.write(out / "capture.json")
            for talk in list(self.capture.talks):
                fmt = chosen_format(talk)
                if fmt is None or not talk.packets:
                    continue
                try:
                    part = out / f"talk-{talk.index}.part.wav"
                    render(talk, fmt, part, self.config.ffmpeg or binary("ffmpeg"))
                    part.replace(out / f"talk-{talk.index}.wav")
                    names.append(f"talk-{talk.index}.wav")
                except (RuntimeError, OSError) as err:
                    self.capture.event("wav_failed", talk=talk.index, error=str(err)[:200])
            return names


class SpeakerCamera:
    """The fixture on a thread of its own, for tests and for the bench's drivers."""

    def __init__(self, config: SpeakerConfig | None = None, workdir: Path | str | None = None, **settings):
        self.config = config or SpeakerConfig(**settings)
        self._workdir = Path(workdir) if workdir else None
        self.camera: Camera | None = None
        self._loop: asyncio.AbstractEventLoop | None = None
        self._thread: threading.Thread | None = None
        self._ready = threading.Event()
        self._stopped = threading.Event()
        self._error: BaseException | None = None
        self._tmp = None

    def start(self) -> "SpeakerCamera":
        if self._workdir is None:
            import tempfile

            self._tmp = tempfile.TemporaryDirectory(prefix="speaker-")
            self._workdir = Path(self._tmp.name)
        self._thread = threading.Thread(target=self._run, name="speaker-camera", daemon=True)
        self._thread.start()
        if not self._ready.wait(30) or self._error is not None:
            raise RuntimeError(f"the speaker camera did not start: {self._error!r}")
        return self

    def _run(self) -> None:
        self._loop = asyncio.new_event_loop()
        asyncio.set_event_loop(self._loop)
        try:
            self.camera = Camera(self.config, self._workdir)
            self._loop.run_until_complete(self.camera.start())
        except BaseException as err:  # noqa: BLE001 - handed to start()
            self._error = err
            self._ready.set()
            return
        self._ready.set()
        self._loop.run_until_complete(self._wait_stop())
        self._loop.run_until_complete(self.camera.stop())
        self._loop.run_until_complete(asyncio.sleep(0.05))
        pending = [t for t in asyncio.all_tasks(self._loop) if not t.done()]
        for task in pending:
            task.cancel()
        self._loop.run_until_complete(asyncio.gather(*pending, return_exceptions=True))
        self._loop.close()

    async def _wait_stop(self) -> None:
        while not self._stopped.is_set():
            await asyncio.sleep(0.02)

    def stop(self) -> None:
        self._stopped.set()
        if self._thread is not None:
            self._thread.join(30)
        if self._tmp is not None:
            self._tmp.cleanup()

    def __enter__(self) -> "SpeakerCamera":
        return self if self._thread is not None else self.start()

    def __exit__(self, *exc) -> None:
        self.stop()

    @property
    def port(self) -> int:
        return self.camera.port

    @property
    def capture(self) -> Capture:
        return self.camera.capture

    def url(self, user: str | None = None, password: str | None = None) -> str:
        return self.camera.url(user, password)

    def mark(self, label: str) -> dict:
        """An event on the fixture's clocks: when a harness made a request."""
        return self.camera.capture.event("mark", label=label)

    def flush(self) -> list[str]:
        return self.camera.flush()

    def wait_for(self, predicate, timeout: float = 10.0) -> bool:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if predicate(self.camera.capture):
                return True
            time.sleep(0.02)
        return False


if __name__ == "__main__":
    from cams.speaker_control import main

    raise SystemExit(main())
