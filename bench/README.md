# bench - the media-server benchmark harness

The harness behind [docs/BENCHMARKS.md](../docs/BENCHMARKS.md): synthetic cameras,
one adapter per contender, browser and RTSP clients, a process-tree sampler, an
interleaved runner and a report generator. Read the plan first; this file says
how to run it and what each piece does.

## Requirements

- Python 3.12 with `psutil` and `PyYAML` (standard library otherwise).
- FFmpeg and ffprobe - `OXRTC_FFMPEG` / `OXRTC_FFPROBE`, default the Chocolatey
  *real* binaries under `C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/`
  (not the shim: killing a shim leaves the real FFmpeg running).
- go2rtc - `OXRTC_GO2RTC` (default `../bench-bin/go2rtc-1.9.15/go2rtc.exe`, a copy of the 1.9.15 openIVR pins). It is the
  camera server in every run, and the first contender.
- Node.js and Playwright for the browser probe. Playwright is not installed by
  the bench: it is loaded from openIVR's frontend (`OXRTC_PLAYWRIGHT_FROM`,
  default `../openIVR/frontend/package.json`) and drives
  the installed Microsoft Edge (`channel: msedge`; `OXRTC_BROWSER_CHANNEL`).
- Contenders: `OXRTC_BIN` (oxrtc, default `target/release/oxrtc(.exe)`),
  `OXRTC_MEDIAMTX`, `OXRTC_RUST2RTC_GPL`. An absent binary is skipped and the
  skip is written into the session.

## Run

From the repository root:

```sh
python bench/run.py --scenarios B01 --servers go2rtc,oxrtc,mediamtx   # 6 repetitions, A B B A
python bench/report.py bench/results/<session> --out bench/results/<session>/report.md
```

`--scenarios all` runs every file in `scenarios/`; `--reps` (6) and `--order`
(`abba`, the contender order reversed every other repetition; `abab` keeps it)
set the repetitions; `--duration 20` shortens every scenario (smoke
runs only - never report a shortened run).

On a machine shared with other work (builds, test suites), a hook gives every run a
quiet machine (`quiet.py`): `OXRTC_BENCH_HOOK`, or the first line of
`bench/.bench-hook` (local, git-ignored), is a command run as `<hook> acquire <run>`
before each run - it returns once the machine is quiet - and `<hook> release <run>`
after it, whatever its outcome. With no hook, runs start at once; a hook that fails is
printed and the run goes on unlocked. Unit tests:

```sh
python -m unittest discover -s bench/tests
```

## Layout

