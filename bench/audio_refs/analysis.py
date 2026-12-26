"""Reading the SDP of a case and comparing what a reference relays with what the camera sent (AUD1)."""

from __future__ import annotations

from .rtsp_tap import Packet


def audio_media(sdp: str) -> dict:
    """The first audio media of `sdp`: payload type(s), rtpmap, fmtp, bandwidth, and whether it has an rtpmap at all."""
    media: dict = {}
    for line in sdp.replace("\r\n", "\n").split("\n"):
        if line.startswith("m="):
            if media:
                break
            if line.startswith("m=audio"):
                parts = line[2:].split()
                media = {"payload_types": [int(p) for p in parts[3:] if p.isdigit()], "rtpmap": {}, "fmtp": {},
                         "bandwidth": None, "line": line}
            continue
        if not media:
            continue
        if line.startswith("a=rtpmap:"):
            pt, _, value = line[len("a=rtpmap:") :].partition(" ")
            media["rtpmap"][pt] = value.strip()
        elif line.startswith("a=fmtp:"):
            pt, _, value = line[len("a=fmtp:") :].partition(" ")
            media["fmtp"][pt] = value.strip()
        elif line.startswith("b=AS:"):
            media["bandwidth"] = int(line[5:].strip() or 0)
    return media


def _swap(data: bytes, width: int) -> bytes:
    whole = len(data) - len(data) % width
    out = bytearray(data[:whole])
    for i in range(0, whole, width):
        out[i : i + width] = out[i : i + width][::-1]
    return bytes(out)


def _flip_u8(data: bytes) -> bytes:
    return bytes(b ^ 0x80 for b in data)


TRANSFORMS = {"identity": lambda d: d, "swap16": lambda d: _swap(d, 2), "swap24": lambda d: _swap(d, 3), "flip_u8": _flip_u8}


def _payload(packets: list[Packet]) -> bytes:
    return b"".join(p.payload for p in packets)


def _ts_per_byte(packets: list[Packet]) -> float | None:
    """RTP clock ticks per payload byte between consecutive packets (None when there is nothing to say)."""
    ticks = nbytes = 0
    for a, b in zip(packets, packets[1:]):
        step = (b.timestamp - a.timestamp) & 0xFFFFFFFF
        if step == 0 or step > 1 << 24 or (b.seq - a.seq) & 0xFFFF != 1:
            continue
        ticks += step
        nbytes += len(a.payload)
    return round(ticks / nbytes, 6) if nbytes else None


def relation(camera: list[Packet], relay: list[Packet], probe: int = 400) -> dict:
    """How the relayed packets relate to the camera's: same bytes (or the bytes changed how), same packet sizes.

    The relay is a window that starts where the reader joined, so its first `probe` payload bytes are looked for in
    the camera's whole first two seconds, as they are and after each byte-order transform. A stream whose encoder
    state carries over (ADPCM) is identical only until the camera's source loops, which the probe length keeps clear of.
    """
    cam, rel = _payload(camera), _payload(relay)
    out: dict = {
        "camera_packets": len(camera), "relay_packets": len(relay),
        "camera_sizes": sorted({len(p.payload) for p in camera}), "relay_sizes": sorted({len(p.payload) for p in relay}),
        "camera_ticks_per_byte": _ts_per_byte(camera), "relay_ticks_per_byte": _ts_per_byte(relay),
        "payload_types": sorted({p.pt for p in relay}), "same_bytes_as": None, "found_at": None,
    }
    if not cam or not rel:
        return out
    head = relay[0].payload[:probe] if len(relay[0].payload) >= 64 else rel[:probe]
    for name, fn in TRANSFORMS.items():
        needle = fn(head)
        at = cam.find(needle)
        if needle and at >= 0:
            out["same_bytes_as"], out["found_at"] = name, at
            break
    out["same_packet_sizes"] = out["camera_sizes"] == out["relay_sizes"]
    return out
