"""The ONVIF fixture camera, its WS-Discovery responder and the SOAP load client (OVD3, PLAN-F18-ONVIF.md).

Every test runs on loopback with a fixture of its own (port 0); nothing leaves the machine. The live proofs with
onvif-zeep-async and go2rtc's client are the lane's report, not these tests."""

import asyncio
import base64
import http.client
import json
import socket
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from cams import onvif_soap as soap  # noqa: E402
from cams import onvif_wsd as wsd  # noqa: E402
from cams.onvif_camera import Fixture, Quirks  # noqa: E402
from clients import onvif_client as client  # noqa: E402

NOW = 1_800_000_000.0


def call(device, body: str, headers=None, user=None, password=None, path="/onvif/device_service", header_xml=""):
    """(status, headers, body) of one SOAP POST to `device`."""
    envelope = soap.ENVELOPE.format(body=body).replace("<s:Body>", f"{header_xml}<s:Body>", 1)
    conn = http.client.HTTPConnection("127.0.0.1", device.port, timeout=10)
    try:
        conn.request("POST", path, envelope.encode(), {"Content-Type": "application/soap+xml", **(headers or {})})
        resp = conn.getresponse()
        return resp.status, dict(resp.getheaders()), resp.read()
    finally:
        conn.close()


class Soap(unittest.TestCase):
    def test_a_usernametoken_digest_is_checked_against_the_devices_clock(self):
        header = soap.wsse_header("bench", "pw", now=NOW)
        sec = soap.parse_request(soap.ENVELOPE.format(body="<tds:GetScopes/>").replace("<s:Body>", header + "<s:Body>", 1).encode()).security
        self.assertTrue(soap.wsse_ok(sec, "bench", "pw", NOW))
        self.assertFalse(soap.wsse_ok(sec, "bench", "other", NOW))
        self.assertFalse(soap.wsse_ok(sec, "someone", "pw", NOW))
        self.assertFalse(soap.wsse_ok(sec, "bench", "pw", NOW + 301), "a token older than 300 s by the device's clock is stale")
        self.assertTrue(soap.wsse_ok(sec, "bench", "pw", NOW + 299))

    def test_password_text_only_when_allowed(self):
        sec = {"username": "u", "password": "pw", "digest": False, "nonce": None, "created": None}
        self.assertTrue(soap.wsse_ok(sec, "u", "pw", NOW))
        self.assertFalse(soap.wsse_ok(sec, "u", "pw", NOW, allow_text=False))
        self.assertFalse(soap.wsse_ok(None, "u", "pw", NOW))

    def test_http_digest_in_md5_and_sha256(self):
        for algorithm in ("MD5", "SHA-256"):
            params = {"realm": "r", "nonce": "n1", "uri": "/onvif/device_service", "nc": "00000001", "cnonce": "c",
                      "qop": "auth", "algorithm": algorithm, "username": "u"}
            response = soap.digest_response(params, "POST", "u", "pw")
            header = "Digest " + ", ".join(f'{k}="{v}"' for k, v in {**params, "response": response}.items())
            self.assertTrue(soap.digest_ok(header, "POST", "u", "pw", {"n1"}), algorithm)
            self.assertFalse(soap.digest_ok(header, "POST", "u", "bad", {"n1"}))
            self.assertFalse(soap.digest_ok(header, "POST", "u", "pw", {"other nonce"}), "a nonce the device never issued")

    def test_digest_matches_rfc_2617s_worked_example(self):
        params = {"realm": "testrealm@host.com", "nonce": "dcd98b7102dd2f0e8b11d0f600bfb0c093", "uri": "/dir/index.html",
                  "nc": "00000001", "cnonce": "0a4f113b", "qop": "auth"}
        self.assertEqual(soap.digest_response(params, "GET", "Mufasa", "Circle Of Life"), "6629fae49393a05397450978507c4ef1")

    def test_basic(self):
        token = base64.b64encode(b"u:pw").decode()
        self.assertTrue(soap.basic_ok(f"Basic {token}", "u", "pw"))
        self.assertFalse(soap.basic_ok(f"Basic {token}", "u", "no"))
        self.assertFalse(soap.basic_ok("Basic ???", "u", "pw"))

    def test_the_operation_is_the_first_element_of_the_body(self):
        req = soap.parse_request(soap.envelope("<trt:GetStreamUri><trt:ProfileToken> p1 </trt:ProfileToken></trt:GetStreamUri>"))
        self.assertEqual((req.service, req.operation, req.text("ProfileToken")), ("media", "GetStreamUri", "p1"))
        self.assertEqual(soap.parse_request(soap.envelope("<tr2:GetProfiles/>")).service, "media2")
        for junk in (b"", b"<a/>", b"<s:Envelope", soap.envelope("")):
            self.assertIsNone(soap.parse_request(junk))


