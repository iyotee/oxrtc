"""The fixtures AUD1 keeps in crates/depacketize/tests/data/audio (read by the audio steps' tests).

Layout (every file is small, gzip-compressed where it is not text):

  README.md                         what this is and how it was made (written by hand, not here)
  results.json                      every case on both references: SDPs, relations, browser, format probes
  sources/<bits>-<rate>-<ch>.pcm.gz the original PCM of a case (little-endian, `s16` or `s24`)
  camera/<case>.json.gz             the camera's own RTP from its first sample (FFmpeg's RTP muxer) and its SDP
  <reference>/<case>.json.gz        what the reference sent a reader of the same stream (DESCRIBE SDP, a window of RTP)

A packet is {seq, timestamp, pt, marker, payload} with the payload in hex: the file is a JSON corpus, readable by
any test harness, and a fuzz seed after a short conversion.
"""

from __future__ import annotations

import gzip
import json
from pathlib import Path

from .cases import Case
from .rtsp_tap import Packet


#: A corpus keeps the whole two seconds when its source is at most this many bytes a second, and `HEAVY_SECONDS`
#: of the camera's packets and of the original PCM when it is more (44.1 and 48 kHz PCM would otherwise put several
#: megabytes of the same sine in the repository). A relay window keeps `HEAVY_RELAY_SECONDS`: what it shows is its
#: packet sizes and bytes, which the first packets carry.
LIGHT_BYTES_PER_SECOND = 64_000
HEAVY_SECONDS = 0.5
HEAVY_RELAY_SECONDS = 0.25


def bytes_per_second(case: Case) -> int:
    return case.rate * case.channels * (3 if case.source_bits == 24 else 2)


def keep_seconds(case: Case, relay: bool = False) -> float | None:
    """How many seconds of a case's corpus are kept (None: all of it)."""
    if bytes_per_second(case) <= LIGHT_BYTES_PER_SECOND:
        return None
    return HEAVY_RELAY_SECONDS if relay else HEAVY_SECONDS


def trim_packets(packets: list[Packet], rate: int, seconds: float | None) -> list[Packet]:
    """The packets whose RTP timestamp is within `seconds` of the first one (`rate` ticks a second)."""
    if seconds is None or not packets:
        return packets
    first = packets[0].timestamp
    return [p for p in packets if ((p.timestamp - first) & 0xFFFFFFFF) < seconds * rate]


def trim_tree(root: Path) -> int:
    """Applies the policy to a fixtures folder already written; returns how many files changed."""
    import gzip

    from .cases import all_cases

    changed = 0
    for case in all_cases():
        for folder in ("camera", "mediamtx", "go2rtc"):
            path = root / folder / f"{case.id}.json.gz"
            seconds = keep_seconds(case, relay=folder != "camera")
            if seconds is None or not path.exists():
                continue
            doc = json.loads(gzip.decompress(path.read_bytes()))
            kept = trim_packets(packets_from_json(doc["packets"]), case.rate, seconds)
            if len(kept) != len(doc["packets"]):
                doc["packets"] = [packet_json(p) for p in kept]
                doc["kept_seconds"] = seconds
                write_gz_json(path, doc)
                changed += 1
        src = root / "sources" / f"{source_name(case)}.pcm.gz"
        seconds = keep_seconds(case)
        if seconds is not None and src.exists():
            pcm = gzip.decompress(src.read_bytes())
            cut = int(seconds * bytes_per_second(case)) // 6 * 6  # whole frames of 2 and 3 byte samples, 1 and 2 channels
            if len(pcm) > cut:
                src.write_bytes(gzip.compress(pcm[:cut], 9, mtime=0))
                changed += 1
    return changed


def packet_json(p: Packet) -> dict:
    return {"seq": p.seq, "timestamp": p.timestamp, "pt": p.pt, "marker": p.marker, "payload": p.payload.hex()}


def packets_from_json(rows: list[dict]) -> list[Packet]:
    return [Packet(0.0, r["seq"], r["timestamp"], r["pt"], r["marker"], 0, bytes.fromhex(r["payload"])) for r in rows]


def write_gz_json(path: Path, value: object) -> int:
    path.parent.mkdir(parents=True, exist_ok=True)
    # mtime 0: the same corpus is the same bytes, whenever it was made
    data = gzip.compress(json.dumps(value, separators=(",", ":")).encode("utf-8"), 9, mtime=0)
    path.write_bytes(data)
    return len(data)


def source_name(case: Case) -> str:
    return f"s{case.source_bits}-{case.rate}-{case.channels}"


def write_source(root: Path, case: Case, pcm: bytes) -> Path:
    path = root / "sources" / f"{source_name(case)}.pcm.gz"
    path.parent.mkdir(parents=True, exist_ok=True)
    seconds = keep_seconds(case)
    if seconds is not None:
        pcm = pcm[: int(seconds * bytes_per_second(case)) // 6 * 6]
    path.write_bytes(gzip.compress(pcm, 9, mtime=0))
    return path


def write_camera(root: Path, case: Case, sdp: str, packets: list[Packet], ffmpeg_version: str) -> int:
    seconds = keep_seconds(case)
    packets = trim_packets(packets, case.rate, seconds)
    doc = {"case": case.id, "encoder_args": case.encode_args(), "source": source_name(case), "ffmpeg": ffmpeg_version,
           "kept_seconds": seconds or 2.0, "sdp": sdp, "packets": [packet_json(p) for p in packets]}
    return write_gz_json(root / "camera" / f"{case.id}.json.gz", doc)


def write_relay(root: Path, reference: str, version: str, case: Case, sdp: str, packets: list[Packet],
                relation: dict) -> int:
    seconds = keep_seconds(case, relay=True)
    packets = trim_packets(packets, case.rate, seconds)
    doc = {"case": case.id, "reference": reference, "version": version, "describe_sdp": sdp, "relation": relation,
           "kept_seconds": seconds or 2.0, "packets": [packet_json(p) for p in packets]}
    return write_gz_json(root / reference / f"{case.id}.json.gz", doc)
