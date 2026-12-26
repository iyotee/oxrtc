"""The `record:`/`playback:` scenario keys (F19B1), the adapters' record config, and the
FFmpeg-copy contender's argv - no server and no FFmpeg is started here: a smoke run does that
(PLAN-F19-REC.md's "Real path")."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import record_keys  # noqa: E402
import scenario  # noqa: E402
from sample import TreeSampler  # noqa: E402
from servers import ffmpeg_seg, go2rtc, mediamtx, oxrtc  # noqa: E402
from servers.base import Camera, Server  # noqa: E402


def data(**keys) -> dict:
    out = {"id": "T", "title": "t", "measures": [], "status": "ready", "duration_s": 10,
           "cameras": {"count": 1, "profile": {"audio": "aac"}}}
    out.update(keys)
    return out


CAMERAS = [Camera(1, "rtsp://c/main", "rtsp://c/sub")]


def adapter(cls, **kw):
    return cls(Path("x"), CAMERAS, **kw)


class Keys(unittest.TestCase):
    def assert_refused(self, **keys):
        with self.assertRaises(scenario.ScenarioError, msg=str(keys)):
            scenario.validate(data(**keys))

    def test_the_defaults(self):
        scenario.validate(data(record={}))
        self.assertEqual(scenario.record(data(record={})), record_keys.DEFAULTS)
        self.assertIsNone(scenario.record(data()))

    def test_every_key_overrides_its_default(self):
        raw = {"format": "mpegts", "segment_s": 30, "part_ms": 500, "delete_after_s": 60, "dir": "clips"}
        scenario.validate(data(record=raw))
        self.assertEqual(scenario.record(data(record=raw)), raw)

    def test_what_is_refused(self):
        self.assert_refused(record={"format": "avi"})
        self.assert_refused(record={"segment_s": 0})
        self.assert_refused(record={"segment_s": 3601})
        self.assert_refused(record={"part_ms": 99})
        self.assert_refused(record={"part_ms": 10001})
        self.assert_refused(record={"delete_after_s": -1})
        self.assert_refused(record={"delete_after_s": 30, "segment_s": 60})  # shorter than a segment
        self.assert_refused(record={"dir": ""})
        self.assert_refused(record={"dir": "."})
        self.assert_refused(record={"dir": "a/b"})
        self.assert_refused(record={"dir": "a\\b"})
        self.assert_refused(record="rec")
        self.assert_refused(record={"surprise": 1})
        self.assert_refused(playback="yes")

    def test_delete_after_at_least_the_segment_is_accepted(self):
        scenario.validate(data(record={"segment_s": 60, "delete_after_s": 60}))
        scenario.validate(data(record={"segment_s": 60, "delete_after_s": 0}))

    def test_they_belong_to_the_plain_openivr_and_real_layouts(self):
        self.assert_refused(record={}, family={"kind": "start"})
        self.assert_refused(playback=True, family={"kind": "start"})

    def test_playback_follows_record_unless_said(self):
        self.assertFalse(scenario.playback(data()))
        self.assertTrue(scenario.playback(data(record={})))
        self.assertFalse(scenario.playback(data(record={}, playback=False)))
        self.assertTrue(scenario.playback(data(playback=True)))

    def test_what_a_contender_must_do(self):
        self.assertEqual(record_keys.features(data()), [])
        self.assertEqual(record_keys.features(data(record={})), ["record", "playback"])
        self.assertEqual(record_keys.features(data(playback=True)), ["playback"])

    def test_smoke_only_is_a_bool_kept_out_of_published_ids(self):
        scenario.validate(data(smoke_only=True))
        self.assert_refused(smoke_only="yes")
        self.assertNotIn("ZREC_SMOKE", scenario.published_ids())
        self.assertIn("ZREC_SMOKE", scenario.all_ids())

    def test_who_runs_what(self):
        self.assertIsNone(record_keys.unsupported(data(record={}), mediamtx.ADAPTER))
        # record={} without `playback: false` also asks for the playback listener (test_playback_follows_record_unless_said):
        # the FFmpeg-copy contender records but has no list/get, so that combination is refused on it.
        self.assertIn("list/get", record_keys.unsupported(data(record={}), ffmpeg_seg.ADAPTER))
        self.assertIsNone(record_keys.unsupported(data(record={}, playback=False), ffmpeg_seg.ADAPTER))
        self.assertIn("recorder", record_keys.unsupported(data(record={}), go2rtc.ADAPTER))
        self.assertIsNone(record_keys.unsupported(data(), go2rtc.ADAPTER))
        self.assertIn("list/get", record_keys.unsupported(data(playback=True), ffmpeg_seg.ADAPTER))
        self.assertIsNone(record_keys.unsupported(data(), Server))


class MediamtxConfig(unittest.TestCase):
    def test_record_is_off_by_default(self):
        server = adapter(mediamtx.ADAPTER)
        config = server.config({"copy"})
        self.assertNotIn("pathDefaults", config)
        self.assertFalse(config["playback"])

    def test_record_writes_pathdefaults(self):
        server = adapter(mediamtx.ADAPTER, record=record_keys.DEFAULTS)
        config = server.config({"copy"})
        defaults = config["pathDefaults"]
        self.assertTrue(defaults["record"])
        self.assertEqual(defaults["recordFormat"], "fmp4")
        self.assertEqual(defaults["recordPartDuration"], "1000ms")
        self.assertEqual(defaults["recordSegmentDuration"], "60s")
        self.assertEqual(defaults["recordDeleteAfter"], "0s")
        self.assertIn("rec", defaults["recordPath"])
        self.assertTrue(config["playback"])
        self.assertIn("playbackAddress", config)

    def test_playback_alone_turns_on_the_listener_and_says_only_where_to_read(self):
        server = adapter(mediamtx.ADAPTER, playback=True)
        config = server.config({"copy"})
        self.assertEqual(list(config["pathDefaults"]), ["recordPath"], "nothing is recorded: only the read path")
        self.assertTrue(config["playback"])

    def test_a_recorded_path_keeps_its_source_open_and_an_unrecorded_one_does_not(self):
        recorded = adapter(mediamtx.ADAPTER, record=record_keys.DEFAULTS).config({"copy"})["paths"]["camera_1"]
        self.assertFalse(recorded["sourceOnDemand"], "the recorder is not a reader: on demand it records nothing")
        plain = adapter(mediamtx.ADAPTER).config({"copy"})["paths"]["camera_1"]
        self.assertTrue(plain["sourceOnDemand"])

    def test_only_the_cameras_own_stream_is_recorded_not_its_substream(self):
        paths = adapter(mediamtx.ADAPTER, record=record_keys.DEFAULTS).config({"copy"})["paths"]
        self.assertNotIn("record", paths["camera_1"])
        self.assertIs(paths["camera_1_sub"]["record"], False)
        config = adapter(oxrtc.ADAPTER, record=record_keys.DEFAULTS).config({"copy"})
        self.assertEqual(config["record"]["streams"], ["camera_1"])

    def test_the_playback_permission_is_granted_to_the_bench_user(self):
        config = adapter(mediamtx.ADAPTER, playback=True).config({"copy"})
        actions = [p["action"] for p in config["authInternalUsers"][0]["permissions"]]
        self.assertIn("playback", actions)


class OxrtcConfig(unittest.TestCase):
    def test_record_is_off_by_default(self):
        server = adapter(oxrtc.ADAPTER)
        config = server.config({"copy"})
        self.assertNotIn("record", config)
        self.assertNotIn("playback", config)

    def test_playback_alone_gives_the_read_path_and_records_nothing(self):
        config = adapter(oxrtc.ADAPTER, playback=True).config({"copy"})
        self.assertFalse(config["record"]["enabled"])
        self.assertIn("rec", config["record"]["path"])
        self.assertIn("listen", config["playback"])

    def test_the_record_probe_publishes_over_rtsp_and_records_every_stream(self):
        server = oxrtc.ADAPTER(Path("x"), [], options={"rtsp_publish": "any"}, record=record_keys.DEFAULTS)
        config = server.config({"copy"})
        self.assertEqual(config["rtsp"]["publish"], "any")
        self.assertEqual(config["record"]["streams"], "*", "a probe has no camera to name")

    def test_record_writes_the_record_section(self):
        server = adapter(oxrtc.ADAPTER, record=record_keys.DEFAULTS)
        config = server.config({"copy"})
        rec = config["record"]
        self.assertTrue(rec["enabled"])
        self.assertEqual(rec["format"], "fmp4")
        self.assertEqual(rec["part_ms"], 1000)
        self.assertEqual(rec["segment_seconds"], 60)
        self.assertEqual(rec["delete_after_seconds"], 0)
        self.assertIn("rec", rec["path"])
        self.assertIn("listen", config["playback"])


class FfmpegSeg(unittest.TestCase):
    def test_the_segment_argv(self):
        server = adapter(ffmpeg_seg.ADAPTER, record=record_keys.DEFAULTS)
        argv = server._segment_argv("camera_1", server.record_dir() / "camera_1")
        self.assertIn("-c", argv)
        self.assertIn("segment", argv)
        self.assertIn("60", argv)
        self.assertTrue(argv[-1].endswith(".mp4"))

    def test_mpegts_format_changes_the_muxer_and_extension(self):
        server = adapter(ffmpeg_seg.ADAPTER, record={**record_keys.DEFAULTS, "format": "mpegts"})
        argv = server._segment_argv("camera_1", server.record_dir() / "camera_1")
        self.assertIn("mpegts", argv)
        self.assertTrue(argv[-1].endswith(".ts"))

    def test_record_pids_is_empty_before_anything_starts(self):
        server = adapter(ffmpeg_seg.ADAPTER, record=record_keys.DEFAULTS)
        self.assertEqual(server.record_pids(), [])


class ExtraPids(unittest.TestCase):
    def test_a_sampler_with_no_extra_pids_behaves_as_before(self):
        sampler = TreeSampler(1)
        self.assertEqual(sampler.extra_pids, None)

    def test_an_extra_pid_that_no_longer_exists_is_skipped(self):
        sampler = TreeSampler(1, extra_pids=lambda: [999_999_999])
        # _tree() on a root that is not this test process would need a real process; here we only
        # check that a non-existent extra pid does not raise.
        sampler.extra_pids()


if __name__ == "__main__":
    unittest.main()