| Path | What |
|---|---|
| `cams/media.py` | builds each camera profile's media once (cached in `bench/media/`, git-ignored): `testsrc2` with the 12-bit frame code, a flash and a beep each second, main **and** substream in one Matroska file, exactly 4096 frames so a loop does not break the code |
| `cams/publisher.py` | the camera server (a go2rtc of its own on free ports, distinct from the server under test) and ONE FFmpeg per camera pushing main + substream from one demuxer (`-c copy`, real-time, looping); `calibrate()` reads the emitter's clock off the camera server |
| `cams/speaker.py` and its parts (`speaker_config.py`, `_formats.py`, `_rtsp.py`, `_session.py`, `_capture.py`, `_wav.py`, `_video.py`, `_control.py`) | the **speaker camera** (F12D1, two-way audio): an asyncio RTSP server on 127.0.0.1, every port from the OS, that is an ONVIF Profile T camera - H.264 from a real FFmpeg (`-re -stream_loop -1 -c copy` to RTP, relayed interleaved or by UDP) and, to a client that sends `Require: www.onvif.org/ver20/backchannel`, an `a=sendonly` audio line; records every audio RTP packet (`perf_counter_ns` and wall clock arrival, sequence, timestamp, SSRC, marker, payload) to `capture.json` and one WAV per talk. See "The speaker camera" below |
| `speaker_analysis.py` | what to read off a capture: loss, duplicates and reordering, pacing error in ppm against the audio clock, RFC 3550 jitter, duration, start latency from a marked request, Goertzel tone level and SNR, tone-burst onsets, the arrival of the packet that holds an onset |
| `clients/rtsp_talk.py` | a blocking RTSP client that talks to a camera (backchannel, TCP and UDP, Basic and Digest): the fixture's client in its tests, and a command line (`python bench/clients/rtsp_talk.py <url> --seconds 5`) |
| `audio.py` | G.711, WAV files and tones in plain Python (the fixture decodes with it, the tests make sound with it) |
| `servers/*.py` | one adapter per contender: config generator, start, stop, health, WHEP/RTSP URLs, preload |
| `clients/whep_probe.mjs` | headless Edge viewers (one browser process per probe; a real scenario's group with `browsers: N` runs N probes at once, each with its own copy of the group's viewers, in tiles of `tile_px` at 16:9 on a 1920x1080 page): WHEP offer/answer, frame code read per presented frame (`requestVideoFrameCallback`), `getStats()` each second (picture and sound: jitter buffers, the sound's concealed, removed and inserted samples, each track's `estimatedPlayoutTimestamp`), first frame decomposed (answer, ICE, track, frame). `clients/browser.py` turns the readings of the run's second half into `lip_sync`: the sound and the picture held by the browser, what the browser adds to the picture's delay to wait for the sound (its target beyond what the network asks), and how far the sound is behind the picture (the picture's playout timestamp minus the sound's, by the server's own clocks); and `av_offset_ms`, the same lag that no server's dating can move: the probe hears the camera's beep through Web Audio (a `MediaStreamAudioSourceNode` on the received sound, onsets on the page's clock by `getOutputTimestamp`) and pairs each onset with the displayed frame whose code starts a second (the flash), within 400 ms. Its absolute value carries the measuring path's own latency (about 80 ms in headless Edge for every contender): compare it between contenders |
| `clients/stream_probe.mjs`, `stream_check.py` | one headless Edge whose player sets `video.srcObject = event.streams[0]` at EVERY track event, against each server (`python bench/stream_check.py --servers go2rtc,oxrtc,mediamtx`): passes when both track events name one stream and the `<video>` has a picture; also records the answer's `msid` lines, how long the browser held each presented picture (from its last packet to its display: the wait for the sound included) the browser's audio and video jitter buffers every 100 ms for 3 s, then every second (roadmap W1), how far the sound is behind the picture for the viewer and when the browser started to hold the picture for the sound (W1b: a browser synchronises only once it has a sender report of each track and then moves the picture a little each second, so the default 12 s shows no hold: `--seconds 60` or more does). `--camera-audio none` is a camera with no microphone, `--player own` the player that adds every track to a stream of its own; the header extensions the browser offered and the answer kept are recorded too (`offerExtmap`, the answer's `a=extmap` lines). `OXRTC_BENCH_LIP_SYNC=0` runs oxrtc with `webrtc.lip_sync: false`, for this probe and for `run.py` alike |
| `clients/framecode.js` | the probe's decoder - the JavaScript twin of `framecode.py`, checked against it by the tests |
| `clients/rtsp_reader.py` | ffprobe readers over TCP: the packets of the first video stream stamped with when they arrived, or the frames decoded (`frames: true`) |
| `clients/arrivals.py` | the arrival stamps of a reader's packets and the window of wall clock its rate is read in (see "How the measurements work") |
| `clients/preload.py` | holds a stream open: the server's preload API, or an RTSP reader where there is none |
| `scenarios/*.yaml` | one declarative file per scenario ID (format in `scenario.py`) |
| `sample.py` | process-tree CPU, RSS, private bytes, threads and handles every second; background load before each run |
| `run.py` | the interleaved runner; one raw JSON per run in `bench/results/<session>/` |
| `report.py` | raw JSON to markdown: per-run values, mean ± 95 % CI across runs, "no difference" when intervals overlap |
| `tables.py` | a real and a synthetic session to the published two-way tables (`--out-md`, `--out-csv`): one row per scenario x metric, one column per contender, the verdict, and the oxrtc mode the row's runs used (`oxrtc mode`: lip sync on, live, or 0.1.x's stream per track); the markdown opens with the scoreboard |
| `scoreboard.py` | a `results.csv` to its scoreboard (`python bench/scoreboard.py <results.csv>`): oxrtc's rows won, tied (oxrtc among the best), tied behind, lost and without verdict, for the rows D29 counts, for the stress rows apart (B05, B06: D35) and for all; then every lost and tied-behind row with the three values and the oxrtc mode |
| `slim.py` | a session's run files without their bulk, for the `raw/` folder of a published session (`python bench/slim.py <session> ... --out <dir>`): the samples, the server's configuration and the browser's dump left out, the figures kept, the oxrtc mode written in; a slim session gives the same tables (the 54 synthetic runs of 2026-11-17: 225.5 MB to 1.6 MB) |
| `work.py` | what a run's contender did beside what it cost: the oxrtc mode of a run; the frames it delivered (every viewer's pictures decoded and every recorder's count) and its CPU per delivered frame, the server split from its FFmpeg children; a camera's FFmpeg CPU per picture its viewer decoded; the tree's CPU and memory over the samples where its FFmpeg processes are at their most (every transcode running) |

