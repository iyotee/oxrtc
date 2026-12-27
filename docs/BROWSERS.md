# Codecs by browser

What a viewer gets depends on two things: the codecs of the camera (and of the
stream's other sources) and what the reader says it decodes. oxrtc never reads
a `User-Agent` to decide: a WebRTC offer lists the browser's codecs, an MSE
request carries the list its `MediaSource.isTypeSupported` accepted, and the
web interface's player detects what the browser has before it picks a mode.
From those, oxrtc gives each reader the **first source of the stream whose
codecs it takes** - the camera's own picture when it can, a transcode only
for a reader that cannot - and starts nothing for nothing.

Each line below says whether it was **measured** here (on the owner's PC:
Windows 11, RTX 4080, headless and headed Chromium browsers, headless
Firefox) or **read** from go2rtc's player and the browsers' documentation;
nothing was run on a Mac, an iPhone or a Chromecast.

## The camera's codec, through each output

| Camera sends | WebRTC | MSE (`/api/ws`) | MP4 over HTTP | HLS | RTSP | Motion JPEG, `frame.jpeg` |
|---|---|---|---|---|---|---|
| H.264 | as is | as is | as is | as is (MPEG-TS or fMP4) | as is | encoded by one shared FFmpeg |
| H.265 | as is to a browser whose offer takes the camera's profile, tier and level; else the stream's next source without H.265 (an `ffmpeg:#video=h264` source); a stream with no such source sends its H.265 anyway | the same rule, read from the list's `hvc1`/`hev1` strings | as is | as is | as is | encoded by one shared FFmpeg |
| Motion JPEG (a webcam) | needs an `ffmpeg:<stream>#video=h264` source | needs one too | needs one too | needs one too | as is (RTP/JPEG) | the camera's own pictures, untouched |
| AAC sound | needs an `ffmpeg:<stream>#audio=opus` source | as is | as is | as is | as is | - |
| G.711 (PCMA, PCMU) sound | as is when the browser offers that codec at the camera's rate; else `ffmpeg:<stream>#audio=opus`, made inside oxrtc with no FFmpeg | as FLAC, packed by oxrtc | as FLAC with `mp4=flac` | as FLAC with `mp4=flac` (fMP4) | as is | - |
| L16 (PCM) sound | `ffmpeg:<stream>#audio=opus`, made inside oxrtc | as FLAC | as FLAC with `mp4=flac` | as FLAC with `mp4=flac` | as is | - |
| Opus sound | as is | as is | with `mp4=all` | with `mp4=all` (fMP4) | as is | - |

The usual stream for browsers is therefore the camera, an H.264 transcode and
an Opus one ([SOURCES.md](SOURCES.md), "Several sources, one stream"): a
browser that decodes the camera's H.265 gets it with no FFmpeg running.

## By browser

| Browser | WebRTC | MSE | MP4 (`<video src>`) | HLS | MJPEG | Checked |
|---|---|---|---|---|---|---|
| Chrome 136 and later, desktop | H.264, H.265 (Main and Main 10 up to level 6.0), Opus, G.711 | H.264, H.265 where the GPU decodes it, AAC, Opus, FLAC | H.264, H.265, AAC, FLAC, Opus | over MSE: hls.js, or the web player's own reader | yes | WebRTC measured (Chrome 157: H.265 from libx265 720p and an XM camera at 2304x1296, no FFmpeg started); the rest read |
| Edge, desktop | H.264 only (Edge 157 and 158 offer no H.265 for WebRTC, headed or headless: an H.265 camera is sent its H.264 transcode, D57), Opus, G.711 | H.264, H.265 (`hvc1`, `hev1` listed on this PC), AAC, Opus, FLAC | H.264, AAC, FLAC: 4.0 s played in 4.0 s | Edge's own HLS plays nothing (`DEMUXER_ERROR_COULD_NOT_PARSE`, go2rtc's too); hls.js 1.7.4 plays fMP4 and MPEG-TS, 0.3 s behind the camera; dash.js 5.3.0 plays DASH | yes | measured, Edge 157 and 158 headless, go2rtc's player and the web player |
| Firefox, desktop | H.264, Opus, G.711 | H.264, AAC, Opus, FLAC (no H.265: the transcode) | H.264, AAC | over MSE: hls.js, or the web player's own reader | yes | measured, Firefox 159 headless, a 720p or 1080p H.264 camera, single runs (2026-12-08): WebRTC (first picture 0.16 s, 27 ms behind the camera); go2rtc's player over MSE with FLAC (made from A-law), Opus and AAC sound, and no picture for H.265 (nor from go2rtc); `stream.mp4` with AAC (first picture 3.8 s, 2.9 s behind, the same through go2rtc); hls.js 1.7.4 on fMP4 (3.2 s behind where Edge is 0.5 s; first picture in 3.4 s and in 11.4 s in two runs; go2rtc's fMP4 showed no picture) and on MPEG-TS (2.2 s and 1.7 s behind; go2rtc's showed none); dash.js 5.3.0 on DASH; Motion JPEG. A sound track was there wherever the camera had one; Firefox reports no decoded byte count, so the sound itself was not measured |
| Chrome, Android | as Chrome desktop | as Chrome desktop | as Chrome desktop | over MSE: hls.js, or the web player's own reader | yes | read |
| Safari 17.1 and later (macOS, iPadOS, iOS) | H.264, Opus, G.711; H.265 from Safari 18 | `ManagedMediaSource`: H.264, H.265, AAC, FLAC (go2rtc's player drops `opus` for Safari) | no: Safari plays no endless MP4 (`frame.mp4`, with its length, shows) | native HLS: MPEG-TS and fMP4 | yes | read, not run |
| Safari on iPhone before iOS 17.1 | H.264, Opus, G.711 | none | no | native HLS | yes | read, not run |
| Home Assistant (core `go2rtc` integration) | the dashboard's browser, as its row above, the offer relayed by Home Assistant over `/api/ws` | - | - | - | stills from `frame.jpeg` | measured with its client library `go2rtc-client` 0.4.0: H.264 and Opus, 146 pictures and 256 sound packets in 5 s; Home Assistant 2026.11.3 itself run with its frontend in headless Edge 158 (COMPATIBILITY's "Home Assistant and its cards"): an H.264 camera plays over WebRTC with its sound, an H.265 camera's picture plays over WebRTC through the H.264 transcode oxrtc makes for Edge, which offers no H.265 (D57: 1280x720, 25 pictures a second, in 2.7 to 3.4 s; go2rtc 1.9.15 gives the sound only, and the picture comes from Home Assistant's own HLS in 11.3 s) |

