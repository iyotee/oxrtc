# Outputs

Every stream is readable in every form below, at once, from one connection
to its camera. The examples assume the default addresses (API on
`127.0.0.1:1984`, RTSP on `127.0.0.1:8554`), a stream named `garden` and the
API's credential `admin:change-me`; every `/api/...` address of this page is
checked against [API.md](API.md) and every RTSP query against the server's
parser by `apps/oxrtc/tests/docs_examples.rs`. Which browser plays which
output with which codec is [BROWSERS.md](BROWSERS.md).

| Output | Address | Latency | Carries | Proven by |
|---|---|---|---|---|
| WebRTC (WHEP) | `POST /api/webrtc?src=` | lowest (a few hundred ms) | H.264, H.265 to a browser that offers it; Opus, G.711 | `apps/oxrtc/tests/e2e.rs`, `crates/webrtc/tests/whep.rs` |
| WebRTC over go2rtc's WebSocket | `/api/ws?src=` | the same | the same | `apps/oxrtc/tests/ws.rs`, `crates/api/tests/ws.rs` |
| RTSP | `rtsp://host:8554/<name>` | low | every codec of the source, H.264, H.265, Motion JPEG, AAC, Opus, G.711, L16 | `crates/rtsp-server/tests/ffmpeg.rs`, `openivr_readers.rs` |
| MSE (fragmented MP4 over the WebSocket) | `/api/ws?src=`, `{"type":"mse"}` | about 1 s | H.264, H.265, AAC, Opus, G.711 and L16 as FLAC | `apps/oxrtc/tests/ws_mse.rs`, `crates/api/tests/ws_mse.rs`, `ws_mse_hevc.rs` |
| MP4 over HTTP | `/api/stream.mp4?src=`, `/api/frame.mp4?src=` | a group of pictures | H.264, H.265, AAC; FLAC and Opus on request | `apps/oxrtc/tests/stream_mp4.rs`, `crates/api/tests/stream_mp4.rs`, `frame_mp4.rs` |
| AAC over HTTP | `/api/stream.aac?src=` | the sound's own, a few frames | AAC as ADTS, as it came | `crates/api/tests/stream_aac.rs`, `apps/oxrtc/tests/stream_aac.rs` |
| MPEG-TS over HTTP | `/api/stream.ts?src=` | a group of pictures | H.264, H.265, AAC, Opus (not G.711) | `crates/api/tests/stream_ts.rs`, `apps/oxrtc/tests/stream_ts.rs` |
| Motion JPEG | `/api/stream.mjpeg?src=`, `/api/frame.jpeg?src=`, `{"type":"mjpeg"}` | low | JPEG | `apps/oxrtc/tests/mjpeg.rs`, `crates/api/tests/stream_mjpeg.rs`, `frame_jpeg.rs`, `ws_mjpeg.rs` |
| HLS and Low-Latency HLS | `/api/stream.m3u8?src=` | about 0.3 s with hls.js (Low-Latency), seconds with a plain player | MPEG-TS: H.264, H.265, AAC; fMP4: as MP4 | `apps/oxrtc/tests/hls.rs`, `crates/api/tests/hls.rs`, `ws_hls.rs` |
| MPEG-DASH | `/api/stream.mpd?src=` | about 2.4 s with dash.js | fMP4 | `apps/oxrtc/tests/hls.rs`, `crates/api/tests/hls.rs` |
| The web interface's player | `/stream.html?src=` | the mode it plays | WebRTC, then MSE, then HLS, then MJPEG | headless Edge (D50) |

Every reader starts from the stream's cached group of pictures: a viewer
joining a running camera has a picture at once, not at the camera's next
keyframe (up to 6 s on cameras with a long group).

## WebRTC

**WHEP** (RFC 9725): post the offer, get the answer and the session's
address. Any WHEP client works; `docs/examples/whep.html` is a short page that
plays one (served beside the API by `docs/examples/serve.py`, since oxrtc
answers no CORS header).

    curl -u admin:change-me -H "Content-Type: application/sdp" --data-binary @offer.sdp \
         -D - "http://127.0.0.1:1984/api/webrtc?src=garden"
    # 201 Created, Location: /api/webrtc/<id>, the answer in the body

The answer is complete (no trickle needed); a client may still trickle with
`PATCH /api/webrtc/<id>` and ends the session with `DELETE`. Media goes over
the UDP port of `webrtc.listen` (8555), or TCP on the same port, or a TURN
relay of `webrtc.ice_servers`. A viewer outside the LAN needs that port
reachable, or `webrtc.candidates` naming the public address, or a TURN
server.