## Scenarios

| ID | Status | What it measures |
|---|---|---|
| B01 | ready | 1 H.264 camera, 1 WebRTC viewer: tree CPU, RSS, first frame, latency |
| B02 | ready | 1 H.265 camera, a viewer through the H.264 transcode: transcode cost (Edge offers no H.265 in WebRTC) |
| B03 | ready | **reference**: 10 H.265 cameras (owner's profile, 100/7 fps, GOP 69) with substreams, 10 WebRTC through the H.264 transcode, 10 RTSP readers on the substreams, 10 preloads. `OXRTC_BENCH_RTSP_INPUT=<template>` runs oxrtc with that `ffmpeg.rtsp` input template (an experiment, M4 fix round 1: go2rtc's own, `-fflags nobuffer` first, against oxrtc's default, D11; also for B07); an acceptance run leaves it unset |
| B04 | ready | 25 cameras, 50 viewers: scaling |
| B05 | ready | 50 cameras, 100 viewers: scaling (client load is heavy, read the machine CPU) |
| B06 | ready | 1 camera, 50 viewers: fan-out cost |
| L01 | ready | glass-to-glass latency per frame, mean and P95; the sound held, the picture held for the sound and the sound behind the picture (W1b). The browser synchronises the picture with the sound for every contender (one stream each), oxrtc included unless `OXRTC_BENCH_LIP_SYNC=0`. `OXRTC_BENCH_SOUND_LAG_MS=<ms>` runs oxrtc with that `webrtc.sound_lag_ms` (W1c: the sweep that chose the default; `0` is the sound dated when it arrived); an acceptance run leaves it unset |
| L02 | ready | warm first frame: preload held, a new viewer 20 times, GOP 69 |
| L03 | ready | cold first frame: nothing held, 20 viewers with an 8 s gap |
| R01 | ready | camera down 10 s then 60 s: time from its return to the next frame. The outage stops the camera's publisher (its FFmpeg ends) while the camera server stays up: a reader's session goes silent without an error, and a new DESCRIBE is answered `404` until a new publisher comes back. The recovery is the first NEW picture (`run.recovery_ms`): every viewer decodes the frame code, and a picture whose code was already shown (a frozen keyframe a server replays when the frozen browser asks for one) is not the camera back. `OXRTC_BENCH_LOG_LEVEL=debug` runs oxrtc with that `log.level`, to read a run's timeline (a diagnosis, never an acceptance run) |
| R02 | ready | 10 cameras down together: reconnection storm |
| R03 | needs-linux | one viewer behind netem; skipped off Linux |
| RC1 | ready | **real cameras**: openIVR's layout on the owner's six cameras for 5 minutes - one WebRTC viewer, one RTSP reader (the recorder) and one hold per camera: frames delivered vs the source rate, freezes, CPU and RSS split server / FFmpeg children, transcoder count. `OXRTC_BENCH_NATIVE_AUDIO=0` runs oxrtc with `ffmpeg.native_audio: false` (W5: every sound transcode an FFmpeg, the "without" side of its measure; also for B07) |
| RC2 | ready | real cameras, warm first frame: the recorder's hold open, ten new viewers per camera in sequence. `OXRTC_BENCH_TRANSCODE_GRACE_MS=<ms>` runs oxrtc with that `api.transcode_idle_grace_ms` (an experiment, W4: how long a transcode outlives its viewer) |
| RC3 | ready | real cameras, cold first frame: nothing holding, five viewers per camera, twelve seconds apart |
| RC4 | ready | real cameras, fan-out: ten viewers on each camera at once for two minutes |
| RC5 | ready | **the real case** (the owner, 2026-11-19: two to five viewers, each on a device of its own): five browser processes started together, each showing openIVR's live grid - one 600 px tile per enabled camera, each a WHEP session on `camera_N` (the transcode with its sound) - while the recorder and its hold run as in RC1, for three minutes; RC1's rows per camera and over all, and B04 to B06's browser rows (first frame, frames presented, dropped, freezes per viewer). `OXRTC_BENCH_LIP_SYNC=0` is the live-mode session of the same rows (each mode against its peer, D30) |
| S01 | ready | 24 h soak: RSS, handles, threads, delivery |
| X01 | not-implemented | hostile clients: needs an attacker the bench does not have yet |

## The speaker camera

A camera that listens. A server that plays a file, a microphone or a synthetic voice "on a camera" sends audio to the camera's backchannel; this fixture is the camera, so that what arrives can be measured: when the first packet came, whether it came paced, whether the tone is still a tone.

```sh
python bench/cams/speaker.py --out bench/results/speaker   # prints {"event": "ready", "rtsp_port": ..., "control_port": ..., "url": ...}
python bench/clients/rtsp_talk.py rtsp://127.0.0.1:<port>/cam --seconds 5      # a talker of our own
python bench/speaker_analysis.py bench/results/speaker/capture.json --freq 1000 --expected-s 5
```

In a test: `SpeakerCamera(SpeakerConfig(formats="pcma,pcmu")).start()`, then `cam.url()`, `cam.capture.talks[0].packets`, `cam.mark("request")` (an event on both clocks: the request's time for a start latency), `cam.stop()`. The control port (HTTP, 127.0.0.1) answers `GET /status`, `GET /capture`, `POST /mark?label=`, `POST /flush`, `POST /reset`, `POST /stop`.

| Setting | What the camera does |
|---|---|
| `formats` | the backchannel line's payload types, comma separated: `pcma` (default), `pcmu`, `pcma16`, `pcmu16`, `l16`, `aac`, `opus`, `g726`; several on one line (`pcma,pcmu`): the client picks one |
| `backchannel` | `onvif` (the line to a client that asks), `always`, `ignore` (a camera with no speaker), `551` (answers 551 to the Require: go2rtc then dials again without it) |
| `user`, `password`, `auth` | Digest (with or without qop), Basic, or both challenges |
| `transports` | `tcp,udp`: interleaved and UDP (RTP and RTCP; sources are checked) |
| `setup_audio_status`, `single_backchannel` | 453 to the backchannel's SETUP, always or when one is already open (Dahua and Amcrest) |
| `profile` | `reolink`: A-law in 1024-byte packets, timestamp 0, marker on every packet, `a=ptime:128`; `profile_strict` drops what is off the profile |
| `stall_after_packets`, `stall_s` | stops reading the talk (TCP back-pressure) for `stall_s` or for ever |
| `close_after_packets`, `close_after_s`, `close_kind` | closes (FIN or RST) in the middle of a talk |
| `session_timeout_s`, `max_connections`, `max_talks` | the camera's own bounds |

Validity. go2rtc 1.9.15 as the client (`POST /api/streams?dst=cam&src=ffmpeg:<tone.wav>#audio=pcma#input=file`, its documented call, backchannel on by default) plays a tone on the fixture and the capture has the tone for the right duration; FFmpeg and ffprobe read the fixture's video as an ordinary RTSP camera (`bench/tests/test_speaker_go2rtc.py`, `test_speaker.py`). Clock. The arrival stamps are compared with a sender's own in a second process (`test_speaker_clock.py`: median and 95th percentile of arrival minus send, TCP and UDP) and with FFmpeg's `-re` pacing. Limits: over TCP several packets that arrive in one read share one stamp (`speaker_analysis.chunking` says how many); a talk is recorded in memory (1,000,000 packets at most); UDP is proven against the Python client only, go2rtc's client is TCP.

## How the measurements work

- **Frame code.** Square `b` of 12 (36 px each at the main stream's width,
  top left) is white when bit `b` of the frame number is set. The reader scales
  the square size by `video width / reference width`, so the substream and the
  browser's picture read the same code. Codes that do not follow their
  predecessor by 0-5 frames are rejected (garbage before a keyframe), unless
  the next two codes follow them: then the reader re-anchors (a freeze or a
  skip of more than 5 frames would otherwise reject the rest of the run).
- **Emitter clock.** Frame `n` leaves the camera server at `E0 + n x frame`.
  At publisher start a single-threaded FFmpeg reads the substream off the
  camera server; the smallest `arrival - n x frame` is taken as E0, minus one
  frame interval: FFmpeg's parser hands an access unit over only when the next
  one starts (measured: the uncorrected offset scaled with the frame interval,
  28 ms at 25 fps and 56 ms at 100/7 fps). Everything is modulo the code's wrap
  (4096 frames), so no unwrapping is needed.
- **Latency** of a presented frame = its wall time in the browser minus its
  emission. The browser clock (`performance.timeOrigin + now`) is checked
  against `Date.now()` at start and end (`clock_skew_ms`).
- **CPU** is the cumulative user+system time of the server's process tree
  (its FFmpeg children included), per second, as % of one core and of the
  machine. A child that lives less than one sampling interval is missed.
- **First frame** = from the WHEP POST to the first presented frame.
- **An RTSP reader's rate** (`clients/arrivals.py`, D61) is the packets of its
  first video stream that ARRIVED in a window of wall clock: ffprobe writes each
  packet as it reads it, the reader follows the file and stamps every packet with
  the monotonic time it saw it, and the window is the run's seconds, beginning 1 s
  after the first packet (what ffprobe read ahead while probing is written in one
  go and is no pace). `-count_packets` over `-read_intervals` counted a span of the
  packets' OWN timestamps, which a server that steps them back (MediaMTX's
  republished `camera_N_rec`, 0.79 s, 41-302 times a run) stretches over more wall
  clock: RC5's recorders read 14.5 a second of cameras that make 14.3. The run
  file keeps ffprobe's count (`count`), the window's (`count_window`),
  `per_s` (the window's) and the old figure (`per_s_stream_time`);
  `window_cut_short` says a read that ended before its window did.
- **How a row is judged** (D61). The mean of each run, then mean ± 95 % interval
  across runs; intervals that overlap, or sit less than a figure's resolution
  apart (0.01 points for a row in percent: `scoreboard.RESOLUTION_PCT`), are "no
  difference". L01's two lip-sync rows (the beep heard minus the flash seen, judged
  by its size; the picture held for the sound, lower is better) have a direction
  only in the default mode (lip sync on); in live mode (`webrtc.lip_sync: false`)
  oxrtc does not synchronise by design (D30) and they are information, with their
  figures published. B04 to B06 also show the viewers' latency, mean jitter buffer
  and PLI count as information rows (D35: no verdict).
- **Cycles** (L02, L03): each offer waits `spread_ms x frac(i x 0.618)` first
  (`clients/browser.py` `cycle_delays`), one GOP wide, the same sequence for
  every server. A cycle otherwise lasts first frame + hold + gap, so its length
  depends on the server and every offer lands at the same phase of the GOP:
  in phase A, go2rtc's L03 cycle was two GOPs to within 30 ms and its "cold
  start" read 515 ms flat, a keyframe always 400 ms away.
- **Reconnect** (R01, R02): a lost session is replaced as openIVR's live view
  does (`frontend/src/stores/streaming.ts`: failed or closed at once,
  disconnected after 5 s, retried after 1 s, 2 s, 4 s ... 30 s). MediaMTX
  closes its viewers' sessions when the source drops; go2rtc and oxrtc keep
  them, so for those two nothing changes.
- **Layout** (B07, `layout: openivr`): the streams openIVR's
  go2rtc_manager.py writes, copied in `servers/go2rtc.py` (`openivr_streams`)
  and held to openIVR's source by `tests/test_layout.py` when that repository
  sits next to this one. Every other scenario keeps the plain layout (one copy
  stream, one substream, one transcode stream per camera). An adapter that
  cannot configure a layout is skipped for that scenario, and the skip is in
  `session.json`. MediaMTX configures it with its own means (`servers/mediamtx.py`:
  the camera and its substream native on-demand sources, `camera_N_rec` and
  `camera_N` FFmpeg `runOnDemand` lines as for an RTSP camera of the real layout,
  the recorder's hold an RTSP reader): B07 has a MediaMTX column, in both modes.

## Real cameras (RC1-RC4)

`layout: real` runs on the owner's real cameras, with openIVR's exact streams
(`servers/go2rtc.py` `real_streams`: `camera_N_src`, `camera_N_rec`, `camera_N`;
no substream, his cameras have none). Nothing identifying is in the repository:

- **Source lines** are read at run time from openIVR's generated config
  (`OXRTC_OPENIVR_CONFIG`, default `../openIVR/config`: `go2rtc.yaml`, else
  `oxrtc.yaml`), by camera number (`cameras.ids` of the scenario). They live in
  memory; every text the run records goes through `real.scrub()`, which replaces
  each URL, address and credential by `<camera_N>`, and the run's JSON is checked
  for leaks before it is written.
- **Every camera answers before the first run.** A real scenario's first run used
  to pin the cameras that answered at that minute for the whole session, so a
  camera off the network (the ESP32, camera_12) was "unreachable" in every row of
  it. `run.py` now connects to every camera of the scenario before its first run,
  looks again at the silent ones every 5 s for `--camera-wait` seconds (180; 0
  looks once), and a camera still silent ends the session with an error naming it
  (exit code 2, no run made). `--accept-silent-cameras` measures the cameras that
  answer, knowingly, as before; a camera the owner disabled in openIVR is not
  waited for (it is "absent"). Set `OXRTC_OPENIVR_CONFIG` when the repository does
  not sit beside openIVR's.
- **One contender at a time**, as for every scenario; a run holds one session per
  camera (the server's own), `real.RealCamera.reachable()` is a single TCP
  connect, and a pause follows each run so the cameras release their connection.
  A camera that does not answer stays in the server's config and gets no client:
  its row says "unreachable". A camera the owner has since disabled or removed
  (in neither file) is left out and named in the run's `cameras_absent`.
  **A session keeps one set of cameras**: `run.py` hands the cameras of a real
  scenario's first run to every later run of it (`RealRun(pinned=...)`), so a
  camera the owner enables during the session is left out of it, and one he
  disables or removes ends the scenario there (the run is an error with
  `camera_set_changed`, `session.json` names why): on 2026-11-21 he disabled
  camera_5 and camera_11 and enabled camera_12 during an RC5 session, whose
  runs had measured three different sets and whose tables averaged them into
  one row. The cameras pinned are those that answered in the first run: one
  that did not is left out of the session, and a later run where a pinned one
  does not answer is an error (`cameras_unanswered`) and the session goes on -
  a camera that drops off the network and comes back (camera_12, the ESP32)
  would otherwise give one contender two cameras' viewers and another three on
  every row over all cameras (W6 review). When none of them answers, the run is an error and
  no server is started: it was this machine's network (its link dropped twice
  during the session of 2026-11-19, and two runs of an idle server had been
  tabulated as repetitions).
- **MediaMTX** gets the equivalent through its own means (`servers/mediamtx.py`
  `real_paths`): a native `source:` for RTSP cameras, FFmpeg `runOnDemand` for the
  HTTP(S) MJPEG webcams it cannot read (each picture dated when it arrives, as
  go2rtc and oxrtc date a webcam's: undated, FFmpeg stamped them 1/25 s apart, and
  until W6 its recorder read 25 pictures a second of camera_5's 30 and nothing of
  camera_4's one), for an RTSP camera's `camera_N_rec` (sound to Opus) and for the
  transcode; a webcam's `camera_N_rec` is its `camera_N_src` read back, with no
  FFmpeg, as go2rtc and oxrtc have it.
  Its start timeouts are 30 s (openIVR waits 30 s; its 10 s default is shorter
  than the owner's slowest webcam). Its hold of `camera_N_rec` is an RTSP reader.
- **Retries.** The recorder's reader and MediaMTX's hold dial again when a read
  ends with no picture (`retry` / `keep`), as a recorder does; a stream that
  starts late costs the time it was late.
- **Figures.** Frames delivered per second: the browser's `framesDecoded`
  (`decoded_fps`) and the presented-frame rate (`fps`); the source rate is what
  the recorder reads on `camera_N_rec`. A freeze is a gap above 1 s between two
  presented frames, or above 2.5 source intervals when a webcam sends fewer than
  2.5 pictures a second. CPU and RSS are split between the server process and its
  FFmpeg children (`sample.py`), FFmpeg processes are counted, and a child's CPU is
  attributed to the `camera_N` its command line names. No latency: real pictures
  carry no frame code (L01 on the synthetic rig measures it).
- **The work done** (W6), beside what it cost: the picture bitrate each viewer
  received (`video_kbps`, from `getStats()`: x264 told a fast webcam's rate
  encodes it at about 7 Mbit/s, told none at 2.9), the tracks each viewer and
  each recorder was given (`viewer_tracks`, `recorder_tracks`), the CPU per
  delivered frame (the server, its FFmpeg children, the tree: a contender that
  delivers fewer pictures is charged for what it delivered), a camera's FFmpeg
  CPU per picture its viewer decoded (a transcode that starts late is charged for
  the pictures it showed, not for the run's length), and the tree while every
  transcode runs (the samples where its FFmpeg processes are at their most). A
  CPU row of a webcam is read beside its bitrate row.
- **Equal bitrate** (the owner, 2026-11-24; docs/DECISIONS.md D29): every
  contender's H.264 transcode of a camera is held to the same rate,
  `bitrate.py`'s value for that camera (the real cameras by id, the synthetic
  ones by picture size and rate), each at least oxrtc's own mean at its
  defaults in round 1: go2rtc and oxrtc get go2rtc's `#bitrate=<R>k` on the
  transcode's line (both write `-b:v R -maxrate R -bufsize R` after the video
  codec), MediaMTX's FFmpeg the same three arguments. The run's JSON records
  the rates (`server.transcode_kbps`). `OXRTC_BENCH_BITRATE=defaults` imposes
  none, each server at its own defaults (an experiment; a session that judges
  a row leaves it unset). Imposed is not always met: in RC4 of round 2 go2rtc's transcode of the owner's 30-a-second webcam sent
  its viewers 24 kbit/s of the 1800 imposed in all six runs (x264 told 90000 pictures a second by FFmpeg's
  own guess), and its CPU row was read as a win. So a RUN whose viewers of a camera received less than
  80 % of what the transcode can be held to (the rate imposed, or the highest contender's median run when
  nobody reaches it), more than 125 % of the rate, or no bitrate at all, is left out of the verdict of that
  camera's two transcode rows (its FFmpeg children's CPU, and per picture), and the verdict says so
  (`oxrtc better [not at equal bitrate, 1800 kbit/s imposed, left out: go2rtc 2 of 6 runs (24 kbit/s)]`;
  `equal_bits.py`, M4 fix round 2 and its review, 2026-11-30); each run, not each contender's mean (go2rtc
  met the rate in four runs of RC1 and sent 24 kbit/s in two); oxrtc is held to the same rule (every run
  left out, the row has no verdict), and a camera nobody's transcode can fill (the ESP32, about 900 of 2400
  under all three) leaves nobody out.
