"""clients/rtsp_swarm.py: the RTSP reader of O03 - its parsers, and a swarm against a fake server that loses packets."""

import asyncio
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from clients import rtsp_swarm  # noqa: E402

SDP = (b"v=0\r\ns=x\r\nm=audio 0 RTP/AVP 8\r\na=control:trackID=1\r\n"
       b"m=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\na=control:trackID=0\r\n")


def rtp(seq: int, size: int = 40, timestamp: int = 0) -> bytes:
    return b"\x80\x60" + seq.to_bytes(2, "big") + timestamp.to_bytes(4, "big") + b"\x00" * 4 + b"x" * size


def frame(channel: int, payload: bytes) -> bytes:
    return b"$" + bytes([channel]) + len(payload).to_bytes(2, "big") + payload


class Parsers(unittest.TestCase):
    def test_a_response_head(self):
        status, headers = rtsp_swarm.parse_headers("RTSP/1.0 200 OK\r\nCSeq: 2\r\nSession: abc;timeout=60\r\nContent-Length: 3")
        self.assertEqual(status, 200)
        self.assertEqual(headers["session"], "abc;timeout=60")
        self.assertEqual(rtsp_swarm.parse_headers("HTTP/1.1 200 OK"), (0, {}))
        self.assertEqual(rtsp_swarm.parse_headers("RTSP/1.0 x"), (0, {}))

    def test_the_video_control_of_a_sdp_with_sound_first(self):
        base = "rtsp://127.0.0.1:1/s"
        self.assertEqual(rtsp_swarm.video_control(SDP.decode(), base), base + "/trackID=0")
        absolute = SDP.decode().replace("trackID=0", "rtsp://h/s/video")
        self.assertEqual(rtsp_swarm.video_control(absolute, base), "rtsp://h/s/video")
        self.assertIsNone(rtsp_swarm.video_control("v=0\r\nm=audio 0 RTP/AVP 8\r\n", base))

    def test_sequence_numbers_wrap_and_gaps_are_losses(self):
        track = rtsp_swarm.SeqTracker()
        for seq in (65534, 65535, 0, 1, 5, 6):  # 2, 3, 4 missing
            track.see(seq)
        self.assertEqual((track.received, track.lost), (6, 3))

    def test_a_reorder_or_a_restart_is_not_a_loss(self):
        track = rtsp_swarm.SeqTracker()
        for seq in (100, 99, 5000, 5001):
            track.see(seq)
        self.assertEqual(track.lost, 4900)  # 99 after 100 is a reorder, the jump 99 -> 5000 a forward gap
        track = rtsp_swarm.SeqTracker()
        for seq in (100, 40000):  # a jump over half the range reads as a restart
            track.see(seq)
        self.assertEqual(track.lost, 0)

    def test_frames_are_cut_across_chunks_and_responses_between_them_skipped(self):
        parser = rtsp_swarm.InterleavedParser()
        stream = frame(0, rtp(1)) + b"RTSP/1.0 200 OK\r\nCSeq: 9\r\n\r\n" + frame(1, b"rtcp") + frame(0, rtp(2))
        got = []
        for i in range(0, len(stream), 5):
            got += parser.feed(stream[i:i + 5])
        self.assertEqual([c for c, _ in got], [0, 1, 0])


class FakeServer:
    """An RTSP server that plays `packets` RTP packets to each reader, skipping `skip` sequence numbers."""

    def __init__(self, packets: int, skip: set[int], refuse_after: int | None = None):
        self.packets, self.skip, self.refuse_after, self.count = packets, skip, refuse_after, 0

    async def play(self, writer):
        for seq in range(self.packets):
            if seq not in self.skip:
                writer.write(frame(0, rtp(seq)))
        await writer.drain()
        await asyncio.sleep(30)

    async def handle(self, reader, writer):
        self.count += 1
        if self.refuse_after is not None and self.count > self.refuse_after:
            writer.close()
            return
        try:
            while True:
                head = await reader.readuntil(b"\r\n\r\n")
                method = head.split(b" ", 1)[0]
                cseq = next(l for l in head.split(b"\r\n") if l.lower().startswith(b"cseq")).split(b":")[1].strip()
                body = b""
                extra = b""
                if method == b"DESCRIBE":
                    body = SDP
                    extra = b"Content-Type: application/sdp\r\nContent-Base: rtsp://127.0.0.1/s/\r\n"
                if method == b"SETUP":
                    extra = b"Session: 12345678;timeout=60\r\nTransport: RTP/AVP/TCP;interleaved=0-1\r\n"
                writer.write(b"RTSP/1.0 200 OK\r\nCSeq: " + cseq + b"\r\n" + extra
                             + b"Content-Length: %d\r\n\r\n" % len(body) + body)
                await writer.drain()
                if method == b"PLAY":
                    await self.play(writer)
        except (asyncio.IncompleteReadError, ConnectionError, asyncio.CancelledError):
            pass
        finally:
            writer.close()


class PacingServer(FakeServer):
    """Sends 100 pictures at once at PLAY (a cached group of pictures), then one of two packets every 50 ms."""

    def __init__(self):
        super().__init__(0, set())

    async def play(self, writer):
        seq = 0
        for picture in range(100):
            writer.write(frame(0, rtp(seq, timestamp=picture)))
            seq += 1
        await writer.drain()
        for picture in range(100, 1000):
            await asyncio.sleep(0.05)
            for _ in range(2):
                writer.write(frame(0, rtp(seq, timestamp=picture)))
                seq += 1
            await writer.drain()


class Swarm(unittest.TestCase):
    def run_swarm(self, server: FakeServer, readers: int, seconds: float = 1.5, **more):
        async def go():
            listener = await asyncio.start_server(server.handle, "127.0.0.1", 0)
            port = listener.sockets[0].getsockname()[1]
            try:
                return await rtsp_swarm.swarm(f"rtsp://127.0.0.1:{port}/s", "127.0.0.1", port, readers, seconds,
                                              batch=4, batch_gap_s=0.05, **more)
            finally:
                listener.close()

        return asyncio.run(go())

    def test_readers_count_their_packets_and_the_gaps_in_them(self):
        results = self.run_swarm(FakeServer(100, skip={10, 11, 50}), 6)
        self.assertEqual([r["played"] for r in results], [True] * 6)
        self.assertEqual([r["packets"] for r in results], [97] * 6)
        self.assertEqual([r["lost"] for r in results], [3] * 6)
        self.assertTrue(all(r["first_packet_ms"] is not None for r in results))

    def test_pictures_are_counted_in_one_window_for_every_reader_after_the_join(self):
        # The readers of a late batch had less time, and what a server sends at the join is not its pace: both are
        # left out by counting the pictures (RTP timestamps) of one window, the same for every reader.
        results = self.run_swarm(PacingServer(), 8, seconds=1.0, settle_s=0.5)
        self.assertTrue(all(r["packets"] > 100 for r in results))  # everything received is still counted
        for r in results:
            self.assertTrue(10 <= r["window_pictures"] <= 56, r["window_pictures"])  # about 20 a second

    def test_readers_a_server_refuses_are_not_readers_that_played(self):
        results = self.run_swarm(FakeServer(20, set(), refuse_after=3), 6)
        self.assertEqual(sum(1 for r in results if r["played"]), 3)
        self.assertEqual(sum(1 for r in results if r["status"] == "error"), 3)


if __name__ == "__main__":
    unittest.main()
