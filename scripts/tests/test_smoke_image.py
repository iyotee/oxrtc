"""smoke_image.py's pure parts: the configuration it hands the image and the
RTSP it speaks. The run itself needs Docker (the release workflow's smoke job).

Run: python -m unittest discover -s scripts/tests   (from the repository root)
"""

from __future__ import annotations

import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import smoke_image as smoke  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]


class Config(unittest.TestCase):
    def test_the_configuration_listens_on_the_ports_the_image_documents(self):
        text = smoke.config_text("pw", 4000)
        dockerfile = (ROOT / "Dockerfile").read_text(encoding="utf-8")
        exposed = re.findall(r"EXPOSE (.*)", dockerfile)
        self.assertTrue(exposed)
        for line in exposed:
            self.assertIn(f"{smoke.API_PORT}/tcp", line)
            self.assertIn(f"{smoke.RTSP_PORT}/tcp", line)
        self.assertIn(f'listen: ":{smoke.API_PORT}"', text)
        self.assertIn(f'listen: ":{smoke.RTSP_PORT}"', text)
        self.assertIn("rtsp://host.docker.internal:4000/cam", text)
        self.assertIn('password: "pw"', text)

    def test_the_credential_is_asked_for_and_the_stream_is_named(self):
        text = smoke.config_text("pw", 1)
        self.assertIn("username: smoke", text)
        self.assertIn("streams:\n  cam:", text)


class Rtsp(unittest.TestCase):
    ANSWER = (b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nContent-Type: application/sdp\r\nContent-Length: 20\r\n\r\n"
              b"v=0\r\nm=video 0 RTP/AVP\r\n")

    def test_a_describe_names_the_stream_and_the_port(self):
        request = smoke.describe_request(8554).decode()
        self.assertTrue(request.startswith("DESCRIBE rtsp://127.0.0.1:8554/cam RTSP/1.0\r\nCSeq: 1\r\n"))
        self.assertTrue(request.endswith("\r\n\r\n"))

    def test_an_answer_is_read_into_status_headers_and_body(self):
        status, headers, body = smoke.parse_rtsp_answer(self.ANSWER)
        self.assertEqual(status, 200)
        self.assertEqual(headers["content-type"], "application/sdp")
        self.assertIn("m=video", body)

    def test_a_line_that_is_not_an_rtsp_status_is_refused(self):
        for bad in (b"HTTP/1.1 200 OK\r\n\r\n", b"RTSP/1.0\r\n\r\n", b"RTSP/1.0 ok\r\n\r\n", b""):
            with self.assertRaises(ValueError):
                smoke.parse_rtsp_answer(bad)

    def test_a_basic_credential(self):
        self.assertEqual(smoke.basic("smoke", "pw"), "Basic c21va2U6cHc=")


if __name__ == "__main__":
    unittest.main()
