"""Interleaved runner: scenario x contender x repetitions, one raw JSON per run.

Usage (from the repository root, Python 3.12 with psutil and PyYAML):

    python bench/run.py --scenarios B01 --servers go2rtc,oxrtc,mediamtx   # 6 reps, A B B A
    python bench/run.py --scenarios B01 --servers go2rtc --reps 1 --duration 20   # smoke

Order: repetition-major, contenders interleaved inside each repetition
(A B B A ..., the default, or A B A B ... with --order abab), never all of A
then all of B.
Each run starts from nothing - camera server, publishers, server under test,
clients - and stops all of it by handle before the next. The machine's load is
read just before each run and stored with it. A contender whose binary is
absent is skipped (and the skip recorded); so is a scenario whose status is
not `ready` (needs-linux off Linux, not-implemented always), and a contender
that cannot do what a scenario needs (a family's output, publication over a
protocol: ingest_keys.py).

Output: bench/results/<session>/<run>.json (git-ignored), plus each run's
working files (configs, logs, probe output) in bench/results/<session>/<run>/.
"""

from __future__ import annotations

import argparse
import contextlib
import importlib
import json
import os
import platform
import sys
import threading
import time
from datetime import UTC, datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import always_keys  # noqa: E402
import always_run  # noqa: E402
import hass_keys  # noqa: E402
import hls_keys  # noqa: E402
import hass_run  # noqa: E402
import shim_keys  # noqa: E402
import bitrate  # noqa: E402
import durability  # noqa: E402
import ingest_keys  # noqa: E402
import ingest_run  # noqa: E402
import onvif_keys  # noqa: E402
import netem_lab  # noqa: E402
import fault_keys  # noqa: E402
import pull_keys  # noqa: E402
import pull_run  # noqa: E402
import real  # noqa: E402
import rec_run  # noqa: E402
import record_keys  # noqa: E402
import scenario as scenarios  # noqa: E402
import whip_run  # noqa: E402
from cams import media  # noqa: E402
from cams import hls_origin  # noqa: E402
from cams.publisher import CameraServer, Publisher, calibrate, stream_names  # noqa: E402
from cams.stall_proxy import StallProxy  # noqa: E402
from clients.browser import BrowserProbe, Viewer, analyze_viewer  # noqa: E402
from clients.preload import Preload  # noqa: E402
from clients.rtsp_reader import RtspReader, reader_label  # noqa: E402
from common import RESULTS, binary, binary_version, machine_facts  # noqa: E402
import framecode  # noqa: E402
from quiet import KEEP_MARGIN_S, quiet_machine  # noqa: E402
from sample import TreeSampler, background_load, summarize  # noqa: E402
from servers.base import Camera  # noqa: E402

CONTENDERS = ("go2rtc", "oxrtc", "mediamtx", "rust2rtc_gpl", "ffmpeg_seg",
              # the second rows of HLS-origin scenarios (hls_keys.py): a server's other way to read the same origin
              "go2rtc_ffmpeg", "oxrtc_ffmpeg", "mediamtx_always")


def adapter(name: str):
    if name not in CONTENDERS:
        raise SystemExit(f"unknown contender {name!r}; one of {', '.join(CONTENDERS)}")
    return importlib.import_module(f"servers.{name}").ADAPTER


def schedule(names: list[str], reps: int, order: str, first: int = 1, last: int | None = None) -> list[tuple[int, str]]:
    """(repetition, contender) in run order: interleaved, never batched. `first` and `last` (1-based, both
    included) cut a slice of the repetitions, so a long session can be run in blocks that each hold the machine
    for a bounded time while the order of every repetition stays what the whole session's would be."""
    runs = []
    for rep in range(max(0, first - 1), min(reps, last if last is not None else reps)):
        seq = list(names)
        if order == "abba" and rep % 2 == 1:
            seq.reverse()
        runs += [(rep, name) for name in seq]
    return runs


def broken(statuses: list[str], limit: int) -> bool:
    """True when the last `limit` runs were all errors (limit 0: never): a set-up that does not work."""
    return limit > 0 and len(statuses) >= limit and all(s == "error" for s in statuses[-limit:])


def family_unsupported(data: dict, server_cls) -> str | None:
    """Why a family scenario's output does not exist on this contender (its adapter's `unsupported`), or None."""
    fam = scenarios.family(data)
    if not fam:
        return None
    return server_cls.unsupported.get(fam.get("output") or fam["kind"].split("_")[0])