**go2rtc's WebSocket**: `ws://127.0.0.1:1984/api/ws?src=garden`, then
`{"type":"webrtc/offer","value":"<SDP>"}`, answered `{"type":"webrtc/answer",...}`
and one `{"type":"webrtc/candidate",...}` per candidate; Home Assistant's
`{"type":"webrtc","value":{"type":"offer","sdp":...}}` is answered in kind.
The session outlives its socket, as go2rtc's. **Home Assistant**'s core
`go2rtc` integration (through its client library `go2rtc-client` 0.4.0) runs
its calls against oxrtc: the version check, `/api/schemes`, the camera set as
a stream, the offer over the socket and in JSON, preload, the snapshot
(Home Assistant itself was not run: PARITY.md).

The browser's offer chooses the source: H.265 when the browser offers a
profile, tier and level that take the camera's (Chrome 136 and later, Safari
18), else the stream's H.264 source; Opus, or G.711 when the browser offers it
and the source has it. `webrtc.lip_sync: false` makes Chromium-based browsers
show each picture as soon as it is decoded.

## RTSP

`rtsp://127.0.0.1:8554/<name>[?<query>]`, over TCP (interleaved), for a
recorder, FFmpeg, VLC, Frigate. The query filters the tracks; without one every
track of the stream is described, video first:

| Query | Tracks |
|---|---|
| none | every track |
| `?video` | the picture alone, any codec |
| `?audio` | the sound alone |
| `?video=h264` | H.264 (the camera's, or the stream's H.264 transcode) |
| `?video=h264,h265&audio=aac` | either picture, AAC sound |
| `?video&audio=opus` | the picture and an Opus sound |
| `?video&queue=live` | **oxrtc only**: a reader that shows what it reads (an analysis decoder) is cut to a keyframe after 2 s behind, where a recorder (the default, `queue=recorder`) keeps 10 s or 32 MiB |

    ffplay -rtsp_transport tcp "rtsp://127.0.0.1:8554/garden?video"
    ffmpeg -rtsp_transport tcp -i "rtsp://127.0.0.1:8554/garden" -c copy -f segment -segment_time 60 -reset_timestamps 1 garden_%03d.mp4

