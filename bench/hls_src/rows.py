"""The rows of the reference matrix (docs/COMPATIBILITY.md, 'HLS as a source'): a question, the run that answers it, the figures quoted.

(id, group, question, run id, shows, read) - `shows` are keys of docs.SHOW; `read` says, per server, what its source
code says where the code settles the question (`refs/<project>/<file>:<line>`), quoted beside the measurement or alone.
gohlslib (MediaMTX's HLS client) is not in refs/: every MediaMTX cell is measured on the 1.21.3 binary.
"""

from __future__ import annotations

G = "go2rtc"
F = "go2rtc_ffmpeg"
M = "mediamtx"
READ_G = "refs/go2rtc/pkg/hls/reader.go"
READ_H = "refs/go2rtc/internal/http/http.go"

#: (id, group, question, run, shows, read)
ROWS: list[tuple[str, str, str, str, tuple[str, ...], dict[str, str]]] = [
    # --- video and audio codecs, in the two containers ---------------------------------------------------------
    ("c01", "codec", "H.264 and AAC in MPEG-TS, 2 s segments (the reference)", "ts_aac", ("plays", "tracks", "first"), {}),
    ("c02", "codec", "H.264 without sound in MPEG-TS", "ts_video", ("plays", "tracks"), {}),
    ("c03", "codec", "H.265 and AAC in MPEG-TS", "ts_h265", ("plays", "tracks", "first"), {}),
    ("c04", "codec", "AC-3 in MPEG-TS", "ts_ac3", ("plays", "tracks"), {}),
    ("c05", "codec", "MP3 in MPEG-TS", "ts_mp3", ("plays", "tracks"), {}),
    ("c06", "codec", "Opus in MPEG-TS", "ts_opus", ("plays", "tracks"), {}),
    ("c07", "codec", "H.264 High 4:2:2 in MPEG-TS", "ts_422", ("plays", "tracks"), {}),
    ("c08", "codec", "H.264 and AAC in fMP4 (CMAF, EXT-X-MAP)", "fmp4_aac", ("plays", "tracks", "first", "notes"), {G: f"{READ_G}:134-141 hands every segment to an MPEG-TS reader (no EXT-X-MAP in the file)"}),
    ("c09", "codec", "H.265 (hvc1) and AAC in fMP4", "fmp4_h265", ("plays", "tracks", "notes"), {}),
    ("c10", "codec", "Opus in fMP4", "fmp4_opus", ("plays", "tracks", "notes"), {}),
    ("c11", "codec", "FLAC in fMP4", "fmp4_flac", ("plays", "tracks", "notes"), {}),
    ("c12", "codec", "VP9 and Opus in fMP4", "fmp4_vp9", ("plays", "tracks", "notes"), {}),
    ("c13", "codec", "AV1 and AAC in fMP4", "fmp4_av1", ("plays", "tracks", "notes"), {}),
    ("c14", "codec", "audio only, AAC in MPEG-TS segments", "audio_ts", ("plays", "tracks"), {}),
    ("c15b", "codec", "audio only, packed AAC (ADTS) with the ID3 timestamp of each segment", "packed_aac_id3", ("plays", "tracks", "notes"), {}),
    ("c16b", "codec", "audio only, packed MP3 with the ID3 timestamp of each segment", "packed_mp3_id3", ("plays", "tracks", "notes"), {}),
    ("c15", "codec", "audio only, packed AAC (ADTS) segments, as FFmpeg writes them (no ID3 timestamp)", "packed_aac", ("plays", "tracks", "notes"), {}),
    ("c16", "codec", "audio only, packed MP3 segments, as FFmpeg writes them (no ID3 timestamp)", "packed_mp3", ("plays", "tracks", "notes"), {}),
    ("c17", "codec", "HE-AAC", "", ("static",), {G: "not measured: FFmpeg 8.0.1's AAC encoders here (aac, aac_mf) make no HE-AAC", M: "not measured: same", F: "not measured: same"}),
    ("c18", "codec", "Dolby Vision", "", ("static",), {G: "not measured: no Dolby Vision encoder or RPU writer in the build", M: "not measured: same", F: "not measured: same"}),
    ("c19", "codec", "timestamps that wrap at 33 bits (13 s in)", "wrap", ("plays", "gap", "tracks"), {}),
    ("c20", "codec", "a track that appears later (video only, then video and sound after a discontinuity)", "late_audio", ("plays", "tracks", "gap"), {}),
    # --- segment layer ------------------------------------------------------------------------------------------
    ("s01", "segments", "1 s segments: first picture and reload cadence", "seg1", ("plays", "first", "cadence"), {}),
    ("s02", "segments", "6 s segments: first picture and reload cadence", "seg6", ("plays", "first", "cadence"), {}),
    ("s03", "segments", "10 s segments: first picture and reload cadence", "seg10", ("plays", "first", "cadence"), {}),
    ("s04", "segments", "fMP4 with 1 s segments", "fmp4_seg1", ("plays", "tracks", "first"), {}),
    ("s05", "segments", "fMP4 with 6 s segments", "fmp4_seg6", ("plays", "tracks", "first"), {}),
    ("s06", "segments", "byte ranges in one MPEG-TS file", "byterange_ts", ("plays", "range", "notes"), {G: f"{READ_G}:133-134 fetches the segment URI whole: the file has no EXT-X-BYTERANGE"}),
    ("s07", "segments", "byte ranges in one fMP4 file (EXT-X-MAP and ranges)", "byterange_fmp4", ("plays", "range", "notes"), {}),
    ("s08", "segments", "EXT-X-PROGRAM-DATE-TIME in the playlist", "pdt", ("plays", "tracks"), {}),
    ("s09", "segments", "EXT-X-DISCONTINUITY (the second encode starts again at 0)", "disc", ("plays", "gap", "tracks"), {}),
    # --- encryption ------------------------------------------------------------------------------------------------
    ("e01", "encryption", "AES-128, IV left out (the media sequence number)", "aes_implicit", ("plays", "tracks", "notes"), {G: f"{READ_G} has no EXT-X-KEY: the segment is read as MPEG-TS as it is"}),
    ("e02", "encryption", "AES-128 with an explicit IV", "aes_iv", ("plays", "tracks", "notes"), {}),
    ("e03", "encryption", "AES-128 on fMP4 segments", "aes_fmp4", ("plays", "tracks", "notes"), {}),
    ("e04", "encryption", "SAMPLE-AES (a plaintext segment whose playlist declares it)", "sample_aes", ("plays", "tracks", "notes"), {}),
    # --- master playlists ---------------------------------------------------------------------------------------------
    ("m01", "master", "which variant of three (listed 320x240, 160x120, 640x480)", "master3", ("variant", "tracks"), {G: f"{READ_G}:31-41 takes the first EXT-X-STREAM-INF of the file (a regular expression)"}),
    ("m02", "master", "H.265 variant listed first, H.264 second", "master_codecs", ("variant", "tracks"), {}),
    ("m03", "master", "a variant with sound listed first, a mute one second", "master_nosound", ("variant", "tracks"), {}),
    ("m04", "master", "demuxed audio group of two languages (default first)", "master_audio", ("variant", "tracks", "first"), {G: f"{READ_G}:31-41 ignores EXT-X-MEDIA: the sound of a demuxed group is never fetched"}),
    # --- a live origin ---------------------------------------------------------------------------------------------------
    ("l01", "live", "where reading starts: window of 6 segments", "live_w6", ("start", "first"), {G: f"{READ_G}:115-120 starts at the first EXTINF of the playlist (no last segment yet), the oldest"}),
    ("l02", "live", "where reading starts: window of 3 segments", "live_w3", ("start", "first"), {}),
    ("l03", "live", "playlist reload cadence at 2 s segments", "live_w3", ("cadence",), {G: f"{READ_G}:93-95 waits one second between two playlist loads"}),
    ("l04", "live", "a VOD playlist (EXT-X-ENDLIST from the start)", "vod", ("start", "plays", "after_end"), {}),
    ("l05", "live", "what happens after EXT-X-ENDLIST (an origin that ends)", "endlist", ("after_end", "plays", "state"), {}),
    ("l06", "live", "an origin whose playlist stops advancing", "stall", ("after_end", "plays", "state"), {}),
    ("l07", "live", "an origin restarted at media sequence 0 (timestamps start again)", "restart0", ("plays", "gap", "refetch"), {}),
    ("l08", "live", "a playlist frozen for 12 s while the origin lives", "freeze", ("plays", "gap"), {}),
    ("l09", "live", "playlist answers 503 for 10 s", "outage503", ("plays", "gap", "after_end"), {}),
    ("l10", "live", "connections dropped for 6 s", "outage_drop", ("plays", "gap"), {}),
    ("l11", "live", "a segment that is always 404", "seg404", ("plays", "gap", "statuses"), {G: f"{READ_G}:134-141 does not look at the status: the body of the 404 is read as media"}),
    ("l12", "live", "a segment that is 404 once", "seg404_once", ("plays", "gap", "statuses"), {}),
    ("l13", "live", "segments slower than 7 s for 8 s (MediaMTX's readTimeout is 10 s)", "seg_slow7", ("plays", "gap"), {G: "refs/go2rtc/pkg/core/helpers.go:13: 5 s client timeout (ConnDialTimeout) on every request"}),
    ("l14", "live", "segments slower than 12 s for 8 s", "seg_slow12", ("plays", "gap"), {}),
    ("l15", "live", "truncated segments (the body ends before its Content-Length)", "seg_truncated", ("plays", "gap", "statuses"), {}),
    # --- hostile origins ------------------------------------------------------------------------------------------------
    ("h01", "hostile", "a segment with a 10 GiB body (served at 32 MiB/s, read for 25 s)", "seg_endless", ("plays", "resources", "notes"), {G: f"{READ_G}:141 reads the body whole (io.ReadAll), no limit"}),
    ("h02", "hostile", "a playlist of about 100 MB", "playlist_100mb", ("plays", "resources", "notes"), {G: f"{READ_G}:103 reads the playlist whole (io.ReadAll), no limit"}),
    ("h03", "hostile", "a segment named file:// in the playlist", "ssrf_file", ("plays", "notes"), {}),
    ("h04", "hostile", "a segment on another loopback port in the playlist", "ssrf_loopback", ("canary", "notes"), {}),
    ("h05", "hostile", "a segment redirected (302) to another loopback port", "redirect_cross", ("canary", "plays"), {}),
    ("h06", "hostile", "a segment redirected (302) to another path of the origin", "redirect_same", ("plays", "statuses"), {}),
    # --- HTTP -------------------------------------------------------------------------------------------------------------------
    ("t01", "http", "User-Agent sent", "ts_aac", ("ua",), {}),
    ("t02", "http", "Accept-Encoding sent and gzip playlists accepted", "ts_aac", ("ae", "gzip"), {}),
    ("t03", "http", "conditional requests (If-None-Match, If-Modified-Since)", "ts_aac", ("cond",), {}),
    ("t04", "http", "connections used for the whole run, keep-alive", "ts_aac", ("conn", "requests"), {}),
    ("t05", "http", "requests a second at the origin (2 s segments)", "ts_aac", ("requests", "resources"), {}),
    ("t06", "http", "a cookie set by the playlist: sent back", "cookie", ("cookie", "plays"), {}),
    ("t07", "http", "a query string on the playlist URL: kept for the segments", "token_query", ("plays", "statuses"), {}),
    ("t08", "http", "Basic authentication in the URL (user:password@)", "basic", ("plays", "auth", "statuses"), {}),
    ("t09", "http", "Digest authentication in the URL", "digest", ("plays", "auth", "statuses"), {}),
    ("t10", "http", "every file answered application/octet-stream", "types_wrong", ("plays", "tracks"), {G: f"{READ_H}:85 chooses HLS from the Content-Type or the .m3u8 extension"}),
    ("t11", "http", "no Content-Type at all", "types_none", ("plays", "tracks"), {}),
    ("t12", "http", "the playlist answered text/plain", "types_text", ("plays", "tracks"), {}),
    ("t13", "http", "a playlist URL with no extension and a query (/stream?id=cam1)", "query_url", ("plays", "tracks"), {G: f"{READ_H}:85 needs the Content-Type or the extension: the one it gets here is the origin's"}),
    ("t14", "http", "an https origin with a certificate nobody trusts: ALPN offered", "tls_selfsigned", ("alpn", "plays"), {M: "refs/mediamtx/internal/staticsources/hls/source.go:70-92: http.Transport with its own TLSClientConfig (Go does not try h2 then)"}),
    ("t15", "http", "custom request headers", "", ("static",), {G: f"{READ_H}:43-46: the `#header=Key: value` fragment of the URL", M: "no key for request headers in refs/mediamtx/internal/conf/path.go (grep: no `header`)", F: "FFmpeg's own `-headers`, not a go2rtc key"}),
    ("t16", "http", "an origin that closes the connection after every answer (HTTP/1.0)", "plain_http1", ("plays", "conn", "requests"), {}),
    # --- one source, measured ------------------------------------------------------------------------------------------------
    ("r01", "resources", "CPU and RSS of one source (H.264 and AAC, 2 s segments)", "ts_aac", ("resources", "first"), {}),
]