def redact_config(text: str, server) -> str:
    return text.replace(server.password, "***") if server.password else text


def record_summary(server, data: dict, profile, count: int, began_at: float, born: dict | None = None) -> dict:
    """What ended up on disk after a recording run, for `work.py`'s recording metrics
    (F19B1): `durability.tree_summary`'s file/byte/length figures, the scenario's own ask
    (`record.segment_s`) and the source's nominal bitrate (so `work.py` stays a pure function
    of the run dict, as every other metric there is, never touching the filesystem itself)."""
    summary = durability.tree_summary(server.record_dir(), began_at, born)
    rec = scenarios.record(data)
    summary["segment_s_asked"] = rec["segment_s"] if rec else None
    summary["source_bits_per_s"] = profile.bits_per_second() * count
    return summary


class Run:
    """One scenario x contender x repetition."""

    def __init__(self, data: dict, server_cls, rep: int, session_dir: Path, duration: float | None):
        self.data = data
        self.server_cls = server_cls
        self.rep = rep
        self.duration = float(duration or data["duration_s"])
        stamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%SZ")
        self.run_id = f"{data['id']}_{server_cls.name}_r{rep + 1}_{stamp}"
        self.dir = session_dir / self.run_id
        self.json_path = session_dir / f"{self.run_id}.json"
        self.profile = scenarios.profile(data)
        self.count = data["cameras"]["count"]
        self.publishers: dict[int, Publisher] = {}
        self._stall: StallProxy | None = None
        #: The cameras that publish into the server under test (ingest_run.Feed), and that server.
        self._feeds: dict[int, ingest_run.Feed] = {}
        #: The Edge a group of browser publishers lives in (whip_run.py), one a group.
        self.browsers: list = []
        self._server = None
        #: R03: the netem lab of this run and the labels of the viewers that live behind it (netem_lab.py).
        self._lab: netem_lab.Lab | None = None
        self._shaped: set[str] = set()
        self.events: list[dict] = []
        self._e0: dict[str, float | None] = {}
        #: Set when the run ends: the fault thread must not restart a publisher after it.
        self._halt = threading.Event()
        self._lock = threading.Lock()
        #: HA02: the RTSP address of the camera a viewer hands the shim (set once the camera server is up).
        self._camera_url: str | None = None
        #: WR04: the relay between the contenders and the camera server (pull_run.Impaired), set once that server is up.
        self._impaired = None
        #: The cameras read as HLS (hls_keys.py): their origin and what feeds it, or None.
        self._hls: hls_origin.HlsOrigin | None = None

    def execute(self) -> dict:
        record: dict = {
            "schema": 1, "run_id": self.run_id, "scenario": self.data, "repetition": self.rep + 1,
            "duration_s": self.duration, "started_at": datetime.now(UTC).isoformat(),
            "machine": machine_facts(),
            "tools": {
                "ffmpeg": binary_version(binary("ffmpeg"), ["-hide_banner", "-version"]),
                "camera_server": binary_version(binary("go2rtc"), ["-version"]),
                "node": binary_version(binary("node"), ["--version"]),
            },
            "profile": self.profile.__dict__,
        }
        record["background"] = background_load()
        media_path = media.build(self.profile)
        cam_server = None
        stand_in = None
        server = None
        sampler = probe = durability_sampler = driver = None
        readers: list[RtspReader] = []
        preloads: list[Preload] = []
        extra: dict[str, list] = {}
        faults: threading.Thread | None = None
        fed = ingest_run.fed_cameras(self.data)
        try:
            cam_server = pull_run.camera_server(self.data, self.dir / "cams", self.count)
            cam_server.start()
            if pull_keys.pulled(self.data):
                record["pull"] = pull_run.facts(self.data, cam_server)
                self._impaired = pull_run.impaired(self.data, cam_server, self.dir / "impair")
            if hass_keys.is_hass(self.data):
                stand_in = hass_run.StandIn(self.dir / "hass", hass_keys.protocol(self.data),
                                            f"http://127.0.0.1:{cam_server.signalling_port}",
                                            stream_names(1)[0]).start()
                record["hass"] = hass_run.facts(self.data, stand_in, cam_server.kind)
            away = always_keys.never_started(self.data)  # AA02, AA03: the camera is never started
            if hls := hls_keys.spec(self.data):
                self._hls = hls_origin.HlsOrigin(hls, self.dir / "hls", self.count).start()
            for i in range(1, self.count + 1):
                if i not in fed and not away:  # a camera that publishes starts once the server under test is healthy
                    self.publishers[i] = self._publisher(i, cam_server, media_path).start()
            for pub in self.publishers.values():
                pub.wait_ready()
            if not fed and not away:
                self._read_clock(cam_server, record)
            url = cam_server.url
            if stall_ms := scenarios.keyframe_stall_ms(self.data):
                stall = StallProxy(cam_server.rtsp_port, stall_ms).start()
                self._stall = stall
                url = stall.url  # every contender reads the cameras through the stall (W8)
            cameras = ([Camera(i, *(url(n) for n in stream_names(i))) for i in range(1, self.count + 1)]
                       if not pull_keys.pulled(self.data)
                       else pull_run.cameras(self.data, self.server_cls, cam_server, self.count,
                                             self._impaired.port if self._impaired else None))
            if self._hls is not None:
                cameras = [Camera(i, self._hls.url(i), None) for i in range(1, self.count + 1)]
            if stand_in is not None:
                cameras = hass_run.cameras(self.data, self.server_cls, stand_in)
            if shim_keys.is_shim(self.data):
                # no configured stream: each viewer makes its own through the shim, from the camera's address
                self._camera_url = url(stream_names(1)[0])
                cameras = []
            server = self.server_cls(self.dir / "server", cameras, layout=scenarios.layout(self.data),
                                     transcode_kbps=bitrate.synthetic(self.count, self.profile.width,
                                                                      self.profile.height, self.profile.fps))
            if netem := scenarios.netem(self.data):
                # One viewer behind a shaped link: the lab comes up before the server is configured, which then
                # listens for viewers on the lab's address too (servers/base.py viewer_host).
                self._lab = netem_lab.Lab(netem).start()
                server.viewer_host = netem_lab.SERVER_ADDR
            wants = scenarios.wants(self.data)
            self._feeds = ingest_run.feeds(self.data, server, self.profile)
            server.ingest, server.rtmp = ingest_run.targets(self._feeds), ingest_keys.needs_rtmp(self.data)
            server.record, server.playback = scenarios.record(self.data), scenarios.playback(self.data)
            if prepared := rec_run.prepare(self, server):  # F19B2: the tree a scenario reads, the volume it fills
                record["rec_prepared"] = prepared
            # a publisher's tracks are FFmpeg's own order (video first): the profile's
            order = None if away or fed or not always_keys.wanted(self.data) else always_run.camera_order(
                cam_server.url(stream_names(1)[0]))
            server.always = always_run.prepare(self.data, server, self.count, self.profile, order)
            server.start(wants)
            if shim_keys.is_shim(self.data) and not shim_keys.wait_ready(server):
                raise RuntimeError(f"{server.name}'s RTSPtoWeb routes did not answer within {shim_keys.READY_S:.0f} s")
            self._server = server
            record["server"] = server.describe()
            record["server_config"] = redact_config(server.config_text(wants), server)
            if self._feeds:
                record["ingest"] = ingest_run.start(self, self._feeds, server, cam_server)
                self._read_clock(cam_server, record)
            for group in self.data.get("preloads") or []:
                for cam in scenarios.camera_list(group, self.count):
                    stream = server.stream(cam, sub=bool(group.get("sub"))) + group.get("suffix", "")
                    preloads.append(Preload(f"cam{cam}", stream, self.dir / "clients",
                                            queries=list(group.get("queries", [""]))).start(server))
            sampler = TreeSampler(server.pid, extra_pids=server.record_pids).start()
            t0 = time.time()
            hls_t0 = self._hls.now() if self._hls is not None else 0.0
            if server.record:
                durability_sampler = durability.DurabilitySampler(
                    server.record_dir(), interval=0.1 if self.duration <= 3600 else 1.0).start()
            driver = rec_run.make(self, server, sampler, durability_sampler, t0, wants)
            for group in self.data.get("rtsp") or []:
                for cam in scenarios.camera_list(group, self.count):
                    for k in range(int(group.get("per_camera", 1))):
                        stream = server.stream(cam, sub=bool(group.get("sub"))) + group.get("suffix", "")
                        url = server.rtsp_url(stream)
                        label = reader_label(cam, bool(group.get("sub")), group.get("suffix", ""), k)
                        if any(r.label == label for r in readers):
                            raise ValueError(f"two RTSP readers labelled {label}: their output files would collide")
                        readers.append(RtspReader(label, url, self.duration, self.dir / "clients",
                                                  frames=bool(group.get("frames"))).start())
            extra = ingest_run.readers(self.data, server, self.dir / "clients", self.duration)
            viewers = self._viewers(server)
            if viewers:
                origin = server.whep_url("x").split("/", 3)
                channel = os.environ.get("OXRTC_BROWSER_CHANNEL", "msedge")
                if self._lab is not None:
                    probe = self._shaped_probes(viewers, "/".join(origin[:3]), channel)
                    record["netem"] = {**self._lab.facts(), "shaped_viewers": sorted(self._shaped)}
                else:
                    probe = BrowserProbe(self.dir / "clients", "/".join(origin[:3]), viewers, self.duration,
                                         channel=channel).start()
            faults = threading.Thread(target=self._faults, args=(t0, cam_server, media_path), daemon=True)
            faults.start()
            whip_run.go(self.browsers, t0 * 1000)
            if driver is not None:
                driver.go()  # REC2's load, REC3's kills: foreground work; S02's probes and REC5's watch start behind it
            raw = probe.wait(grace=150 if self.browsers else 60) if probe else {}
            if not probe:
                time.sleep(max(0.0, self.duration - (time.time() - t0)))
            self._halt.set()
            faults.join(timeout=30)
            if self._hls is not None:
                record["hls_origin"] = self._hls.facts(hls_t0, self._hls.now())
            record["readers"] = [r.result() for r in readers]
            for key, group in extra.items():
                record[key] = [r.result() for r in group]
            if self._feeds:
                record["ingest_restarts"] = sum(self.publishers[c].restarts for c in self._feeds)
            record["preloads"] = [p.stop() for p in preloads]
            record["samples"] = sampler.stop()
            sampler = None
            if driver is not None:
                record["rec"] = driver.result()
            whip_run.finish(self, record)  # after the samples: its browser's ending is not the server's load
            if durability_sampler is not None:
                record["record_durability"] = durability_sampler.stop()
                record["record_deleted"] = durability_sampler.deleted
                record["record"] = record_summary(server, self.data, self.profile, self.count, t0, durability_sampler.born)
                durability_sampler = None
            record["summary"] = summarize(record["samples"])
            record["server_alive_at_end"] = server.child.alive() if server.child else False
            record["faults"] = self.events
            record["browser"] = self._browser(raw)
            always_run.finish(record, self.data, self.profile, self.events, readers, 1000 * (t0 + self.duration),
                              getattr(server, "always", None))
            record["status"] = "ok"
            problems = []
            if probe and (raw.get("error") or len(raw.get("viewers") or []) != len(viewers)):
                problems.append(f"browser probe: {raw.get('error') or 'viewers missing'}")
            if probe and not away:  # with a camera that never starts, a viewer shown nothing is the figure (`no_picture`)
                problems += viewer_problems(record["browser"]["viewers"])
            if not record["server_alive_at_end"]:
                problems.append("server under test exited during the run")
            if problems:
                record["status"] = "error"
                record["error"] = "; ".join(problems)[:2000]
        except Exception as err:  # noqa: BLE001 - a failed run is recorded, then the next one runs
            record["status"] = "error"
            record["error"] = f"{type(err).__name__}: {err}"[:2000]
        finally:
            self._halt.set()
            if faults is not None:
                faults.join(timeout=30)
            if sampler is not None:
                record.setdefault("samples", sampler.stop())
            if durability_sampler is not None:
                record.setdefault("record_durability", durability_sampler.stop())
            if probe is not None:
                probe.stop()
            if driver is not None:
                driver.stop()
            for r in readers + [r for group in extra.values() for r in group]:
                if r.child:
                    r.child.stop()
            for p in preloads:
                p.stop()
            if server is not None:
                server.stop()
                rec_run.after_stop(record, self, server)  # audit what was recorded; remove the tree; release the volume
            if self._lab is not None:
                self._lab.stop()  # after the server and the probes: nothing is left inside the namespace
            with self._lock:
                for pub in self.publishers.values():
                    pub.stop()
            if self._stall is not None:
                record["stall"] = {"keyframe_ms": scenarios.keyframe_stall_ms(self.data), "keyframes": self._stall.keyframes}
                self._stall.stop()
            if stand_in is not None:
                stand_in.stop()
            if self._hls is not None:
                self._hls.stop()  # after the publishers: they write into its folder
            if self._impaired is not None:
                pull_run.finish(record, self._impaired)
            if cam_server is not None:
                cam_server.stop()
            record["ended_at"] = datetime.now(UTC).isoformat()
        self.json_path.parent.mkdir(parents=True, exist_ok=True)
        self.json_path.write_text(json.dumps(record), encoding="utf-8")
        return record

    def _shaped_probes(self, viewers: list[Viewer], origin: str, channel: str) -> netem_lab.ProbePair:
        """R03: two browsers, the shaped viewer's inside the lab's namespace and everyone else's outside it."""
        assert self._lab is not None
        shaped, others = netem_lab.split(viewers, scenarios.netem(self.data) or {})
        for viewer in viewers:
            netem_lab.check_target(viewer.url)  # a viewer can only be pointed at loopback or the lab
        self._shaped = {v.label for v in shaped}
        inside = BrowserProbe(self.dir / "clients" / "netem", origin, shaped, self.duration, channel=channel,
                              wrap=self._lab.wrap([]))
        probes = [inside] + ([BrowserProbe(self.dir / "clients", origin, others, self.duration, channel=channel)]
                             if others else [])
        return netem_lab.ProbePair(probes, [v.label for v in viewers]).start()

    def _decoded_cameras(self) -> list[int]:
        cams: set[int] = set()
        for group in self.data.get("webrtc") or []:
            if int(group.get("decode_first", 0)) > 0:
                cams.update(scenarios.camera_list(group, self.count))
        return sorted(cams)

    def _read_clock(self, cam_server: CameraServer, record: dict) -> None:
        record["calibration"] = self._calibrate(cam_server)
        self._e0 = {cam: c.get("E0_ms") for cam, c in record["calibration"].items()}

    def _publisher(self, cam: int, cam_server: CameraServer, media_path: Path) -> Publisher:
        """Camera `cam`'s publisher, again (after a fault)."""
        if cam in self._feeds:
            return ingest_run.publisher(self._feeds[cam], self._server, cam_server, self.dir / "cams")
        if self._hls is not None:
            return self._hls.publisher(cam, media_path, self.profile, cam_server, self.dir / "cams")
        return Publisher(cam, media_path, self.profile, cam_server, self.dir / "cams")

    def _calibration_s(self) -> float:
        """How long the emitter's clock is read: 8 s, and twice what a group of pictures lasts beyond 1.5 s (a reader
        joins a camera at its next keyframe: with a GOP of 69 pictures at 14.3 a second, 4.8 s, WR01's camera 2 read
        nothing in 8 s)."""
        gop_s = self.profile.gop * self.profile.frame_ms / 1000
        return 8.0 + 2 * max(0.0, gop_s - 1.5)

    def _calibrate(self, cam_server: CameraServer) -> dict:
        out: dict = {}
        threads = []
        for cam in self._decoded_cameras()[:8]:  # bounded: latency is read on a few cameras
            if cam in self._feeds and self._feeds[cam].browser:
                continue  # a browser's camera is not on the camera server: whip_run.finish reads its clock
            main, sub = stream_names(cam)

            def job(cam=cam, sub=sub):
                out[str(cam)] = calibrate(cam_server.url(sub), self.profile, self.dir / "cams", self._calibration_s())

            t = threading.Thread(target=job, daemon=True)
            t.start()
            threads.append(t)
        for t in threads:
            t.join(timeout=30)
        return out

    def _viewers(self, server) -> list[Viewer]:
        viewers = []
        for group in self.data.get("webrtc") or []:
            want = group.get("want", "copy")
            decode_left = int(group.get("decode_first", 0))
            arrived = 0
            for cam in scenarios.camera_list(group, self.count):
                for k in range(int(group.get("per_camera", 1))):
                    stream = server.stream(cam, want, sub=bool(group.get("sub")))
                    viewers.append(Viewer(
                        label=f"cam{cam}-{want}-{k + 1}", url=server.whep_url(stream),
                        headers=server.auth_header(), reference_width=self.profile.width,
                        decode=decode_left > 0, cycles=int(group.get("cycles", 0)),
                        hold_after_first_frame_ms=int(group.get("hold_ms", 1000)),
                        gap_ms=int(group.get("gap_ms", 0)),
                        spread_ms=int(group.get("spread_ms", 0)),
                        reconnect=bool(group.get("reconnect", False)),
                        classify=always_run.classifies(self.data) and decode_left > 0,
                        start_ms=arrived * int(group.get("stagger_ms", 0)),
                        shim=(shim_keys.spec(shim_keys.protocol(self.data), self._camera_url)
                              if shim_keys.is_shim(self.data) else None),
                    ))
                    decode_left -= 1
                    arrived += 1
        return viewers

    def _faults(self, t0: float, cam_server: CameraServer, media_path: Path) -> None:
        """Camera outages, inside the measured window only, stopped as soon as the run ends.

        A fault that would end after the window (a smoke run's --duration) is
        recorded as skipped, not played: a publisher restarted after the
        run's teardown would outlive it. Every wait is on `_halt`, so the
        teardown never races a restart.
        """
        for fault in sorted(self.data.get("faults") or [], key=lambda f: f["at_s"]):
            cams = scenarios.camera_list(fault, self.count)
            if fault["at_s"] + fault["down_s"] >= self.duration:
                self.events.append({"cameras": cams, "skipped": "ends after the measured window",
                                    "at_s": fault["at_s"], "down_s": fault["down_s"]})
                continue
            if self._halt.wait(max(0.0, t0 + fault["at_s"] - time.time())):
                return
            down = time.time() * 1000
            down_mono = time.monotonic()
            upstream = fault_keys.target(fault) == "upstream"
            with self._lock:
                for cam in cams:
                    self.publishers[cam].stop()
                if upstream:  # the pull's connection is lost, not only its media (fault_keys.py)
                    cam_server.stop()
            if self._halt.wait(fault["down_s"]):
                return
            with self._lock:
                if self._halt.is_set():
                    return
                if upstream:
                    cam_server.start()  # the same ports: a contender's source lines name them
                for cam in cams:
                    self.publishers[cam] = self._publisher(cam, cam_server, media_path).start()
            self.events.append({"cameras": cams, "down_wall_ms": down, "up_wall_ms": time.time() * 1000,
                                "down_s": fault["down_s"], "target": fault_keys.target(fault),
                                # the same instants on the readers' clock (always_metrics.reader)
                                "down_mono_s": down_mono, "up_mono_s": time.monotonic()})

    def _browser(self, raw: dict) -> dict:
        viewers = []
        for v in raw.get("viewers") or []:
            cam = (v.get("label") or "cam0").split("-")[0][3:]
            e0 = self._e0.get(cam)
            figures = analyze_viewer(v, e0, self.profile.frame_ms, end_ms=pull_run.read_at(self.data, raw))
            figures["shaped"] = v.get("label") in self._shaped
            figures["recovery_ms"] = self._recovery(v)
            viewers.append(figures)
        return {
            "error": raw.get("error"),
            "channel": raw.get("channel"),
            "ua": raw.get("ua"),
            "clock_skew_ms": [raw.get("clockSkewStartMs"), raw.get("clockSkewEndMs")],
            "console_errors": raw.get("consoleErrors"),
            "viewers": viewers,
            "raw": raw,
        }

    def _recovery(self, viewer: dict) -> list[float | None]:
        frames = viewer.get("frames") or []
        camera = int((viewer.get("label") or "cam0").split("-")[0][3:] or 0)
        # a viewer reads the outages of ITS camera (a publisher that leaves is one camera's)
        return [recovery_ms(frames, event["down_wall_ms"], event["up_wall_ms"])
                for event in self.events if "up_wall_ms" in event and camera in (event.get("cameras") or [camera])]