- **Not for publication as is**: the per-run folders (configs, logs) name the
  cameras. Publish `bench/tables.py`'s output and `bench/slim.py`'s run files,
  never a run folder.

## Rules

- **Interleave.** Never "all of A, then all of B". The runner orders runs
  repetition-major with contenders interleaved inside each repetition.
- **Idle machine.** Real runs happen with the machine idle; the background
  load is recorded before every run and the machine CPU beside the server's
  during it. A difference that follows the background is not a result.
- **Six repetitions, A B B A**, for a session that judges a row against go2rtc
  or MediaMTX (`--reps 6 --order abba`, the runner's defaults; the owner,
  2026-11-20): judged on that session alone, never pooled with another. Three
  for oxrtc against itself (`--reps 3`: native audio against FFmpeg's sound, a
  build against the one before, a key on against off; 2026-11-21). Means with
  95 % confidence intervals; overlap means "no difference". One repetition gives
  no interval and no verdict.
- **Never a median.** Latency is reported as mean and P95.
- **Raw JSON is the result.** `bench/results/` is git-ignored; the markdown is
  regenerated from it, never edited. Record versions (the runner does).
- **Publish the rows where oxrtc loses.**
- **Never touch the owner's processes or ports.** Every port is free and
  random (1984, 8554, 8555, 7998-8000, 11984, 18554, 18555, 18998, 21984 and
  28554 are refused); every process is started from an argument vector and
  stopped through its own handle with its descendants, never by name. On
  Windows each child is put in a job object that kills its whole tree when the
  job closes - on `stop()`, or when the runner dies, however it dies
  (`tests/test_processes.py` kills a runner abruptly and checks its FFmpeg is
  gone). Without a job, `stop()` walks the tree from our pid with psutil, and
  only while that pid is still the process it started (same creation time).
