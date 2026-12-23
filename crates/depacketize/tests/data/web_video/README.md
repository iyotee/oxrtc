# Web video corpus (F30 WEB1)

VP8, VP9 and AV1 as FFmpeg 8.0.1 encodes them, as go2rtc 1.9.15 and MediaMTX 1.21.3 serve them over RTSP, and what
Edge 158 and the references say to each other over WHEP. Made by `bench/web_video/` (see its README section in
`bench/README.md`); no media file is committed (the clips are re-made by `python bench/web_video/clips.py`), only eight init segments of about 650
bytes as MediaMTX served them, the reference bytes for the `vpcC` and `av1C` builders of WEB2.

## RTSP captures: `<source>__<clip>.json`

`<source>` is `ffmpeg` (the packets FFmpeg's RTP muxer sends, captured from its own UDP output: what a camera-side
muxer produces), `mediamtx` or `go2rtc` (the packets each serves a TCP-interleaved RTSP reader, after the same FFmpeg
published the clip into it over RTSP TCP). `<clip>` is a name of `bench/web_video/clips.py`.

| field | meaning |
|---|---|
| `describe` | status, headers and the SDP text of the DESCRIBE answer (for `ffmpeg`: the muxer's `-sdp_file`) |
| `media` | the SDP's media sections: payload types, `rtpmap`, `fmtp`, `control` |
| `setup`, `play`, `options` | the SETUP and PLAY answers, the OPTIONS `Public` list |
| `ffprobe` | the track list ffprobe reads from the server's RTSP (`streams`, `stderr`) |
| `packets` | one object per RTP packet, in arrival order: `t_ms` (since PLAY), `seq`, `ts`, `ssrc`, `pt`, `marker`, `csrc`, `ext`, `len`, `frame_start`, `keyframe`, `payload` (hex, after the fixed header, the CSRCs and the extension) |
| `packets_before_first_keyframe`, `first_keyframe_ms` | what a reader joining the live stream receives before it can decode: neither reference keeps a group of pictures for a late reader |

The packets start at the first key frame of the capture and span 2 s of RTP time, ending on a marker bit (a picture
boundary); the `*_ressw_*` clip instead keeps the window around its change of picture size (`switch`, `key_frame_sizes`).
`frame_start` and `keyframe` are hints read by the capture script from the payload descriptor (VP8: RFC 7741; AV1: the
aggregation header's Z and N bits) and, for VP9, from the descriptor plus the frame's uncompressed header: FFmpeg's VP9
payloader never sets the descriptor's P bit, so a VP9 key frame cannot be told from the descriptor alone. The
depacketizers of WEB3 do not use these hints; they are there so that a test can find a picture's first packet.

## WHEP captures: `edge/`

`<server>__<clip>__<offer>.offer.sdp` is what headless Edge 158 offered (`any`: its whole default offer; `vp8`, `vp9p0`,
`vp9p2`, `av1`: the offer restricted with `setCodecPreferences` to that codec and its RTX line), ICE candidates blanked;
`.answer.sdp` the server's answer when it gave one. `edge_capabilities.txt` is `RTCRtpReceiver.getCapabilities('video')`.
`edge_summary.json` has, for every run, the answer's status and video lines, the time to the first presented picture,
the pictures presented and the number read back through the 12-bit frame code, the steady-state gaps in that code and
the browser's own `getStats` at the end of the run.
`edge_summary_latejoin.json` is the same for the three clips with one key frame in 10 s, the offer POSTed 4 s after the
publisher started (`--join-delay 4000`, 14 s runs, three passes: the first picture comes when the next key frame does, so
it is spread over the whole group); `edge_summary_transcode.json` is go2rtc's documented answer for a browser, a second
stream `ffmpeg:cam#video=h264` read with an H.264-only offer (`--transcode`). `edge_passes.json` is three passes of MediaMTX on the six 640x360 clips (go2rtc's rows of that first run were
discarded: its WebRTC listener was bound to 127.0.0.1 and no ICE completed with Edge, see D116). All of them are held by `bench/tests/test_web_video.py` (`EdgeFindings`).

## Media captures: `media/`

`mediamtx__<clip>.json` holds the HLS measurements (three variants), the recorder's output and the paths API's track
list; `go2rtc__<clip>.json` the `/api/streams` producer list, the MSE WebSocket exchange, `stream.mp4`, `stream.m3u8`
and `frame.jpeg` outcomes; `media/hls/` the playlists and init segments as served.

## Elementary streams and their RTP: `es/` and `rtp/` (WEB2, WEB3)

`es/<clip>.ivf` are 31 short streams of libvpx, libvpx-vp9 and libaom (WEB2's fixtures, `bench/web_video/fixtures.py`); the parsers of `oxrtc-codec`
are proven on them against ffprobe (`oracle/<clip>.oracle.json`). `rtp/<clip>.rtp` is what FFmpeg 8.0.1's RTP muxer makes of each (`ffmpeg -re -i <clip>.ivf
-c copy -strict experimental -f rtp`, `python bench/web_video/rtp_from_es.py`): a 16-bit big-endian length, then one whole RTP packet, every packet
kept in arrival order (a clip with a gap in its sequence numbers is not written). `crates/depacketize/tests/web_video_rtp.rs` depacketizes each and
compares picture by picture with the IVF; the `depacketize` fuzz seeds and the proptest twin of `rtsp-server` are cut from the same files.
