"""go2rtc + an FFmpeg segment muxer - how a go2rtc user records, since go2rtc has no recorder (F19B1).

go2rtc serves RTSP and WebRTC exactly as servers/go2rtc.py configures it; when the scenario's
`record:` is on, one more FFmpeg process per camera reads its copy stream back over RTSP and
segments it (`-c copy -f segment -segment_time <segment_s> -strftime 1 -reset_timestamps 1`), the
form go2rtc's own docs point operators to (it has no recorder of its own). Each writer is a
sibling of go2rtc, not its child - sample.py's TreeSampler folds its pids in beside go2rtc's own
tree (`record_pids()`), the same way it already walks MediaMTX's `runOnDemand` children.

MPEG-TS or plain MP4 (never fMP4: an FFmpeg segment muxer writing fragmented MP4 needs
`-movflags +frag_keyframe` wired through `-f segment`'s own init, which drifts from what MediaMTX
and oxrtc write); the files carry none of oxrtc's and MediaMTX's `mtxi` segment/run metadata (3.2)
- differences listed, not hidden, in docs/COMPATIBILITY.md (F19B4).
"""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path

from common import Child, binary
from servers.go2rtc import Go2rtc


@dataclass
class Go2rtcFfmpeg(Go2rtc):
    #: The segment-writing FFmpegs, one a camera, started once `self.record` is set and the
    #: server itself is up; siblings of go2rtc (record_pids() hands their pids to the sampler).
    _writers: list[Child] = field(default_factory=list, repr=False)

    name = "go2rtc_ffmpeg"
    binary_name = "go2rtc"
    tested = False
    provenance = (
        "go2rtc README (1.9.x, no built-in recorder) and PLAN-F19-REC.md F19B1: "
        "the FFmpeg segment muxer on its own RTSP output, as an operator would run it"
    )
    #: Unlike go2rtc itself (Go2rtc.without): "record" is supported (the FFmpeg segment muxer
    #: above); "playback" never is (no list/get route - only MediaMTX and oxrtc serve them, F19B3).
    without = {"playback": "the FFmpeg-copy contender has no list/get route: only MediaMTX and oxrtc serve them"}

    def _segment_argv(self, stream: str, out_dir: Path) -> list[str]:
        rec = self.record or {}
        ext = "ts" if rec.get("format") == "mpegts" else "mp4"
        muxer = "mpegts" if rec.get("format") == "mpegts" else "mp4"
        out_dir.mkdir(parents=True, exist_ok=True)
        ffmpeg = Path(binary("ffmpeg") or "ffmpeg").as_posix()
        return [
            ffmpeg, "-hide_banner", "-nostdin", "-loglevel", "error",
            "-rtsp_transport", "tcp", "-i", self.rtsp_url(stream),
            "-c", "copy", "-f", "segment", "-segment_format", muxer,
            "-segment_time", str(rec.get("segment_s", 60)),
            "-reset_timestamps", "1", "-strftime", "1",
            str((out_dir / f"%Y-%m-%d_%H-%M-%S.{ext}").as_posix()),
        ]

    def _start_writers(self) -> None:
        for cam in self.cameras:
            stream = self.stream(cam.index)
            child = Child(f"rec-{stream}", self._segment_argv(stream, self.record_dir() / stream),
                         self.workdir / f"rec-{stream}.log", cwd=self.workdir).start()
            self._writers.append(child)

    def start(self, wants: set[str]) -> "Go2rtcFfmpeg":
        super().start(wants)
        if self.record:
            self._start_writers()
        return self

    def stop(self) -> None:
        for writer in self._writers:
            writer.stop()
        self._writers = []
        super().stop()

    def record_pids(self) -> list[int]:
        return [w.pid for w in self._writers if w.popen is not None and w.alive()]

    @classmethod
    def hls_unsupported(cls, spec: dict) -> str | None:
        return f"the {cls.name} adapter has no HLS source"


ADAPTER = Go2rtcFfmpeg
