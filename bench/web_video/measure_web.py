"""WEB1, part 2: what each reference does for a headless Edge viewer (WHEP), for every clip.

    python bench/web_video/measure_web.py [--only CLIP ...] [--servers mediamtx go2rtc] [--passes N] [--seconds S]

For every (server, clip, offer): the server is started, FFmpeg publishes the clip, headless Edge (edge_whep.mjs) offers
either its whole default offer ("any") or only the codec of the clip, and the outcome is kept: the answer's codec
lines, the status, the time to the first picture, the frame code read from every presented picture (gaps = missing
pictures), the browser's own getStats. The offers and answers go to
crates/depacketize/tests/data/web_video/edge/ as SDP text (ICE candidates blanked), the figures to
`edge_summary.json` beside them. The raw per-run JSON stays in bench/results/web_video/ (git-ignored).
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))

from clips import FPS, MATRIX, SECONDS, by_name  # noqa: E402
from common import REPO, binary  # noqa: E402
from refs import RefServer  # noqa: E402

DATA = REPO / "crates" / "depacketize" / "tests" / "data" / "web_video" / "edge"
WORK = HERE.parent / "results" / "web_video"

#: Presented pictures at the start of a session that are not held to the frame code's continuity.
STARTUP_PICTURES = 3
#: The single-codec offer each clip is shown with.
OFFER_FOR = {"vp8": "vp8", "vp9": "vp9p0", "av1": "av1"}


def offers_for(clip_name: str) -> list[str]:
    codec = by_name(clip_name).codec
    offer = "vp9p2" if clip_name.startswith("vp9_p2") else OFFER_FOR[codec]
    return ["any", offer]


def whep(kind: str, server: RefServer, name: str = "cam") -> tuple[str, str]:
    origin = f"http://127.0.0.1:{server.http_port}"
    return origin, origin + (f"/{name}/whep" if kind == "mediamtx" else f"/api/webrtc?src={name}")


def run_edge(job: dict, tag: str) -> dict:
    node = binary("node")
    WORK.mkdir(parents=True, exist_ok=True)
    job_path, out_path = WORK / f"{tag}.job.json", WORK / f"{tag}.out.json"
    job_path.write_text(json.dumps(job), encoding="utf-8")
    out_path.unlink(missing_ok=True)
    proc = subprocess.run(  # noqa: S603
        [node, str(HERE / "edge_whep.mjs"), str(job_path), str(out_path)],
        capture_output=True, text=True, timeout=180,
    )
    if not out_path.is_file():
        return {"error": f"no output: {(proc.stderr or proc.stdout)[-400:]}"}
    return json.loads(out_path.read_text(encoding="utf-8"))


def video_lines(sdp: str) -> list[str]:
    """The video section's codec facts of an SDP: m= line, rtpmap, fmtp, rtcp-fb of the first payload."""
    lines, inside = [], False
    for line in sdp.replace("\r", "").split("\n"):
        if line.startswith("m="):
            inside = line.startswith("m=video")
        if inside and line.startswith(("m=", "a=rtpmap", "a=fmtp", "a=sendonly", "a=recvonly", "a=inactive")):
            lines.append(line)
    return lines


