"""AUD1: what go2rtc 1.9.15 and MediaMTX 1.21.3 do with G.722, G.726, LPCM and the other audio an FFmpeg camera sends.

    python bench/audio_refs/run.py [--cases id,id|all] [--refs mediamtx,go2rtc] [--no-listen] [--seconds 2]

Per case and reference: the camera's own RTP (kept from its first sample), the reference's DESCRIBE and a window of
its RTP, how the two relate, what FFmpeg reads from the reference's RTSP, the other outputs (formats.py) and what
headless Edge hears over WebRTC (listen.py). One JSON per (reference, case) goes to the work folder as it is done, so
a cut run resumes; the fixtures and results.json go to crates/depacketize/tests/data/audio. Through lane-run.sh:
FFmpeg and a browser are heavy and the bench's lock is the machine's.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from audio_refs import analysis, fixtures, formats, listen, publish, refs, rtsp_tap, signal  # noqa: E402
from audio_refs.cases import Case, all_cases, by_id  # noqa: E402
from common import REPO, binary, binary_version, wait_until  # noqa: E402

FIXTURES = REPO / "crates" / "depacketize" / "tests" / "data" / "audio"
VERSIONS = {"mediamtx": "MediaMTX 1.21.3", "go2rtc": "go2rtc 1.9.15"}


def write_sources(cases: list[Case], work: Path) -> dict[str, Path]:
    """One raw source file per distinct (bits, rate, channels), in the work folder; the originals go to the fixtures."""
    out: dict[str, Path] = {}
    for case in cases:
        name = fixtures.source_name(case)
        if name in out:
            continue
        x = signal.signal(case.rate, case.channels)
        pcm = signal.to_s24le(x) if case.source_bits == 24 else signal.to_s16le(x)
        path = work / "sources" / f"{name}.pcm"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(pcm)
        fixtures.write_source(FIXTURES, case, pcm)
        out[name] = path
    return out


def camera_side(case: Case, source: Path, work: Path) -> tuple[dict, list[rtsp_tap.Packet]]:
    sdp, packets, log = publish.camera_capture(case, source, work / "camera")
    ffmpeg = binary("ffmpeg")
    version = (binary_version(ffmpeg, ["-version"]) or "").splitlines()[0] if ffmpeg else ""
    size = fixtures.write_camera(FIXTURES, case, sdp, packets, version)
    info = {"sdp_media": analysis.audio_media(sdp), "packets": len(packets),
            "payload_bytes": sum(len(p.payload) for p in packets), "fixture_bytes": size, "ffmpeg_log": log[-300:]}
    return info, packets


def log_since(ref: refs.Reference, mark: int) -> list[str]:
    path = ref.workdir / f"{ref.name}.log"
    try:
        text = path.read_bytes()[mark:].decode("utf-8", "replace")
    except OSError:
        return []
    keep = [ln for ln in text.splitlines()
            if any(k in ln for k in ("ERR", "WAR", "closed:", "invalid", "error", "unsupported", "not matched"))
            and "path not found" not in ln and "wsarecv" not in ln and "peer connection closed" not in ln]
    return [ln[-240:] for ln in keep[-6:]]


def crashed(ref: refs.Reference) -> list[str]:
    """The panic lines of a reference whose process is gone (go2rtc 1.9.15 dies on some cameras), else an empty list."""
    child = ref.child
    if child is None or child.popen is None or child.popen.poll() is None:
        return []
    try:
        lines = (ref.workdir / f"{ref.name}.log").read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        lines = []
    keep = [ln for ln in lines if ln.startswith(("panic:", "fatal error:")) or "pkg/" in ln and ".go:" in ln]
    return [f"exit {child.popen.poll()}"] + [ln.strip()[:200] for ln in keep[:6]]


def reference_side(ref: refs.Reference, case: Case, source: Path, camera: list[rtsp_tap.Packet], work: Path,
                   seconds: float, do_listen: bool) -> dict:
    log_path = ref.workdir / f"{ref.name}.log"
    mark = log_path.stat().st_size if log_path.exists() else 0
    result: dict = {"case": case.id, "reference": ref.name, "version": VERSIONS[ref.name]}
    pub = publish.start_publisher(case, source, ref.rtsp_url(case.id), work / "pub")
    try:
        ready = wait_until(lambda: ref.ready(case.id) or not pub.alive(), 12)
        accepted = bool(ready and pub.alive() and ref.ready(case.id))
        result["accepted"] = accepted
        if not accepted:
            result["publisher"] = {"exit": pub.popen.poll() if pub.popen else None, "log": pub.tail(6)}
            result["server_log"] = log_since(ref, mark)
            return result
        time.sleep(0.6)
        result["server_view"] = ref.tracks(case.id) if ref.name == "mediamtx" else ref.producers(case.id)
        tap = rtsp_tap.tap("127.0.0.1", ref.rtsp_port, case.id, seconds)
        result["rtsp"] = {"describe": tap.describe_status, "setup": tap.setup_status, "play": tap.play_status,
                          "error": tap.error, "sdp": tap.sdp, "sdp_media": analysis.audio_media(tap.sdp)}
        if tap.packets:
            result["relation"] = analysis.relation(camera, tap.packets)
            fixtures.write_relay(FIXTURES, ref.name, VERSIONS[ref.name], case, tap.sdp, tap.packets, result["relation"])
        url = ref.rtsp_url(case.id)
        result["ffprobe_rtsp"] = formats.probe_audio(url, rtsp=True)
        if "error" not in result["ffprobe_rtsp"]:
            result["ffmpeg_decode"] = formats.decode_beeps(url, case.rate, case.channels, rtsp=True)
        if ref.name == "go2rtc":
            result["outputs"] = formats.go2rtc_outputs(ref, case.id, work / "formats", f"{ref.name}-{case.id}")
        else:
            result["outputs"] = formats.mediamtx_outputs(ref, case.id, work / "formats", f"{ref.name}-{case.id}")
        if do_listen:
            result["edge"] = {"plain": _trim(listen.listen(ref, case.id, 6, work / "listen", f"{ref.name}-{case.id}-plain"))}
            if ref.name == "mediamtx":  # the only one whose answer can carry L16: ask it for it
                result["edge"]["offering_l16"] = _trim(listen.listen(
                    ref, case.id, 6, work / "listen", f"{ref.name}-{case.id}-l16", listen.L16_OFFER))
        result["server_log"] = log_since(ref, mark)
    finally:
        pub.stop()
        time.sleep(0.4)
    return result


def _trim(viewer: dict) -> dict:
    """The viewer's record without its raw SDPs (the codecs it lists are what is kept)."""
    keep = {k: v for k, v in viewer.items() if k not in ("answer", "offerCodecs")}
    keep["beep_count"] = len(viewer.get("beeps") or [])
    keep.pop("beeps", None)
    return keep


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--cases", default="all")
    parser.add_argument("--refs", default="mediamtx,go2rtc")
    parser.add_argument("--work", type=Path, default=REPO.parent / "codeccdaud-work" / "aud1")
    parser.add_argument("--seconds", type=float, default=2.0)
    parser.add_argument("--no-listen", action="store_true")
    parser.add_argument("--camera-from-fixtures", action="store_true",
                        help="read the camera's packets from the kept fixtures instead of capturing them again "
                             "(a second run on another reference, or a resumed one)")
    parser.add_argument("--redo", action="store_true", help="ignore the per-case results already in the work folder")
    args = parser.parse_args(argv)
    cases = all_cases() if args.cases == "all" else [by_id(c) for c in args.cases.split(",")]
    work: Path = args.work
    sources = write_sources(cases, work)
    camera_info: dict[str, dict] = {}
    camera_packets: dict[str, list[rtsp_tap.Packet]] = {}
    cam_file = work / "camera.json"
    if args.camera_from_fixtures:
        import gzip

        for case in cases:
            doc = json.loads(gzip.decompress((FIXTURES / "camera" / f"{case.id}.json.gz").read_bytes()))
            camera_packets[case.id] = fixtures.packets_from_json(doc["packets"])
    else:
        for case in cases:
            info, packets = camera_side(case, sources[fixtures.source_name(case)], work)
            camera_info[case.id], camera_packets[case.id] = info, packets
            print(f"camera {case.id}: {info['packets']} packets, pt {info['sdp_media'].get('payload_types')}", flush=True)
        known = json.loads(cam_file.read_text(encoding="utf-8")) if cam_file.exists() else {}
        cam_file.write_text(json.dumps({**known, **camera_info}, indent=1), encoding="utf-8")
    for name in args.refs.split(","):
        ref = (refs.Mediamtx if name == "mediamtx" else refs.Go2rtc)(work / f"{name}-{os.getpid()}", [c.id for c in cases]).start()
        try:
            for case in cases:
                done = work / "results" / name / f"{case.id}.json"
                if done.exists() and not args.redo:
                    continue
                result = reference_side(ref, case, sources[fixtures.source_name(case)], camera_packets[case.id],
                                        work, args.seconds, not args.no_listen)
                crash = crashed(ref)
                if crash:  # a reference that died on this case: say so, and give the next case a live one
                    result["reference_crashed"] = crash
                    ref.stop()
                    ref.start()
                done.parent.mkdir(parents=True, exist_ok=True)
                done.write_text(json.dumps(result, indent=1), encoding="utf-8")
                print(f"{name} {case.id}: accepted={result.get('accepted')} "
                      f"relation={result.get('relation', {}).get('same_bytes_as')}", flush=True)
        finally:
            ref.stop()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
