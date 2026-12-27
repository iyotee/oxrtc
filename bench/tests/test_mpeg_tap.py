"""MPG1's RTSP tap against a scripted RTSP server, and the SDP and summary helpers.

Run: python -m unittest discover -s bench/tests   (from the repository root)
"""

from __future__ import annotations

import socket
import struct
import sys
import threading
import unittest
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from mpeg import rtsp_tap  # noqa: E402

SDP = (
    "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=x\r\nt=0 0\r\n"
    "m=video 0 RTP/AVP 96\r\na=rtpmap:96 MP4V-ES/90000\r\na=fmtp:96 profile-level-id=1; config=000001B0\r\na=control:trackID=0\r\n"
    "m=audio 0 RTP/AVP 14\r\na=control:trackID=1\r\n"
)


def rtp(pt: int, marker: bool, seq: int) -> bytes:
    return struct.pack(">BBHII", 0x80, (0x80 if marker else 0) | pt, seq, seq * 3000, 1) + b"payload"


class FakeServer(threading.Thread):
    """One RTSP/TCP session: answers DESCRIBE, SETUP x2, PLAY, then sends interleaved packets (and one RTCP)."""

    def __init__(self, describe_status: str = "200 OK") -> None:
        super().__init__(daemon=True)
        self.sock = socket.socket()
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(1)
        self.port = self.sock.getsockname()[1]
        self.describe_status = describe_status
        self.requests: list[str] = []

    def _read_request(self, conn: socket.socket) -> str:
        data = b""
        while b"\r\n\r\n" not in data:
            chunk = conn.recv(4096)
            if not chunk:
                return ""
            data += chunk
        return data.decode()

    def run(self) -> None:
        conn, _ = self.sock.accept()
        self.sock.close()
        with conn:
            while True:
                request = self._read_request(conn)
                if not request:
                    return
                line = request.splitlines()[0]
                self.requests.append(line)
                cseq = next(h.split(":")[1].strip() for h in request.splitlines() if h.lower().startswith("cseq"))
                method = line.split()[0]
                if method == "DESCRIBE":
                    if not self.describe_status.startswith("200"):
                        conn.sendall(f"RTSP/1.0 {self.describe_status}\r\nCSeq: {cseq}\r\n\r\n".encode())
                        return
                    body = SDP.encode()
                    conn.sendall((f"RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nContent-Base: rtsp://127.0.0.1:{self.port}/cam/\r\n"
                                  f"Content-Type: application/sdp\r\nContent-Length: {len(body)}\r\n\r\n").encode() + body)
                elif method == "SETUP":
                    transport = next(h.split(":", 1)[1].strip() for h in request.splitlines() if h.lower().startswith("transport"))
                    conn.sendall(f"RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: abc;timeout=60\r\nTransport: {transport}\r\n\r\n".encode())
                elif method == "PLAY":
                    conn.sendall(f"RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: abc\r\n\r\n".encode())
                    for seq in range(5):
                        for channel, pt in ((0, 96), (2, 14)):
                            packet = rtp(pt, seq == 4, seq)
                            conn.sendall(b"$" + bytes([channel]) + struct.pack(">H", len(packet)) + packet)
                    conn.sendall(b"$\x01\x00\x08" + b"\x80\xc8" + bytes(6))  # an RTCP sender report on an odd channel
                else:
                    conn.sendall(f"RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\n\r\n".encode())
                    return


class SdpTest(unittest.TestCase):
    def test_sections_carry_media_control_rtpmap_fmtp(self) -> None:
        sections = rtsp_tap.media_sections(SDP)
        self.assertEqual([s["media"] for s in sections], ["video", "audio"])
        self.assertEqual(sections[0]["rtpmap"], ["96 MP4V-ES/90000"])
        self.assertEqual(sections[0]["fmtp"], ["96 profile-level-id=1; config=000001B0"])
        self.assertEqual(sections[1]["rtpmap"], [])
        self.assertEqual(sections[1]["control"], "trackID=1")

    def test_a_relative_control_joins_the_base(self) -> None:
        self.assertEqual(rtsp_tap._absolute("trackID=0", "rtsp://h/cam/"), "rtsp://h/cam/trackID=0")
        self.assertEqual(rtsp_tap._absolute("trackID=0", "rtsp://h/cam"), "rtsp://h/cam/trackID=0")
        self.assertEqual(rtsp_tap._absolute("rtsp://o/x", "rtsp://h/cam"), "rtsp://o/x")
        self.assertEqual(rtsp_tap._absolute("*", "rtsp://h/cam"), "rtsp://h/cam")


class TapTest(unittest.TestCase):
    def test_keeps_the_sdp_and_the_rtp_of_each_track_and_drops_rtcp(self) -> None:
        server = FakeServer()
        server.start()
        result = rtsp_tap.tap(f"rtsp://127.0.0.1:{server.port}/cam", seconds=0.6, timeout=3)
        self.assertEqual(result["sdp"], SDP)
        self.assertEqual(result["status"]["play"], "RTSP/1.0 200 OK")
        self.assertEqual(len(result["packets"]), 10)
        self.assertEqual({p["track"] for p in result["packets"]}, {0, 1})
        self.assertTrue(all(p["data"].endswith(b"payload") for p in result["packets"]))
        summary = rtsp_tap.summarize(result)
        self.assertEqual(summary["tracks"][0], {"packets": 5, "bytes": 5 * 19, "payload_types": [96], "markers": 1})
        self.assertEqual(summary["tracks"][1]["payload_types"], [14])

    def test_setup_asks_one_interleaved_pair_per_media(self) -> None:
        server = FakeServer()
        server.start()
        rtsp_tap.tap(f"rtsp://127.0.0.1:{server.port}/cam", seconds=0.3, timeout=3)
        setups = [r for r in server.requests if r.startswith("SETUP")]
        self.assertEqual(len(setups), 2)
        self.assertTrue(setups[0].endswith("RTSP/1.0") and "trackID=0" in setups[0] and "trackID=1" in setups[1])

    def test_a_refused_describe_is_a_result_not_an_exception(self) -> None:
        server = FakeServer("404 Not Found")
        server.start()
        result = rtsp_tap.tap(f"rtsp://127.0.0.1:{server.port}/cam", seconds=0.2, timeout=3)
        self.assertIn("404", result["status"]["describe"])
        self.assertEqual(result["packets"], [])

    def test_the_corpus_is_base64_and_round_trips(self) -> None:
        import base64

        corpus = rtsp_tap.corpus({"sdp": SDP, "packets": [{"track": 0, "t_ms": 1.0, "data": b"\x80\x60abc"}]}, "x", "clip")
        self.assertEqual(base64.b64decode(corpus["packets"][0]["data"]), b"\x80\x60abc")
        self.assertEqual(corpus["clip"], "clip")


if __name__ == "__main__":
    unittest.main()