- **Nothing identifying in tracked files or results**: no camera address, no
  password, no account name. ICE candidates are summarized (protocol, type,
  loopback or not) - the raw lines carry the machine's addresses. The oxrtc
  adapter's per-run API password is redacted from the recorded config (it
  is random, and still present in the run folder's `server/oxrtc.yaml` and in
  `clients/probe-job.json` as an HTTP Basic header). The
  servers' own logs (kept beside each run's JSON) can name the machine's
  interface addresses: `bench/results/` is git-ignored, and a run folder is
  never published as is - publish the generated report.

## Known limits

- The server under test's WebRTC port is bound on every interface (as openIVR
  deploys go2rtc): bound to 127.0.0.1 alone, ICE never completed with go2rtc
  1.9.15 and Edge 157. go2rtc's default public STUN server is disabled - it
  added 5 s to every WHEP answer.
- With the camera's PCMA track, go2rtc's B01 latency is 419 ms in phase A
  (217 ms in an early smoke run, about 30 ms without audio). The cause is
  established since 2026-11-17 (roadmap W1, DECISIONS D30): go2rtc sends
  G.711 to a WebRTC viewer in packets of 1024 samples (128 ms at 8 kHz: 929
  packets in 120 s, where oxrtc and MediaMTX pass the camera's 20 ms packets),
  the browser's audio buffer grows to hold them, and the browser holds the
  picture for the sound because both are one MediaStream. oxrtc 0.1.x read
  about 30 ms with the same tracks only because its answer named a stream per
  track, which left the browser's lip sync off for it alone. It is part of
  what a viewer sees, and is measured, not removed.
- The GPL rust2rtc adapter is written from the assumption that it is
  go2rtc-compatible and has never run; it says so in its module docstring and
  in every run's JSON (`tested_adapter`). oxrtc's has run every ready
  scenario (2026-11-14), MediaMTX's too, against v1.21.3 (2026-11-15).
- MediaMTX's transcode is an FFmpeg command line the bench writes
  (`servers/mediamtx.py`), not go2rtc's template: its B02/B03 figures measure
  that recipe, through one more RTSP hop.
- After a camera outage the publisher restarts its file at frame 0: latency is
  not computed across a fault (R01/R02 do not decode the code). A fault that
  would end after the measured window (a short `--duration`) is recorded as
  skipped in the run's `faults`, never played after the teardown.
- Off Windows there is no job object: a runner killed abruptly (SIGKILL)
  leaves its children running: find those whose command line names the run's
  folder or `bench/media/`, and stop them by pid, never by name.