#: Codes presented this long before the outage are the frozen picture's: a
#: server that answers a frozen viewer's keyframe request from its cache shows
#: one of them again (its last keyframe is at most a group of pictures old).
FROZEN_MARGIN_MS = 3000.0


def recovery_ms(frames: list, down_ms: float, up_ms: float) -> float | None:
    """From the camera's return to the first NEW picture presented, in ms.

    `frames` are the probe's [wall ms, code, presented] (code -1 when the
    viewer does not decode). A picture presented after the return is not a
    recovery when it is the frozen one shown again - oxrtc answers a frozen
    viewer's keyframe request from its cache, and the browser presents that
    old keyframe anew (HEAD 691bd35: 2.1 s counted where the camera's first
    picture came at 7.1 s). So with codes, the recovery is the first picture
    after `up_ms` whose code was not presented from `down_ms - FROZEN_MARGIN_MS`
    to `up_ms`, confirmed by the next picture's code following it (a misread
    code is not a picture of the new publisher). Without codes, the first
    picture after `up_ms`, as before.
    """
    after = [f for f in frames if f[0] > up_ms]
    if not any(len(f) > 1 and f[1] >= 0 for f in frames):
        return after[0][0] - up_ms if after else None
    frozen = {f[1] for f in frames if down_ms - FROZEN_MARGIN_MS <= f[0] <= up_ms and f[1] >= 0}
    coded = [f for f in after if f[1] >= 0]
    for this, nxt in zip(coded, coded[1:]):
        if this[1] not in frozen and 0 < (nxt[1] - this[1]) % framecode.MODULO <= 5:
            return this[0] - up_ms
    return None