class Camera(unittest.TestCase):
    def fixture(self, **quirks):
        fx = Fixture(1, 3, quirks=Quirks(**quirks), rtsp_target=("127.0.0.1", 9)).start()
        self.addCleanup(fx.stop)
        return fx, fx.devices[0]

    def test_the_services_and_what_they_answer(self):
        fx, dev = self.fixture(auth="none")
        status, _, body = call(dev, "<trt:GetProfiles/>", path="/onvif/media_service")
        self.assertEqual(status, 200)
        self.assertEqual(soap.parse_request(body).service, "media")
        for token in dev.tokens:
            self.assertIn(f'token="{token}"'.encode(), body)
        status, _, body = call(dev, f"<trt:GetStreamUri><trt:ProfileToken>{dev.tokens[1]}</trt:ProfileToken></trt:GetStreamUri>")
        self.assertEqual(client.uri_of(body), f"rtsp://127.0.0.1:{dev.rtsp_port}/camera_1")
        self.assertEqual(call(dev, "<tr2:GetProfiles/>")[0], 200)
        self.assertEqual(call(dev, "<tds:GetDeviceInformation/>")[0], 200)
        self.assertEqual(fx.stats()["total_calls"], 4)

    def test_an_unknown_token_and_an_unknown_operation_are_faults_not_answers(self):
        fx, dev = self.fixture(auth="none")
        status, _, body = call(dev, "<trt:GetStreamUri><trt:ProfileToken>nope</trt:ProfileToken></trt:GetStreamUri>")
        self.assertEqual(status, 400)
        self.assertIn(b"ter:InvalidArgVal", body)
        self.assertIsNone(client.uri_of(body))
        status, _, body = call(dev, "<tds:SetHostname/>")
        self.assertEqual((status, b"ter:ActionNotSupported" in body), (400, True))
        self.assertEqual(fx.stats()["total_calls"], 0, "a refused call is not a call the device answered")

    def test_a_profile_s_camera_refuses_media2(self):
        _, dev = self.fixture(auth="none", media2=False)
        status, _, body = call(dev, "<tr2:GetProfiles/>")
        self.assertEqual((status, b"ActionNotSupported" in body), (400, True))

    def test_get_requests_and_garbage_are_told_what_this_is(self):
        _, dev = self.fixture(auth="none")
        conn = http.client.HTTPConnection("127.0.0.1", dev.port, timeout=5)
        conn.request("GET", "/onvif/device_service")
        resp = conn.getresponse()
        self.assertEqual(resp.status, 400)
        self.assertIn(b"ONVIF device", resp.read())
        self.assertEqual(call(dev, "<tds:GetScopes/>", path="/elsewhere")[0], 400)

    def test_wsse_refuses_without_a_credential_but_answers_the_clock(self):
        _, dev = self.fixture(auth="wsse")
        self.assertEqual(call(dev, "<tds:GetSystemDateAndTime/>")[0], 200)
        status, _, body = call(dev, "<tds:GetScopes/>")
        self.assertEqual((status, b"ter:NotAuthorized" in body), (400, True))
        ok = call(dev, "<tds:GetScopes/>", header_xml=soap.wsse_header("bench", dev.password))
        self.assertEqual(ok[0], 200)
        bad = call(dev, "<tds:GetScopes/>", header_xml=soap.wsse_header("bench", "wrong"))
        self.assertEqual(bad[0], 400)

    def test_a_camera_whose_clock_is_far_off_refuses_a_client_that_signs_with_its_own(self):
        _, dev = self.fixture(auth="wsse", clock_skew_s=3600)
        self.assertEqual(call(dev, "<tds:GetScopes/>", header_xml=soap.wsse_header("bench", dev.password))[0], 400)
        # a client that read the device's clock first signs with it
        self.assertEqual(call(dev, "<tds:GetScopes/>", header_xml=soap.wsse_header("bench", dev.password, now=dev.clock))[0], 200)

    def test_http_digest_challenge_and_answer(self):
        _, dev = self.fixture(auth="digest")
        status, headers, _ = call(dev, "<tds:GetScopes/>")
        self.assertEqual(status, 401)
        challenge = soap.parse_auth_params(headers["WWW-Authenticate"][len("Digest "):])
        params = {**challenge, "uri": "/onvif/device_service", "nc": "00000001", "cnonce": "abc", "username": "bench"}
        params["response"] = soap.digest_response(params, "POST", "bench", dev.password)
        header = "Digest " + ", ".join(f'{k}="{v}"' for k, v in params.items())
        self.assertEqual(call(dev, "<tds:GetScopes/>", headers={"Authorization": header})[0], 200)

    def test_basic_and_any(self):
        _, dev = self.fixture(auth="basic")
        token = base64.b64encode(f"bench:{dev.password}".encode()).decode()
        self.assertEqual(call(dev, "<tds:GetScopes/>")[0], 401)
        self.assertEqual(call(dev, "<tds:GetScopes/>", headers={"Authorization": f"Basic {token}"})[0], 200)
        _, any_dev = self.fixture(auth="any")
        self.assertEqual(call(any_dev, "<tds:GetScopes/>", header_xml=soap.wsse_header("bench", any_dev.password))[0], 200)
        self.assertEqual(call(any_dev, "<tds:GetScopes/>")[0], 401)

    def test_restart_changes_the_tokens_and_the_rtsp_port(self):
        fx, dev = self.fixture(auth="none")
        before = (list(dev.tokens), dev.rtsp_port)
        fx.restart()
        self.assertNotEqual(list(dev.tokens), before[0])
        self.assertNotEqual(dev.rtsp_port, before[1])
        status, _, body = call(dev, f"<trt:GetStreamUri><trt:ProfileToken>{before[0][0]}</trt:ProfileToken></trt:GetStreamUri>")
        self.assertEqual(status, 400, "the old token is gone")
        status, _, body = call(dev, f"<trt:GetStreamUri><trt:ProfileToken>{dev.tokens[0]}</trt:ProfileToken></trt:GetStreamUri>")
        self.assertIn(f":{dev.rtsp_port}/".encode(), body)

    def test_the_relay_moves_bytes_and_dies_with_its_port(self):
        upstream = socket.socket()
        upstream.bind(("127.0.0.1", 0))
        upstream.listen(1)
        threading.Thread(target=lambda: (lambda c: c[0].sendall(b"hello"))(upstream.accept()), daemon=True).start()
        self.addCleanup(upstream.close)
        fx = Fixture(1, 1, quirks=Quirks(auth="none"), rtsp_target=("127.0.0.1", upstream.getsockname()[1])).start()
        self.addCleanup(fx.stop)
        with socket.create_connection(("127.0.0.1", fx.devices[0].rtsp_port), timeout=5) as conn:
            self.assertEqual(conn.recv(5), b"hello")
        old = fx.devices[0].rtsp_port
        fx.restart()
        with self.assertRaises(OSError):
            socket.create_connection(("127.0.0.1", old), timeout=2)

    def test_the_cameras_own_oddities(self):
        _, dev = self.fixture(auth="none", uri_host="0.0.0.0", uri_credentials=True, chunked=True)
        _, _, body = call(dev, f"<trt:GetStreamUri><trt:ProfileToken>{dev.tokens[0]}</trt:ProfileToken></trt:GetStreamUri>")
        self.assertTrue(client.uri_of(body).startswith(f"rtsp://bench:{dev.password}@0.0.0.0:"))

    def test_the_stats_are_on_a_path_that_is_not_counted(self):
        fx, dev = self.fixture(auth="none")
        call(dev, "<tds:GetScopes/>")
        conn = http.client.HTTPConnection("127.0.0.1", dev.port, timeout=5)
        conn.request("GET", "/__bench/stats")
        stats = json.loads(conn.getresponse().read())
        self.assertEqual(stats["total_calls"], 1)
        self.assertEqual(stats["devices"][0]["calls"], {"device.GetScopes": 1})
        fx.reset()
        self.assertEqual(fx.stats()["total_calls"], 0)


