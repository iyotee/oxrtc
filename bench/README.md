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
  the bench: it is loaded from the `package.json` that
  `OXRTC_PLAYWRIGHT_FROM` names (set it: the default is a folder of the
  author's machine) and drives the installed Microsoft Edge
  (`channel: msedge`; `OXRTC_BROWSER_CHANNEL`).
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
runs only - never report a shortened run). `--first-rep N --last-rep M` runs a
block of the repetitions in the order the whole session would have run them (a
long session in blocks that each take the machine once; the blocks of one
`--session` are read as one), and `--stop-after-errors N` ends a session after
N runs in a row that are errors, so a broken set-up does not hold the machine.

On a machine shared with other work (builds, test suites), a hook gives every run a
quiet machine (`quiet.py`): `OXRTC_BENCH_HOOK`, or the first line of
`bench/.bench-hook` (local, git-ignored), is a command run as `<hook> acquire <run>`
before each run - it returns once the machine is quiet - and `<hook> release <run>`
after it, whatever its outcome. With no hook, runs start at once; a hook that fails is
printed and the run goes on unlocked - the run file keeps the machine's CPU just before it
(`background.machine_cpu_pct`) and the tables give no figure for a run that began at 90 %
or more (`work.SATURATED_PCT`, D61 rule 9). Unit tests:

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
| `cams/ingest.py` | cameras that publish INTO the server under test (`ingest:`): one FFmpeg a camera, the same demuxer feeding the camera server (the emitter's clock) and, `-c copy`, each of the camera's publications; started once the server is healthy, started again when it ends (counted), stopped by its own handle |
| `mpeg/clips.py` | the MPEG clips of F30 MPG1: MPEG-4 Visual (with and without B-VOPs), MPEG-2 (progressive, interlaced, 4:2:2) and MPEG-1 video with the frame code, MP2, MP3 (CBR and VBR, 22.05/44.1/48 kHz), AC-3, E-AC-3 (stereo and 5.1) and AAC with the 1 kHz beep, each encoded bit-exact by FFmpeg straight to its elementary stream (a Matroska encode would move the MPEG-4 VOL out of the stream), remuxed to `.mkv`, with `<name>.oracle.json` (ffprobe's stream and every frame's type, key flag, size and timestamps) and, with `--check`, the code or the beep read back after decoding; `klv_async.ts` and `klv_sync.ts` for KLV (`python bench/mpeg/clips.py --check`; output in `bench/media/mpeg/`, git-ignored) |
| `cams/klv_ts.py` | a SMPTE ST 336 / ST 0601 KLV track written from the specifications, no FFmpeg: UAS local-set packets (time stamp, heading, latitude, the ST 0601 checksum), a scanner for whole packets, and an MPEG-TS holding one KLV stream (private data with the `KLVA` registration, or the synchronous metadata form of ST 1402) |
| `mpeg/matrix.py`, `stack.py`, `probes.py`, `browser.py`, `rtsp_tap.py`, `fixtures.py`, `docs.py`, `eac3_refusal.py`, `clients/codec_probe.mjs` | the measurement of F30 MPG1 (`python bench/mpeg/matrix.py [--only clip,..] [--support]`, then `fixtures.py` and `docs.py --update docs/COMPATIBILITY.md`): per clip an FFmpeg camera into MediaMTX 1.21.3 (the camera server; AC-3 and KLV as an MPEG-TS push, E-AC-3 refused by FFmpeg's TS muxer: `eac3_refusal.py`), go2rtc 1.9.15 relaying it, the RTSP answer and 2 s of RTP of each, every other output read by ffprobe, and headless Edge on WebRTC, MSE, hls.js and `stream.mp4` per server; the browser's own codec table with `--support`. Results go to `mpg1-work/results/`, the fixtures to `crates/depacketize/tests/data/mpeg/`, the tables to COMPATIBILITY.md |
| `audio_refs/` | the telephony and PCM measurements of F30 AUD1 (`python bench/audio_refs/run.py`, `flac.py`): a deterministic two-second signal (`signal.py`: a quiet bed and a 1 kHz beep each second), FFmpeg standing in for a camera in G.722, G.726 (both packings, 16-40 kbit/s), G.711, L16, L24, 16-bit little-endian and 8-bit PCM at 8, 16, 44.1 and 48 kHz mono and stereo, Speex, AMR-NB and Vorbis; the camera's own RTP from its first sample, then go2rtc 1.9.15 and MediaMTX 1.21.3 as camera servers, each read by `rtsp_tap.py` (DESCRIBE and a window of RTP, compared with the camera's: same bytes, byte-swapped, repacketised), by FFmpeg, by their other outputs (`formats.py`: MP4, MSE, HLS, FLV, TS, RTMP) and by headless Edge (`listen_probe.mjs`: negotiated codec, decoder statistics, beep onsets; MediaMTX is also offered the `L16` lines Edge does not offer by itself); the corpora, sources and `results.json` are in `crates/depacketize/tests/data/audio/` |
| `whip_keys.py`, `whip_run.py`, `cams/whip_capture.py`, `clients/whip_publisher.mjs`, `clients/mtx_forward.py`, `tests/test_mtx_forward.py`, `whip_hooks.js`, `whip_browser.py` | cameras that a BROWSER publishes by WHIP (PW1-PW4): the keys `client`, `codec`, `bitrate_kbps`, `fault` of an `ingest:` group with `protocol: whip`; the fake camera and microphone files a headless Edge shows (the camera's own picture and its beep, decoded to Y4M: 5.7 GB, cached in `bench/media/`); the Edge that holds the group's publishers and the three files it talks to the run through; what it measured and the emitter's clock read off its own screen; the run's start and finish of it (see "Browser publishers (WHIP)") |
| `ingest_keys.py`, `ingest_run.py`, `ingest_rows.py` | the keys `ingest`, `rtmp`, `flv`, `push` and their bounds; a run's publishers, the wait for each publication at the server's output and its RTMP and HTTP-FLV readers; their rows in the tables (see "Publication and RTMP") |
| `pull_keys.py`, `pull_run.py`, `cams/mtx_server.py` | the keys `camera_source` (`rtsp`, default, `whep`, `ws`) `upstream` (`go2rtc`, `mediamtx`) and `upstream_tcp` (the camera server's WebRTC takes TCP only) of a scenario whose cameras the contenders PULL over WebRTC instead of reading their RTSP (WR01-WR08; PLAN-F29-WEBRTCSRC.md, D113): go2rtc and oxrtc read `webrtc:http://.../api/webrtc?src=<camera>` (or `/<path>/whep` of a MediaMTX camera server, or `webrtc:ws://.../api/ws?src=` for the WebSocket dialect), MediaMTX `whep://...`, and has no WebSocket dialect (its run is left out and the session says why: measured, its configuration refuses a `ws://` source). The camera server is a go2rtc or a MediaMTX (`cams/mtx_server.py`, the same role: the same FFmpeg publications, both upstreams reported apart) whose WebRTC listener is on the PC's LAN address (`common.lan_address`, `OXRTC_BENCH_LAN_ADDRESS`; go2rtc 1.9.15's client does not connect over a loopback candidate) with no STUN, while its API, its signalling and its RTSP stay on 127.0.0.1; the run's `pull` record names the network with its last octet stripped. oxrtc has no run until its binary lists `webrtc` in `/api/schemes`. The `ZPULL_SMOKE*` scenarios prove each path (`smoke_only`, 20 s, never reported) |
| `pull_rows.py`, `fault_keys.py`, `scenarios/WR*.yaml`, `tests/test_pull_scenarios.py` | the pulled-camera scenarios WR01-WR08 (F29 WQ2: WR01/WR01M cold first frame decomposed, WR02S/WR02/WR02L cost of 1, 4 and 16 pulls, WR03 one pull and twenty viewers, WR04 and WR04H loss at 1 and 5 percent (`impair`, below), WR05 the upstream cut, WR06 go2rtc's WebSocket dialect, WR07/WR07M a TCP-only upstream (`upstream_tcp`), WR08 24 h soak with an upstream restart every 10 minutes), the fault keys `target: upstream` (the camera server is stopped with its cameras and started again on the same ports) and `every_s` + `times` (a repeated fault, expanded at load), the first frame's steps (`answer_ms`, `ice_connected_ms`, `track_ms`, `after_track_ms` of `report.run_metrics`) and their rows |
| `clients/udp_impair.py`, `clients/impair_model.py`, `clients/impair_count.py`, `clients/impair_signal.py`, `clients/impair_proof.py`, `tests/test_udp_impair.py` | the UDP impairment relay (F29 WQ3; Windows has no netem) of the scenario key `impair: {loss, burst, duplicate, reorder, reorder_ms, delay_ms, jitter_ms, rate_kbps, seed, directions}` (WR04, WR04H; `whep` only, the WebSocket signalling is not proxied). `impair_model.Link` decides each datagram from a seeded generator (uniform or Gilbert-Elliott burst loss, duplication, reordering, delay with jitter, a rate limit, a 1000-packet buffer that drops beyond it); `udp_impair.Relay` is one session a pair on real sockets, both ways (ICE, DTLS, RTP and RTCP all cross it: loss hits the repairs too), counting every datagram by kind and every drop by kind, direction and SSRC (`stats()`, the `impair` record of the run) and writing one JSON line a drop to `impair/drops.jsonl` of the run; `impair_signal.Proxy` forwards a camera server's WHEP route, replaces the offer's candidates by the relay's (the camera server is never told where the puller is) and the answer's by ONE on a fresh relay session (TCP and other candidates dropped, so no contender goes round the relay). `pull_run.finish` makes a run whose media never crossed the relay an error (it met no loss), and records each session's target with its last octet stripped. A test tool, not shipped: per-run sessions capped at 64, idle ones closed after 30 s, a target that is one of the relay's own ports refused. Standalone: `python bench/clients/udp_impair.py serve --upstream 127.0.0.1:1984 --loss 0.05` |
| `shim_keys.py`, `shim_rows.py`, `families/shim_library.py`, `families/shim_leak.py`, `clients/shim_library.py`, `clients/make_offer.mjs`, `tests/test_shim.py` | the key `shim: {protocol: rtsptoweb\|rtsptowebrtc}` (HA02, HA02W, HA02L, HA02K; PLAN-N-HASS.md HASRIG3): the contender starts with NO stream and each viewer makes its own through the RTSPtoWeb shim from the camera's RTSP address, as Home Assistant's older integration does. A WebRTC viewer (`whep_probe.mjs`, the spec `shim_keys.spec`) replays the library's requests (`GET /streams`, add or edit, the offer as the form field `data`, or the older server's one `POST /stream` with `url` and `sdp64`) and records `shim_setup_ms` and `offer_ms` beside the first frame; the family `shim_library` runs the real `rtsp-to-webrtc` 0.6.1 client (`OXRTC_SHIM_PYTHON` names the python of a venv with it: `python -m venv V && V/Scripts/python -m pip install rtsp-to-webrtc==0.6.1`) for 50 offers and the management path, with an offer a headless browser made (`make_offer.mjs`); the family `shim_leak` (oxrtc only: `unsupported` says why for go2rtc) fills the registry to its cap, runs 1000 add and delete cycles reading the tree's RSS and handles, and waits for an ephemeral stream's idle removal. The oxrtc adapter takes `options: {rtsp_to_web_max, rtsp_to_web_idle_s}`; the binary is asked, from its OpenAPI description, whether it has `/stream/{id}/add` and `/stream` (`rtsptoweb-shim`, `rtsptowebrtc-shim`). go2rtc 1.9.15 has no `POST /stream` (HA02W), MediaMTX 1.21.3 no shim: their runs are not made and the session says why |
| `hass_keys.py`, `hass_run.py`, `tests/test_hass.py` | the layout `hass` and its key `hass: {protocol: current\|legacy, mode: webrtc\|mjpeg\|hls\|snapshot}` (HA01, HA01C, HA03, HA03M, HA03H, HA03S; PLAN-N-HASS.md HASRIG2): the camera is `camera.cam1` of a stand-in Home Assistant (`crates/hass/examples/fake_ha.rs`, built once with `cargo build --release --examples -p oxrtc-hass --features fake` through `lane-run.sh`; `OXRTC_FAKE_HA` names the binary), started ONE PER CONTENDER AND RUN with its own token and stopped with the run, in front of the camera server as its WHEP provider (`--provider <camera server> --stream <name>`; `--legacy` for go2rtc's protocol). Each contender's stream is a `hass://127.0.0.1:<stand-in>?entity_id=camera.cam1&token=...` source (oxrtc adds `#mode=`); the camera server's WebRTC listener is on the LAN address as in a pulled scenario. go2rtc reads only the legacy protocol and no other mode, MediaMTX has no Home Assistant source: their runs are not made and the session says why. A scenario is skipped, with the step it waits for, while the stand-in of the tree has no `--provider` (HASAPI3), `--legacy` (HASAPI4) or HTTP views (HASAPI5) - read in its source, so it runs by itself once they are merged; oxrtc's own binary is asked whether `/api/schemes` lists `hass`. The run records `hass` (protocol, mode, provider, what the stand-in emulates), never the token or an address |
| `talk_keys.py`, `talk_rows.py`, `families/talk_common.py`, `talk_play.py`, `talk_mic.py`, `talk_viewers.py`, `talk_hostile.py`, `clients/mic_bench.mjs`, `tests/test_talk.py` | the two-way audio scenarios TW01 to TW04 (F12D3) and their keys `talk:` and `mic:`: family kinds `talk_play`, `talk_mic`, `talk_viewers`, `talk_hostile`, each with its own cameras (`OWN_CAMERAS`: the speaker camera fixture, no camera server and no publisher) and its own server starts. See "Two-way audio (TW01-TW04)" |
| `onvif_keys.py`, `onvif_run.py`, `onvif_rows.py`, `families/onvif_source.py`, `onvif_device.py`, `onvif_discovery.py`, `cams/onvif_camera.py`, `onvif_soap.py`, `onvif_wsd.py`, `clients/onvif_client.py`, `onvif_probe.py`, `zeep_gate.py`, `tests/test_onvif.py`, `tests/test_onvif_fixture.py` | the ONVIF scenarios OV01 (an `onvif://` source), OV02 (the server as a device under SOAP load, with a correctness gate) and OV03 (WS-Discovery) and their key `onvif:` (PLAN-F18-ONVIF.md OVD3): family kinds `onvif_source`, `onvif_device`, `onvif_discovery`, a server started once a size. `cams/onvif_camera.py` is the fixture camera (an asyncio SOAP device on a thread of its own: Device, Media and Media2, WS-Security digest, HTTP Digest and Basic, the quirks of real cameras as switches, a GetStreamUri that points at the camera server's RTSP stream through a relay that a `restart()` moves, and the calls it counts on `/__bench/stats`); `cams/onvif_wsd.py` answers WS-Discovery Probes for N devices on ONE interface (the Hyper-V one: nothing of this bench is probed on the LAN; `OXRTC_ONVIF_IFACE` names another). `clients/onvif_client.py` is the SOAP load client (1, 16, 128 in flight; GetProfiles, GetStreamUri, GetSnapshotUri, GetDeviceInformation; a latency histogram; errors by kind; a correctness gate that counts a made-up address for an unknown token, a Media2 request answered with the Media1 body, and every sampled answer that onvif-zeep-async 4.3.0's deserializer refuses: `OXRTC_ZEEP_PYTHON` names the interpreter that has it, `OXRTC_MEDIA2_WSDL` a local Media2 WSDL; a gate that did not run says so). MediaMTX has no ONVIF: its cells read "unsupported by the reference". oxrtc's binary is asked what it serves (`/api/schemes` lists `onvif`, the OpenAPI description has `/onvif/` and `/api/onvif`), and its discovery runs only in a tree that has the `wsd` interface key, so that no run can probe a LAN |
| `always_keys.py`, `always_run.py`, `always_metrics.py`, `always_rows.py`, `cams/slate_media.py` | the key `always:` of a scenario (AA01-AA05, PLAN-F24-ALWAYS.md F24B1) and what a run does with it: MediaMTX is given `alwaysAvailable: yes` on the camera's path (a static source, on demand off, `alwaysAvailableTracks` derived from the camera's profile - it refuses a source whose tracks differ - or, with `file: grey`, `alwaysAvailableFile`: a mid-grey progressive MP4 made by FFmpeg in the camera's shape, `cams/slate_media.py`, for a camera with AAC, Opus or no sound: MediaMTX refuses G.711 in a file), oxrtc the `always_available:` section (`streams`, a mid-grey `background`, every other default; `OXRTC_BENCH_ALWAYS_AVAILABLE=0` leaves it out, `OXRTC_BENCH_ALWAYS_AFTER_MS` / `_CONNECT_MS` are F24B5's sweep), go2rtc nothing (its viewers keep the last picture, frozen: that is its row). The WHEP probe reads each presented picture as `camera` (the twelve code squares black or white), `slate` (all twelve the same mid-grey) or `dark` (all near black: MediaMTX's own default slate reads 2 on all twelve, measured on its embedded `offline_h264.mp4`) or `other` (`framecode.classify_rgba`, and its twin in `clients/framecode.js` that `tests/test_framecode.py` holds to it), counts the sessions a viewer loses and its decoder errors, and the run's record gains, per outage and per viewer: `slate_first_ms`, `back_ms`, `slate_pictures`, `freeze_max_ms`, `decoder_errors`, `connection_resets`; an RTSP reader's packets are read the same way (`packets_across`, `gap_max_ms`, `ended`). `report.py` and `tables.py` print them (`always_rows.py`). AA01-AA05 are `not-implemented` until their features land (F24B2, F24B3 flip them); `ingest: [{protocol: rtsp}]` beside `always:` makes the camera publish into the server under test (AA05: a stream with no source, MediaMTX a path with no source and `alwaysAvailable`); across each outage also the pictures shown twice and the lip sync in the 5 s after the return (AA04) |
| `web_video/` | the VP8, VP9 and AV1 measurements of F30 WEB1 (no scenario, no oxrtc: what the two references do, kept as fixtures). `clips.py` makes the clips (FFmpeg 8.0.1: libvpx realtime with and without `-error-resilient`, libvpx-vp9 profile 0 and profile 2 10-bit, a resolution switch, two temporal layers, libaom `-cpu-used 8` with a 2 s GOP, and the three again with one key frame in 10 s) with the 12-bit frame code; `refs.py` starts a go2rtc 1.9.15 or MediaMTX 1.21.3 on free ports and publishes a clip into it over RTSP TCP (`-strict experimental` is required for FFmpeg to packetize VP9 and AV1); `rtsp_capture.py` and `capture_ffmpeg.py` record the DESCRIBE, SETUP, PLAY answers, ffprobe's track list and 2 s of RTP as JSON (`crates/depacketize/tests/data/web_video/<source>__<clip>.json`: the references' and FFmpeg's own muxer's); `measure_web.py` + `edge_whep.mjs` run headless Edge through WHEP (`--join-delay` joins late, `--transcode` is go2rtc's documented `ffmpeg:cam#video=h264` row) and save Edge's offers, the answers and the pictures read back through the frame code; `measure_media.py` asks for HLS (playlists, CODECS, init segment boxes through `mp4_boxes.py`), MSE, `stream.mp4`, snapshots and the recorder; `rtp_from_es.py` (WEB3) makes FFmpeg's RTP of every elementary stream of the corpus (`rtp/<clip>.rtp`); `analyze_corpus.py` states what each packetizer does. `python -m unittest bench.tests.test_web_video`. Needs `OXRTC_MEDIAMTX` and `OXRTC_GO2RTC`; the corpus README is `crates/depacketize/tests/data/web_video/README.md` |
| `record_keys.py` | the keys `record`, `playback` and their bounds (see "Recording and playback") |
| `servers/ffmpeg_seg.py` | the `go2rtc_ffmpeg` contender: go2rtc's own RTSP output recorded by an FFmpeg segment muxer, as a go2rtc user records (go2rtc has no recorder of its own) |
| `rec_tree.py` | a synthetic multi-segment recorded tree built from one real fixture segment (its `mtxi` box renumbered), for scenarios that need a store larger than a run can record in real time |
| `durability.py` | the recorder's durability lag, polled every 100 ms while a run records; the on-disk tree summary (files, bytes, first-file delay, segment lengths) read once at the end |
| `cams/stall_proxy.py` | a TCP proxy between the camera server and the contenders of a scenario with `stall:` (W8): each H.264 keyframe is found in the interleaved RTP and held `keyframe_ms` with every byte behind it, then released at once, in order, as a link that was held up delivers; a SETUP that is not TCP is answered 461 so that no reader goes round it by UDP |
| `servers/*.py` | one adapter per contender: config generator, start, stop, health, WHEP/RTSP/RTMP/HTTP-FLV URLs, preload; `oxrtc_probe.py` asks the oxrtc binary under test what it serves of RTMP and FLV |
| `clients/whep_probe.mjs` | headless Edge viewers (one browser process per probe; a real scenario's group with `browsers: N` runs N probes at once, each with its own copy of the group's viewers, in tiles of `tile_px` at 16:9 on a 1920x1080 page): WHEP offer/answer, frame code read per presented frame (`requestVideoFrameCallback`), `getStats()` each second (picture and sound: jitter buffers, the sound's concealed, removed and inserted samples, each track's `estimatedPlayoutTimestamp`), first frame decomposed (answer, ICE, track, frame). `clients/browser.py` turns the readings of the run's second half into `lip_sync`: the sound and the picture held by the browser, what the browser adds to the picture's delay to wait for the sound (its target beyond what the network asks), and how far the sound is behind the picture (the picture's playout timestamp minus the sound's, by the server's own clocks); and `av_offset_ms`, the same lag that no server's dating can move: the probe hears the camera's beep through Web Audio (a `MediaStreamAudioSourceNode` on the received sound, onsets on the page's clock by `getOutputTimestamp`) and pairs each onset with the displayed frame whose code starts a second (the flash), within 400 ms. Its absolute value carries the measuring path's own latency (about 80 ms in headless Edge for every contender): compare it between contenders |
| `clients/stream_probe.mjs`, `stream_check.py` | one headless Edge whose player sets `video.srcObject = event.streams[0]` at EVERY track event, against each server (`python bench/stream_check.py --servers go2rtc,oxrtc,mediamtx`): passes when both track events name one stream and the `<video>` has a picture; also records the answer's `msid` lines, how long the browser held each presented picture (from its last packet to its display: the wait for the sound included) the browser's audio and video jitter buffers every 100 ms for 3 s, then every second (roadmap W1), how far the sound is behind the picture for the viewer and when the browser started to hold the picture for the sound (W1b: a browser synchronises only once it has a sender report of each track and then moves the picture a little each second, so the default 12 s shows no hold: `--seconds 60` or more does). `--camera-audio none` is a camera with no microphone, `--player own` the player that adds every track to a stream of its own; the header extensions the browser offered and the answer kept are recorded too (`offerExtmap`, the answer's `a=extmap` lines). `OXRTC_BENCH_LIP_SYNC=0` runs oxrtc with `webrtc.lip_sync: false`, for this probe and for `run.py` alike |
| `clients/framecode.js` | the probe's decoder - the JavaScript twin of `framecode.py`, checked against it by the tests |
| `clients/ticks.js` | the probe's bounded record of `getStats()` readings: every one for the first hour, then every second one with the spacing doubled, the newest always kept (see "The 24 h soak") |
| `clients/drain.mjs` | the probe's result out of the page: everything but the frame lists and `getStats()` readings in one call, then each list in slices of 20,000 as JSON text (one call for a day of ten viewers fails) |
| `clients/rtsp_reader.py` | ffprobe readers over TCP: the packets of the first video stream stamped with when they arrived, or the frames decoded (`frames: true`) |
| `clients/hostile.py`, `hostile_wire.py`, `families/hostile.py`, `hostile_attacks.py` | X01's misbehaving clients: connections held or dripped a byte at a time, oversized requests (an HTTP header, an RTSP request, a WHEP offer, a WebSocket message of 1 MiB), bursts of valid openings (WHEP offers left unfinished, RTSP PLAYs that never read), from 127.0.0.2 and up, never from the normal viewer's 127.0.0.1; loopback only (a non-loopback host is refused), every count, size, rate and time capped. The driver runs the phases of the scenario file one after the other, each with a fresh normal viewer, and keeps the figures a phase gives (`family_rows_x01.py` turns them into rows) |
| `clients/rtmp_reader.py` | RTMP and HTTP-FLV readers: the RTSP reader's ffprobe with another input, or `ffmpeg -c copy -f null` counted by its `-progress` reports; both give the time to the first packet |
| `clients/first_keyframe.py` | a raw RTSP reader that says when the server's output first described a stream and first delivered the start of a keyframe (H.264, H.265) |
| `clients/arrivals.py` | the arrival stamps of a reader's packets and the window of wall clock its rate is read in (see "How the measurements work") |
| `clients/preload.py` | holds a stream open: the server's preload API, or an RTSP reader where there is none |
| `family_run.py`, `families/*.py` | the family scenarios (H, M, J, O: a scenario file with `family: {kind: ...}`): the same camera side as the WebRTC rows, then one driver a kind (`hls`, `hls_cold`, `hls_readers`, `mse`, `mse_cold`, `mp4`, `mjpeg`, `snapshot`, `start`, `idle`, `swarm`) that runs its readers against the server under test and records what it saw in `record["family"]`; `family_rows.py` turns those into the tables' rows. A contender with no such output (MediaMTX: MSE, MP4, MJPEG, snapshots) has no run, its cells say why |
| `clients/hls_probe.mjs`, `page_server.mjs` | hls.js 1.7.4 and dash.js 5.3.0 (`npm install` in `bench/clients`), a `<video src>` and go2rtc's own player page (read from the reference's clone, `OXRTC_GO2RTC_WWW`, never copied) in one headless browser, `channel: firefox` for Firefox: the picture shown is read by its frame code against the camera's clock (latency mean and P95, first picture, frames dropped, sound decoded, behind the live edge); every request goes through a same-origin proxy to the server under test, which adds the credential. A headless Chromium is shown to the servers with a headed browser's user agent (go2rtc takes `HeadlessChrome` for Safari and redirects `stream.mp4` to HLS) |
| `hooks/matrix.py`, `timeline.py`, `recorder.py`, `demand.py`, `reference/mediamtx-1.21.3.json` | the hooks choreography of F23 HKD2 (`python bench/hooks/matrix.py --server mediamtx [--out FILE]`, then `--server compare --reference A --other B`): a publisher with a query, an RTSP, an RTMP and two HLS readers, an on-demand path whose command publishes after 1.5 s, one whose command never does (the start timeout), the publisher ending. MediaMTX 1.21.3 runs every hook as a command that records itself (`cmd /c echo ...%TIME%` on Windows: a Python process per hook started 100 to 600 ms late and unevenly, measured; `recorder.py` elsewhere); `timeline.py` normalises the records into rows (event, stream, type, order, gap) and compares two runs per step as multisets (the order inside a few tens of ms is the jitter of a process per command) plus the two intervals a server's own timer decides (close-after, start timeout) within 150 ms - the largest difference MediaMTX shows against itself over three passes (0 to 130 ms). The HLS session end is left out (it comes with the idle timeout or the publisher, one pass in three). oxrtc's side (web hooks to a sink) is added when the hooks engine is on main: `--server oxrtc` says so and exits. `reference/mediamtx-1.21.3.json` is one measured pass |
| `hooks/hostile_sink.py`, `hooks/storm.py`, `tests/test_hooks_storm.py` | F23 HKD3: web hook receivers that misbehave (one loopback port per behaviour), and the delivery engine under 2,000 events a second against all of them, sampled and judged (`cargo build --release -p oxrtc-hooks --example hostile_drive`, then `python bench/hooks/storm.py --drive <target>/release/examples/hostile_drive --seconds 300`). The engine alone: the server builds none until HKA4. |
| `clients/hls_readers.py`, `mjpeg_readers.py`, `rtsp_swarm.py`, `jpeg_probe.mjs` | plain readers with no browser: a hundred HLS sessions (cookies, retries as a player does), Motion JPEG readers, a thousand RTSP readers over TCP in one asyncio process (packets, gaps in the sequence numbers), and a page that fetches `frame.jpeg` and reads the picture's age from its frame code |
| `scenarios/*.yaml` | one declarative file per scenario ID (format in `scenario.py`) |
| `sample.py` | process-tree CPU, RSS, private bytes, threads and handles every second; background load before each run |
| `soak.py` | the verdict of an S01 run: RSS, handles and threads of a baseline hour against the closing hour, and each viewer's delivery, with thresholds (`python bench/soak.py <run.json>`) |
| `run.py` | the interleaved runner; one raw JSON per run in `bench/results/<session>/` |
| `report.py` | raw JSON to markdown: per-run values, mean ± 95 % CI across runs, "no difference" when intervals overlap |
| `tables.py` | a real and a synthetic session to the published two-way tables (`--out-md`, `--out-csv`): one row per scenario x metric, one column per contender, the verdict, and the oxrtc mode the row's runs used (`oxrtc mode`: lip sync on, live, or 0.1.x's stream per track); the markdown opens with the scoreboard |
| `scoreboard.py` | a `results.csv` to its scoreboard (`python bench/scoreboard.py <results.csv>`): oxrtc's rows won, tied (oxrtc among the best), tied behind, lost and without verdict, for the rows D29 counts, for the stress rows apart (B05, B06: D35) and for all; then every lost and tied-behind row with the three values and the oxrtc mode |
| `slim.py` | a session's run files without their bulk, for the `raw/` folder of a published session (`python bench/slim.py <session> ... --out <dir>`): the samples, the server's configuration and the browser's dump left out, the figures kept, the oxrtc mode written in; a slim session gives the same tables (the 54 synthetic runs of 2026-11-17: 225.5 MB to 1.6 MB) |
| `work.py` | what a run's contender did beside what it cost: the oxrtc mode of a run; the frames it delivered (every viewer's pictures decoded and every recorder's count) and its CPU per delivered frame, the server split from its FFmpeg children; a camera's FFmpeg CPU per picture its viewer decoded; the tree's CPU and memory over the samples where its FFmpeg processes are at their most (every transcode running); a recording run's files and bytes written, first-file delay, segment-length error, bytes per source bit, and durability lag (F19B1) |
| `hls_src/origin.py` | an HLS origin the bench controls (HSPR1): a directory or a live window, Range, ETag, gzip, content types right and wrong, redirects, cookies, a token, Basic and Digest, per-path delay, status, truncated, endless and throttled bodies, dropped connections, a TLS mode that logs the ClientHello's ALPN, a proxy; one JSON line a request (`python bench/hls_src/origin.py serve DIR --live index.m3u8`) |
| `hls_src/replay.py` | a VOD playlist shown as a live one (window, base sequence, restarts at sequence 0, a frozen playlist, an ending, wall-clock `EXT-X-PROGRAM-DATE-TIME`) so that a live origin costs no encoder |
| `hls_src/fixtures.py` | the 35 FFmpeg 8.0.1 fixtures of the HLS matrix (MPEG-TS and fMP4, 1 to 10 s, byte ranges, AES-128, masters, demuxed audio, packed audio, H.265, VP9, AV1, wrap, discontinuity) built once into `hspr1-work/` |
| `hls_src/matrix.py`, `cells.py`, `rows.py`, `docs.py`, `stack.py`, `summary.py` | the reference matrix: each run of `cells.py` is an origin read by go2rtc, go2rtc through `ffmpeg:` and MediaMTX; `rows.py` are the questions of docs/COMPATIBILITY.md ('HLS as a source'); `docs.py` writes the table and `hls_src/matrix.json` (`python bench/hls_src/matrix.py --session NAME`, then `python bench/hls_src/docs.py <session> --update docs/COMPATIBILITY.md --json bench/hls_src/matrix.json`) |
| `hls_keys.py`, `cams/hls_origin.py`, `hls_rows.py`, `scenarios/HS0*.yaml`, `servers/go2rtc_ffmpeg.py`, `oxrtc_ffmpeg.py`, `mediamtx_always.py`, `tests/test_hls_bench.py` | the HLS-origin scenarios (HSPR3): the key `cameras.origin: {kind: hls, ...}`, the camera's one FFmpeg that publishes over RTSP (for the emitter's clock) and packages HLS, served by `hls_src/origin.py` (a MediaMTX of the bench's own for Low-Latency), the second rows of each server's other way to read the origin, and the table rows (docs/BENCHMARKS.md "HLS as a source") |

## Scenarios

| ID | Status | What it measures |
|---|---|---|
| B01 | ready | 1 H.264 camera, 1 WebRTC viewer: tree CPU, RSS, first frame, latency |
| B02 | ready | 1 H.265 camera, a viewer through the H.264 transcode: transcode cost (Edge offers no H.265 in WebRTC) |
| B03 | ready | **reference**: 10 H.265 cameras (owner's profile, 100/7 fps, GOP 69) with substreams, 10 WebRTC through the H.264 transcode, 10 RTSP readers on the substreams, 10 preloads. `OXRTC_BENCH_RTSP_INPUT=<template>` runs oxrtc with that `ffmpeg.rtsp` input template (an experiment, M4 fix round 1: go2rtc's own, `-fflags nobuffer` first, against oxrtc's default, D11; also for B07); an acceptance run leaves it unset. `OXRTC_BENCH_FFMPEG_TEMPLATES='{"rtsp": "..."}'` (a JSON object of `ffmpeg:` templates) does the same for any template (P3 FFMEM: a decoder's `-threads`) |
| B04 | ready | 25 cameras, 50 viewers: scaling |
| B05 | ready | 50 cameras, 100 viewers: scaling (client load is heavy, read the machine CPU) |
| B06 | ready | 1 camera, 50 viewers: fan-out cost |
| L01 | ready | glass-to-glass latency per frame, mean and P95; the sound held, the picture held for the sound and the sound behind the picture (W1b). The browser synchronises the picture with the sound for every contender (one stream each), oxrtc included unless `OXRTC_BENCH_LIP_SYNC=0`. `OXRTC_BENCH_SOUND_LAG_MS=<ms>` runs oxrtc with that `webrtc.sound_lag_ms` (W1c: the sweep that chose the default; `0` is the sound dated when it arrived); an acceptance run leaves it unset |
| L02 | ready | warm first frame: preload held, a new viewer 20 times, GOP 69 |
| L03 | ready | cold first frame: nothing held, 20 viewers with an 8 s gap |
| W8 | ready | **a camera whose keyframes come late** (D70): one 1080p H.264 camera with a group of 160 pictures (6.4 s, the owner's XM cameras'), four viewers in one browser, and every keyframe held back 600 ms - `stall: {keyframe_ms: 600}`, through `cams/stall_proxy.py` for every contender - with the pictures behind it released in one burst, as the XM cameras deliver them: frames presented and dropped and freezes per viewer, and the latency a viewer pays for the stall. The owner's cameras are not opened |
| W8T | ready | W8's camera watched through its H.264 transcode, as openIVR's live view watches an H.265 camera (D70): the camera's late keyframe is rarely a keyframe of the transcode, whose viewers are held for what is read from the camera |
| R01 | ready | camera down 10 s then 60 s: time from its return to the next frame. The outage stops the camera's publisher (its FFmpeg ends) while the camera server stays up: a reader's session goes silent without an error, and a new DESCRIBE is answered `404` until a new publisher comes back. The recovery is the first NEW picture (`run.recovery_ms`): every viewer decodes the frame code, and a picture whose code was already shown (a frozen keyframe a server replays when the frozen browser asks for one) is not the camera back. `OXRTC_BENCH_LOG_LEVEL=debug` runs oxrtc with that `log.level`, to read a run's timeline (a diagnosis, never an acceptance run) |
| R02 | ready | 10 cameras down together: reconnection storm |
| R03 | needs-linux | one of four viewers behind netem (2 % loss, 300 ms each way, `netem:` key, `netem_lab.py`), the others unshaped, and reported apart (`netem_rows.py`: rows "other viewers" and "slow viewer"); skipped off Linux, run in the WSL2 lab with `netem/run_r03.sh`; smoke-proven on 2026-12-22 against go2rtc, oxrtc and MediaMTX (1 repetition, 45 s; the closing round is not run: [`netem/README.md`](netem/README.md), [BENCHMARKS.md](../docs/BENCHMARKS.md) "R03, the netem smoke") |
| RC1 | ready | **real cameras**: openIVR's layout on the owner's six cameras for 5 minutes - one WebRTC viewer, one RTSP reader (the recorder) and one hold per camera: frames delivered vs the source rate, freezes, CPU and RSS split server / FFmpeg children, transcoder count. `OXRTC_BENCH_NATIVE_AUDIO=0` runs oxrtc with `ffmpeg.native_audio: false` (W5: every sound transcode an FFmpeg, the "without" side of its measure; also for B07) |
| RC2 | ready | real cameras, warm first frame: the recorder's hold open, ten new viewers per camera in sequence. `OXRTC_BENCH_TRANSCODE_GRACE_MS=<ms>` runs oxrtc with that `api.transcode_idle_grace_ms` (an experiment, W4: how long a transcode outlives its viewer) |
| RC3 | ready | real cameras, cold first frame: nothing holding, five viewers per camera, twelve seconds apart |
| RC4 | ready | real cameras, fan-out: ten viewers on each camera at once for two minutes |
| RC5 | ready | **the real case** (the owner, 2026-11-19: two to five viewers, each on a device of its own): five browser processes started together, each showing openIVR's live grid - one 600 px tile per enabled camera, each a WHEP session on `camera_N` (the transcode with its sound) - while the recorder and its hold run as in RC1, for three minutes; RC1's rows per camera and over all, and B04 to B06's browser rows (first frame, frames presented, dropped, freezes per viewer). `OXRTC_BENCH_LIP_SYNC=0` is the live-mode session of the same rows (each mode against its peer, D30) |
| S01 | ready | 24 h soak: RSS, handles, threads, delivery; the runbook and the pass criteria are in "The 24 h soak" |
| H01 | ready | HLS in a player (hls.js; dash.js for oxrtc's DASH): latency by frame code (mean, P95), first picture, frames dropped, the server's CPU and RSS, per variant: fMP4 (go2rtc `&mp4`, oxrtc Low-Latency, MediaMTX Low-Latency), MPEG-TS (go2rtc, oxrtc), DASH (oxrtc, information) |
| H02 | ready | HLS cold first picture: twenty cameras nobody read, one hls.js player each in turn: mean, P95, slowest, readers without a picture |
| H03 | ready | a hundred plain HLS readers of one camera: the server's CPU and RSS, readers served |
| M01 | ready | go2rtc's own MSE player over `/api/ws`, four cameras (H.264 + A-law made FLAC, H.264 + Opus, H.265, H.264 + AAC): first picture cold and joining, latency, CPU. MediaMTX has no MSE |
| M02 | ready | `stream.mp4` in a `<video>`: first picture cold and joining, latency, CPU |
| M03 | ready | MSE cold first picture, twenty cameras (alternating FLAC and Opus), sixty starts a session: M01's six per case cannot tell a quarter of a second from a keyframe's luck |
| J01 | ready | `stream.mjpeg` held by 1, 5 and 10 readers: the server's CPU and its FFmpeg's, first picture, pictures a second (after a reader's first 3 s, which hold what a server sends at the join); a browser `<img>`'s latency |
| J02 | ready | `frame.jpeg` twenty times on a held camera: the time and the picture's age by frame code; oxrtc's `start=next` judged against go2rtc's `frame.jpeg` (the same policy) |
| O01 | ready | start-up to a 200 on the API and to the first RTSP DESCRIBE answered; the binary's size (information). Each port is tried with a 20 ms connect before it is asked: a refused connect on Windows takes 2 s |
| O02 | ready | resident memory of an idle server with 0, 10 and 100 configured streams |
| O03 | ready | a thousand RTSP readers of one stream: CPU, RSS, pictures delivered in one window for all readers, packets lost, readers that could not play |
| X01 | ready | misbehaving clients (stress rows, outside the D29 count): 2000 idle connections and 200 slow requests on each listener, 1 MiB requests (HTTP header, RTSP DESCRIBE and SETUP, WHEP offer, WebSocket message), 60 s bursts of valid WHEP offers and RTSP PLAYs, each with a normal viewer (headless Edge WHEP + an RTSP reader) that must still be served; the server tree's RSS, CPU, handles and threads before, during and after. The attacker is `clients/hostile.py` (127.0.0.2 and up, loopback only, every count, size, rate and time capped). oxrtc runs at its default limits for it (`options: default_limits`) |
| TW01 | a sound played on a camera's speaker by an API call (`talk_play`) | a 30 s tone as WAV, the same tone as a 48 kHz stereo MP3, another camera's live sound, each by `POST /api/streams?dst=&src=` and `POST /api/ffmpeg?dst=&file=\|live=`: request to first RTP at the camera, pace in ppm, loss and reordering, tone SNR, length, the tree's CPU and RSS, FFmpeg processes started. MediaMTX: unsupported by the reference |
| TW02 | a browser's microphone to a camera's speaker (`talk_mic`) | headless Edge, a fake microphone playing tone bursts, WebRTC over `/api/ws`; one run for each speaker format (A-law, L16, AAC): latency of each burst, SNR, loss, CPU. go2rtc converts nothing ("codecs not matched": a failed row); oxrtc adapts L16: its row is a feature win, never a tie (AAC waits for the pipe encoder, F12A4/F12C4) |
| TW03 | a talk starts and stops under three viewers (`talk_viewers`) | the longest wait for a new picture before and during the talk, viewers dropped, the camera's connections and sessions, the tree's CPU |
| TW04 | many speakers and hostile talkers (`talk_hostile`) | 8 plays at once, an RTSP talker 20 times faster than real time, 1000 play requests in 30 s, a camera that stops reading: survival, statuses, latency, memory and handles |
| PW1 | ready | **a browser camera by WHIP**: one headless Edge publishes the camera's file (1280x720, 25 a second, a keyframe a second, Opus) to the server's own WHIP address, H.264 pinned and held to 2500 kbit/s, one WHEP viewer: connect time (POST to connected), first frame, glass-to-glass latency read against the publisher's own screen, the rate the browser actually sent, the server tree's CPU and RSS (and per publisher) |
| PW2 | ready | ten browser cameras (one Edge, ten connections), ten WebRTC viewers, ten RTSP readers: B04's method with the cameras publishing |
| PW3 | ready | the publisher leaves for 10 s (its session DELETEd and closed) and returns on the same stream: from its new POST to the viewer's next NEW picture (R01's method; the viewer reconnects as openIVR's does) |
| PW4 | ready | the browser as a camera through each server's OWN publish page (go2rtc `webrtc.html?dst=`, MediaMTX `/<name>/publish`, oxrtc's go2rtc-compatible page), H.264 pinned: connect time from the page's own offer, first frame, latency, CPU. A contender with no such page has no run, said in the session |
| PW4U | ready | PW4 with the codec left to the browser and the page: what each server answers (Edge sends VP8 to a server that follows the offer's order, AV1 from MediaMTX's page) |
| RM01 | ready | RTMP ingest: one camera pushes (H.264 1080p25, GOP 25, no sound) into the server (`ingest: rtmp`), one WebRTC viewer: publisher start to the first keyframe at the RTSP output, the viewer's first frame, latency by frame code, CPU, RSS, CPU per delivered frame |
| RM01A | ready | RM01 with AAC in the FLV: scored on the picture (neither reference converts AAC for a browser) |
| RM01P | ready | RM01 with A-law in the FLV: go2rtc ignores it, MediaMTX carries it; the sound rows say which |
| RM02 | ready | RM01's publication read by one RTSP reader: packets a second, CPU, RSS without a browser |
| RM03 | ready | fifty cameras push, fifty RTSP readers; `partial: true`, so a server that refuses publications is counted (`publications shown`), not an error |

## Publication and RTMP

A scenario may have cameras that publish into the server under test and consumers
that speak RTMP or HTTP-FLV (keys in `ingest_keys.py`):

```yaml
ingest:                      # these cameras push; the server does not pull them
  - {protocol: rtmp, cameras: all, per_camera: 1, audio: aac}   # aac | pcma | opus | none
rtmp:                        # RTMP readers of the server under test
  - {cameras: all, per_camera: 1, tool: ffprobe}                # or tool: ffmpeg
flv:                         # the same over GET /api/stream.flv
  - {cameras: [1]}
```

- A publication's stream is `camera_N` (then `camera_N-2`, ...): go2rtc and oxrtc
  take a publisher on a stream with no source, MediaMTX on its `all_others` path.
  `webrtc` and `rtsp` groups read it by the same name.
- The run records, from the publisher's start (FFmpeg's own start included, the
  same for every server), `live_ms` (the stream described on the server's RTSP
  port) and `first_frame_ms` (the start of a keyframe delivered there), and the
  publisher's restarts. The measured window begins once every publication showed.
  Latency is read against the emitter's clock off the camera server, which the
  same FFmpeg feeds.
- A reader's `first_packet_ms` holds FFmpeg's own opening of a live stream, 1.4 to
  2.6 s on this machine against go2rtc and MediaMTX whatever the probing options
  (2026-12-08): it is no server's time alone, and a row that needs the server's
  uses `clients/first_keyframe.py`'s way.
- A contender that cannot do what a scenario needs has no run of it, with the
  reason in `session.json`: MediaMTX has no HTTP-FLV; the oxrtc binary is tried
  once per scenario that needs RTMP or FLV (`servers/oxrtc_probe.py`: a listener,
  a publication that reaches RTSP, a picture read back, `/api/stream.flv` in its
  OpenAPI description). The RTMP listener is tried rather than `/api/schemes`,
  whose `rtmp` is the pull source and lands apart from the server.
- `partial: true` on an `ingest:` group (RM03): a publication that never shows at the server's output is a result
  (the `publications shown at the output` row counts the ones that did, and the publisher's restarts count the
  retries), not an error; the run is an error only when none of the group showed.
- `push:` (the server pushes to a sink) is validated and not driven yet: a
  scenario that has it is skipped for every contender.

## Browser publishers (WHIP)

A camera that a browser publishes is an `ingest:` group with `protocol: whip` (keys in `whip_keys.py`): it takes the
road RTMP's cameras take - an empty stream on every contender (go2rtc `camera_N:`, MediaMTX's `all_others`, oxrtc's
D80), the same WHEP viewers and RTSP readers by the same names, the same rows - and `ingest_rows.py` adds the WHIP
ones (connect time, the answer's time, the rate sent, the tree's CPU and RSS per publisher, the recovery after a
leave).

```yaml
ingest:
  - {protocol: whip, client: edge, codec: h264, bitrate_kbps: 2500, cameras: all, audio: opus,
     fault: {at_s: 20, down_s: 10, delete: true}}      # fault: the publisher leaves and returns (client edge only)
```

- **`client: edge`** (default): one headless Edge a group (`clients/whip_publisher.mjs`, Playwright from openIVR's
  `node_modules` as the WHEP probe's). The camera and the microphone are files (`--use-file-for-fake-video-capture`,
  `--use-file-for-fake-audio-capture`; `cams/whip_capture.py`): the profile's own main stream decoded to Y4M, so
  the 12-bit frame code, the flash and the beep are the synthetic cameras' (the audio file is one second, looped). One
  `getUserMedia` serves the group, so every publisher shows the same picture at the same instant. The Edge posts its
  offer to the contender's WHIP address (`server.publish_url`: go2rtc `/api/webrtc?dst=<stream>`, MediaMTX
  `/<stream>/whip`, oxrtc go2rtc's), once ICE gathering is done (non-trickle, as the WHEP probe's), and holds the session
  until the run ends (DELETE of its resource then). The flags the Edge needs, measured: `--allow-loopback-in-peer-connection`
  and `--disable-features=WebRtcHideLocalIpsWithMdns`, or a server on 127.0.0.1 stays "connecting".
- **`client: page`**: the contender's own publish page, opened in the same Edge and driven as a person would
  (`server.publish_page`): go2rtc's `webrtc.html?dst=<stream>&media=camera+microphone` starts by itself; MediaMTX's
  `/<stream>/publish` has its devices, its codec list (H264 chosen when the group pins it), its bitrate, frame rate and
  size filled in and its button pressed. A contender with no page has no run (`whip-page`; oxrtc is asked: its
  `/webrtc.html` must read `dst`).
- **`client: ffmpeg`**: FFmpeg's `-f whip` through the camera's own FFmpeg, as RTMP's cameras are published (the
  same demuxer feeds the camera server, so the emitter's clock is read there). It needs a build with the muxer,
  named by `OXRTC_FFMPEG_WHIP` (this machine's FFmpeg 8.0.1 has none; WHIPQ2 installs one): without it the
  scenario has no run on any contender, and says why. Its sound is made Opus at 48 kHz in two channels, the
  muxer's. Not run yet.
- **MediaMTX's forward as a WHIP client** (`clients/mtx_forward.py`, WHIPQ2): a second, independent, real WHIP
  implementation (pion's, in Go) that needs no download. One MediaMTX 1.21.3 whose path `fwd` is fed by one FFmpeg over RTSP
  (H.264 baseline, `-bf 0`, `-g 25`, `yuv420p`, and Opus: both tracks) and has `forward: [{dest: whip://<server>/<route>}]`;
  the destination is an adapter of `servers/` (`--to go2rtc|mediamtx|oxrtc`) started on free ports with an empty stream `fwd`
  and read back over its RTSP port by ffprobe (the codec and the decoded frames of each track). Self-test, which publishes
  10 s and reads it back, exit 0 only when both tracks came back:
  `OXRTC_MEDIAMTX=... OXRTC_GO2RTC=... python bench/clients/mtx_forward.py --to go2rtc --seconds 10`
  (`python -m unittest bench.tests.test_mtx_forward` for the parts that start nothing). The record has the forward's state
  and byte count from MediaMTX's API (`/v3/paths/forward-dests/list?path=fwd`) and the client's HTTP exchange from its
  debug log. Measured 2026-12-26: to go2rtc 1.9.15 `OPTIONS 204, POST 201`, no trickle (go2rtc's OPTIONS does not
  advertise it): 256 H.264 and 554 Opus frames in 10 s; to MediaMTX 1.21.3 `OPTIONS 204, POST 201, PATCH 204 x 4`
  (`application/trickle-ice-sdpfrag`, `If-Match: *`: the trickle), 231 and 500 frames. Both read back in 3-4 s.
- **Equal bits.** `whip_hooks.js` sets the codec preference to H.264 before an offer is made (`codec: h264`) and holds
  the video sender to `bitrate_kbps` once the answer is applied: one ceiling for every contender. A browser's
  encoder also follows the bandwidth the server lets it estimate (transport-wide feedback, REMB), so what it
  ACTUALLY sent is recorded each second (`whip.publishers.camN.video`: codec, picture size, rate, pictures a second,
  encoder, why it was held back, keyframe requests) and is a row (information). Measured in the smoke runs: the
  same Edge sent 30 kbit/s at 320x180, 300 kbit/s at 480 px and 1500 kbit/s at 1280x720 to go2rtc (which gives no
  feedback to speak of) and 1700-1990 kbit/s to MediaMTX, with OpenH264 for some of ten publishers and the D3D12
  hardware encoder for others. So the tree's CPU and RSS per publisher are judged as the transcode rows are
  (`equal_bits.left_out_of`, used by `ingest_rows.unequal_publishers`): a run whose publishers sent under 80 % of
  what the contenders' medians reached (at most `bitrate_kbps`), or over 125 % of `bitrate_kbps`, or nothing that was read, is left out of the CPU rows and the row says which
  runs and why; the rate row stays whole.
- **The emitter's clock** is the publisher's own screen. A browser's camera is not on the camera server, so L01's way
  of reading the clock does not exist: the hooks keep a clone of the camera track in a hidden `<video>` and read
  the frame code of every picture it presents with the wall clock (`whip_browser.emitter_clock`: the smallest
  bound of `wall - n x frame`, as `cams/publisher.calibrate` does). The browser's screen is a frame or two
  behind its camera, the same for every contender: a latency read this way is short by that, never different
  between servers. Viewers' pictures are read in another browser on the same wall clock (`clock_skew_ms`).
- **Connect time** is from the POST of the offer to the connection (the bench's own page) or from the page's own
  `setLocalDescription` (a contender's page: it posts when it likes). The browser's own start-up (its camera, 1 to 3 s)
  is outside it. Because go2rtc registers `/api/webrtc` only when its WebRTC listener opens, seconds after its
  API answers on a busy machine, the run waits for `server.publish_ready()` (go2rtc: its WebRTC port accepts a
  TCP connection) before the browser starts: a 404 "page not found" is what the first POST gets otherwise.
- **The three files** (`clients/whip_browser.py`): `status.json` (written by the browser: publishers connected and
  failed, each one's POST and connection times), `go.json` (the run writes the measured window's start: a fault's
  `at_s` counts from it), `stop` (the run writes it at the end: the browser DELETEs its sessions, closes and writes
  `out.json`). No signal crosses a Windows process boundary. The run reads `out.json` after the server's samples
  stop, so the browser's ending is not the server's load.
- A fault (PW3): the publisher's session is DELETEd (`delete: true`) and closed `at_s` seconds into the window, the
  browser stays away `down_s` seconds, and posts a new offer to the same stream (up to ten tries, a second apart:
  a publisher retries). `delete: false` leaves the DELETE out: the old session is still there when the new one
  arrives, a takeover. The recovery row is from that new POST to the viewer's next NEW picture (`run.recovery_ms`),
  of the viewer of that camera only.
- Not done here, and said: the Edge's own CPU is not in any figure (a separate process), FFmpeg's WHIP muxer
  (above), OBS and GStreamer (WHIPQ2), Safari and a phone. The smoke runs of 2026-12-13 were made on a machine at
  100 % CPU from other builds: connect times of 5 to 36 s and a session that dropped once are that load, never figures.

## Recording and playback

A scenario may turn recording on for the run's length, on every camera's own stream
(F19B1, PLAN-F19-REC.md; keys in `record_keys.py`):

```yaml
record: {format: fmp4, segment_s: 60, part_ms: 1000, delete_after_s: 0, dir: rec}  # every key optional
playback: true    # the playback listener (default: on with record:, off otherwise)
```

- Three contenders record: MediaMTX (`pathDefaults.record*`, its own on-disk format,
  3.2 of PLAN-F19-REC.md), oxrtc (`record:`/`playback:`, once W2 is on origin/main), and
  `go2rtc_ffmpeg` (`servers/ffmpeg_seg.py`) - go2rtc itself has no recorder, so this third
  contender is how a go2rtc user records in practice: an FFmpeg segment muxer (`-c copy -f
  segment`) on go2rtc's own RTSP output, a sibling process the sampler folds in beside
  go2rtc's tree (`Server.record_pids()`). go2rtc itself refuses `record:` (`Go2rtc.without`);
  the FFmpeg-copy contender refuses `playback:` (no list/get route).
- `rec_tree.py` builds a large synthetic recorded tree (REC2's 1000 segments, REC4's
  retention walk) from ONE real fixture segment, renumbering its `mtxi` box rather than
  recording for real: a believable multi-segment run out of one short real recording.
- `durability.py` samples, every 100 ms while a run records, how far the newest byte on
  disk lags the sample's own wall clock (`DurabilitySampler`), and at the end walks the
  tree once for the figures REC1 compares: files and bytes written, the first segment's
  delay, and the gaps between closed segments' own mtimes against `record.segment_s`
  (`durability.tree_summary`, read by `run.py`'s `record_summary` into the run's `record`
  and `record_durability` keys - `work.py`'s `record_*` and `durability_lag` getters never
  touch the filesystem themselves). Bytes written are also read against the camera's own
  nominal bitrate (`cams.media.Profile.bits_per_second`): near 1 says a straight copy.
- A scenario may set `smoke_only: true`: proof that a feature path works end to end
  (`--duration 20`, never a published number), left out of `--scenarios all` and of the
  published-ids test (`scenario.published_ids()`). `scenarios/ZREC_SMOKE.yaml` is F19B1's;
  `ZREC_CRASH.yaml` and `ZREC_SOAK.yaml` are F19B2's: REC3's kill loop and S02's probes and
  retention, shortened to a minute or two, to see that each path executes.

### The recording scenarios (F19B2)

| Id | What it asks | Beside the plain run |
|---|---|---|
| REC1, REC1T | one and ten H.264 + AAC 1080p25 cameras recorded 120 s in 20 s segments of 1 s parts | the frame-code audit of the files once the server has stopped (`rec_audit.py`: pictures recorded over pictures the camera made) |
| REC2 | a tree of 1000 segments (`record_tree:`) read through `/list` and `/get` | `playback_load:` (`rec_client.py`): cold and warm list, first byte of a 10 minute range at the start and the middle, eight gets at once; the CPU and RSS of that window |
| REC3 | the server killed (kill -9) ten times 13 s into a segment, over a 1000-segment store | `crash:` (`rec_crash.py`): what FFmpeg makes of the torn file, the data lost, the time to write again, the time to `/list` the store |
| REC4, REC4S | 10 s segments deleted 30 s after they close, 5 minutes (REC4S: 3 s and 12 s, the plan's own, which oxrtc refuses: `record.segment_seconds` is 10 to 86400) | `DurabilitySampler`'s file count and dated deletions (`record_deleted`): the age of each deleted file against the age asked |
| REC5 | ten cameras onto a 64 MiB tmpfs (`disk:`; **needs Linux**, as root) | the volume's free space twice a second; the server's log lines and CPU once it is full |
| S02 | three cameras for 24 h with retention | `probe:` a list and a read of the newest seconds every minute; `python bench/soak.py <run.json>` gives the verdict (`rec_soak.py`: S01's flat memory, handles and threads, every probe answered, files bounded, the disk not creeping up, the retention deleting) |

- The contenders are oxrtc, MediaMTX and `go2rtc_ffmpeg`, which is the go2rtc column of every
  recording row. A contender with no route to ask (`playback: true`) is skipped with its reason
  and its cells say so; `playback: if-served` (REC1, REC3, REC4) keeps a contender with no route
  in the run and leaves only its list figures blank.
- `rec_fixture.py` makes the tree's fixture once: a short run of MediaMTX recording the
  scenario's own camera, its first closed segment kept under `results/_fixtures/` and repeated by
  `rec_tree.py` with the `mtxi` box renumbered. The tree is removed when the run ends.
- Every contender records the camera's own stream and not its substream (MediaMTX's substream
  path has `record: false`, oxrtc's `record.streams` lists the main streams, FFmpeg takes one
  input). MediaMTX's path keeps its source open (`sourceOnDemand: false`): its recorder is not a
  reader, and a source started on demand never starts for it - the first smoke run wrote no file.
- REC3 dates a segment's start by the sampler's first sight of its file (within 100 ms), so the
  data lost at a kill is read to that precision.
- `rec_rows.py` writes the rows (`tables.py` calls it); a figure no contender produced is no row.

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

## Two-way audio (TW01-TW04)

The camera of these scenarios is the speaker camera fixture (above): the contender's one stream is that camera, and what the
contender plays on its speaker is what the fixture records. No camera server and no FFmpeg publisher run for them (the driver
module says `OWN_CAMERAS = True`; TW01's live input starts a publisher of its own). The scenario's `family.kind` picks the
driver, `talk:` holds its parameters and `mic:` the browser's microphone (`talk_keys.py` lists every key and its range).

- Calls: go2rtc's own, which oxrtc answers (F12C2): `POST /api/streams?dst=<stream>&src=ffmpeg:<input>#audio=pcma#input=<file|live>`,
  `POST /api/ffmpeg?dst=&file=|live=`, and the stop, an empty `src`. go2rtc must be asked after its modules have registered
  (the adapter waits, then retries on "unsupported scheme"); both servers are given the camera's address as it is
  (`plain_source`): go2rtc 1.9.15 answers `can't find consumer` to a play on a stream whose RTSP source has `#timeout=` (measured).
- oxrtc plays a local file only inside `talk.media_dirs`: the run sets it to the folder of its own files (go2rtc reads any file).
- What is read off the camera (`speaker_analysis.py`): first RTP minus the request on the wall clock, the pace against the audio
  clock, loss and reordering from the sequence numbers, the tone's SNR, the length; for the microphone, the onset of each burst
  against the moment the page opened its fake device. TW02's latency is relative between contenders (the same browser is in
  both); the page's own clock and the loss concealment are F12B4's `mic_probe.mjs`.
- A play that puts no sound at the camera is not an error of the run: its cells say what the contender answered
  (`talk_rows.silent`), so a "codecs not matched" is go2rtc's row.
- Run (smoke only here): `python bench/run.py --scenarios TW01,TW02,TW03,TW04 --servers go2rtc,oxrtc,mediamtx --reps 1 --duration 20`.
  MediaMTX has no run: `unsupported["talk"]` on its adapter says why (its RTSP source skips the camera's back channel).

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
- **Arrivals** (AA02): a webrtc group's `stagger_ms` makes viewer k of the group arrive `k x stagger_ms` after the run
  begins (`startDelayMs` of the probe's job): twenty viewers with `cycles: 1` are twenty fresh sessions eight seconds
  apart, each given up after its first picture. With `always.camera: never` the camera is never started (no
  publisher, no clock read) and a viewer shown nothing is a figure (`no_picture`), not a failed run; the run's
  first picture, its slowest, and for AA03 and AA03H the cost per stream and per delivered picture
  (`always_metrics.cost`) are in the record's `always.run`.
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
  (the folder `OXRTC_OPENIVR_CONFIG` names: `go2rtc.yaml`, else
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
  left out, the row has no verdict). The ESP32 (camera_12) shows both ways a camera can sit against the rate.
  Its pictures are dated on a 25-a-second grid and fill one slot in three to five (D36). In RC5 the
  recorder holds its source, every transcode is told the grid's 25 a second and x264 has 2400/25 kbit of
  budget a picture: about 900 kbit/s of 2400 under all three, nobody is left out. In RC4 the ten viewers ask
  for the transcode at once (cold): oxrtc's first transcode of a source nothing holds is told the pace it
  has seen, 8.3 a second, and sends the rate (2062 to 3212 kbit/s of 2400 in round 2), where go2rtc's and
  MediaMTX's, told 25, send 788 to 1001; they are left out and the rows have no verdict, said so in the row.
  That is a camera of 25-slot dating asked cold, not a transcode that cannot be filled (the sentence this
  replaces, "nobody's transcode can fill the ESP32", was wrong for RC4).
- **Not for publication as is**: the per-run folders (configs, logs) name the
  cameras. Publish `bench/tables.py`'s output and `bench/slim.py`'s run files,
  never a run folder.

## The 24 h soak (S01)

S01 answers one question: after a day with ten cameras and ten viewers, is the server's memory, handle count,
thread count and delivery where they were after the first hours? It is not a ranked row (a flat line has no
"faster"): oxrtc must pass every check below, and go2rtc and MediaMTX are measured the same way so that the
owner can see whether oxrtc's growth, peaks and losses are no worse than theirs. `summarize()` keeps means and
maxima of the whole run, which hide a slow climb; `bench/soak.py` reads the raw samples instead.

### What a run records, and what it cannot

- **The server tree**, every second (`sample.py`): RSS, private bytes, threads, handles, CPU; 86,400 samples, about
  300 bytes each. The sampler holds a week at 1 Hz (`max_samples`).
- **Each viewer's `getStats()`**, every second (`clients/whep_probe.mjs`): a picture track and a sound track, about
  1.2 KB a second. Kept whole for the first hour (`maxStatsTicks`, 3600 readings a viewer); past that the record
  is thinned to every second reading and the spacing doubles (`clients/ticks.js`), so a day ends with 1800-3600
  ticks a viewer 32 s apart, the newest reading always kept. This is not cosmetic: unthinned, ten viewers hold
  a gigabyte of readings in the page, and `JSON.stringify` of that output fails (V8's longest string is 2^29 - 24
  characters) after 24 h, at the very end, with nothing written. `OXRTC_BENCH_MAX_STATS_TICKS=<n>` sets the
  bound for a test of the thinning on a short run; an acceptance run leaves it unset.
- **The result leaves the page in pieces** (`clients/drain.mjs`). One `page.evaluate` cannot return a day of ten
  viewers: measured on headless Edge, three viewers (600,000 frames) take 30 s and ten fail with "Execution
  context was destroyed", at the very end of the run, with nothing written. In slices of 20,000 the same ten
  viewers leave in 3.5 s (90 MB of JSON; `run.py` reads and analyses it in 7 s).
- **Not delivery evidence**: `frames_presented`, `presented_fps` and every row built on the frame list. The probe
  keeps at most 200,000 frames a viewer (`maxFramesPerViewer`, 2.2 h at 25 fps) and S01 decodes no frame code
  (`decode_first: 0`), so those figures describe the first 2.2 h. Delivery is read from the counters of
  `getStats()` (`framesDecoded`, `framesDropped`, `totalFreezesDuration`, `packetsLost`).
- **Nothing is written until the run ends**: the raw JSON is assembled at the end, and the viewers' readings live in
  the browser page until then. A crash of the machine, or of the runner, at hour 20 loses the day; only the
  servers' logs, the camera logs and the run folder's configuration survive. A day is therefore started only on
  a machine that has not crashed that week and is kept awake (below).

### Before starting

1. Free disk: `df -h /k`. A run writes about 130 MB of JSON (samples 26 MB; the frame lists of the first 2.2 h, 56 MB
   for ten viewers; the thinned readings, up to 49 MB: 3600 ticks of two readings at 0.7 KB, ten viewers) and the servers' logs, which the harness does not rotate
   (a camera-side FFmpeg's log is 172 bytes; in the 60 s smoke the servers' logs were 0.6-7.7 KB in all, mostly
   start-up and tear-down lines, so their steady rate over a day is not known before the first hour). Start with at least 10 GB free and look again at the end of the first hour: a log that
   grows by more than 100 MB is a finding, not a number to wait for. Do not raise a server's log level for this
   run.
2. The machine awake and not updating: no sleep, no restart for updates for 26 h (`powercfg /change standby-timeout-ac 0`,
   Windows Update paused), and no other bench or browser proof planned in the window. The owner's NVR (his own six cameras, a browser
   or two) is a load beside the soak that he decides on: the run needs none of his ports, and `machine_cpu_pct`
   in every sample says what the machine was doing.
3. Node, Playwright, headless Edge and the three binaries as for any run (see "Requirements"). `OXRTC_BIN` names
   the build to judge: the tag under test, not a binary a lane is rebuilding.
4. The lock (next section; `bench/.bench-hook` present in this clone) and the quiet machine:
   `bash K:/LABS/CascadeProjects/oxrtc-lanes/bench-lock.sh status`
   must show no busy marker and no compiler.

### The lock and the lanes

`run.py` wraps every run in the hook: `bench-lock.sh acquire <session>/<run id>` before it, `release` after it.
`acquire` lets the lanes already waiting go (90 s), creates `bench.lock` holding `<who> <epoch seconds>` (only if it
does not exist), then waits until no busy marker and no compiler is seen (twice in a row, 20 min at most, after
which it holds the lock anyway and says so). Every lane command goes through `lane-run.sh`, which waits while the
lock exists (9 min a call, then exit 75 "still held" and the lane calls again). For a 24 h run this is what is
wanted: the lanes build and test nothing beside it.

**A lock older than 90 minutes is stale**: `lane-run.sh` and `acquire` both delete it (`5400` s in each). A run
longer than that stamps its own lock again, and nothing has to be started beside it: `quiet.py` rewrites the stamp
every 10 minutes while the run lasts (`<who> <now>`, whole or not at all), for its duration and two hours at most,
so that a hung run's lock still goes stale. It finds the lock as `bench.lock` beside a hook script named
`bench-lock.sh`; another hook names its file in `OXRTC_BENCH_LOCK_FILE`. The runner's log says so if the lock is
found removed (it takes it again: something may have run beside the soak) or held by another (it leaves it: a
second bench run takes the lock after waiting 20 minutes, holder or not).

Two ways to get this wrong:

- **No hook configured.** `bench/.bench-hook` is git-ignored: a fresh clone has none, the run takes no lock at all
  and prints no `quiet machine:` line. Look for `quiet machine: held after ... s` under `run ...` in the log.
- **Starting the soak through `lane-run.sh`.** That marks the machine busy with the soak's own command, so
  `acquire` waits its full 20 minutes for it before holding the lock anyway. `run.py` is started directly.

### Starting a run

One contender a run, in its own invocation, so that a stop or a failure costs one day, not three:

```sh
python bench/run.py --scenarios S01 --servers oxrtc --reps 1 --session soak_<date>_oxrtc
python bench/run.py --scenarios S01 --servers go2rtc --reps 1 --session soak_<date>_go2rtc
python bench/run.py --scenarios S01 --servers mediamtx --reps 1 --session soak_<date>_mediamtx
```

Run it detached with its output in a log (`nohup ... > soak.log 2>&1 &`): the runner prints nothing between "run ..." and
the end. Never pass `--duration` to a run that is to be reported (`--duration` is for smoke runs). With six
repetitions A B B A, as the other rows are judged, the three contenders take 18 days; a soak is judged against
itself (flat or not), so one run each is the plan until the owner decides otherwise (recorded in the ROADMAP).

### During the run

Nothing to do but look, rarely, and nothing that costs CPU: `df -h /k`; the size of `bench/results/<session>/S01_*/server/*.log`;
`bash .../bench-lock.sh status` (the lock held by the soak, no busy marker); the runner and the server's processes
alive (`tasklist`). A lane waiting on the lock for hours is expected. If the machine restarts, the run is lost:
say so, and start again once it has been stable for a day.

### What "done" looks like

`python bench/soak.py bench/results/<session>/S01_<server>_r1_<stamp>.json` prints one line a check and exits 1 when
any fails. The windows are a baseline hour starting two hours into the run and the closing hour (`soak.windows`:
a shorter run scales both down to a twelfth, so a smoke run exercises the same code; its numbers prove nothing).

| Check | Passes when | Why this threshold |
|---|---|---|
| run status, server alive at the end, no fault | `status` is `ok`, the server process was alive when the run ended, `faults` is empty | S01 injects no fault: a restart is a failure, not a measurement |
| sample coverage | at least 98 % of the run's seconds have a sample | a stalled sampler is a hole in the evidence |
| RSS growth | mean RSS of the closing hour minus that of the baseline hour is at most the larger of 10 MiB and 10 % of the baseline | the allocator's plateau and a slow climb are told apart by two windows, not by the whole-run mean; the slope (MiB/h) is printed beside it for the reader |
| handles, threads | the peak of the closing hour is at most the baseline hour's plus the larger of 20 (handles) or 4 (threads) and 5 % or 10 % | a leak per connection or per task is a straight line; this bound is some minutes of one |
| viewers | ten viewers, no page or browser error | |
| delivery, per viewer (picture) | decoded frames a second at least 98 % of the camera's rate over the whole run and over the closing hour; frozen time, dropped frames and lost packets each at most 0.1 % of the whole run and of the closing hour; readings from the first two minutes to the last minute of the probe | a viewer that slowly stops, or starts to freeze late in the day, is caught by the closing window, which the whole-run ratios would average away; a session torn down reports nothing more, so its readings must reach the end |
| sound, per viewer | when the camera has sound: at least 7840 samples a second that came from the network (98 % of 8 kHz), packets lost at most 0.1 % and samples concealed at most 1 %, each over the whole run and over the closing hour; the same coverage of the run | sound that stops or breaks up leaves the picture's figures untouched; samples, not packets, because go2rtc sends G.711 as 7.8 packets a second and the others as 50; the concealment bound is ten times the loss bound, because a jitter buffer conceals a little on a busy machine with nothing lost |

The thresholds are constants at the top of `soak.py`, held by `tests/test_soak.py` (a flat day passes; a leak of
3 MiB an hour, a handle every ten minutes, a thread an hour, a stalled, torn-down or late viewer, freezes or drops
in the closing hour only, sound that stops and a holed sampler each fail). Read them with the references' runs beside oxrtc's: a failing check on a reference is reported as
theirs, and oxrtc's figures are "no worse" when each of its growth and peak figures is at most the reference's
(one run each has no interval: a difference inside the thresholds above is called a tie, never a win).

A stall in all ten viewers at the same second is the browser or the machine until shown otherwise (the machine's CPU
is in each sample: `machine_cpu_pct`); one viewer's, or one camera's, is the server's.

### After the run

`bash .../bench-lock.sh status` (the soak's lock released by the runner; after a runner that was killed, the lock
goes stale 90 minutes later or is released by hand: `bench-lock.sh release <session>/<run id>`), restore what was changed for the day (sleep and update settings), the owner's NVR started again by whoever
stopped it, and the figures written into `docs/BENCHMARKS.md` and the ROADMAP row from `soak.py`'s output.
`bench/results/` stays git-ignored: publish the lines of `soak.py`, never the run folder.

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
