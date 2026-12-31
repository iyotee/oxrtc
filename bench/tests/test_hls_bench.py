"""The HLS-origin scenarios (HS01, HS02; hls_keys.py): the keys, the packaging, each contender's source line, the
table rows, and the real packaging by FFmpeg (and by MediaMTX for Low-Latency) read back over HTTP."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import hls_keys  # noqa: E402
import hls_rows  # noqa: E402
import run as runner  # noqa: E402
import scenario  # noqa: E402
import tables  # noqa: E402
from cams import hls_origin, media  # noqa: E402
from cams.publisher import CameraServer, calibrate, stream_names  # noqa: E402
from common import binary  # noqa: E402
from servers.base import Camera  # noqa: E402

PLAIN = {"segment": "mpegts", "segment_s": 2, "window": 6, "part_ms": 200, "variants": 1, "audio": True,
         "encrypted": False}


def data(**origin) -> dict:
    return {"id": "HSX", "title": "t", "measures": ["latency"], "status": "ready", "duration_s": 10,
            "cameras": {"count": 1, "origin": {"kind": "hls", **origin},
                        "profile": {"codec": "h264", "audio": "aac"}},
            "webrtc": [{"cameras": "all"}]}


class Keys(unittest.TestCase):
    def test_the_defaults(self):
        self.assertEqual(hls_keys.spec(data()), PLAIN)
        self.assertEqual(hls_keys.spec(data(segment="lowlatency"))["window"], hls_keys.MIN_LL_WINDOW)
        self.assertIsNone(hls_keys.spec({"cameras": {"count": 1}}))

    def test_good_and_bad_origins(self):
        for good in ({}, {"segment": "fmp4"}, {"segment": "lowlatency", "part_ms": 500}, {"variants": 2},
                     {"encrypted": True, "segment": "fmp4"}, {"audio": False}):
            scenario.validate(data(**good))
        for bad in ({"segment": "ogg"}, {"segment_s": 0}, {"segment_s": 1.5}, {"window": 2}, {"variants": 3},
                    {"part_ms": 200}, {"segment": "lowlatency", "window": 6},
                    {"segment": "lowlatency", "encrypted": True}, {"audio": "yes"}, {"surprise": 1}):
            with self.assertRaises(scenario.ScenarioError, msg=str(bad)):
                scenario.validate(data(**bad))
        silent = data()
        silent["cameras"]["profile"]["audio"] = "none"
        silent["cameras"]["origin"]["audio"] = True
        with self.assertRaises(scenario.ScenarioError):
            scenario.validate(silent)
        for extra in ({"faults": [{"at_s": 1, "cameras": "all", "down_s": 1}]}, {"layout": "openivr"}, {"camera_source": "whep"}):
            with self.assertRaises(scenario.ScenarioError, msg=str(extra)):
                scenario.validate({**data(), **extra})

    def test_who_reads_what(self):
        def why(name, scenario_data):
            return hls_keys.unsupported(scenario_data, runner.adapter(name))

        hs01, hs02 = scenario.load("HS01"), scenario.load("HS02")
        for name in ("go2rtc", "go2rtc_ffmpeg", "mediamtx", "mediamtx_always", "oxrtc_ffmpeg"):
            self.assertIsNone(why(name, hs01), name)
        self.assertIn("MPEG-TS", why("go2rtc", hs02))
        for name in ("go2rtc_ffmpeg", "mediamtx", "oxrtc_ffmpeg"):
            self.assertIsNone(why(name, hs02), name)
        self.assertIn("EXT-X-KEY", why("go2rtc", data(encrypted=True)))
        self.assertIn("no HLS source", why("ffmpeg_seg", hs01))
        # a second row exists only for an HLS origin
        for name in ("go2rtc_ffmpeg", "oxrtc_ffmpeg", "mediamtx_always"):
            self.assertIn("HLS-origin scenario only", why(name, scenario.load("L01")), name)
        for name in ("go2rtc", "oxrtc", "mediamtx"):
            self.assertIsNone(why(name, scenario.load("L01")), name)


class Packaging(unittest.TestCase):
    def test_the_ffmpeg_outputs(self):
        profile = media.Profile(audio="aac")
        folder = Path("w")
        ts = hls_origin.hls_outputs(PLAIN, profile, folder)
        self.assertEqual(ts[-1], "w/index.m3u8")
        self.assertIn("h264_mp4toannexb", ts)
        self.assertIn("seg_%05d.ts", ts)
        self.assertEqual([ts[i + 1] for i, a in enumerate(ts) if a == "-map"], ["0:v:0", "0:a:0?"])
        cmaf = hls_origin.hls_outputs({**PLAIN, "segment": "fmp4", "audio": False}, profile, folder)
        self.assertIn("seg_init.mp4", cmaf)
        self.assertNotIn("h264_mp4toannexb", cmaf)
        self.assertNotIn("0:a:0?", cmaf)
        both = hls_origin.hls_outputs({**PLAIN, "variants": 2, "encrypted": True}, profile, folder)
        self.assertIn("w/main.m3u8", both)
        self.assertIn("w/sub.m3u8", both)
        self.assertEqual(both.count("-hls_key_info_file"), 2)

    def test_the_multivariant_playlist_and_the_key(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp) / "cam1"
            hls_origin.prepare_folder({**PLAIN, "variants": 2, "encrypted": True}, media.Profile(), folder)
            master = (folder / "index.m3u8").read_text(encoding="utf-8")
            self.assertIn("BANDWIDTH=4464000,RESOLUTION=1920x1080\nmain.m3u8", master)
            self.assertIn("RESOLUTION=512x288\nsub.m3u8", master)
            self.assertEqual(len((folder / "key.bin").read_bytes()), 16)

    def test_gaps_are_no_segments(self):
        text = "#EXTM3U\n#EXT-X-GAP\n#EXTINF:1,\ngap.mp4\n#EXTINF:1,\na.mp4\n#EXT-X-PART:URI=p\n#EXTINF:1,\nb.mp4\n"
        self.assertEqual(hls_origin.listed_segments(text), 2)


class SourceLines(unittest.TestCase):
    URL = "http://127.0.0.1:9/cam1/index.m3u8"

    def config(self, name: str) -> dict:
        server = runner.adapter(name)(Path("unused"), [Camera(1, self.URL, None)])
        return yaml.safe_load(server.config_text({"copy"}))

    def test_go2rtc_and_oxrtc(self):
        for name in ("go2rtc", "oxrtc"):
            self.assertEqual(self.config(name)["streams"], {"camera_1": [self.URL]}, name)
        for name in ("go2rtc_ffmpeg", "oxrtc_ffmpeg"):
            self.assertEqual(self.config(name)["streams"], {"camera_1": [f"ffmpeg:{self.URL}#video=copy"]}, name)

    def test_an_rtsp_camera_keeps_its_timeout(self):
        server = runner.adapter("go2rtc")(Path("unused"), [Camera(1, "rtsp://127.0.0.1:9/a", None)])
        self.assertEqual(yaml.safe_load(server.config_text({"copy"}))["streams"],
                         {"camera_1": ["rtsp://127.0.0.1:9/a#timeout=15"]})

    def test_mediamtx(self):
        on_demand = self.config("mediamtx")["paths"]["camera_1"]
        self.assertEqual(on_demand, {"source": self.URL, "sourceOnDemand": True})
        self.assertFalse(self.config("mediamtx_always")["paths"]["camera_1"]["sourceOnDemand"])


def fake_run(value_by_key: dict) -> dict:
    return {"status": "ok", "scenario": data(), "summary": {"cpu_pct_core_mean": value_by_key["cpu"]},
            "browser": {"viewers": [{"latency_ms_mean": value_by_key["latency"], "frames_presented": 10}]},
            "hls_origin": {"requests": {"per_second": value_by_key["rps"]}}}


class Rows(unittest.TestCase):
    def table(self) -> list:
        def runs(cpu, latency, rps):
            return [fake_run({"cpu": cpu + i / 100, "latency": latency + i, "rps": rps}) for i in range(3)]

        syn = {"HS01": {"go2rtc": runs(1, 5000, 1.5), "go2rtc_ffmpeg": runs(9, 3000, 1.0),
                        "oxrtc": runs(2, 2000, 0.6), "mediamtx": runs(3, 4000, 0.7),
                        "oxrtc_ffmpeg": runs(10, 3100, 1.0)}}
        return hls_rows.rows(syn, tables)

    def test_go2rtc_at_its_best_row_by_row(self):
        rows = {row.label: row for row in self.table()}
        latency = rows["glass-to-glass latency (mean) (go2rtc through ffmpeg:)"]
        self.assertEqual(tables.judged(latency)[1], "oxrtc")
        cpu = rows["server tree CPU"]  # go2rtc's own reader is the cheaper: no mark
        self.assertEqual(tables.judged(cpu)[1], "go2rtc")
        self.assertIn("requests at the origin (go2rtc through ffmpeg:)", rows)

    def test_the_ffmpeg_rows_compare_the_two_ffmpeg_paths(self):
        row = next(r for r in self.table() if r.label == "through ffmpeg:, glass-to-glass latency (mean)")
        self.assertEqual(tables.cell_text(row, "mediamtx", {}), hls_rows.NO_FFMPEG_PATH)
        self.assertEqual(tables.judged(row)[1], "go2rtc")

    def test_another_scenario_has_no_row(self):
        self.assertEqual(hls_rows.rows({"L01": {"oxrtc": [{"scenario": {"cameras": {"count": 1}}}]}}, tables), [])


@unittest.skipUnless(binary("ffmpeg") and binary("go2rtc"), "needs ffmpeg and go2rtc")
class RealPackaging(unittest.TestCase):
    """The camera's one FFmpeg packages real segments; FFmpeg reads each origin back, decrypting included."""

    PROFILE = media.Profile(width=640, height=360, sub_width=320, sub_height=180, bitrate="1M", audio="aac")

    @classmethod
    def setUpClass(cls):
        cls.media = media.build(cls.PROFILE)

    def read(self, spec: dict, check_clock: bool = False) -> None:
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            work = Path(tmp)
            server = CameraServer(work / "cams", 1)
            origin = publisher = None
            try:
                server.start()
                origin = hls_origin.HlsOrigin(spec, work / "hls", 1).start()
                publisher = origin.publisher(1, self.media, self.PROFILE, server, work / "cams").start()
                publisher.wait_ready()
                url = origin.url(1)
                got = subprocess.run(  # noqa: S603
                    [binary("ffmpeg"), "-hide_banner", "-loglevel", "error", "-extension_picky", "0", "-i", url,
                     "-map", "0:v", "-frames:v", "30", "-f", "framecrc", "-"],
                    capture_output=True, text=True, timeout=60, check=False)
                self.assertEqual(got.returncode, 0, got.stderr[-2000:])
                pictures = [line for line in got.stdout.splitlines() if not line.startswith("#")]
                self.assertGreaterEqual(len(pictures), 30, got.stderr[-2000:])
                if spec["variants"] == 2:
                    self.assertIn("#dimensions 1: 320x180", got.stdout)
                if check_clock:
                    clock = calibrate(server.url(stream_names(1)[1]), self.PROFILE, work / "cams", 4.0)
                    self.assertIsNotNone(clock["E0_ms"])
                facts = origin.facts(0.0, origin.now())
                if spec["segment"] != "lowlatency":
                    self.assertGreaterEqual(facts["requests"]["counts"]["media"], 1)
                    self.assertEqual(facts["requests"]["counts"].get("key", 0) > 0, spec["encrypted"])
            finally:
                if publisher is not None:
                    publisher.stop()
                if origin is not None:
                    origin.stop()
                server.stop()

    def test_mpegts(self):
        self.read({**PLAIN, "segment_s": 1, "window": 4}, check_clock=True)

    def test_fmp4(self):
        self.read({**PLAIN, "segment": "fmp4", "segment_s": 1, "window": 4})

    def test_encrypted(self):
        self.read({**PLAIN, "segment_s": 1, "window": 4, "encrypted": True})

    def test_two_variants(self):
        self.read({**PLAIN, "segment": "fmp4", "segment_s": 1, "window": 4, "variants": 2})

    @unittest.skipUnless(binary("mediamtx"), "needs mediamtx")
    def test_low_latency(self):
        self.read({**PLAIN, "segment": "lowlatency", "segment_s": 1, "window": 7})


if __name__ == "__main__":
    unittest.main()