class Load(unittest.TestCase):
    def test_pure_parts(self):
        self.assertEqual(client.percentile([5, 1, 3, 2, 4], 0.5), 3)
        self.assertEqual(client.percentile(list(range(1, 101)), 0.99), 99)
        self.assertIsNone(client.percentile([], 0.5))
        self.assertEqual(client.histogram([0.2, 1.5, 3, 3.5, 9]), {"<1": 1, "1-2": 1, "2-4": 2, "8-16": 1})

    def test_the_answers_are_judged(self):
        uri = soap.media_uri("GetStreamUri", "rtsp://h:1/cam1")
        self.assertIsNone(client.check_answer("GetStreamUri", "cam1", 200, uri))
        self.assertEqual(client.check_answer("GetStreamUri", "cam2", 200, uri), "stream_uri_wrong")
        self.assertIsNone(client.check_answer("GetStreamUri", "cam2", 200, uri, uri_ends_in_token=False))
        self.assertEqual(client.check_answer("negative_token", "x", 200, uri), "unknown_token_answered")
        self.assertIsNone(client.check_answer("negative_token", "x", 400, soap.fault("ter:InvalidArgVal", "no")))
        self.assertEqual(client.check_answer("negative_media2", "", 200, soap.profiles1(["a"])), "media2_answered_with_media1")
        self.assertIsNone(client.check_answer("negative_media2", "", 200, soap.profiles2(["a"])))
        self.assertIsNone(client.check_answer("negative_media2", "", 400, soap.fault("ter:ActionNotSupported", "no")))

    def test_a_load_against_the_fixture_is_clean(self):
        fx = Fixture(1, 3, quirks=Quirks(auth="wsse"), rtsp_target=("127.0.0.1", 9)).start()
        self.addCleanup(fx.stop)
        dev = fx.devices[0]
        out = asyncio.run(client.load(client.LoadSpec(f"http://127.0.0.1:{dev.port}", 4, 0.6, "bench", fx.password,
                                                      uri_ends_in_token=False, negative_every=10)))
        self.assertGreater(out["requests"], 20)
        self.assertEqual((out["errors"], out["wrong"]), ({}, {}))
        self.assertGreater(out["negative_checks"], 0)
        self.assertTrue(out["p50_ms"] <= out["p99_ms"] <= out["max_ms"])
        self.assertEqual(sum(v["n"] for v in out["by_op"].values()), out["requests"])
        self.assertEqual(fx.stats()["total_calls"] >= out["requests"], True)

    def test_a_device_that_answers_everything_is_caught(self):
        """go2rtc 1.9.15 answers an unknown token with an address and a Media2 request with the Media1 body."""

        async def serve(reader, writer):
            while True:
                try:
                    head = await reader.readuntil(b"\r\n\r\n")
                except (asyncio.IncompleteReadError, ConnectionError):
                    return
                length = int([h.split(b":")[1] for h in head.split(b"\r\n") if h.lower().startswith(b"content-length")][0])
                body = await reader.readexactly(length)
                req = soap.parse_request(body)
                if req.operation == "GetCapabilities":
                    out = soap.capabilities("127.0.0.1:1")
                elif req.operation == "GetProfiles":
                    out = soap.profiles1(["main"])
                elif req.operation == "GetStreamUri":
                    out = soap.media_uri("GetStreamUri", f"rtsp://h:1/{req.text('ProfileToken')}")
                else:
                    out = soap.device_information("a", "b", "c", "d")
                writer.write(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n" % len(out) + out)
                await writer.drain()

        async def go():
            server = await asyncio.start_server(serve, "127.0.0.1", 0)
            port = server.sockets[0].getsockname()[1]
            try:
                return await client.load(client.LoadSpec(f"http://127.0.0.1:{port}", 2, 0.5, negative_every=5))
            finally:
                server.close()

        out = asyncio.run(go())
        self.assertGreater(out["wrong"]["unknown_token_answered"], 0)
        self.assertGreater(out["wrong"]["media2_answered_with_media1"], 0)
        self.assertNotIn("stream_uri_wrong", out["wrong"])

    def test_the_gate_says_when_it_did_not_run(self):
        import os
        from unittest import mock

        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop(client.ZEEP_PYTHON_ENV, None)
            gate = client.zeep_gate(Path(tempfile.gettempdir()))
        self.assertFalse(gate["ran"])
        self.assertIn(client.ZEEP_PYTHON_ENV, gate["reason"])


class Discovery(unittest.TestCase):
    class Dev:
        def __init__(self, index, port=5000):
            self.index, self.port, self.uuid = index, port, f"urn:uuid:{index}"

        def scopes(self):
            return [f"onvif://www.onvif.org/name/cam-{self.index}", f"onvif://www.onvif.org/hardware/fixture-{self.index}",
                    "onvif://www.onvif.org/Profile/Streaming"]

    def test_the_odd_devices(self):
        host = "10.0.0.1"
        self.assertEqual(wsd.xaddrs(1, host, 7, True), ["http://10.0.0.1:7/onvif/device_service"])
        self.assertEqual(len(wsd.xaddrs(2, host, 7, True)), 2)
        self.assertTrue(wsd.xaddrs(5, host, 7, True)[0].startswith(f"http://{wsd.UNREACHABLE}"))
        self.assertTrue(wsd.xaddrs(3, host, 7, True)[0].startswith("http://0.0.0.0:7"))
        self.assertTrue(wsd.xaddrs(14, host, 7, True)[0].startswith("http://[fe80::1"))
        for i in range(1, 30):
            self.assertEqual(wsd.xaddrs(i, host, 7, False), ["http://10.0.0.1:7/onvif/device_service"])

    def test_a_probe_is_read_and_matched(self):
        probe = wsd.parse_probe(wsd.probe_message("abc"))
        self.assertEqual((probe["message_id"], probe["types"], probe["scopes"]), ("uuid:abc", ["dn:NetworkVideoTransmitter"], []))
        dev = self.Dev(1)
        self.assertTrue(wsd.matches(probe, dev))
        self.assertTrue(wsd.matches({"types": [], "scopes": []}, dev), "a Probe with no type is for every device")
        self.assertFalse(wsd.matches({"types": ["tns:Printer"], "scopes": []}, dev))
        self.assertTrue(wsd.matches({"types": [], "scopes": ["onvif://www.onvif.org/name"]}, dev))
        self.assertFalse(wsd.matches({"types": [], "scopes": ["onvif://www.onvif.org/location"]}, dev))
        self.assertIsNone(wsd.parse_probe(b"<Envelope>not a probe MessageID</Envelope>"))
        self.assertIsNone(wsd.parse_probe(b"\xff\xfe"))

    def test_the_answer_names_the_device_its_scopes_and_what_it_relates_to(self):
        text = wsd.probe_matches(self.Dev(7), "uuid:abc", ["http://h:1/x", "http://g:1/x"], 5, 9).decode()
        self.assertIn("<a:RelatesTo>uuid:abc</a:RelatesTo>", text)
        self.assertIn("<d:XAddrs>http://h:1/x http://g:1/x</d:XAddrs>", text)
        self.assertIn("onvif://www.onvif.org/name/cam-7", text)
        self.assertIn('InstanceId="5" MessageNumber="9"', text)

    def test_the_responder_answers_a_probe_sent_to_the_group(self):
        try:
            iface = wsd.interface_address()
        except wsd.NoInterface:
            self.skipTest("no Hyper-V interface here")
        devices = [self.Dev(i, 5000 + i) for i in (1, 2)]
        try:
            responder = wsd.Responder(devices, iface, jitter_ms=20).start()
        except OSError as err:
            self.skipTest(f"cannot join the group on {iface}: {err}")
        self.addCleanup(responder.stop)
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.addCleanup(sock.close)
        sock.bind((iface, 0))
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(iface))
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 1)
        sock.settimeout(3)
        sock.sendto(wsd.probe_message("probe-1"), (wsd.GROUP, wsd.PORT))
        seen = set()
        try:
            while len(seen) < 2:
                data, _ = sock.recvfrom(65535)
                self.assertIn(b"RelatesTo>uuid:probe-1<", data)
                seen.update(n for n in (1, 2) if f"cam-{n}".encode() in data)
        except socket.timeout:
            pass
        self.assertEqual(seen, {1, 2})
        self.assertGreaterEqual(responder.probes, 1)
        deadline = time.monotonic() + 2  # the counter is bumped by the answering thread after its send
        while responder.answers < 2 and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertEqual(responder.answers, 2)


if __name__ == "__main__":
    unittest.main()
