# Changelog

The notes of each [published release](https://github.com/iyotee/oxrtc/releases),
newest first; the list of assets, which every release repeats, is left out.
Each release's archives are on its page. What has changed since the last one is
in the commit history and [docs/ROADMAP.md](docs/ROADMAP.md).

## [0.3.0](https://github.com/iyotee/oxrtc/releases/tag/v0.3.0) - 2026-11-30

oxrtc 0.3.0: the outputs of go2rtc beside WebRTC (MSE, MP4, Motion JPEG, HLS, Low-Latency HLS, DASH, the rest of its API), its own web interface, the sound of G.711 cameras without FFmpeg, H.265 to the browsers that take it, and cheaper, faster transcodes. Built and published by the release workflow on its tag.

### What changed for a user

- Latency won with lip sync on (W1c, D30). The sound may be dated up to 40 ms later than it arrived (`webrtc.sound_lag_ms`, 20 by default, inside ATSC IS-191's 45 ms), so the picture the browser holds for it is no later than MediaMTX's: glass to glass 70 ms against about 105 ms (MediaMTX) and 480 ms (go2rtc). `webrtc.lip_sync: false` (the live picture) stays an option; `webrtc.max_sound_late_ms` keeps its 400 ms.
- Native audio (W5, D37). The sound of a G.711 or L16 camera is turned into Opus, G.711 or G.722 in process (libopus 1.6.1 linked through a safe wrapper): an `#audio=` transcode of such a source starts no FFmpeg. `ffmpeg.native_audio` (on) turns it off.
- H.265 to the browsers that offer it (W7, D41). The camera's SPS is matched against each H.265 payload type of the offer (profile, tier, level); a browser that takes it gets the camera's own H.265 and no transcode starts, any other gets the stream's next source.
- The transcoder's cost and life (W4, D36). A transcode stops with its last viewer (`api.transcode_idle_grace_ms`, 0) and a camera after its grace (`api.idle_grace_ms`); FFmpeg runs with no console host on Windows; a webcam's transcode is told the camera's own rate and starts in 0.1 to 0.3 s; a viewer is not kept waiting for a sound its source declined. x264 gets two threads when no template says a count (D49).
- go2rtc's outputs and API (M5, F1 to F7): MSE and the other messages of `/api/ws` (`mse`, `hls`, `mjpeg`, `mp4`), `stream.mp4` and `frame.mp4`, `stream.mjpeg` and `frame.jpeg` with `width`, `height`, `rotate` and `cache`, HLS with MPEG-TS and fMP4 segments, Low-Latency HLS (parts of 100 ms) and an MPEG-DASH manifest; `/api/streams` `PUT`, `PATCH`, `POST` and `DELETE` (written into the file, comments kept, when `api.allow_config_write` holds), `/api/schemes`, `/api/streams.dot`, `/api/config`, `/api/log`, `/api/restart`, `/api/exit` and `/api/openapi.yaml`. `GET /api` answers go2rtc's API version with oxrtc's beside it (`1.9.15+oxrtc.0.3.0`, `oxrtc_version` the release), which Home Assistant's go2rtc client accepts; `api.reported_version: oxrtc` gives the release alone back. `api.origin: "*"` lets pages of other origins read the API and use a WHEP session (its `Location` exposed to them).
- A web interface of its own (F8, D50), embedded: the streams with each source's state and viewers, a player that picks WebRTC, MSE, HLS or MJPEG, add and edit a stream, the configuration, the log, the connections; behind the API's authentication, a page of another site may change nothing.
- Recovery and viewers: the fixes of the full bench's two rounds (a camera that does not answer TEARDOWN within a short wait is not waited for again, a webcam's first transcode told its rate rather than its connection's opening, a WebRTC answer's `Location` under a reverse proxy's path) and the defects found by fuzzing, each with its input kept as a seed.
- The documents: README, CONFIGURATION.md (every key), SOURCES.md, OUTPUTS.md, API.md, BROWSERS.md, SECURITY.md.

Measured (round 2 of the bench, 2026-11-24 to 2026-11-30, go2rtc 1.9.15 and MediaMTX 1.21.3, six repetitions A B B A, every transcode at the same bitrate): 343 rows, 130 won, 155 tied, 2 tied behind, 7 lost, 49 without verdict ([BENCHMARKS.md](docs/BENCHMARKS.md)). B05 and B06 (50 and 100 viewers) are stress rows outside that count; the real case is up to five viewers, each in a browser of its own (D29, D35).

### Known limits

7 rows of round 2 are lost (two cameras' recorder rate under MediaMTX, the browser's frames dropped on cameras whose keyframes arrive late, the memory of B03 and B07) and the XM cameras' keyframe stall shows as a freeze in oxrtc's tiles where go2rtc's longer buffer absorbs it (W8); with FFmpeg 6.1 and 7.1 a webcam's transcode keeps FFmpeg's own rate guess (the one-a-second webcam's first picture about 20 s); the browser measurements are Edge only, Safari untested. Not yet served: RTMP, SRT, WHIP, publishing, RTSP over UDP, recording of its own, hardware encoders. The test suite runs in CI with FFmpeg 6.1, 7.1 (x86-64 and arm64) and 8.0; this release's linux-arm64 binary has not yet run on a Raspberry Pi (0.2.0's runs on one inside openIVR); nothing is signed; the configuration and the API carry no stability promise before 1.0. See [ROADMAP.md](docs/ROADMAP.md).

## [0.2.0](https://github.com/iyotee/oxrtc/releases/tag/v0.2.0) - 2026-11-19

oxrtc 0.2.0: one stream per viewer, a choice between lip sync and the live picture, recovery after an outage, smoother viewers under load. The first release built and published by the release workflow on its tag.