Two limits of browsers, the same in front of go2rtc:

- **MSE and long groups of pictures.** go2rtc's player keeps 5 s of MSE buffer
  and trims it at each append; a camera whose keyframes are more than 5 s
  apart does not play in its `mse` mode, from either server (measured). It
  plays over WebRTC, which the player tries first. oxrtc's own player trims
  only what is more than 30 s behind the playhead, down to 15 s, so a 6 s
  group is not cut (read from its code, not measured with such a camera).
- **H.265 over WebRTC** needs a browser that offers it at the camera's level;
  a camera above it (or Main 10 to a Main-only browser) gets the stream's H.264
  source, which is why the H.264 transcode stays in the stream. go2rtc sends
  every H.265 it has and starts the transcode beside it; MediaMTX checks no
  level.

## The web interface's player

`/stream.html?src=<name>` tries WebRTC, then MSE (`MediaSource` or
`ManagedMediaSource`, with the codecs it accepts), then HLS (where MSE exists,
its own small reader of the fMP4 playlist, `/ui/hls.js` - whole segments, no
Low-Latency parts, so a segment or more behind the camera, not measured,
where hls.js is 0.3 s; where
only HLS exists, the browser's own), then MJPEG, each until
its first picture, and shows the mode it plays; `mode=` forces one. Measured in
headless Edge on the release build: each mode forced and advancing, the
fall-back as features are taken away, a phone's width in dark mode.

## A maintenance slate over WebRTC and MSE (F24P3, headless Edge, 2026-12-27)

`scripts/slate_page_proof.mjs` against the real binary and a real camera (go2rtc 1.9.15
serving FFmpeg's test card at 640x360): the player's WebRTC session and its MSE socket
stay open across `POST /api/slate` and `DELETE /api/slate` (one offer, one socket from
the first picture to the last), the video's picture goes from the card (luma deviation
84 to 86) to a flat slate (22 over WebRTC, 12 over MSE) at the camera's own size and
back, and over WebRTC `currentTime` and the decoded-frame count rise under the slate. Not measured:
Firefox and Safari (F24P5), the gap between the last camera picture and the first slate
picture on the screen.
