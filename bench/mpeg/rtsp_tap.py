"""A minimal RTSP reader that keeps what it receives: the DESCRIBE answer and the RTP packets.

MPG1 records, for every codec and every server, the exact SDP a reader is given and two seconds of the
packets that follow, as the fixtures of the depacketizers of F30 (`crates/depacketize/tests/data/mpeg/`).
RTP over the RTSP connection (interleaved TCP), no authentication, one session. Standard library only.

    python bench/mpeg/rtsp_tap.py rtsp://127.0.0.1:PORT/cam [seconds]
"""

from __future__ import annotations

import base64
import json
import socket
import struct
import sys
import time
from urllib.parse import urlsplit

MAX_HEAD = 16 * 1024
MAX_BODY = 256 * 1024


def _read_until(sock: socket.socket, marker: bytes, buffer: bytearray) -> bytes:
    while marker not in buffer:
        if len(buffer) > MAX_HEAD:
            raise ValueError("RTSP header too long")
        chunk = sock.recv(4096)
        if not chunk:
            raise ConnectionError("closed while reading a response")
        buffer += chunk
    end = buffer.index(marker) + len(marker)
    head = bytes(buffer[:end])
    del buffer[:end]
    return head


def _exchange(sock: socket.socket, buffer: bytearray, method: str, url: str, cseq: int, headers: dict[str, str]) -> tuple[str, dict[str, str], bytes]:
    lines = [f"{method} {url} RTSP/1.0", f"CSeq: {cseq}", "User-Agent: oxrtc-mpg1"]
    lines += [f"{k}: {v}" for k, v in headers.items()]
    sock.sendall(("\r\n".join(lines) + "\r\n\r\n").encode())
    while True:
        # interleaved packets may precede the answer after PLAY: skip whole frames
        while buffer[:1] == b"$":
            while len(buffer) < 4:
                buffer += sock.recv(4096)
            size = struct.unpack(">H", buffer[2:4])[0]
            while len(buffer) < 4 + size:
                buffer += sock.recv(65536)
            del buffer[:4 + size]
        head = _read_until(sock, b"\r\n\r\n", buffer).decode("latin-1")
        status, *rest = head.strip().split("\r\n")
        fields = {}
        for line in rest:
            key, _, value = line.partition(":")
            fields[key.strip().lower()] = value.strip()
        length = int(fields.get("content-length", "0"))
        if length > MAX_BODY:
            raise ValueError("RTSP body too long")
        while len(buffer) < length:
            buffer += sock.recv(65536)
        body = bytes(buffer[:length])
        del buffer[:length]
        return status, fields, body


def _absolute(control: str, base: str) -> str:
    if control.startswith("rtsp://"):
        return control
    if control in ("", "*"):
        return base
    return (base if base.endswith("/") else base + "/") + control


def media_sections(sdp: str) -> list[dict]:
    """`m=` sections of an SDP: media, port line, payload types, control and rtpmap/fmtp lines."""
    out: list[dict] = []
    for raw in sdp.splitlines():
        line = raw.strip()
        if line.startswith("m="):
            out.append({"media": line[2:].partition(" ")[0], "m": line, "control": "", "rtpmap": [], "fmtp": []})
        elif out and line.startswith("a=control:"):
            out[-1]["control"] = line[len("a=control:"):]
        elif out and line.startswith("a=rtpmap:"):
            out[-1]["rtpmap"].append(line[len("a=rtpmap:"):])
        elif out and line.startswith("a=fmtp:"):
            out[-1]["fmtp"].append(line[len("a=fmtp:"):])
    return out


