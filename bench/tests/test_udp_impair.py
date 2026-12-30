"""The UDP impairment relay and its signalling proxy (WQ3, PLAN-F29-WEBRTCSRC.md): the link model drawn from a seed,
the relay on real sockets (what the tool counts is what the receiver sees), the loop guard and the rewrite of an
answer's candidates. No camera server and no browser here: bench/clients/udp_impair.py's real-peer proof (a browser
behind a go2rtc and a MediaMTX answer) is in the WR04 runs."""

import http.client
import json
import socket
import sys
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "clients"))

import impair_model  # noqa: E402
import impair_signal  # noqa: E402
import udp_impair  # noqa: E402
from impair_model import Impairment, Link  # noqa: E402

LOCAL = "127.0.0.1"


def rtp(seq: int, ssrc: int = 0x1234, pt: int = 96) -> bytes:
    return bytes([0x80, pt]) + seq.to_bytes(2, "big") + (0).to_bytes(4, "big") + ssrc.to_bytes(4, "big") + b"x" * 40


def udp_socket(timeout: float = 0.2) -> socket.socket:
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
    s.bind((LOCAL, 0))
    s.settimeout(timeout)
    udp_impair.quiet_reset(s)
    return s


def drain(s: socket.socket, quiet_s: float = 0.4) -> list[bytes]:
    out, last = [], time.monotonic()
    while time.monotonic() - last < quiet_s:
        try:
            out.append(s.recvfrom(2048)[0])
            last = time.monotonic()
        except TimeoutError:
            pass
    return out


class Model(unittest.TestCase):
    def draws(self, spec: Impairment, n: int = 100_000):
        link, now = Link(spec), 0.0
        out = []
        for _ in range(n):
            now += 0.001
            out.append(link.plan(now, 1000))
        return out

    def test_the_same_seed_loses_the_same_packets(self):
        a = [p.dropped for p in self.draws(Impairment(loss=0.05, seed=7), 5000)]
        b = [p.dropped for p in self.draws(Impairment(loss=0.05, seed=7), 5000)]
        c = [p.dropped for p in self.draws(Impairment(loss=0.05, seed=8), 5000)]
        self.assertEqual(a, b)
        self.assertNotEqual(a, c)

    def test_uniform_loss_keeps_its_rate(self):
        for loss in (0.01, 0.05):
            plans = self.draws(Impairment(loss=loss))
            rate = sum(1 for p in plans if p.dropped) / len(plans)
            self.assertAlmostEqual(rate, loss, delta=loss * 0.1, msg=f"{loss}")

    def test_burst_loss_keeps_its_rate_and_comes_in_runs(self):
        plans = self.draws(Impairment(loss=0.05, burst=5.0))
        lost = [bool(p.dropped) for p in plans]
        self.assertAlmostEqual(sum(lost) / len(lost), 0.05, delta=0.006)
        runs, run = [], 0
        for x in lost:
            if x:
                run += 1
            elif run:
                runs.append(run)
                run = 0
        self.assertGreater(sum(runs) / len(runs), 3.5)  # five on average, never the uniform ~1.05

    def test_duplication_reordering_and_delay_with_jitter(self):
        plans = self.draws(Impairment(duplicate=0.1, reorder=0.1, reorder_ms=30, delay_ms=50, jitter_ms=10), 20_000)
        self.assertAlmostEqual(sum(len(p.leaves) == 2 for p in plans) / len(plans), 0.1, delta=0.01)
        self.assertAlmostEqual(sum(p.reordered for p in plans) / len(plans), 0.1, delta=0.01)
        waits = [p.leaves[0] - (i + 1) * 0.001 for i, p in enumerate(plans) if not p.reordered]
        self.assertGreaterEqual(min(waits), 0.0399)
        self.assertLessEqual(max(waits), 0.0601)

    def test_the_rate_limit_spaces_the_datagrams(self):
        link = Link(Impairment(rate_kbps=800))  # 1000 bytes take 10 ms
        leaves = [link.plan(0.0, 1000).leaves[0] for _ in range(5)]
        self.assertEqual([round(t, 6) for t in leaves], [0.0, 0.01, 0.02, 0.03, 0.04])

    def test_a_full_buffer_drops_the_next_datagram(self):
        link = Link(Impairment(delay_ms=1000, buffer=10))
        plans = [link.plan(0.0, 100) for _ in range(12)]
        self.assertEqual([p.dropped for p in plans[:10]], [None] * 10)
        self.assertEqual([p.dropped for p in plans[10:]], [impair_model.OVERFLOW] * 2)
        self.assertIsNone(link.plan(2.0, 100).dropped)  # the queue has drained

    def test_the_default_buffer_is_a_thousand_packets(self):
        self.assertEqual(Impairment().buffer, 1000)

    def test_out_of_range_values_are_refused(self):
        for bad in (dict(loss=1.0), dict(loss=-0.1), dict(burst=0.5), dict(delay_ms=-1), dict(buffer=0), dict(duplicate=2)):
            with self.assertRaises(ValueError, msg=str(bad)):
                Impairment(**bad).check()

    def test_a_link_with_nothing_set_is_inactive(self):
        self.assertFalse(Impairment().active)
        self.assertTrue(Impairment(loss=0.01).active)


