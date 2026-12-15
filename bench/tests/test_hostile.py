"""clients/hostile.py and hostile_wire.py: X01's misbehaving clients, against fake servers on 127.0.0.1:0."""

import asyncio
import random
import sys
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from clients import hostile, hostile_wire as wire  # noqa: E402

MIB = 1024 * 1024


class serve:  # noqa: N801 - used as `async with serve(handler) as port`
    """A fake server on 127.0.0.1:0 for the length of an async test body; its handler's connection is always closed."""

    def __init__(self, handler):
        async def wrapped(reader, writer):
            try:
                await handler(reader, writer)
            finally:
                writer.close()

        self.handler = wrapped
        self.server = None

    async def __aenter__(self) -> int:
        self.server = await asyncio.start_server(self.handler, "127.0.0.1", 0)
        return self.server.sockets[0].getsockname()[1]

    async def __aexit__(self, *exc) -> None:
        await asyncio.sleep(0.1)  # connections still being accepted are not left half attached
        self.server.close()
        try:
            await asyncio.wait_for(self.server.wait_closed(), 3)
        except asyncio.TimeoutError:
            pass


class Builders(unittest.TestCase):
    def test_a_header_is_one_long_value_and_the_request_is_well_formed(self):
        raw = wire.padded_http_header("/api", "127.0.0.1", 1984, MIB, {"Authorization": "Basic x"})
        head, _, body = raw.partition(b"\r\n\r\n")
        self.assertEqual(body, b"")
        lines = head.split(b"\r\n")
        self.assertEqual(lines[0], b"GET /api HTTP/1.1")
        self.assertIn(b"Host: 127.0.0.1:1984", lines)
        self.assertEqual(len([l for l in lines if l.startswith(b"X-Padding: ")]), 1)
        self.assertGreaterEqual(len(raw), MIB)
        self.assertEqual(wire.status_of(b"HTTP/1.1 431 Request Header Fields Too Large\r\n"), 431)

    def test_an_rtsp_request_has_its_cseq_and_a_header_of_the_size_asked(self):
        raw = wire.padded_rtsp("DESCRIBE", "rtsp://127.0.0.1:1/s", MIB, {"Accept": "application/sdp"})
        self.assertTrue(raw.startswith(b"DESCRIBE rtsp://127.0.0.1:1/s RTSP/1.0\r\nCSeq: 1\r\n"))
        self.assertTrue(raw.endswith(b"\r\n\r\n"))
        self.assertGreaterEqual(len(raw), MIB)
        self.assertEqual(wire.status_of(b"RTSP/1.0 454 Session Not Found\r\nCSeq: 1"), 454)
        self.assertIsNone(wire.status_of(b"garbage"))
        self.assertIsNone(wire.status_of(b"HTTP/1.1 x"))

    def test_an_offer_is_valid_sdp_and_only_larger_when_asked(self):
        small = wire.whep_offer(random.Random(1))
        self.assertLess(len(small), 2000)
        for needle in ("v=0", "m=video 9 UDP/TLS/RTP/SAVPF 96", "a=ice-ufrag:", "a=ice-pwd:", "a=fingerprint:sha-256 ",
                       "a=setup:actpass", "a=recvonly", "a=rtpmap:96 H264/90000"):
            self.assertIn(needle, small)
        big = wire.whep_offer(random.Random(1), MIB)
        self.assertGreaterEqual(len(big), MIB)
        self.assertLess(len(big), MIB + wire.LINE)
        self.assertTrue(big.startswith(small.rstrip("\r\n")))
        self.assertTrue(all(line.startswith(("v=", "o=", "s=", "t=", "m=", "c=", "a=")) for line in big.split("\r\n") if line))
        self.assertTrue(all(len(line) <= wire.LINE for line in big.split("\r\n")))

    def test_every_offer_is_another_peer(self):
        a, b = wire.whep_offer(random.Random(1)), wire.whep_offer(random.Random(2))
        pick = lambda text, key: next(l for l in text.split("\r\n") if l.startswith(key))  # noqa: E731
        for key in ("a=ice-ufrag:", "a=ice-pwd:", "a=fingerprint:"):
            self.assertNotEqual(pick(a, key), pick(b, key))
        self.assertEqual(wire.whep_offer(random.Random(1)), a)

    def test_a_websocket_frame_is_masked_and_reads_back(self):
        key = bytes([1, 2, 3, 4])
        for n in (0, 5, 125, 126, 65535, 65536, MIB):
            payload = bytes(range(256)) * (n // 256) + bytes(range(n % 256))
            frame = wire.ws_frame(payload, key, opcode=2)
            self.assertEqual(frame[0], 0x82)
            self.assertTrue(frame[1] & 0x80)
            skip = 2 + (0 if n < 126 else 2 if n < 65536 else 8)
            self.assertEqual(frame[skip:skip + 4], key)
            self.assertEqual(wire.mask_payload(frame[skip + 4:], key), payload)
        with self.assertRaises(ValueError):
            wire.mask_payload(b"x", b"abc")

    def test_a_text_message_is_one_json_object_of_the_size_asked(self):
        import json

        msg = wire.ws_text_message(MIB)
        self.assertEqual(len(msg), MIB)
        self.assertEqual(json.loads(msg)["type"], "x-pad")

    def test_server_frames_are_cut_and_a_close_code_is_read(self):
        close = bytes([0x88, 2]) + (1009).to_bytes(2, "big")
        text = bytes([0x81, 126]) + (300).to_bytes(2, "big") + b"t" * 300
        frames = wire.parse_ws_frames(text + close + b"\x81")
        self.assertEqual([(op, len(p)) for op, p in frames], [(1, 300), (8, 2)])
        self.assertEqual(wire.close_code(frames[1][1]), 1009)
        self.assertEqual(wire.parse_ws_frames((text + close)[:200]), [])

    def test_a_payload_has_a_bound(self):
        for bad in (0, -1, wire.MAX_PAYLOAD + 1, 1.5):
            with self.assertRaises(ValueError):
                wire.check_size(bad)


class Bounds(unittest.TestCase):
    def test_only_loopback_is_ever_aimed_at(self):
        self.assertEqual(hostile.loopback("127.0.0.1"), "127.0.0.1")
        for host in ("192.168.1.10", "localhost", "10.0.0.1", "::1", "example.com"):
            with self.assertRaises(ValueError):
                hostile.loopback(host)

    def test_the_attacker_never_speaks_from_the_normal_viewers_address(self):
        listed = hostile.sources(16)
        self.assertEqual(listed[0], "127.0.0.2")
        self.assertEqual(len(set(listed)), 16)
        self.assertNotIn("127.0.0.1", hostile.sources(64))
        self.assertTrue(all(a.startswith("127.0.") for a in hostile.sources(64)))
        for bad in (0, 65):
            with self.assertRaises(ValueError):
                hostile.sources(bad)

    def test_a_connection_to_another_host_is_refused_before_any_socket(self):
        with self.assertRaises(ValueError):
            asyncio.run(hostile.connect("192.0.2.1", 80, "127.0.0.2", timeout=0.1))


async def keep_none(reader, writer):
    return None


class Held(unittest.IsolatedAsyncioTestCase):
    async def test_connections_a_server_keeps_are_counted_open_and_seen_from_the_attackers_addresses(self):
        seen = []

        async def keep(reader, writer):
            seen.append(writer.get_extra_info("peername")[0])
            await reader.read()

        async with serve(keep) as port:
            out = await hostile.hold("127.0.0.1", port, 40, 0.5, hostile.sources(4), batch=10, batch_gap_s=0.01)
        self.assertEqual((out["requested"], out["connected"], out["open_at_end"], out["closed_by_server"]), (40, 40, 40, 0))
        self.assertEqual(sorted(set(seen)), hostile.sources(4))
        self.assertEqual(out["close_s_median"], None)
        self.assertEqual(out["close_s_median_capped"], 0.5)

    async def test_a_server_that_closes_them_is_timed(self):
        async def close_after(reader, writer):
            await asyncio.sleep(0.3)
            writer.close()

        async with serve(close_after) as port:
            out = await hostile.hold("127.0.0.1", port, 20, 2.0, hostile.sources(1))
        self.assertEqual((out["connected"], out["closed_by_server"], out["open_at_end"]), (20, 20, 0))
        self.assertGreaterEqual(out["close_s_min"], 0.25)
        self.assertLess(out["close_s_max"], 1.0)
        self.assertLess(out["close_s_median_capped"], 1.0)

    async def test_a_server_that_drops_them_at_accept_is_seen_as_closed_within_a_second(self):
        count = [0]

        async def limit(reader, writer):
            count[0] += 1
            if count[0] > 5:
                writer.close()
                return
            await reader.read()

        async with serve(limit) as port:
            out = await hostile.hold("127.0.0.1", port, 12, 0.6, hostile.sources(1))
        self.assertEqual((out["connected"], out["open_at_end"], out["closed_within_1s"]), (12, 5, 7))

    async def test_a_port_nobody_listens_on_is_a_refusal_counted(self):
        async with serve(keep_none) as port:
            pass
        out = await hostile.hold("127.0.0.1", port, 6, 0.2, hostile.sources(1))
        self.assertEqual((out["connected"], out["failed_to_connect"]), (0, 6))
        self.assertTrue(out["errors"])

    async def test_a_slow_request_drips_a_byte_every_interval_and_is_cut_when_the_server_says_so(self):
        got = []

        async def head_timeout(reader, writer):
            data = bytearray()
            end = time.monotonic() + 0.9
            while time.monotonic() < end:
                try:
                    data += await asyncio.wait_for(reader.read(100), 0.1)
                except asyncio.TimeoutError:
                    pass
            got.append(bytes(data))
            writer.write(b"HTTP/1.1 408 Request Timeout\r\n\r\n")
            await writer.drain()
            writer.close()

        async with serve(head_timeout) as port:
            out = await hostile.hold("127.0.0.1", port, 3, 3.0, hostile.sources(1), initial=b"GET / HTTP/1.1\r\n",
                                     drip=b"x", interval_s=0.2)
        self.assertEqual((out["connected"], out["closed_by_server"], out["answered"]), (3, 3, {"408": 3}))
        self.assertTrue(all(chunk.startswith(b"GET / HTTP/1.1\r\n") and 2 <= chunk.count(b"x") <= 6 for chunk in got), got)
        self.assertGreater(out["dripped_bytes"], 3)

    async def test_the_count_and_the_time_are_bounded_whatever_is_asked(self):
        async def keep(reader, writer):
            await reader.read()

        async with serve(keep) as port:
            out = await hostile.hold("127.0.0.1", port, 10, 0.1, hostile.sources(1))
        self.assertEqual(out["requested"], 10)
        self.assertEqual(hostile.MAX_CONNECTIONS, 5000)
        self.assertLessEqual(hostile.MAX_SECONDS, 180)
        self.assertLessEqual(hostile.MAX_RATE, 200)


class Oversized(unittest.IsolatedAsyncioTestCase):
    async def test_a_server_that_answers_early_and_closes_is_read_whole(self):
        async def refuse(reader, writer):
            await reader.read(1000)
            writer.write(b"HTTP/1.1 431 Too Large\r\nConnection: close\r\n\r\n")
            await writer.drain()
            writer.close()

        async with serve(refuse) as port:
            out = await hostile.send_and_read("127.0.0.1", port, wire.padded_http_header("/", "h", 1, MIB), "127.0.0.2")
        self.assertEqual(out["status"], 431)
        self.assertEqual(out["head"], "HTTP/1.1 431 Too Large")
        self.assertIn(out["ended"], ("eof", "reset"))

    async def test_a_server_that_reads_it_all_and_answers_is_seen_to_have_taken_it(self):
        total = [0]

        async def take(reader, writer):
            need = MIB
            while need > 0:
                data = await reader.read(65536)
                if not data:
                    return
                need -= len(data)
                total[0] += len(data)
            writer.write(b"RTSP/1.0 404 Not Found\r\nCSeq: 1\r\n\r\n")
            await writer.drain()
            await asyncio.sleep(0.2)
            writer.close()

        async with serve(take) as port:
            out = await hostile.send_and_read("127.0.0.1", port, wire.padded_rtsp("DESCRIBE", "rtsp://x/s", MIB), "127.0.0.2")
        self.assertEqual(out["status"], 404)
        self.assertGreaterEqual(out["sent"], MIB)
        self.assertGreaterEqual(total[0], MIB)

    async def test_a_server_that_never_answers_is_open_after_the_read_time(self):
        async def mute(reader, writer):
            await reader.read()

        async with serve(mute) as port:
            out = await hostile.send_and_read("127.0.0.1", port, b"x" * 1000, "127.0.0.2", read_s=0.3)
        self.assertEqual((out["status"], out["ended"]), (None, "open"))

    async def test_a_websocket_message_gets_a_close_code(self):
        async def ws(reader, writer):
            await reader.readuntil(b"\r\n\r\n")
            writer.write(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
            await writer.drain()
            await reader.read(70000)
            writer.write(bytes([0x88, 2]) + (1009).to_bytes(2, "big"))
            await writer.drain()
            writer.close()

        async with serve(ws) as port:
            out = await hostile.ws_send_message("127.0.0.1", port, "/api/ws", {}, wire.ws_text_message(MIB), "127.0.0.2")
        self.assertEqual((out["upgrade"], out["close_code"]), (101, 1009))
        self.assertFalse(out["replied"])

    async def test_a_websocket_that_is_not_there_is_the_upgrade_s_status(self):
        async def none(reader, writer):
            await reader.readuntil(b"\r\n\r\n")
            writer.write(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
            await writer.drain()
            writer.close()

        async with serve(none) as port:
            out = await hostile.ws_send_message("127.0.0.1", port, "/api/ws", {}, b"{}", "127.0.0.2")
        self.assertEqual((out["upgrade"], out["close_code"]), (404, None))


class Bursts(unittest.IsolatedAsyncioTestCase):
    async def test_offers_go_out_on_a_fixed_schedule_and_the_answers_are_sorted(self):
        bodies, froms = [], []

        async def whep(reader, writer):
            head = await reader.readuntil(b"\r\n\r\n")
            length = int(next(l for l in head.split(b"\r\n") if l.lower().startswith(b"content-length")).split(b":")[1])
            bodies.append(await reader.readexactly(length))
            froms.append(writer.get_extra_info("peername")[0])
            status = b"201 Created" if len(bodies) <= 6 else b"503 Service Unavailable"
            writer.write(b"HTTP/1.1 " + status + b"\r\nContent-Length: 0\r\n\r\n")
            await writer.drain()
            writer.close()

        async with serve(whep) as port:
            t0 = time.monotonic()
            out = await hostile.burst(lambda i, src: hostile.whep_offer_once("127.0.0.1", port, "/api/webrtc?src=x", {}, src, i),
                                      rate=20, seconds=1.0, source_list=hostile.sources(2))
            took = time.monotonic() - t0
        self.assertEqual((out["scheduled"], out["offered"], out["accepted"], out["refused"], out["failed"]), (20, 20, 6, 14, 0))
        self.assertEqual(out["statuses"], {"201": 6, "503": 14})
        self.assertGreater(took, 0.85)
        self.assertLess(took, 3.0)
        self.assertEqual(len({b for b in bodies}), 20)  # each offer another peer
        self.assertEqual(sorted(set(froms)), hostile.sources(2))

    async def test_a_burst_has_a_bound_on_its_rate_and_on_what_is_in_flight(self):
        async def slow(i, src):
            await asyncio.sleep(0.5)
            return {"status": 201, "ms": 500}

        out = await hostile.burst(slow, rate=hostile.MAX_RATE * 10, seconds=0.05, source_list=["127.0.0.2"])
        self.assertLessEqual(out["scheduled"], hostile.MAX_RATE * 0.05 + 1)
        self.assertEqual(out["offered"] + out["skipped_by_client"], out["scheduled"])

    async def test_an_rtsp_play_is_held_without_reading_until_the_end(self):
        sdp = b"v=0\r\nm=video 0 RTP/AVP 96\r\na=control:trackID=0\r\n"
        state = {"play": 0, "closed": 0}

        async def rtsp(reader, writer):
            try:
                while True:
                    head = await reader.readuntil(b"\r\n\r\n")
                    method = head.split(b" ", 1)[0]
                    body = sdp if method == b"DESCRIBE" else b""
                    extra = b"Session: s1\r\n" if method != b"DESCRIBE" else b""
                    writer.write(b"RTSP/1.0 200 OK\r\nCSeq: 1\r\n" + extra + b"Content-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body)
                    await writer.drain()
                    if method == b"PLAY":
                        state["play"] += 1
                        writer.write(b"$\x00\x00\x0c" + b"\x80\x60" + b"\x00" * 10)
                        await writer.drain()
            except (asyncio.IncompleteReadError, ConnectionError):
                state["closed"] += 1

        async with serve(rtsp) as port:
            until = time.monotonic() + 0.8
            out = await hostile.burst(lambda i, src: hostile.rtsp_play_once("127.0.0.1", port, f"rtsp://127.0.0.1:{port}/s", src, until),
                                      rate=10, seconds=0.5, source_list=hostile.sources(1))
            await asyncio.sleep(0.2)
        self.assertEqual((out["offered"], out["accepted"], state["play"]), (5, 5, 5))
        self.assertEqual(state["closed"], 5)

    async def test_an_rtsp_refusal_names_the_step_that_was_refused(self):
        async def busy(reader, writer):
            await reader.readuntil(b"\r\n\r\n")
            writer.write(b"RTSP/1.0 503 Service Unavailable\r\nCSeq: 1\r\n\r\n")
            await writer.drain()
            writer.close()

        async with serve(busy) as port:
            out = await hostile.rtsp_play_once("127.0.0.1", port, "rtsp://127.0.0.1/s", "127.0.0.2", time.monotonic())
        self.assertEqual((out["status"], out["step"]), (503, "DESCRIBE"))


class Summaries(unittest.TestCase):
    def test_a_burst_summary_counts_by_status_class_and_times_the_answers(self):
        rows = [{"status": 201, "ms": 10}, {"status": 201, "ms": 30}, {"status": 503, "ms": 5}, {"status": None, "error": "timeout", "ms": 10000}]
        out = hostile.summarize_burst(rows)
        self.assertEqual((out["offered"], out["accepted"], out["refused"], out["failed"]), (4, 2, 1, 1))
        self.assertEqual(out["statuses"], {"201": 2, "503": 1, "timeout": 1})
        self.assertEqual(out["answer_ms_max"], 30)
        self.assertEqual(hostile.summarize_burst([])["accepted"], 0)

    def test_a_held_summary_with_nothing_connected_has_no_times(self):
        out = hostile.summarize_held([{"connected": False, "error": "refused", "closed_s": None}], 5.0)
        self.assertEqual((out["connected"], out["errors"], out["close_s_median_capped"]), (0, {"refused": 1}, None))


if __name__ == "__main__":
    unittest.main()
