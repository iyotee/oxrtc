"""An RTSP reader that keeps what a server says and sends: the DESCRIBE answer and the RTP packets.

    python bench/web_video/rtsp_capture.py <rtsp-url> <seconds> <out.json>

TCP interleaved only (`RTP/AVP/TCP;unicast;interleaved=0-1`), one track per media section. The output is the corpus
format of crates/depacketize/tests/data/web_video/: the DESCRIBE request's answer (status, headers, SDP text), the
SETUP answers, and every RTP packet of the video track in arrival order with its header fields, its arrival time in
milliseconds since PLAY and its payload in hex. `frame_start` and `keyframe` are hints read from the payload
descriptor of the codec (RFC 7741 for VP8, RFC 9628 plus the frame's header for VP9, the AV1 RTP specification's aggregation header): they
tell a test where a picture begins; WEB3's depacketizers replace them with real parsing.

A server that does not send the stream from a keyframe (every one of them: a reader joins the live stream where it
is) leaves `packets_before_first_keyframe` packets that no decoder can use; `trim_from_keyframe` cuts the corpus to
start at the first keyframe and last `corpus_seconds` of RTP time.
"""

from __future__ import annotations

import json
import re
import socket
import struct
import sys
import time
from dataclasses import dataclass, field
from urllib.parse import urlparse


@dataclass
class Response:
    status: int
    reason: str
    headers: dict[str, str]
    body: bytes


@dataclass
class Rtsp:
    url: str
    sock: socket.socket = field(init=False)
    cseq: int = 0
    session: str | None = None
    buffer: bytearray = field(default_factory=bytearray)

    def __post_init__(self) -> None:
        parsed = urlparse(self.url)
        self.sock = socket.create_connection((parsed.hostname, parsed.port or 554), timeout=10)

    def _read_more(self) -> bool:
        data = self.sock.recv(65536)
        self.buffer += data
        return bool(data)

    def request(self, method: str, url: str, headers: dict[str, str] | None = None) -> tuple[Response, str]:
        self.cseq += 1
        lines = [f"{method} {url} RTSP/1.0", f"CSeq: {self.cseq}", "User-Agent: oxrtc-web-video-capture"]
        if self.session:
            lines.append(f"Session: {self.session}")
        for k, v in (headers or {}).items():
            lines.append(f"{k}: {v}")
        self.sock.sendall(("\r\n".join(lines) + "\r\n\r\n").encode())
        return self.response(), "\r\n".join(lines)

    def response(self) -> Response:
        while True:
            # interleaved data may precede the answer after a PLAY: skip whole `$` frames first
            while self.buffer[:1] == b"$":
                if len(self.buffer) < 4:
                    break
                size = struct.unpack(">H", self.buffer[2:4])[0]
                if len(self.buffer) < 4 + size:
                    break
                del self.buffer[: 4 + size]
            end = self.buffer.find(b"\r\n\r\n")
            if end >= 0 and self.buffer[:1] != b"$":
                head = bytes(self.buffer[:end]).decode("latin-1")
                lines = head.split("\r\n")
                m = re.match(r"RTSP/1\.0 (\d+) ?(.*)", lines[0])
                if not m:
                    raise RuntimeError(f"bad status line {lines[0]!r}")
                headers = {}
                for line in lines[1:]:
                    if ":" in line:
                        k, v = line.split(":", 1)
                        headers[k.strip()] = v.strip()
                length = int(headers.get("Content-Length", "0"))
                total = end + 4 + length
                while len(self.buffer) < total:
                    if not self._read_more():
                        raise RuntimeError("closed inside a body")
                body = bytes(self.buffer[end + 4 : total])
                del self.buffer[:total]
                return Response(int(m.group(1)), m.group(2), headers, body)
            if not self._read_more():
                raise RuntimeError("connection closed before an answer")