def viewer_problems(viewers: list[dict]) -> list[str]:
    """What makes a run's viewers an error. Every viewer must present a frame:
    "at least one" passed a B07 run where four of ten cameras had neither
    picture nor sound (oxrtc's FFmpeg cap, 2026-11-15)."""
    blind = [v.get("label") for v in viewers if not v.get("frames_presented")]
    if not blind:
        return []
    return [f"{len(blind)} of {len(viewers)} viewers presented no frame: {', '.join(map(str, blind[:10]))}"]


def arguments() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--scenarios", default="B01", help="comma-separated IDs, or 'all'")
    parser.add_argument("--servers", default="go2rtc", help=f"comma-separated, from {', '.join(CONTENDERS)}")
    # Six repetitions, A B B A, for every session that judges a row against the
    # references (the owner, 2026-11-20; docs/BENCHMARKS.md "The rule").
    parser.add_argument("--reps", type=int, default=6)
    parser.add_argument("--order", choices=("abab", "abba"), default="abba")
    parser.add_argument("--first-rep", type=int, default=1, metavar="N",
                        help="run the repetitions from N (1-based) of --reps: a block of a long session")
    parser.add_argument("--last-rep", type=int, metavar="N", help="... up to and including N")
    parser.add_argument("--stop-after-errors", type=int, default=0, metavar="N",
                        help="end the session after N runs in a row that are errors (a broken set-up should not hold "
                             "the machine's lock for a whole block); 0 never stops")
    parser.add_argument("--duration", type=float, help="override every scenario's duration_s (smoke runs)")
    parser.add_argument("--session", help="session folder name under bench/results/")
    parser.add_argument("--camera-wait", type=float, default=180.0, metavar="SECONDS",
                        help="real scenarios: how long to wait, before the first run of each, for a camera that "
                             "does not answer (0 looks once); a camera still silent then stops the session with an "
                             "error naming it")
    parser.add_argument("--accept-silent-cameras", action="store_true",
                        help="real scenarios: measure the cameras that answer when others stay silent, as the "
                             "session did before this check (the silent ones are rows of 'unreachable')")
    return parser


