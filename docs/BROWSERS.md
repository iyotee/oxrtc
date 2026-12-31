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

**Talk** (the player's button, and `webrtc.html?media=video+audio+microphone`):
a browser opens a microphone only on a secure page. `http://localhost:<port>`
and `http://127.0.0.1:<port>` count; a LAN address over `http` does not, so
from another machine the server is reached over `https` (`api.tls_listen`, or a
TLS reverse proxy). The page says which of these it is. The microphone is asked
for with echo cancellation, noise suppression and automatic gain on, one
channel; noise suppression takes a steady tone for noise and fades it, which
matters for a test with a tone and not for speech.

## A maintenance slate over WebRTC and MSE (F24P3, headless Edge, 2026-12-27)

`scripts/slate_page_proof.mjs` against the real binary and a real camera (go2rtc 1.9.15
serving FFmpeg's test card at 640x360): the player's WebRTC session and its MSE socket
stay open across `POST /api/slate` and `DELETE /api/slate` (one offer, one socket from
the first picture to the last), the video's picture goes from the card (luma deviation
84 to 86) to a flat slate (22 over WebRTC, 12 over MSE) at the camera's own size and
back, and over WebRTC `currentTime` and the decoded-frame count rise under the slate. Not measured:
Firefox and Safari (F24P5), the gap between the last camera picture and the first slate
picture on the screen.

## The publish page, by browser (F11 WHIPW3, headless, 2026-12-28)

`/publish.html` (the browser as a camera, D106) was run in every browser this PC has, by
`crates/api/tests/browser/whip_coverage.mjs`: the page is the shipped one, served by a real oxrtc, and
its own `api/webrtc?dst=` exchange goes on to a real reference server (oxrtc's binary does not
take a WebRTC publisher yet: its ingest is WHIPE2's and not wired in `apps/oxrtc`), once to
MediaMTX 1.21.3 (which takes H.264, H.265, VP9, AV1, VP8 and every sound codec, so the codec rows
mean something) and once to go2rtc 1.9.15 (H.264 only). Each browser has fake devices and a
screen picker answered by its own flags. 18 checks a browser against MediaMTX, 16 against go2rtc
(the codec rows need a server that takes them all). The times to "publishing" (1 to 21 s) were
taken on a PC whose other lanes were compiling, MediaMTX alone gathering for 3.4 s: they are
not a bench.

| | Edge 159 (the reference) | Chromium 153 (Playwright's) | Firefox 159 (Playwright's) | Pixel 7 descriptor (Chromium 153) | iPhone 14 descriptor (Chromium 153) | WebKit |
|---|---|---|---|---|---|---|
| Sends (`getCapabilities`) | VP8, H.264 (4 profiles), AV1, VP9; Opus, G.722, PCMU, PCMA | the same, and H.265 | VP8, VP9, H.264 (2), AV1; the same sound | as Chromium | as Chromium | not run: not installed (see below) |
| Picks by default | H.264 | H.264 | H.264 (but see below) | H.264 | H.264 | - |
| `setCodecPreferences`, `setParameters`, `replaceTrack`, wake lock, `getDisplayMedia` | all five | all five | all five | all five | all five | - |
| Each codec pinned is the codec sent (MediaMTX) | H.264, VP9, AV1, VP8 | H.264, H.265, VP9, AV1, VP8 | H.264 (silent), VP9, AV1, VP8 | as Chromium | as Chromium | - |
| Bit rate cap (`setParameters maxBitrate`) | holds: 237 to 132 kbit/s (cap 150), 160 to 72 (go2rtc) | holds: 163 to 55, 262 to 121 | holds with VP8: 130 to 68; H.264 sends nothing | holds: 242 to 106 | holds: 247 to 98 | - |
| Audio only, video only, one producer at the server | both | both | both (video only on VP8) | both | both | - |
| Screen published (`getDisplayMedia`), with sound | 1280x720 H.264; the sound shared | the same | VP8 2364x1330; **no sound** (Firefox shares none) | 1082x610 | 1170x658 | - |
| Camera replaced by the screen with no new offer (`replaceTrack`) | yes, the RTP stream goes on | yes | yes | yes | yes | - |
| Size changed under the session (`applyConstraints`) | 640x480 to 320x240 sent as such | the same | not run: Firefox's fake camera keeps 640x480 | 320x240 | 320x240 | - |
| Mute picture: the stream keeps growing, the picture is black | yes (luma 0) | yes | yes | yes | yes | - |
| Stop then Start on the same page | one session, never two | the same | the same | the same | the same | - |
| Insecure origin, no device, permission refused, codec the browser cannot send | each said in plain words, Start off on the first | the same | the same | the same | the same | - |
| Script errors | none | none | none | none | none | - |

What the measurements changed in the page:

- **A browser that cannot choose the codec of a transceiver** (no `setCodecPreferences`: older
  Safari, older Firefox, an embedded WebView) used to be refused as soon as a codec was pinned and
  sent whatever its offer listed first otherwise. The page now puts the offer's own m-line in the
  order it wants (`OXWhip.reorderOffer`: H.264 first, packetization mode 1 before 0, VP9, AV1, VP8,
  each with its retransmission; a pinned codec keeps itself and its retransmission only) and a
  codec the offer does not list is the same refusal as before. Proven with the method deleted from
  `RTCRtpTransceiver.prototype` before the page runs: automatic sent H.264 and VP9 pinned sent VP9
  in Edge, Chromium and Firefox. The function is bounded (an SDP over 256 KB, 128 payload types in
  a section, a type that is not a number or an unknown pinned codec comes back unchanged) and
  never throws: `tests/browser/whip_parts.mjs` runs it on written cases and 20,000 generated
  offers, from `python3 -m unittest discover -s scripts/tests` (the CI `scripts` job).
- **Switching a source while publishing** (a camera for another, the screen for the camera)
  goes through `RTCRtpSender.replaceTrack`: no new offer, the same RTP stream, the encoder starts a
  new picture; the screen is asked for before the devices because Firefox and Safari spend the
  click on the first picker or prompt they show.
- **Mute picture / Mute sound** set `track.enabled`: the browser then sends black frames and silence
  and the stream never stalls (measured: the server's byte count kept growing with a black preview).
- **A phone that hides the tab** (capture paused, wake lock released): the page asks for the wake
  lock where it exists, dials again at once when the tab is shown again instead of waiting out its
  back-off, and takes a capture the phone ended again.
- **A browser that lists H.264 and sends no picture.** Playwright's Firefox has no OpenH264 plugin
  (Firefox downloads it on first use; its test profile does not), so its automatic choice, H.264,
  connects and sends sound only. The page says so ("This browser reports a picture but is not
  sending one ... choose VP8 or VP9"), and on MediaMTX, with VP8 pinned, Firefox publishes (30 fps
  480x360, 141 kbit/s). go2rtc takes H.264 only, so against go2rtc Firefox shows no picture here:
  three picture checks are reported as not judged, not as passed. oxrtc's ingest takes H.264
  and H.265 only until WHIPE5 (VP8, VP9, AV1 are listed in the page but answered "codecs not
  matched"), so a Firefox without OpenH264 cannot publish to oxrtc either: a real Firefox installs
  the plugin and does.
- **The self-test** (`Self-test of this browser` on the page, `selftest.js`) prints a block of
  JSON: the user agent, secure context, touch points, the capabilities above, the codecs sent
  with their profiles, the device counts and the page's state. It names no device (a label is a
  fingerprint) and sends nothing; Copy puts it on the clipboard, or selects it where the browser
  has none.

### Not run here: Safari, iOS, Android Chrome on a phone, WebKit

None of these is on this PC, and Playwright's WebKit build is not downloaded (a download the owner
has not agreed to). The Pixel 7 and iPhone 14 columns are Chromium 153 with those devices'
screen, touch points and user agent: they prove the layout, the touch events and the page's
logic on a narrow screen, not Safari's engine or Android's capture. What is read, not measured:
Safari sends H.264 (Constrained Baseline, level asymmetry allowed), needs the click that
starts publishing to be fresh when `getUserMedia` is called (the page asks for the screen,
then the devices, in the click handler), shares no screen sound, and pauses capture when the
page is hidden (the wake lock, and the dial-again on `visibilitychange`, are for that).

**Two minutes on a phone** (an owner with Android Chrome or an iPhone): open
`https://<server>/publish.html?dst=<stream>` on a page the phone calls secure (a TLS reverse
proxy, SECURITY.md, or `localhost` through a port forward); open "Self-test of this browser", press
Run and Copy, and send the text; press Start with the camera and microphone, wait for
`publishing`, read the codec and rate in the numbers, press Mute picture (the picture at a
viewer goes black, the rate stays), switch the front and back camera from the facing mode
(`replaceTrack`, the number of sessions stays one), lock the phone for ten seconds, unlock
it (the page comes back to `publishing`), press Stop. On an iPhone the sound of the screen
is not shared (read, not measured).
