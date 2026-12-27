"""The runs of the reference matrix: one origin set-up, read by each server, recorded as one JSON file per server.

A `Run` is a fixture, how the origin presents it (a live window, a fault, an authentication, a content type) and
how long it is read; the rows of docs/COMPATIBILITY.md (docs.py: `ROWS`) each quote one run and one figure of it.
Several rows can read the same run: a reload cadence, a User-Agent and a count of connections are one run.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Callable

from hls_src.origin import Rule

SERVERS = ("go2rtc", "go2rtc_ffmpeg", "mediamtx")
CONTROL = "ffmpeg"  # not a column of the table: FFmpeg reads the origin itself, to tell a wrong fixture from a failing server


@dataclass
class Run:
    id: str
    fixture: str
    live: bool = True  # a window sliding over the VOD playlist (replay.py); False: the VOD playlist as it is
    replay: dict = field(default_factory=dict)  # Replay options: window, base_seq, restarts, freeze, on_end, limit, wallclock_pdt
    origin: dict = field(default_factory=dict)  # Origin options: types, tls, alpn, gzip_playlists, aliases
    rules: Callable[[dict], list[Rule]] | None = None  # built per server, from {"canary": <canary origin url>}
    seconds: float = 20.0  # read back after the first picture
    timeout: float = 25.0  # wait for the first picture
    picture: bool = True  # False: no H.264/H.265 keyframe to wait for (audio only, VP9, AV1)
    codec: str = "h264"
    userinfo: str = ""  # user:password@ in the playlist URL
    query: str = ""  # appended to the playlist URL
    path: str = ""  # a different playlist path (with `aliases`)
    canary: bool = False  # a second origin that nothing should ever call
    servers: tuple[str, ...] = SERVERS + (CONTROL,)


RUNS: dict[str, Run] = {}


def run(id: str, fixture: str, **kw) -> None:  # noqa: A002, ANN003
    RUNS[id] = Run(id, fixture, **kw)


def _ssrf(ctx: dict, target: str) -> list[Rule]:
    body = ("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:0\n" + f"#EXTINF:2.0,\n{target}\n" * 4)
    return [Rule("/live/index.m3u8", body=body.replace("{canary}", ctx["canary"]).replace("{canary_file}", ctx["canary_file"]).encode(), content_type="application/vnd.apple.mpegurl")]


def _huge(ctx: dict) -> list[Rule]:
    head = b"#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:0\n"
    lines = b"".join(b"#EXTINF:2.0,\nseg_%07d.ts\n" % i for i in range(3_500_000))  # about 100 MB
    return [Rule("/live/index.m3u8", body=head + lines)]


def define() -> dict[str, Run]:
    RUNS.clear()
    # --- codecs and containers: what a server makes of each ------------------------------------------------
    run("ts_aac", "ts2_aac")
    run("ts_video", "ts2_video")
    run("ts_h265", "ts2_h265", codec="h265")
    run("ts_ac3", "ts2_ac3")
    run("ts_mp3", "ts2_mp3")
    run("ts_opus", "ts2_opus")
    run("ts_422", "ts2_422")
    run("fmp4_aac", "fmp4_2_aac")
    run("fmp4_h265", "fmp4_h265", codec="h265")
    run("fmp4_opus", "fmp4_opus")
    run("fmp4_flac", "fmp4_flac")
    run("fmp4_vp9", "fmp4_vp9_opus", picture=False)
    run("fmp4_av1", "fmp4_av1", picture=False)
    run("audio_ts", "ts2_audio_aac", picture=False)
    run("packed_aac", "packed_aac", picture=False, replay={"window": 2})
    run("packed_mp3", "packed_mp3", picture=False, replay={"window": 2})
    run("packed_aac_id3", "packed_aac_id3", picture=False, replay={"window": 2})
    run("packed_mp3_id3", "packed_mp3_id3", picture=False, replay={"window": 2})
    run("seg1", "ts1_aac")
    run("seg6", "ts6_aac", seconds=35, replay={"window": 3})
    run("seg10", "ts10_aac", seconds=45, replay={"window": 3}, timeout=40)
    run("fmp4_seg1", "fmp4_1_aac")
    run("fmp4_seg6", "fmp4_6_aac", seconds=35)
    run("byterange_ts", "ts2_single")
    run("byterange_fmp4", "fmp4_single")
    run("pdt", "ts2_pdt")
    run("wrap", "ts2_wrap", seconds=30)
    run("disc", "ts2_disc", seconds=40)
    run("late_audio", "ts2_late_audio", seconds=40)
    # --- encryption ------------------------------------------------------------------------------------------
    run("aes_implicit", "ts2_aes")
    run("aes_iv", "ts2_aes_iv")
    run("aes_fmp4", "fmp4_aes")
    run("sample_aes", "ts2_sampleaes")
    # --- masters -----------------------------------------------------------------------------------------------
    run("master3", "master3")
    run("master_codecs", "master_codecs")
    run("master_nosound", "master_nosound")
    run("master_audio", "master_audio_group", picture=True)
    # --- what a live origin does ---------------------------------------------------------------------------
    run("live_w6", "ts2_aac", replay={"window": 6})
    run("live_w3", "ts2_aac", replay={"window": 3}, seconds=25)
    run("vod", "ts2_aac", live=False, seconds=25)
    run("endlist", "ts2_aac", replay={"window": 3, "limit": 8, "on_end": "endlist"}, seconds=35)
    run("stall", "ts2_aac", replay={"window": 3, "limit": 8, "on_end": "stall"}, seconds=35)
    run("restart0", "ts2_aac", replay={"window": 3, "restarts": [14.0]}, seconds=32)
    run("freeze", "ts2_aac", replay={"window": 3, "freeze": (8.0, 20.0)}, seconds=35)
    run("outage503", "ts2_aac", rules=lambda ctx: [Rule("*.m3u8", status=503, start=10.0, end=20.0)], seconds=35)
    run("outage_drop", "ts2_aac", rules=lambda ctx: [Rule("*", drop=True, start=10.0, end=16.0)], seconds=35)
    run("seg404", "ts2_aac", rules=lambda ctx: [Rule("*/seg_006.ts", status=404)], seconds=30)
    run("seg404_once", "ts2_aac", rules=lambda ctx: [Rule("*/seg_006.ts", status=404, times=1)], seconds=30)
    run("seg_slow7", "ts2_aac", rules=lambda ctx: [Rule("*.ts", delay=7.0, start=8.0, end=16.0)], seconds=35)
    run("seg_slow12", "ts2_aac", rules=lambda ctx: [Rule("*.ts", delay=12.0, start=8.0, end=16.0)], seconds=40)
    run("seg_truncated", "ts2_aac", rules=lambda ctx: [Rule("*/seg_00[5-7].ts", truncate=20000, times=3)], seconds=30)
    run("seg_endless", "ts2_aac", rules=lambda ctx: [Rule("*/seg_005.ts", endless=10 * 1024 ** 3, slow_bps=32 * 1024 ** 2)], seconds=25)
    run("playlist_100mb", "ts2_aac", rules=_huge, seconds=15, timeout=20)
    # --- what a playlist can make a server call ----------------------------------------------------------
    run("ssrf_file", "ts2_aac", rules=lambda ctx: _ssrf(ctx, "{canary_file}"), seconds=10, timeout=12, picture=False)
    run("ssrf_loopback", "ts2_aac", canary=True, rules=lambda ctx: _ssrf(ctx, "{canary}/canary.ts"), seconds=10, timeout=12, picture=False)
    run("redirect_cross", "ts2_aac", canary=True, rules=lambda ctx: [Rule("*/seg_00[3-9].ts", redirect=ctx["canary"] + "/canary.ts")], seconds=20)
    run("redirect_same", "ts2_aac", rules=lambda ctx: [Rule("*/seg_00[3-9].ts", redirect="/live/seg_010.ts")], seconds=20)
    run("cookie", "ts2_aac", rules=lambda ctx: [Rule("*.m3u8", cookie="sid=abc123; Path=/")], seconds=15)
    run("token_query", "ts2_aac", query="?token=t0k3n", rules=lambda ctx: [Rule("*", token="t0k3n")], seconds=15, timeout=15)
    run("basic", "ts2_aac", userinfo="viewer:s3cret@", rules=lambda ctx: [Rule("*", auth=("basic", "viewer", "s3cret"))], seconds=15, timeout=15)
    run("digest", "ts2_aac", userinfo="viewer:s3cret@", rules=lambda ctx: [Rule("*", auth=("digest", "viewer", "s3cret"))], seconds=15, timeout=15)
    # --- HTTP ---------------------------------------------------------------------------------------------------
    run("types_wrong", "ts2_aac", origin={"types": "wrong"}, seconds=15)
    run("types_none", "ts2_aac", origin={"types": "none"}, seconds=15)
    run("types_text", "ts2_aac", rules=lambda ctx: [Rule("*.m3u8", content_type="text/plain")], seconds=15)
    run("query_url", "ts2_aac", origin={"aliases": {"/stream": "/live/index.m3u8"}}, path="/stream", query="?id=cam1", seconds=15)
    run("tls_selfsigned", "ts2_aac", origin={"tls": True, "alpn": ("h2", "http/1.1")}, seconds=5, timeout=8, picture=False)
    run("plain_http1", "ts2_aac", origin={"keepalive": False}, seconds=15)
    return RUNS