def main(argv: list[str] | None = None) -> int:
    ns = arguments().parse_args(argv)
    if ns.reps < 1 or ns.reps > 100:
        raise SystemExit("--reps must be 1..100")
    ids = scenarios.published_ids() if ns.scenarios == "all" else ns.scenarios.split(",")
    session = ns.session or datetime.now(UTC).strftime("session_%Y%m%dT%H%M%SZ")
    session_dir = RESULTS / session
    skipped = []
    stopped = None  # why the session ended before its end
    statuses: list[str] = []
    names = []
    for name in ns.servers.split(","):
        cls = adapter(name)
        if not cls.available():
            skipped.append({"server": name, "reason": f"binary {cls.binary_name} not found"})
            print(f"skip {name}: binary not found")
        else:
            names.append(name)
            if not cls.tested:
                print(f"warning: the {name} adapter is untested ({cls.provenance})")
    for sid in ids:
        data = scenarios.load(sid)
        run_class = Run
        if scenarios.family(data):
            from family_run import FamilyRun  # imported late: it needs the drivers' clients

            run_class = FamilyRun
        if scenarios.layout(data) == "real":
            from real_run import RealRun  # imported late: it needs openIVR's config, which no other run does

            run_class = RealRun
        ready = data["status"] == "ready" or (data["status"] == "needs-linux" and platform.system() == "Linux")
        if not ready:
            skipped.append({"scenario": sid, "reason": data.get("reason", data["status"]).strip()})
            print(f"skip {sid}: {data['status']}")
            continue
        # A binary may be tried to know what it serves (oxrtc_probe.py): not beside a measured run.
        probed = (ingest_keys.features(data) or record_keys.features(data) or pull_keys.features(data)
                  or hass_keys.features(data) or onvif_keys.features(data)
                  or shim_keys.features(data) or hls_keys.features(data))
        tried = quiet_machine(f"{session}/{sid}-contenders") if probed else contextlib.nullcontext()
        with tried:
            reasons = {n: (family_unsupported(data, adapter(n)) or ingest_keys.unsupported(data, adapter(n))
                           or record_keys.unsupported(data, adapter(n)) or pull_keys.unsupported(data, adapter(n))
                           or hass_keys.unsupported(data, adapter(n)) or onvif_keys.unsupported(data, adapter(n))
                           or shim_keys.unsupported(data, adapter(n)) or hls_keys.unsupported(data, adapter(n)))
                       for n in names}
        able = [n for n in names if scenarios.layout(data) in adapter(n).layouts and not reasons[n]]
        for name in sorted(set(names) - set(able)):
            why = reasons[name] or f"no {scenarios.layout(data)} layout"
            skipped.append({"scenario": sid, "server": name, "reason": why})
            print(f"skip {sid} on {name}: {why}")
        if scenarios.layout(data) == "real" and able and not ns.accept_silent_cameras:
            from real_run import check_cameras

            try:
                check_cameras(data, ns.camera_wait)
            except real.CamerasDown as err:
                stopped = f"{sid}: {err}"
                skipped.append({"scenario": sid, "reason": str(err)})
                print(f"stop {sid}: {err}", flush=True)
                break
        pinned = None  # a real scenario's cameras, as its first run measured them
        for rep, name in schedule(able, ns.reps, ns.order, ns.first_rep, ns.last_rep):
            extra = {"pinned": pinned} if scenarios.layout(data) == "real" else {}
            run = run_class(data, adapter(name), rep, session_dir, ns.duration, **extra)
            print(f"run {run.run_id} ...", flush=True)
            with quiet_machine(f"{session}/{run.run_id}", keep_s=run.duration + KEEP_MARGIN_S):
                record = run.execute()
            print(f"  {record['status']} {record.get('error', '')}".rstrip(), flush=True)
            statuses.append(record["status"])
            if broken(statuses, ns.stop_after_errors):
                stopped = f"{ns.stop_after_errors} runs in a row were errors (the last: {run.run_id})"
                skipped.append({"scenario": sid, "reason": stopped})
                break
            if record.get("camera_set_changed"):
                skipped.append({"scenario": sid, "reason": record.get("error", "camera set changed")})
                print(f"stop {sid}: its cameras changed during the session", flush=True)
                break
            if scenarios.layout(data) == "real" and pinned is None:
                from real_run import measured_ids

                pinned = measured_ids(record)
        if stopped:
            break
    session_dir.mkdir(parents=True, exist_ok=True)
    record_path = session_dir / "session.json"
    blocks = []  # a session run in blocks (--first-rep/--last-rep) keeps every block's argv and skips
    if record_path.is_file():
        try:
            before = json.loads(record_path.read_text(encoding="utf-8"))
            blocks = before.get("blocks") or [{"skipped": before.get("skipped", []), "argv": before.get("argv", [])}]
        except (OSError, ValueError):
            blocks = []
    blocks.append({"skipped": skipped, "argv": sys.argv[1:]})
    merged = [s for b in blocks for s in b["skipped"]]
    unique = []
    for item in merged:
        if item not in unique:
            unique.append(item)
    record_path.write_text(json.dumps({"skipped": unique, "argv": sys.argv[1:], "blocks": blocks}, indent=2),
                           encoding="utf-8")
    print(f"results in {session_dir}")
    if stopped:
        print(f"error: the session stopped: {stopped}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
