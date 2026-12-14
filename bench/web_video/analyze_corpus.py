"""Reads the corpus of crates/depacketize/tests/data/web_video/ and states what each packetizer does.

    python bench/web_video/analyze_corpus.py [--json out.json]

Per (source, clip): packets, pictures (marker bits), payload sizes, and the payload descriptor's features of the
codec (VP8: X, I width, L, T/K, S, partition ids; VP9: I width, L, F, V and the scalability structure, B/E; AV1:
Z, Y, W, N and the OBU types of a key frame's elements), plus whether the payload bytes are those FFmpeg's muxer
sent (`same_as_ffmpeg`: the packets compared by sequence-independent payload hash).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

from common import REPO  # noqa: E402

sys.path.insert(0, str(HERE))

from rtsp_capture import _vp9_descriptor_length  # noqa: E402

DATA = REPO / "crates" / "depacketize" / "tests" / "data" / "web_video"
FULL = HERE.parent / "results" / "web_video"


def leb128(data: bytes, pos: int) -> tuple[int, int] | None:
    value = 0
    for i in range(8):
        if pos + i >= len(data):
            return None
        b = data[pos + i]
        value |= (b & 0x7F) << (7 * i)
        if not b & 0x80:
            return value, pos + i + 1
    return None


def vp8_facts(payloads: list[bytes]) -> dict:
    x = i15 = i7 = l = tk = starts = 0
    pids = Counter()
    for p in payloads:
        b0 = p[0]
        pids[b0 & 0x07] += 1
        starts += bool(b0 & 0x10)
        if b0 & 0x80:
            x += 1
            ext = p[1]
            if ext & 0x80:
                if p[2] & 0x80:
                    i15 += 1
                else:
                    i7 += 1
            l += bool(ext & 0x40)
            tk += bool(ext & 0x30)
    return {"packets": len(payloads), "X": x, "PictureID_15bit": i15, "PictureID_7bit": i7, "L": l, "T_or_K": tk,
            "S": starts, "PID_values": dict(sorted(pids.items()))}


def vp9_facts(payloads: list[bytes]) -> dict:
    flags = Counter()
    pid15 = pid7 = 0
    ss = []
    for p in payloads:
        b0 = p[0]
        for name, bit in (("I", 0x80), ("P", 0x40), ("L", 0x20), ("F", 0x10), ("B", 0x08), ("E", 0x04), ("V", 0x02), ("Z", 0x01)):
            flags[name] += bool(b0 & bit)
        if b0 & 0x80:
            if p[1] & 0x80:
                pid15 += 1
            else:
                pid7 += 1
        if b0 & 0x02 and len(p) > 4:
            i = 1 + (2 if b0 & 0x80 and p[1] & 0x80 else 1 if b0 & 0x80 else 0) + (1 if b0 & 0x20 else 0)
            if i < len(p):
                ss.append(p[i : i + 12].hex())
    return {"packets": len(payloads), "flag_counts": dict(flags), "PictureID_15bit": pid15, "PictureID_7bit": pid7,
            "scalability_structure_first_bytes": ss[:2]}


def av1_facts(payloads: list[bytes]) -> dict:
    zy = Counter()
    w = Counter()
    n = 0
    obu_types: Counter = Counter()
    for p in payloads:
        b0 = p[0]
        zy[("Z" if b0 & 0x80 else "-") + ("Y" if b0 & 0x40 else "-")] += 1
        w[(b0 >> 4) & 3] += 1
        n += bool(b0 & 0x08)
        # the first element of a packet whose W is 0 or more: its OBU header names the type
        count = (b0 >> 4) & 3
        pos = 1
        if count != 1 and not b0 & 0x80:
            got = leb128(p, pos)
            if got and got[1] < len(p):
                obu_types[(p[got[1]] >> 3) & 0x0F] += 1
        elif count == 1 and not b0 & 0x80 and len(p) > 1:
            obu_types[(p[1] >> 3) & 0x0F] += 1
    return {"packets": len(payloads), "ZY": dict(zy), "W": dict(sorted(w.items())), "N_set": n,
            "first_element_obu_types": {str(k): v for k, v in sorted(obu_types.items())}}


FACTS = {"VP8": vp8_facts, "VP9": vp9_facts, "AV1": av1_facts}


def load(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8"))


def descriptor_length(encoding: str, p: bytes) -> int:
    """The payload descriptor's length (what a depacketizer strips before the frame's own bytes)."""
    if encoding == "VP8":
        i = 1
        if p[0] & 0x80:
            ext = p[1]
            i = 2
            if ext & 0x80:
                i += 2 if p[i] & 0x80 else 1
            i += bool(ext & 0x40) + bool(ext & 0x30)
        return i
    if encoding == "VP9":
        return _vp9_descriptor_length(p) or 1
    return 1  # AV1: the aggregation header


def frame_hashes(packets: list[dict], encoding: str) -> set[str]:
    """One hash per picture: the payloads of the packets of one RTP timestamp, descriptors stripped, joined."""
    frames: dict[int, bytes] = {}
    for pk in packets:
        raw = bytes.fromhex(pk["payload"])
        frames[pk["ts"]] = frames.get(pk["ts"], b"") + raw[descriptor_length(encoding, raw):]
    return {hashlib.sha256(v).hexdigest() for v in frames.values()}


def analyze() -> dict:
    out: dict = {}
    files = sorted(DATA.glob("*__*.json"))
    full: dict[str, dict] = {}
    for f in sorted(FULL.glob("ffmpeg_full__*.json")):
        d = load(f)
        full[d["clip"]] = d
    for f in files:
        d = load(f)
        packets = d["packets"]
        if not packets:
            continue
        payloads = [bytes.fromhex(p["payload"]) for p in packets]
        enc = d.get("encoding", "")
        row = {
            "encoding": enc,
            "rtpmap_fmtp": [ln for ln in d["describe"]["sdp"].replace("\r", "").split("\n")
                            if ln.startswith(("a=rtpmap", "a=fmtp", "m=video"))],
            "packets": len(packets),
            "pictures": sum(p["marker"] for p in packets),
            "payload_min_max": [min(p["len"] for p in packets), max(p["len"] for p in packets)],
            "payload_types": sorted({p["pt"] for p in packets}),
            "first_keyframe_ms_from_join": d.get("first_keyframe_ms"),
            "packets_before_first_keyframe": d.get("packets_before_first_keyframe"),
            "facts": FACTS[enc](payloads) if enc in FACTS else {},
        }
        base = full.get(d["clip"])
        if base and d["server"] != "ffmpeg":
            exact = {hashlib.sha256(bytes.fromhex(p["payload"])).hexdigest() for p in base["packets"]}
            mine = {hashlib.sha256(p).hexdigest() for p in payloads}
            frames_base = frame_hashes(base["packets"], enc)
            frames_mine = frame_hashes(packets, enc)
            row["vs_ffmpeg_loop"] = {
                "packets_identical": f"{len(mine & exact)}/{len(mine)}",
                "pictures_identical_after_descriptor": f"{len(frames_mine & frames_base)}/{len(frames_mine)}",
            }
        out[f.stem] = row
    return out


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--json")
    ns = parser.parse_args()
    result = analyze()
    for name, row in result.items():
        print(name, json.dumps(row, separators=(",", ":"))[:900])
    if ns.json:
        Path(ns.json).write_text(json.dumps(result, indent=1), encoding="utf-8")


if __name__ == "__main__":
    main()