class Kinds(unittest.TestCase):
    def test_what_a_datagram_is(self):
        stun = bytes([0, 1, 0, 0, 0x21, 0x12, 0xA4, 0x42]) + bytes(12)
        self.assertEqual(udp_impair.kind(stun), "stun")
        self.assertEqual(udp_impair.kind(bytes([22, 254, 253]) + bytes(20)), "dtls")
        self.assertEqual(udp_impair.kind(rtp(1)), "rtp")
        self.assertEqual(udp_impair.kind(bytes([0x81, 205]) + bytes(14)), "rtcp")
        self.assertEqual(udp_impair.kind(b""), "other")
        self.assertEqual(udp_impair.kind(b"\xff" * 30), "other")
        self.assertEqual(udp_impair.rtp_ssrc(rtp(9, ssrc=0xABCDEF)), 0xABCDEF)
        self.assertEqual(udp_impair.rtp_seq(rtp(9)), 9)


class Relay(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.relays = []

    def make(self, spec: Impairment, directions: str = "both", **kw) -> udp_impair.Relay:
        relay = udp_impair.Relay(spec, directions, Path(self.tmp.name) / f"drops{len(self.relays)}.jsonl", **kw)
        self.relays.append(relay)
        self.addCleanup(relay.stop)
        return relay

    def test_the_tool_counts_what_the_receiver_misses(self):
        target, client = udp_socket(), udp_socket()
        relay = self.make(Impairment(loss=0.1, seed=3))
        port = relay.open(target.getsockname(), LOCAL)
        for i in range(2000):
            client.sendto(rtp(i), (LOCAL, port))
        got = drain(target)
        stats = relay.stats()["up"]
        self.assertEqual(stats["seen"], 2000)
        self.assertEqual(stats["delivered"], len(got))
        self.assertEqual(stats["seen"] - stats["dropped_total"], len(got))
        self.assertEqual(stats["dropped"], {"rtp:lost": stats["dropped_total"]})
        self.assertAlmostEqual(stats["dropped_total"] / 2000, 0.1, delta=0.03)
        seen = {udp_impair.rtp_seq(d) for d in got}
        log = [json.loads(x) for x in (Path(self.tmp.name) / "drops0.jsonl").read_text().splitlines()]
        self.assertEqual(len(log), stats["dropped_total"])  # every drop is a line of the log
        self.assertEqual(seen | {line["seq"] for line in log}, set(range(2000)))
        self.assertEqual(stats["ssrc"][str(0x1234)], {"seen": 2000, "dropped": stats["dropped_total"]})

    def test_the_same_seed_drops_the_same_datagrams(self):
        lost = []
        for _ in range(2):
            target, client = udp_socket(), udp_socket()
            relay = self.make(Impairment(loss=0.2, seed=11))
            port = relay.open(target.getsockname(), LOCAL)
            for i in range(300):
                client.sendto(rtp(i), (LOCAL, port))
            lost.append(sorted(set(range(300)) - {udp_impair.rtp_seq(d) for d in drain(target)}))
        self.assertEqual(lost[0], lost[1])

    def test_the_way_back_goes_to_the_one_that_wrote_first(self):
        target, client, other = udp_socket(), udp_socket(), udp_socket()
        relay = self.make(Impairment())
        port = relay.open(target.getsockname(), LOCAL)
        client.sendto(rtp(1), (LOCAL, port))
        _, relay_side = target.recvfrom(2048)
        target.sendto(rtp(2), relay_side)
        self.assertEqual(udp_impair.rtp_seq(client.recvfrom(2048)[0]), 2)
        other.sendto(rtp(3), (LOCAL, port))  # not the puller: not relayed
        self.assertEqual(drain(target, 0.2), [])
        self.assertEqual(relay.stats()["sessions"][0]["strays"], 1)

    def test_one_direction_only(self):
        target, client = udp_socket(), udp_socket()
        relay = self.make(Impairment(loss=0.5, seed=2), directions="down")
        port = relay.open(target.getsockname(), LOCAL)
        for i in range(200):
            client.sendto(rtp(i), (LOCAL, port))
        self.assertEqual(len(drain(target)), 200)  # the way up is untouched
        self.assertEqual(relay.stats()["up"]["dropped_total"], 0)

    def test_duplication_and_delay_on_the_wire(self):
        target, client = udp_socket(1.0), udp_socket()
        relay = self.make(Impairment(duplicate=0.5, delay_ms=80, seed=5))
        port = relay.open(target.getsockname(), LOCAL)
        t0 = time.monotonic()
        for i in range(100):
            client.sendto(rtp(i), (LOCAL, port))
        first = target.recvfrom(2048)
        self.assertGreaterEqual(time.monotonic() - t0, 0.075)
        got = [first[0]] + drain(target)
        self.assertEqual(len(got), 100 + relay.stats()["up"]["duplicated"])
        self.assertGreater(relay.stats()["up"]["duplicated"], 30)

    def test_a_port_of_the_relay_is_not_a_target(self):
        target = udp_socket()
        relay = self.make(Impairment())
        port = relay.open(target.getsockname(), LOCAL)
        with self.assertRaises(Exception) as ctx:
            relay.open((LOCAL, port), LOCAL)  # the relay to itself
        self.assertIn("loop", str(ctx.exception))

    def test_the_sessions_are_capped_and_an_idle_one_goes(self):
        target = udp_socket()
        relay = self.make(Impairment(), max_sessions=2, idle_s=0.3)
        relay.open(target.getsockname(), LOCAL)
        relay.open(target.getsockname(), LOCAL)
        with self.assertRaises(Exception) as ctx:
            relay.open(target.getsockname(), LOCAL)
        self.assertIn("sessions", str(ctx.exception))
        time.sleep(1.8)  # the reaper wakes once a second
        self.assertEqual(relay.sessions, [])
        self.assertEqual(len(relay.stats()["sessions"]), 2)  # what they did is kept
        relay.open(target.getsockname(), LOCAL)

    def test_the_directions_are_checked(self):
        with self.assertRaises(ValueError):
            udp_impair.Relay(Impairment(), "sideways")


OFFER_ANSWER = "\r\n".join([
    "v=0", "o=- 1 2 IN IP4 0.0.0.0", "s=-", "t=0 0", "a=group:BUNDLE 0 1",
    "m=video 9 UDP/TLS/RTP/SAVPF 96", "c=IN IP4 0.0.0.0", "a=mid:0", "a=rtcp-mux",
    "a=candidate:1 1 udp 2130706431 192.168.1.9 50000 typ host",
    "a=candidate:2 1 udp 2130706431 10.0.0.9 50000 typ host",
    "a=candidate:3 1 tcp 1671430143 192.168.1.9 50001 typ host tcptype passive",
    "a=end-of-candidates",
    "m=audio 9 UDP/TLS/RTP/SAVPF 111", "c=IN IP4 0.0.0.0", "a=mid:1", "a=rtcp-mux",
    "a=candidate:1 1 udp 2130706431 192.168.1.9 50000 typ host", ""])


class Signalling(unittest.TestCase):
    def test_candidates_become_one_on_a_relay_session(self):
        seen = []

        def open_session(ip, port):
            seen.append((ip, port))
            return ("192.168.1.9", 40404)

        out, chosen = impair_signal.rewrite_sdp(OFFER_ANSWER, open_session)
        self.assertEqual(chosen, ("192.168.1.9", 50000))
        self.assertEqual(seen, [("192.168.1.9", 50000)])  # one session for the whole answer
        cands = [x for x in out.split("\r\n") if x.startswith("a=candidate")]
        self.assertEqual(cands, ["a=candidate:1 1 udp 2130706431 192.168.1.9 40404 typ host"] * 2)
        self.assertNotIn("tcptype", out)
        self.assertNotIn("10.0.0.9", out)
        self.assertIn("a=end-of-candidates", out)
        self.assertTrue(out.endswith("\r\n"))

    def test_an_answer_with_no_udp_candidate_is_left_alone(self):
        sdp = "v=0\r\na=candidate:3 1 tcp 1 192.168.1.9 50001 typ host tcptype passive\r\n"
        self.assertEqual(impair_signal.rewrite_sdp(sdp, lambda *_: self.fail("opened"))[0], sdp)


class FakeUpstream(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    content_type = "application/sdp"
    seen: list = []

    def log_message(self, *a):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        FakeUpstream.seen.append((self.path, body, self.headers.get("Content-Type")))
        if self.path.startswith("/json"):
            data, kind = json.dumps({"type": "answer", "sdp": OFFER_ANSWER}).encode(), "application/json"
        else:
            data, kind = OFFER_ANSWER.encode(), "application/sdp"
        self.send_response(201)
        self.send_header("Content-Type", kind)
        self.send_header("Location", "/stream/whep/abc")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_PATCH(self):
        self.send_response(204)
        self.send_header("Content-Length", "0")
        self.end_headers()


class ProxyTests(unittest.TestCase):
    def setUp(self):
        self.upstream = HTTPServer((LOCAL, 0), FakeUpstream)
        threading.Thread(target=self.upstream.serve_forever, daemon=True).start()
        self.addCleanup(self.upstream.shutdown)
        self.media = udp_socket()
        self.relay = udp_impair.Relay(Impairment(loss=0.0))
        self.addCleanup(self.relay.stop)
        # the answer names a LAN address that is not here: the proxy reaches the relay at media_host
        self.proxy = impair_signal.Proxy(f"{LOCAL}:{self.upstream.server_address[1]}", self.relay, media_host=LOCAL)
        self.addCleanup(self.proxy.stop)

    def post(self, path: str, body: bytes = b"v=0\r\n"):
        conn = http.client.HTTPConnection(LOCAL, self.proxy.port, timeout=5)
        conn.request("POST", path, body=body, headers={"Content-Type": "application/sdp"})
        resp = conn.getresponse()
        data = resp.read()
        conn.close()
        return resp, data

    def test_a_whep_answer_crosses_the_relay_and_the_rest_is_forwarded_as_is(self):
        resp, data = self.post("/api/webrtc?src=cam1")
        self.assertEqual(resp.status, 201)
        self.assertEqual(resp.getheader("Location"), "/stream/whep/abc")
        self.assertEqual(FakeUpstream.seen[-1][:2], ("/api/webrtc?src=cam1", b"v=0\r\n"))
        port = self.relay.sessions[0].port
        self.assertIn(f"{LOCAL} {port} typ host", data.decode())
        self.assertEqual(self.proxy.answers, 1)

    def test_a_json_answer_is_rewritten_inside(self):
        resp, data = self.post("/json")
        doc = json.loads(data)
        self.assertEqual(doc["type"], "answer")
        self.assertIn(f" {self.relay.sessions[0].port} typ host", doc["sdp"])

    def test_a_patch_and_an_unreachable_upstream(self):
        conn = http.client.HTTPConnection(LOCAL, self.proxy.port, timeout=5)
        conn.request("PATCH", "/stream/whep/abc", body=b"x", headers={"Content-Type": "application/trickle-ice-sdpfrag"})
        self.assertEqual(conn.getresponse().status, 204)
        conn.close()
        dead = impair_signal.Proxy(f"{LOCAL}:1", self.relay)
        self.addCleanup(dead.stop)
        conn = http.client.HTTPConnection(LOCAL, dead.port, timeout=5)
        conn.request("POST", "/x", body=b"y")
        self.assertEqual(conn.getresponse().status, 502)
        conn.close()

    def test_a_websocket_is_refused_not_half_relayed(self):
        conn = http.client.HTTPConnection(LOCAL, self.proxy.port, timeout=5)
        conn.request("GET", "/api/ws?src=cam1", headers={"Upgrade": "websocket", "Connection": "Upgrade"})
        self.assertEqual(conn.getresponse().status, 501)
        conn.close()


if __name__ == "__main__":
    unittest.main()