def summarize(result: dict) -> dict:
    stats = result.get("stats") or []
    last = stats[-1] if stats else {}
    codes = result.get("codes") or []
    read = [c for c in codes if c[1] >= 0]
    ok = 200 <= (result.get("answerStatus") or 0) < 300
    return {
        "answer_status": result.get("answerStatus"),
        "error": result.get("error"),
        "answer_video_lines": video_lines(result.get("answer") or "") if ok else [],
        "answer_text": None if ok else result.get("answer"),
        "answer_ms": round(result["answerMs"], 1) if "answerMs" in result else None,
        "ice_connected_ms": round(result["iceConnectedMs"], 1) if "iceConnectedMs" in result else None,
        "track_ms": round(result["trackMs"], 1) if "trackMs" in result else None,
        "first_frame_ms": round(result["firstFrameMs"], 1) if "firstFrameMs" in result else None,
        "frames_presented": len(codes),
        "frames_with_code": len(read),
        # the first presented pictures of a session are never contiguous (the player starts on a picture that is
        # not the first the decoder made); a steady-state gap is a picture the browser did not present afterwards
        "code_gaps": len([g for g in result.get("gaps") or [] if g["at"] > STARTUP_PICTURES]),
        "missing_pictures": sum(g["step"] - 1 for g in result.get("gaps") or [] if g["at"] > STARTUP_PICTURES),
        "startup_gaps": len([g for g in result.get("gaps") or [] if g["at"] <= STARTUP_PICTURES]),
        "code_gap_detail": [g for g in result.get("gaps") or [] if g["at"] > STARTUP_PICTURES][:5],
        "video_size": result.get("videoSize"),
        "browser_stats_last": last,
        "freezes": last.get("freezeCount"),
        "ua": result.get("ua"),
    }


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--only", nargs="*", default=[])
    parser.add_argument("--servers", nargs="*", default=["mediamtx", "go2rtc"])
    parser.add_argument("--passes", type=int, default=1)
    parser.add_argument("--seconds", type=int, default=8)
    parser.add_argument("--join-delay", type=int, default=0, help="ms to wait before the offer is POSTed")
    parser.add_argument("--summary", default="edge_summary.json")
    parser.add_argument("--transcode", action="store_true",
                        help="go2rtc's documented row for these codecs: a second stream `ffmpeg:cam#video=h264`, "
                             "offered H.264 only (the only way go2rtc puts VP8, VP9 or AV1 in front of a browser)")
    parser.add_argument("--resummarize", action="store_true",
                        help="rebuild the summary from the raw per-run outputs in bench/results/web_video/")
    ns = parser.parse_args()
    DATA.mkdir(parents=True, exist_ok=True)
    if ns.resummarize:
        summary: dict = {}
        for out in sorted(WORK.glob("*__*__*__*.out.json")):
            kind, clip, offer, n = out.name.removesuffix(".out.json").split("__")
            summary.setdefault(f"{kind}__{clip}__{offer}", []).append(summarize(json.loads(out.read_text(encoding="utf-8"))))
        (DATA / ns.summary).write_text(json.dumps(summary, indent=1, sort_keys=True), encoding="utf-8")
        return
    summary_path = DATA / ns.summary
    summary = json.loads(summary_path.read_text(encoding="utf-8")) if summary_path.is_file() else {}
    names = ns.only or [c.name for c in MATRIX]
    for name in names:
        for kind in (["go2rtc"] if ns.transcode else ns.servers):
            extra = ({"streams": {"cam": None, "cam_h264": ["ffmpeg:cam#video=h264"]},
                      "ffmpeg": {"bin": binary("ffmpeg")}} if ns.transcode else {})
            with RefServer(kind, WORK / "web" / kind / (name + ("-h264" if ns.transcode else "")), extra=extra) as server:
                server.publish(by_name(name))
                server.wait_ready()
                origin, url = whep(kind, server, "cam_h264" if ns.transcode else "cam")
                for offer in (["h264"] if ns.transcode else offers_for(name)):
                    for n in range(ns.passes):
                        tag = f"{kind}__{name}__{offer}{'T' if ns.transcode else ''}__{n}"
                        job = {"origin": origin, "whepUrl": url, "codec": offer, "seconds": ns.seconds,
                               "loopFrames": FPS * SECONDS, "joinDelayMs": ns.join_delay}
                        result = run_edge(job, tag)
                        row = summarize(result)
                        summary.setdefault(f"{kind}__{name}__{offer}{'T' if ns.transcode else ''}", []).append(row)
                        if n == 0:
                            stem = f"{kind}__{name}__{offer}{'T' if ns.transcode else ''}"
                            offer_file = DATA / f"offer_{offer}.sdp"  # Edge's offer is the same for every server
                            if result.get("offer") and not offer_file.exists():
                                offer_file.write_text(result["offer"], encoding="utf-8")
                            if result.get("answer") and 200 <= (result.get("answerStatus") or 0) < 300:
                                (DATA / f"{stem}.answer.sdp").write_text(result["answer"], encoding="utf-8")
                            if offer == "any" and result.get("capabilities"):
                                (DATA / "edge_capabilities.txt").write_text(
                                    "\n".join(result["capabilities"]) + "\n", encoding="utf-8")
                        print(f"{kind:9} {name:28} {offer:6} pass {n}: status {row['answer_status']} "
                              f"first {row['first_frame_ms']} ms, frames {row['frames_presented']} "
                              f"(code read {row['frames_with_code']}, gaps {row['code_gaps']}), freezes {row['freezes']}, "
                              f"codec {(row['browser_stats_last'] or {}).get('codec')} {row['error'] or ''} "
                              f"{(row['answer_text'] or '')[:120]}", flush=True)
                        summary_path.write_text(json.dumps(summary, indent=1, sort_keys=True), encoding="utf-8")


if __name__ == "__main__":
    main()