def sdp_media(sdp: str) -> list[dict]:
    """The media sections of an SDP: kind, payload types, rtpmap, fmtp, control."""
    media: list[dict] = []
    for line in sdp.replace("\r", "").split("\n"):
        if line.startswith("m="):
            kind, _port, _proto, *fmts = line[2:].split()
            media.append({"kind": kind, "pts": fmts, "rtpmap": {}, "fmtp": {}, "control": None, "raw": [line]})
        elif media:
            media[-1]["raw"].append(line)
            if line.startswith("a=rtpmap:"):
                pt, enc = line[9:].split(" ", 1)
                media[-1]["rtpmap"][pt] = enc
            elif line.startswith("a=fmtp:"):
                pt, params = line[7:].split(" ", 1)
                media[-1]["fmtp"][pt] = params
            elif line.startswith("a=control:"):
                media[-1]["control"] = line[10:]
    return media


def _vp8_descriptor(p: bytes) -> tuple[bool, bool]:
    if not p:
        return False, False
    b0 = p[0]
    start = bool(b0 & 0x10) and (b0 & 0x07) == 0
    i = 1
    if b0 & 0x80 and len(p) > 1:
        ext = p[1]
        i = 2
        if ext & 0x80 and len(p) > i:  # I: PictureID of 7 or 15 bits
            i += 2 if p[i] & 0x80 else 1
        if ext & 0x40:  # L
            i += 1
        if ext & 0x30:  # T or K
            i += 1
    key = start and len(p) > i and (p[i] & 0x01) == 0
    return start, key


def _vp9_descriptor_length(p: bytes) -> int | None:
    """The length of the RFC 9628 payload descriptor at the start of `p` (None when it does not fit)."""
    b0 = p[0]
    i = 1
    if b0 & 0x80:  # I: PictureID, 7 or 15 bits
        if len(p) <= i:
            return None
        i += 2 if p[i] & 0x80 else 1
    if b0 & 0x20:  # L: layer indices (and TL0PICIDX when not in flexible mode)
        i += 1 if b0 & 0x10 else 2
    if (b0 & 0x50) == 0x50:  # F and P: one P_DIFF byte per reference, N bit continues
        while i < len(p):
            more = p[i] & 0x01
            i += 1
            if not more:
                break
    if b0 & 0x02:  # V: scalability structure
        if len(p) <= i:
            return None
        ss = p[i]
        i += 1
        layers = (ss >> 5) + 1
        if ss & 0x10:  # Y: sizes of every spatial layer
            i += 4 * layers
        if ss & 0x08:  # G: picture groups
            if len(p) <= i:
                return None
            groups = p[i]
            i += 1
            for _ in range(groups):
                if len(p) <= i:
                    return None
                refs = (p[i] >> 2) & 0x03
                i += 1 + refs
    return i if i < len(p) else None


def _vp9_descriptor(p: bytes) -> tuple[bool, bool]:
    """(frame start, key frame). The descriptor's P bit cannot tell a key frame: FFmpeg's VP9 payloader never sets it
    (measured: every frame of its stream has P = 0), so the key frame is read from the frame's uncompressed header
    (VP9 bitstream specification 6.2: frame_marker, profile, show_existing_frame, frame_type)."""
    if not p:
        return False, False
    start = bool(p[0] & 0x08)  # B
    if not start:
        return False, False
    n = _vp9_descriptor_length(p)
    if n is None:
        return True, False
    first = p[n]
    marker_ok = (first >> 6) == 2
    show_existing = bool(first & 0x08) if (first & 0x30) != 0x30 else bool(first & 0x04)
    frame_type_bit = 0x04 if (first & 0x30) != 0x30 else 0x02
    return True, marker_ok and not show_existing and not (first & frame_type_bit)


def _av1_descriptor(p: bytes) -> tuple[bool, bool]:
    if not p:
        return False, False
    b0 = p[0]
    return not (b0 & 0x80), bool(b0 & 0x08)  # Z = 0: starts a frame; N: a new coded video sequence


DESCRIPTORS = {"VP8": _vp8_descriptor, "VP9": _vp9_descriptor, "AV1": _av1_descriptor}


