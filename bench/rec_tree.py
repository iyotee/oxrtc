"""Build a recorded tree of N segments from ONE real fixture segment, for list/get/cleaner
scenarios that need a store far larger than a bench run can record in real time (REC2's
1000-segment tree, REC4's retention walk, F19B1).

The fixture is one segment a real MediaMTX 1.21.3 wrote (`servers/mediamtx.py` with `record:` on,
against any synthetic camera): this module never invents its bytes, only its `udta/mtxi` numbers
(`internal/recordstore/mp4_boxes.go` of refs/mediamtx: a `FullBox` then `StreamID` 16 bytes,
`SegmentNumber` u64, `DTS` i64, `NTP` i64, all big-endian) and its file name (MediaMTX's own
template, 3.2: `%Y-%m-%d_%H-%M-%S-%f_%z`). One run (one `StreamID`, read from the fixture and kept
unchanged): `SegmentNumber` counts 0, 1, 2... and `DTS`/`NTP` step by the segment length, as a real
recorder's would, so a list across the tree reads as one continuous run - never a gap (3.5.2).

`mvhd`'s duration is NOT patched (it stays the fixture's, 0 while MediaMTX writes an open segment):
a reader that needs the true duration computes it from the parts, as both servers' readers do
for an open segment (3.2); fine for list/get and retention, not for a player's seek bar on every
copy - a limitation, not a defect, said here rather than hidden.
"""

from __future__ import annotations

from collections.abc import Sequence
from datetime import datetime, timedelta
from pathlib import Path

#: One nanosecond-resolution NTP/DTS step per second (mtxi's own unit, matching 3.2's "decode time
#: ns, wall ns").
NS_PER_S = 1_000_000_000


def _iter_boxes(data: bytes, start: int, end: int):
    """(type, box_start, box_end, content_start) of every box in `data[start:end]`."""
    pos = start
    while pos + 8 <= end:
        size = int.from_bytes(data[pos:pos + 4], "big")
        typ = data[pos + 4:pos + 8]
        header = 8
        if size == 1:
            if pos + 16 > end:
                break
            size = int.from_bytes(data[pos + 8:pos + 16], "big")
            header = 16
        elif size == 0:
            size = end - pos
        box_end = pos + size
        if size < header or box_end > end:
            break
        yield typ, pos, box_end, pos + header
        pos = box_end


def find_box(data: bytes, path: Sequence[bytes], start: int = 0, end: int | None = None) -> tuple[int, int] | None:
    """(content_start, content_end) of the box nested at `path` (e.g. `[b"moov", b"udta", b"mtxi"]`),
    content_start being right after the box's own size+type header; None when any step is missing."""
    end = len(data) if end is None else end
    if not path:
        return start, end
    for typ, _box_start, box_end, content_start in _iter_boxes(data, start, end):
        if typ == path[0]:
            if len(path) == 1:
                return content_start, box_end
            return find_box(data, path[1:], content_start, box_end)
    return None


#: Offsets of `mtxi`'s fields within its content (after the box's size+type header), in bytes:
#: FullBox version+flags (4), StreamID (16), SegmentNumber (8), DTS (8), NTP (8) - 44 in all
#: (refs/mediamtx's internal/recordstore/mp4_boxes.go).
_FULLBOX = 4
_STREAM_ID = _FULLBOX
_STREAM_ID_LEN = 16
_SEGMENT_NUMBER = _STREAM_ID + _STREAM_ID_LEN
_DTS = _SEGMENT_NUMBER + 8
_NTP = _DTS + 8
MTXI_CONTENT_LEN = _NTP + 8


class NoMtxi(ValueError):
    """The fixture has no `moov/udta/mtxi` box: not MediaMTX's own (or oxrtc's, once W5 writes one)."""


def read_mtxi(data: bytes) -> dict:
    """The fixture's own `mtxi` fields, read once: `stream_id` (16 bytes), `segment_number`,
    `dts_ns`, `ntp_ns`. Raises NoMtxi when the box is absent or short."""
    found = find_box(data, [b"moov", b"udta", b"mtxi"])
    if found is None:
        raise NoMtxi("no moov/udta/mtxi box in this fixture")
    content_start, content_end = found
    if content_end - content_start < MTXI_CONTENT_LEN:
        raise NoMtxi(f"mtxi box is {content_end - content_start} bytes, expected {MTXI_CONTENT_LEN}")
    at = content_start
    return {
        "offset": at,
        "stream_id": bytes(data[at + _STREAM_ID:at + _STREAM_ID + _STREAM_ID_LEN]),
        "segment_number": int.from_bytes(data[at + _SEGMENT_NUMBER:at + _SEGMENT_NUMBER + 8], "big"),
        "dts_ns": int.from_bytes(data[at + _DTS:at + _DTS + 8], "big", signed=True),
        "ntp_ns": int.from_bytes(data[at + _NTP:at + _NTP + 8], "big", signed=True),
    }


def patch_mtxi(data: bytearray, offset: int, *, segment_number: int, dts_ns: int, ntp_ns: int) -> None:
    """Write `segment_number`/`dts_ns`/`ntp_ns` over the mtxi box at `offset` (read_mtxi()'s
    "offset"), in place; the StreamID is never touched (one run, F19B1's whole point)."""
    data[offset + _SEGMENT_NUMBER:offset + _SEGMENT_NUMBER + 8] = segment_number.to_bytes(8, "big")
    data[offset + _DTS:offset + _DTS + 8] = int(dts_ns).to_bytes(8, "big", signed=True)
    data[offset + _NTP:offset + _NTP + 8] = int(ntp_ns).to_bytes(8, "big", signed=True)


def segment_name(wall: datetime, ext: str) -> str:
    """MediaMTX's own file name of a segment that starts at `wall` (3.2's `%Y-%m-%d_%H-%M-%S-%f_%z`;
    `wall` must carry a timezone, as every wall time of this harness does, D12)."""
    if wall.tzinfo is None:
        raise ValueError("segment_name: wall must be timezone-aware (D12: never the naive local clock)")
    return wall.strftime(f"%Y-%m-%d_%H-%M-%S-%f_%z.{ext}")


def build(fixture: Path, dest_dir: Path, *, count: int, segment_s: float, stream: str = "camera_1",
          start: datetime | None = None, ext: str = "mp4") -> list[Path]:
    """`count` consecutive segments under `dest_dir/stream/`, each the fixture's bytes with its
    `mtxi` renumbered 0..count-1 and its DTS/NTP stepped by `segment_s`, named by the wall time of
    its own start (`start`, default now; each one `segment_s` after the last - "wall names").
    Returns the paths written, in order. One real fixture in, a believable multi-segment run out:
    REC2 (1000 segments), REC4 (retention) read this tree exactly as they would a live recording's.
    """
    if count < 0:
        raise ValueError("count must be >= 0")
    fixture_bytes = fixture.read_bytes()
    mtxi = read_mtxi(fixture_bytes)
    start = start or datetime.now().astimezone()
    out_dir = dest_dir / stream
    out_dir.mkdir(parents=True, exist_ok=True)
    step_ns = int(round(segment_s * NS_PER_S))
    written: list[Path] = []
    for i in range(count):
        segment = bytearray(fixture_bytes)
        patch_mtxi(segment, mtxi["offset"], segment_number=i,
                  dts_ns=mtxi["dts_ns"] + i * step_ns, ntp_ns=mtxi["ntp_ns"] + i * step_ns)
        wall = start + timedelta(seconds=i * segment_s)
        path = out_dir / segment_name(wall, ext)
        path.write_bytes(bytes(segment))
        written.append(path)
    return written