A client that talks (an NVR, go2rtc's own RTSP source, retina) sends
`Require: www.onvif.org/ver20/backchannel` on `DESCRIBE` (or `?backchannel=1`, go2rtc's spelling) and finds the
stream's speakers as `a=sendonly` audio lines after the tracks; it sets up the one it sends in over TCP interleaved
and its RTP is played on the camera behind the stream (`rtsp.allow_talk`, `talk:`; D211).

With `rtsp.username` and `rtsp.password`, every reader gives them, as Digest
or Basic, loopback included (`rtsp://recorder:pass@127.0.0.1:8554/garden`).
RTP times do not jump when the camera reconnects, and each track's first
packet follows an RTCP sender report, so a recorder keeps picture and sound
in step from its first packet.

## MSE

The browser opens `/api/ws?src=garden` and sends `{"type":"mse","value":"<codecs>"}`
with the codecs its `MediaSource.isTypeSupported` takes
(`avc1.640029,hvc1.1.6.L153.B0,mp4a.40.2,opus,flac`); the server answers the
MIME type of what it chose (`{"type":"mse","value":"video/mp4; codecs=\"avc1.42c01f,flac\""}`),
then the init segment and one fragment per frame as binary messages. go2rtc's
player and the WebRTC Camera card use it. G.711 and L16 sound is sent as FLAC,
which every MSE plays.

## MP4 over HTTP

    curl -u admin:change-me -o clip.mp4 "http://127.0.0.1:1984/api/stream.mp4?src=garden&duration=10"
    curl -u admin:change-me -o still.mp4 "http://127.0.0.1:1984/api/frame.mp4?src=garden"
    ffplay "http://admin:change-me@127.0.0.1:1984/api/stream.mp4?src=garden"

`stream.mp4` is one endless fragmented MP4 over a chunked body (a `<video
src>`, VLC, FFmpeg, Home Assistant's `stream` component), from the cached
keyframe; `duration=S` ends it after `S` seconds of media, `filename=F`
makes it a download. Codecs: H.264 or H.265 and AAC by default, `mp4=flac`
adds G.711 and L16 as FLAC, `mp4=all` adds Opus, `video=` and `audio=`
filter. `frame.mp4` is one keyframe with its length.

    curl -u admin:change-me -o radio.aac "http://127.0.0.1:1984/api/stream.aac?src=garden&duration=60"
    ffplay "http://admin:change-me@127.0.0.1:1984/api/stream.aac?src=garden"

`stream.aac` is the stream's AAC track as ADTS (`audio/aac`, chunked): one
header and one access unit a chunk, nothing re-encoded, so the sound is the
camera's own and costs no CPU. `duration` and `filename` as `stream.mp4`.
A stream whose sound is G.711 or Opus answers `404` and says so; for AAC
from such a camera, give the source `#audio=aac`.

    ffplay "http://admin:change-me@127.0.0.1:1984/api/stream.ts?src=garden"
    curl -u admin:change-me -o clip.ts "http://127.0.0.1:1984/api/stream.ts?src=garden&duration=30"

`stream.ts` is the stream as MPEG-TS (`video/mp2t`, chunked), nothing
re-encoded: the first picture comes at once from the cached group of pictures,
the PAT and the PMT are repeated before every keyframe and every 100 ms so that
a player that joins late finds its tracks, and every picture carries the
program clock reference. `video=h264&audio=aac` filter as go2rtc's do, `audio=opus`
adds Opus; `duration` and `filename` as `stream.mp4`.

## Motion JPEG and stills

    <img src="http://127.0.0.1:1984/api/stream.mjpeg?src=garden">
    curl -u admin:change-me -o garden.jpg "http://127.0.0.1:1984/api/frame.jpeg?src=garden&width=640&cache=5s"

A camera's own JPEGs are passed on untouched; any other stream is encoded by
one FFmpeg shared by all its Motion JPEG readers (go2rtc answers such a
stream an empty body). `frame.jpeg` takes `width`, `height`, `rotate` and
`cache`. A page that cannot log in to the API (an `<img>` of another site)
gets `401`: put the image behind the site's own server, or a reverse proxy
that adds the credential.

`stream.y4m` is a stream's picture as raw YUV4MPEG2 (a vision pipeline's input;
at most 64 readers decode at once, 16 an address; `format=gray8`, `fps`, `width`, `height`,
`rotate`, at most `api.y4m_max_pixels` and `api.y4m_max_fps`) - see [API.md](API.md).

## HLS and Low-Latency HLS

    ffplay "http://admin:change-me@127.0.0.1:1984/api/stream.m3u8?src=garden"
    # fMP4 segments instead of MPEG-TS, the camera's G.711 as FLAC:
    #   http://127.0.0.1:1984/api/stream.m3u8?src=garden&mp4=flac

`stream.m3u8` opens a session and answers go2rtc's master playlist; the
session's own playlist, segments and parts are read with its id and need no
credential, so a player given the playlist needs nothing else. Segments are
cut at keyframes once 1 s long (7 kept); Low-Latency parts of 100 ms in both
MPEG-TS and fMP4, blocking reloads and preload hints. hls.js 1.7.4 plays it
about 0.3 s behind the camera (go2rtc's fMP4 0.5 s, MediaMTX's Low-Latency
0.7 s: [BENCHMARKS.md](BENCHMARKS.md)); the first picture waits for a
complete segment (behind both references: [PARITY.md](PARITY.md)).

## MPEG-DASH

    ffplay "http://admin:change-me@127.0.0.1:1984/api/stream.mpd?src=garden"

The same session's fMP4 segments described as a dynamic MPD, the picture and
the sound in an adaptation set each; dash.js 5.3.0 plays it about 2.4 s behind
the camera with no picture dropped. Neither go2rtc nor MediaMTX serves DASH.

## The web interface's player

`http://127.0.0.1:1984/stream.html?src=garden` plays the stream in the best
mode the browser has - WebRTC, then MSE, then HLS, then MJPEG - read from what
the browser can do, never its `User-Agent`, and moves on when one fails.
`&mode=mse` (or `webrtc`, `hls`, `mjpeg`, a comma list) forces it, go2rtc's
query. `/links.html?src=garden` lists every address of a stream with a copy
button.

## Across a slate (`always_available:`)

Measured on the real path (`apps/oxrtc/tests/always.rs`): go2rtc 1.9.15 serves a camera that FFmpeg publishes
(H.264 720p at 25 fps with A-law sound), oxrtc reads it with `quiet_ms: 2000`, and one FFmpeg reads oxrtc over
RTSP with `-xerror` while the camera is taken away twice for 8 s. The reader never reconnects and decodes every
picture; it is shown the camera, then the slate (1280x720, 10 pictures a second, with silent A-law beside it),
then the camera again at the first keyframe, twice. Presentation times only rise in the pictures and in the
sound, and the longest step is the 1.6 s of silence the source is given before it is called away (`quiet_ms`).
A viewer that arrives in the middle of an outage gets a picture at once: `GET /api/frame.mp4` answered 200 in
4 ms (the same request on a stream with no slate was not timed here). With the section absent the same run
freezes as before: no picture reaches the reader. `stream.mp4` is one file with one init segment: at the slate the stream's parameter sets are
the slate's, so the file ends there with "the stream's tracks changed" (measured, F24P4 owns the fix); RTSP,
whose parameter sets travel in band, goes on.

## Not served yet

go2rtc's MPEG-TS, AAC, FLV and Y4M over HTTP, RTMP, two-way audio, HomeKit and
the ONVIF server; MediaMTX's RTSP over UDP and multicast, RTSPS, SRT, RTMP and
WebRTC publishing, recording and playback. [PARITY.md](PARITY.md) names the
milestone of each.