def capture(url: str, seconds: float) -> dict:
    """DESCRIBE, SETUP, PLAY the first video track and keep `seconds` of its packets."""
    rtsp = Rtsp(url)
    options, _ = rtsp.request("OPTIONS", url)
    describe, request = rtsp.request("DESCRIBE", url, {"Accept": "application/sdp"})
    out: dict = {
        "url_path": urlparse(url).path,
        "options": {"status": options.status, "public": options.headers.get("Public", "")},
        "describe": {"status": describe.status, "reason": describe.reason, "headers": describe.headers,
                     "sdp": describe.body.decode("utf-8", "replace")},
        "setup": [],
        "packets": [],
    }
    if describe.status != 200:
        return out
    base = describe.headers.get("Content-Base") or url
    media = sdp_media(out["describe"]["sdp"])
    out["media"] = [{k: v for k, v in m.items() if k != "raw"} for m in media]
    video = next((m for m in media if m["kind"] == "video"), None)
    if video is None:
        return out
    control = video["control"] or ""
    track_url = control if control.startswith("rtsp://") else base.rstrip("/") + "/" + control if control and control != "*" else base
    setup, _ = rtsp.request("SETUP", track_url, {"Transport": "RTP/AVP/TCP;unicast;interleaved=0-1"})
    out["setup"].append({"status": setup.status, "transport": setup.headers.get("Transport", "")})
    if setup.status != 200:
        return out
    rtsp.session = setup.headers.get("Session", "").split(";")[0]
    play, _ = rtsp.request("PLAY", url, {"Range": "npt=0.000-"})
    out["play"] = {"status": play.status, "headers": play.headers}
    if play.status != 200:
        return out
    pt = video["pts"][0]
    encoding = video["rtpmap"].get(pt, "").split("/")[0].upper()
    describe_packet = DESCRIPTORS.get(encoding)
    t0 = time.monotonic()
    rtcp = 0
    rtsp.sock.settimeout(2)
    while time.monotonic() - t0 < seconds:
        try:
            while len(rtsp.buffer) < 4 or len(rtsp.buffer) < 4 + struct.unpack(">H", bytes(rtsp.buffer[2:4]))[0]:
                if not rtsp._read_more():
                    raise EOFError
        except (TimeoutError, EOFError, OSError):
            break
        if rtsp.buffer[:1] != b"$":
            raise RuntimeError(f"stray bytes in the interleaved stream: {bytes(rtsp.buffer[:16])!r}")
        channel, size = rtsp.buffer[1], struct.unpack(">H", bytes(rtsp.buffer[2:4]))[0]
        data = bytes(rtsp.buffer[4 : 4 + size])
        del rtsp.buffer[: 4 + size]
        if channel != 0:
            rtcp += 1
            continue
        if len(data) < 12:
            continue
        b0, b1, seq, ts, ssrc = struct.unpack(">BBHII", data[:12])
        header = 12 + 4 * (b0 & 0x0F)
        if b0 & 0x10 and len(data) >= header + 4:
            header += 4 + 4 * struct.unpack(">H", data[header + 2 : header + 4])[0]
        payload = data[header:]
        start, key = describe_packet(payload) if describe_packet else (False, False)
        out["packets"].append({
            "t_ms": round((time.monotonic() - t0) * 1000, 1), "seq": seq, "ts": ts, "ssrc": ssrc,
            "pt": b1 & 0x7F, "marker": bool(b1 & 0x80), "csrc": b0 & 0x0F, "ext": bool(b0 & 0x10),
            "len": len(payload), "frame_start": start, "keyframe": key, "payload": payload.hex(),
        })
    out["rtcp_packets_seen"] = rtcp
    out["encoding"] = encoding
    return out


