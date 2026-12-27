"""A box walker for the init segments and files the references produce (ISO/IEC 14496-12), for WEB1's notes.

`boxes(data)` returns the tree as nested dicts: type, size, and for the boxes whose content matters to a decoder
(`av1C`, `vpcC`, `avcC`, `hvcC`, `esds`, `dOps`, `dfLa`, `colr`, `btrt`) the payload in hex. A video sample entry
(`av01`, `vp09`, `vp08`, `avc1`, `hvc1`) shows its width and height; its children follow the 78-byte header, an audio
entry's the 28-byte one.
"""

from __future__ import annotations

import struct

CONTAINERS = {b"moov", b"trak", b"mdia", b"minf", b"stbl", b"mvex", b"moof", b"traf", b"edts", b"dinf", b"udta"}
VIDEO_ENTRIES = {b"av01", b"vp09", b"vp08", b"avc1", b"avc3", b"hvc1", b"hev1", b"mp4v", b"encv"}
AUDIO_ENTRIES = {b"mp4a", b"Opus", b"fLaC", b"ac-3", b"ec-3", b"alaw", b"ulaw", b"ipcm", b"sowt", b"twos"}
KEEP = {b"av1C", b"vpcC", b"avcC", b"hvcC", b"esds", b"dOps", b"dfLa", b"colr", b"btrt", b"pasp", b"ftyp", b"mdhd",
        b"tkhd"}


def _text(fourcc: bytes) -> str:
    return fourcc.decode("latin-1")


def boxes(data: bytes, depth: int = 0) -> list[dict]:
    out: list[dict] = []
    pos = 0
    while pos + 8 <= len(data) and depth < 12:
        size, kind = struct.unpack(">I4s", data[pos : pos + 8])
        header = 8
        if size == 1 and pos + 16 <= len(data):
            size = struct.unpack(">Q", data[pos + 8 : pos + 16])[0]
            header = 16
        elif size == 0:
            size = len(data) - pos
        if size < header or pos + size > len(data):
            out.append({"type": _text(kind), "size": size, "truncated": True})
            break
        body = data[pos + header : pos + size]
        node: dict = {"type": _text(kind), "size": size}
        if kind in CONTAINERS:
            node["children"] = boxes(body, depth + 1)
        elif kind == b"stsd" and len(body) >= 8:
            node["children"] = boxes(body[8:], depth + 1)
        elif kind in VIDEO_ENTRIES and len(body) >= 78:
            node["width"], node["height"] = struct.unpack(">HH", body[24:28])
            node["children"] = boxes(body[78:], depth + 1)
        elif kind in AUDIO_ENTRIES and len(body) >= 28:
            node["channels"], node["sample_size"] = struct.unpack(">HH", body[16:20])
            node["sample_rate"] = struct.unpack(">I", body[24:28])[0] >> 16
            node["children"] = boxes(body[28:], depth + 1)
        elif kind in KEEP:
            node["hex"] = body.hex()
        out.append(node)
        pos += size
    return out


def find(tree: list[dict], kind: str) -> list[dict]:
    """Every box of `kind` anywhere in the tree."""
    hits: list[dict] = []
    for node in tree:
        if node["type"] == kind:
            hits.append(node)
        hits += find(node.get("children", []), kind)
    return hits


def sample_entries(tree: list[dict]) -> list[dict]:
    """The sample entries (children of every `stsd`)."""
    return [entry for stsd in find(tree, "stsd") for entry in stsd.get("children", [])]