def tap(url: str, seconds: float = 2.0, timeout: float = 10.0) -> dict:
    """DESCRIBE, SETUP every media over interleaved TCP, PLAY, keep `seconds` of RTP. Never raises on a refusal:
    the answer's status line is the result."""
    parts = urlsplit(url)
    result: dict = {"url": url, "status": {}, "sdp": "", "tracks": [], "packets": []}
    with socket.create_connection((parts.hostname, parts.port or 554), timeout=timeout) as sock:
        sock.settimeout(timeout)
        buffer = bytearray()
        status, fields, body = _exchange(sock, buffer, "DESCRIBE", url, 1, {"Accept": "application/sdp"})
        result["status"]["describe"] = status
        result["describe_headers"] = {k: v for k, v in fields.items() if k in ("content-type", "content-base", "server")}
        if " 200" not in status:
            return result
        sdp = body.decode("utf-8", "replace")
        result["sdp"] = sdp
        base = fields.get("content-base") or url
        sections = media_sections(sdp)
        session = None
        cseq = 2
        for index, section in enumerate(sections):
            control = _absolute(section["control"], base)
            headers = {"Transport": f"RTP/AVP/TCP;unicast;interleaved={2 * index}-{2 * index + 1}"}
            if session:
                headers["Session"] = session
            status, fields, _ = _exchange(sock, buffer, "SETUP", control, cseq, headers)
            cseq += 1
            result["status"][f"setup{index}"] = status
            if " 200" not in status:
                return result
            session = fields.get("session", "").split(";")[0] or session
            result["tracks"].append({"media": section["media"], "channel": 2 * index, "m": section["m"],
                                     "transport": fields.get("transport", "")})
        status, _, _ = _exchange(sock, buffer, "PLAY", base, cseq, {"Session": session or "", "Range": "npt=0.000-"})
        result["status"]["play"] = status
        if " 200" not in status:
            return result
        start = time.monotonic()
        sock.settimeout(0.5)
        while time.monotonic() - start < seconds:
            try:
                while len(buffer) < 4:
                    chunk = sock.recv(65536)
                    if not chunk:
                        raise ConnectionError
                    buffer += chunk
                if buffer[0] != 0x24:
                    del buffer[:1]  # an RTSP message in the middle: resynchronise on the next frame marker
                    continue
                channel, size = buffer[1], struct.unpack(">H", buffer[2:4])[0]
                while len(buffer) < 4 + size:
                    chunk = sock.recv(65536)
                    if not chunk:
                        raise ConnectionError
                    buffer += chunk
                packet = bytes(buffer[4:4 + size])
                del buffer[:4 + size]
                if channel % 2 == 0:
                    result["packets"].append({"track": channel // 2, "t_ms": round((time.monotonic() - start) * 1000, 1),
                                              "data": packet})
            except TimeoutError:
                continue
            except (ConnectionError, OSError):
                break
        try:
            sock.sendall(f"TEARDOWN {base} RTSP/1.0\r\nCSeq: {cseq + 1}\r\nSession: {session}\r\n\r\n".encode())
        except OSError:
            pass
    return result


def summarize(result: dict) -> dict:
    """What a reader is told, without the packet bodies: SDP lines and per-track packet counts and rtp fields."""
    per_track: dict[int, dict] = {}
    for packet in result["packets"]:
        data = packet["data"]
        if len(data) < 12:
            continue
        entry = per_track.setdefault(packet["track"], {"packets": 0, "bytes": 0, "payload_types": set(), "markers": 0})
        entry["packets"] += 1
        entry["bytes"] += len(data)
        entry["payload_types"].add(data[1] & 0x7F)
        entry["markers"] += data[1] >> 7
    return {
        "status": result["status"],
        "media": media_sections(result["sdp"]),
        "tracks": {t: {**e, "payload_types": sorted(e["payload_types"])} for t, e in sorted(per_track.items())},
    }


def corpus(result: dict, source: str, clip: str) -> dict:
    """The fixture file of one capture: SDP and packets (base64), what the depacketizer tests read."""
    return {
        "source": source,
        "clip": clip,
        "sdp": result["sdp"],
        "packets": [{"track": p["track"], "t_ms": p["t_ms"], "data": base64.b64encode(p["data"]).decode()} for p in result["packets"]],
    }


def main() -> None:
    url = sys.argv[1]
    seconds = float(sys.argv[2]) if len(sys.argv) > 2 else 2.0
    print(json.dumps(summarize(tap(url, seconds)), indent=1))


if __name__ == "__main__":
    main()