def vp9_key_size(payload: bytes) -> tuple[int, int] | None:
    """(width, height) of a VP9 key frame's first packet payload: uncompressed header, VP9 bitstream specification
    6.2 (frame_marker, profile, show_existing_frame, frame_type, show_frame, error_resilient_mode, sync code,
    color_config, frame_size). None when the packet is not a key frame start or is too short."""
    n = _vp9_descriptor_length(payload)
    if n is None or not payload[0] & 0x08:
        return None
    data = payload[n:]
    if len(data) < 12 or data[0] >> 6 != 2:
        return None
    profile = ((data[0] >> 5) & 1) | (((data[0] >> 4) & 1) << 1)
    if profile == 3 or data[0] & 0x0C:  # profile 3 has a reserved bit; show_existing_frame / non-key
        return None
    if data[1:4] != bytes([0x49, 0x83, 0x42]):
        return None
    bits = int.from_bytes(data[4:12], "big")
    total = 64
    pos = 0

    def take(count: int) -> int:
        nonlocal pos
        pos += count
        return (bits >> (total - pos)) & ((1 << count) - 1)

    if profile >= 2:
        take(1)  # ten_or_twelve_bit
    color_space = take(3)
    if color_space != 7:
        take(1)  # color_range
        if profile in (1, 3):
            take(3)
    else:
        if profile in (1, 3):
            take(1)
    return take(16) + 1, take(16) + 1


def trim_around_switch(result: dict, after_seconds: float, clock: int = 90000) -> dict:
    """For a stream that changes its picture size: from the key frame before the first size change to
    `after_seconds` after the key frame that carries the new size (ending on a marker)."""
    packets = result["packets"]
    sizes = []
    for i, p in enumerate(packets):
        if p["frame_start"] and p["keyframe"]:
            size = vp9_key_size(bytes.fromhex(p["payload"]))
            if size:
                sizes.append((i, size))
    change = next((k for k in range(1, len(sizes)) if sizes[k][1] != sizes[k - 1][1]), None)
    result["key_frame_sizes"] = [list(sz) for _, sz in sizes]
    if change is None:
        return trim_from_keyframe(result, after_seconds, clock)
    start, end_key = sizes[change - 1][0], sizes[change][0]
    limit = packets[end_key]["ts"] + int(after_seconds * clock)
    end = len(packets)
    for i in range(end_key, len(packets)):
        if ((packets[i]["ts"] - packets[end_key]["ts"]) & 0xFFFFFFFF) >= ((limit - packets[end_key]["ts"]) & 0xFFFFFFFF):
            end = i
            break
    while end > start and not packets[end - 1]["marker"]:
        end -= 1
    result["packets_before_first_keyframe"] = start
    result["first_keyframe_ms"] = packets[start]["t_ms"]
    result["switch"] = {"from": list(sizes[change - 1][1]), "to": list(sizes[change][1]),
                        "packet_index_of_new_size_keyframe": end_key - start}
    result["packets"] = packets[start:end]
    return result


def trim_from_keyframe(result: dict, corpus_seconds: float, clock: int = 90000) -> dict:
    """Cut the packets to start at the first keyframe and span `corpus_seconds` of RTP time, ending on a marker."""
    packets = result["packets"]
    first = next((i for i, p in enumerate(packets) if p["keyframe"] and p["frame_start"]), None)
    result["packets_before_first_keyframe"] = first if first is not None else len(packets)
    if first is None:
        result["packets"] = []
        result["first_keyframe_ms"] = None
        return result
    result["first_keyframe_ms"] = packets[first]["t_ms"]
    kept = packets[first:]
    limit = kept[0]["ts"] + int(corpus_seconds * clock)
    end = len(kept)
    for i, p in enumerate(kept):
        if ((p["ts"] - kept[0]["ts"]) & 0xFFFFFFFF) >= ((limit - kept[0]["ts"]) & 0xFFFFFFFF):
            end = i
            break
    while end > 0 and not kept[end - 1]["marker"]:
        end -= 1
    result["packets"] = kept[:end]
    return result


def main() -> None:
    url, seconds, out = sys.argv[1], float(sys.argv[2]), sys.argv[3]
    with open(out, "w", encoding="utf-8") as f:
        json.dump(capture(url, seconds), f, indent=1)


if __name__ == "__main__":
    main()