### What changed for a user

- One MediaStream per WebRTC session (W1). Every media line of an answer names the session's one stream, as go2rtc and MediaMTX do, so a player that sets `video.srcObject = event.streams[0]` at each track shows the picture (with 0.1.x such a page had sound and no picture). The sound queued while ICE and DTLS connect is no longer sent in one burst.
- Lip sync by default, the live picture as an option (W1b). With one stream the browser holds the picture for the sound, as with go2rtc and MediaMTX. Two new keys: `webrtc.lip_sync: false` sends the picture with `playout-delay` 0, shown as soon as it is decoded (L01, glass to glass: 8 ms, against 110 ms for MediaMTX and 499 ms for go2rtc), the sound trailing it; `webrtc.max_sound_late_ms` (default 400, `0` sends all): the sound a stall kept back beyond it is not sent, so a camera that stalls and resumes does not make the browser hold the picture for the backlog.
- Recovery after an outage (W2). A source's silence is judged from its own cadence (four times the longest gap it has shown, at least 10 s, at most its stall timeout), and a source that dropped is asked again every 500 ms for two minutes while each attempt is refused at once; a camera that answers and refuses (an RTSP 461 past its session limit) is on the backoff instead. First new picture after a 10 s outage: 2.1 s, against 5.5 s (go2rtc) and 14.4 s (MediaMTX); after 60 s: 1.2 s; R02 after 20 s: 1.1 s.
- Viewers under load (W3). A keyframe request is left to the camera's own next keyframe when it is due within a second, or when the viewer asks again within 2 s of a replay; a keyframe that comes late makes the interval unknown and the request is answered from the cached group again. Many viewers of one camera (B04, B06) are no longer behind go2rtc and MediaMTX on frames dropped and freezes, at under a third of their CPU (B06: 21.6 % of a core against 75.4 % and 74.5 %); on a transcoded webcam with 50 viewers, 419 frames dropped per viewer against 588 before.
- The API closes a connection in two steps (D31): a refusal sent before a request's body arrived is still read by the client (on Windows, 32 refusals in 480 were lost to Python HTTP clients with 0.1.2, none now).
- Three defects found by fuzzing, fixed: the RTSP framer judged a first line together with the headers that came in the same read; a Digest parameter whose name holds a comma or a quote was read back as another name; a TURN allocation that failed still announced timers. None changed what was served.
- The log's local time comes from jiff (chrono, unmaintained, is gone from the dependency graph).

### Known limits

L01's latency with lip sync on is a tie with MediaMTX, not a win; B05 (many viewers on one browser) is still lost to MediaMTX, and B06's frames presented to go2rtc; the browser measurements are Edge only. The test suite runs in CI with FFmpeg 6.1, 7.1 (x86-64 and arm64) and 8.0; an FFmpeg older than 6.1 is not tested. The published linux-arm64 binary has not run on a Raspberry Pi yet; nothing is signed; the configuration and the API carry no stability promise before 1.0. See [ROADMAP.md](docs/ROADMAP.md).

## [0.1.2](https://github.com/iyotee/oxrtc/releases/tag/v0.1.2) - 2026-11-17

oxrtc 0.1.2: the rest of the fix of 0.1.1, found on the same installation the same morning.

### Fixed (R47)

- A consumer lets go of a source that was declined before it resolved. 0.1.1 only slowed the loop down: a viewer's route to the sound of a webcam with no microphone was given up for the first track list and still held the source for the whole viewing, so its sound transcode kept being run again. It is now let go, before the first track list and after it; the viewer goes on with the picture.
- A source that fails with no demand left is not retried through the idle grace; the next demand starts it at once.
- A decline is said once per source, at info, until the source delivers.

Checked on a real webcam through openIVR's stream layout, one RTSP reader for 90 s: the sound transcode ran 5 times with 3 warnings on 0.1.1, once with none on 0.1.2.

### Known limits

The Linux binaries have only been run under WSL1 (`-version`), nothing is signed, and the configuration and API carry no stability promise before 1.0. See [ROADMAP.md](docs/ROADMAP.md).

## [0.1.1](https://github.com/iyotee/oxrtc/releases/tag/v0.1.1) - 2026-11-17

oxrtc 0.1.1: one fix found on a real installation the day after openIVR switched from go2rtc to oxrtc.

### Fixed (R47)

- A source its input declines from the start is retried slowly. The sound of a webcam with no microphone was run again every 5 s for as long as a viewer watched it: two FFmpeg runs per camera, each declined by its input (a 415 or a 455). A client error of the input (an HTTP or RTSP 4XX) is now retried from 5 s doubling to 60 s while the source has delivered nothing since its demand began; a source that delivered keeps the fast backoff, so a camera back from an outage is noticed as quickly as before.
- FFmpeg's context addresses (`[rtsp @ 000001f97d146600]`) are left out of its error lines, so two runs of the same failure read the same and the retry warning is no longer said at every attempt.

### Known limits

No Linux binary has been run yet (built by cross-compilation, checked by reading the ELF headers), nothing is signed, and the configuration and API carry no stability promise before 1.0. See [ROADMAP.md](docs/ROADMAP.md).

## [0.1.0](https://github.com/iyotee/oxrtc/releases/tag/v0.1.0) - 2026-11-16

oxrtc 0.1.0, the first release: a Rust media gateway for IP cameras (RTSP in, WebRTC/WHEP and RTSP out), go2rtc-compatible at the edge, built to replace go2rtc in openIVR.

### Known limits

No Linux binary has been run yet (built by cross-compilation, checked by reading the ELF headers), nothing is signed, and the configuration and API carry no stability promise before 1.0. See [ROADMAP.md](docs/ROADMAP.md).
