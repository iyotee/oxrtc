# Benchmark plan

Three servers, one bench, one decision: **go2rtc** (in production in openIVR
today), **oxrtc**, **MediaMTX** - and, as a fourth reference, the GPL Rust
reimplementation of go2rtc published in October 2026. The output is a decision
on openIVR's media architecture, made from numbers that anyone can reproduce.

## Phases

| Phase | When | What |
|---|---|---|
| A - Baseline | now | go2rtc 1.9.15 alone, every scenario; freezes the reference |
| B - oxrtc | after M2 | oxrtc on the same scenarios, interleaved A/B with go2rtc |
| C - MediaMTX | after B | MediaMTX on the scenarios it supports (no native transcode: FFmpeg via `runOnDemand`) |
| D - In situ | after C | each server under openIVR itself, with its real viewers, recorder and AI |
| E - Decision | after D | the report, with the rows each server loses |

## Rules (from openIVR's performance campaign)

- Same machine, same binaries of FFmpeg, same media, same minutes: runs are
  **interleaved** (A B A B…), never "baseline this morning, candidate tonight".
  The development machine is shared; background load is read before each run
  and recorded with it.
- Six runs per contender, interleaved A B B A, for a session that judges a row
  against the references; three for oxrtc against itself ("The rule" below);
  report means with 95 % confidence intervals; a difference inside the
  interval is "no difference".
- Never conclude on a quantized median (the live bench's lag was quantized in
  70 ms steps).
- Results are raw JSON with versions, configs and machine facts; the summary is
  generated from them, never hand-edited.
- Publish the rows where oxrtc loses.
- A run mean charges a process for the time it ran. A contender whose
  transcodes start late is charged less CPU and memory than one that shows
  its picture at once (RC4, 2026-11-20: go2rtc's webcam transcodes show their
  first picture 39 to 46 s into a 120 s run, oxrtc's 6 to 9 s, and the
  run-mean FFmpeg rows read 174 % of a core against 220 where the second
  minute reads 235 against 221). Such a row is still published as lost;
  beside it the tables give the same quantity over equal work (W6,
  `bench/work.py`): the CPU per delivered frame and a camera's FFmpeg CPU per
  picture its viewer decoded, and the tree's CPU and memory while every
  transcode runs. On W4's acceptance session (RC4, 3 repetitions) the two
  webcams' FFmpeg CPU per picture reads 30.9 +/- 0.5 and 24.3 +/- 1.5 ms of a
  core against go2rtc's 25.2 +/- 7.0 and 24.0 +/- 3.3 (no difference), the
  children's CPU while every transcode runs 232 against 233 % of a core (no
  difference), and the children's memory then 588 against 543 MiB (lost; that
  build still ran an FFmpeg per camera with sound, W5 removed them).
- **Equal work** (W6). Every contender does the same work, each through its
  own means: the same pictures to every consumer at the camera's rate, the same
  tracks, the same transcodes. Where one cannot, its row says unsupported with
  the reason. **Equal bitrate** (the owner, 2026-11-24, D29 amended): every
  contender's H.264 transcode of a camera is held to the same rate by the bench
  (`bench/bitrate.py`: go2rtc's own `#bitrate=` for go2rtc and oxrtc, the same
  `-b:v R -maxrate R -bufsize R` in MediaMTX's FFmpeg), so that a transcode's
  CPU and memory are no longer lost to a server that simply sends fewer bits:
  told no rate, the same x264 template sent 400 kbit/s under go2rtc against 3993
  under oxrtc from the same webcam (round 1, RC4 camera_11), because FFmpeg's
  rate control reads the pictures' dates each server writes its own way (D36).
  A run whose viewers received less than 80 % of what the transcode can be held
  to (the rate imposed, or the best contender's median run when nobody reaches
  it), more than 125 % of the rate, or no bitrate read, is left out of the
  verdict of that camera's transcode rows, which says so (`bench/equal_bits.py`,
  D29 amended 2026-11-30: go2rtc sent 24 kbit/s of 1800 in RC4 of round 2, and
  met it in four runs of six in RC1).
  Each rate is at least what oxrtc sent at its defaults in round 1 (the others
  are brought up to oxrtc's rate, never oxrtc down to theirs), oxrtc's own
  defaults do not change, and the bitrate each viewer received stays in the
  tables beside the CPU it cost; round 1's tables are the figures at each
  server's defaults. `OXRTC_BENCH_BITRATE=defaults` imposes no rate (an
  experiment). On the real cameras the contenders
  are compared on the same cameras: a session measures the set of cameras
  its first run measured (the ones that answered), ends a scenario when the
  owner disables one of them, and makes a run where one of them does not
  answer an error, not a repetition (bench/README.md, "Real cameras").

## Machines

| Name | What | Why |
|---|---|---|
| DEV | Windows 11, the owner's PC | where openIVR runs today |
| PI5 | Raspberry Pi 5, Linux arm64, Docker | the reference deployment; no H.264 encoder in hardware |
| LNX | a Linux amd64 box (optional) | cgroup-based measurement, `perf` |

## Sources

1. **Synthetic cameras**: `ffmpeg` publishing `testsrc2` with a 12-bit frame
   code burnt into the picture (12 squares of 36 px, top left), audio beeps
   synchronous with a flash; H.264 and H.265, 1080p and 2304×1296, GOP 1 s and
   4.83 s (the owner's cameras: 100/7 fps, GOP 69), plus a 512×288 substream.
   Served by a separate RTSP server process so the camera side is identical for
   every contender.
2. **Replayed recordings** of the owner's cameras, re-encoded with the frame
   code (local only, never committed - they show a home).
3. **The real cameras** (Jooan JA-K12 / XM), for phase D only, gently: they
   ration connections.

## Scenarios

| ID | Sources | Viewers | Measures |
|---|---|---|---|
| B01 | 1 H.264 | 1 WebRTC | CPU, RSS, first frame, latency |
| B02 | 1 H.265 | 1 WebRTC through the H.264 transcode | the same, transcode cost |
| B03 | 10 H.265 + substreams | 10 WebRTC (H.264 transcode) + 10 RTSP readers + 10 preloads | per-stream CPU and RSS - **the reference scenario** (openIVR's shape) |
| B04 | 25 | 50 | scaling |
| B05 | 50 | 100 | scaling |
| B06 | 1 | 50 viewers of the same camera | fan-out cost |
| B07 | 10 H.265 + substreams, G.711 sound at 16 kHz | openIVR's exact layout (`camera_N_src`, `_sub`, `_rec`, `camera_N`): 10 WebRTC with an audio transceiver + 10 recorders on `_rec` + 10 RTSP readers on `_sub` + 10 holds of `_rec` (`audio=opus`, then `video=`) | what B03 leaves out: the relays, the sound transcodes; go2rtc and oxrtc only |
| RC5 | the owner's real cameras, openIVR's layout | 5 browser processes, each with openIVR's live grid (a tile per enabled camera on `camera_N`), the recorder and its hold as in RC1 | **the real case** (D29 as amended): delivery, freezes, first frame, CPU and RSS split server / children, CPU per delivered frame; run in both oxrtc modes |
| L01 | 1 H.264 | 1 browser | glass-to-glass latency, from the frame code; since W1b also the sound the browser holds, how long it holds the picture for the sound, and how far the sound is behind the picture, twice: by the servers' dates (the two tracks' `estimatedPlayoutTimestamp`) and as the viewer meets them (each beep heard, through Web Audio, minus its flash seen; a constant of the measuring path, about 80 ms, is in every contender's figure alike, so it is compared between contenders, not read as an absolute). All three servers name one stream, so the browser synchronises the picture with the sound for each of them (go2rtc, MediaMTX, oxrtc by default); `OXRTC_BENCH_LIP_SYNC=0` runs oxrtc with `webrtc.lip_sync: false`, which the browser does not synchronise (D30). oxrtc dates its sound `webrtc.sound_lag_ms` (20 ms) after its picture since W1c, which the second figure shows and the first cannot (it is built from those dates: add the lag to it); `OXRTC_BENCH_SOUND_LAG_MS=<ms>` runs oxrtc with another value, for a comparison (`0`: dated when it arrived), never for an acceptance run |
| L02 | 1, held by a preload | 1 new viewer, ×20 | time to first frame, warm |
| L03 | 1, cold | 1 new viewer, ×20 | time to first frame, cold |
| HA01 | 1 Home Assistant camera (`hass://` source of a stand-in Home Assistant that forwards each offer to the camera server's WHEP), legacy protocol, cold | 1 new viewer, ×20 | time to first frame, cold, for a source that dials Home Assistant: go2rtc against oxrtc on the one protocol go2rtc speaks (`camera/web_rtc_offer`), emulated by the stand-in's `--legacy` and said so in the table: *Home Assistant up to 2024.10 emulated: no current Home Assistant speaks go2rtc's protocol*. go2rtc waits for ICE gathering before it sends its offer; oxrtc sends it at once. CPU and RSS of the server's tree (the stand-in and the camera server are processes of their own). MediaMTX: no run, it has no Home Assistant source |
| HA01C | the same, current protocol (Home Assistant 2026.11: `camera/webrtc/offer`, trickle both ways) | 1 new viewer, ×20 | HA01 on the protocol a current Home Assistant speaks. oxrtc only: go2rtc 1.9.15's `hass://` fails against every release since 2024.11.0 (D126), MediaMTX has no source: rows without verdict because the references cannot do it, each with its cause |
| HA02 | no configured stream: each viewer makes its own through the RTSPtoWeb shim, as Home Assistant's older `rtsp_to_webrtc` integration does (`rtsp-to-webrtc` 0.6.1 `offer_stream_id`: `GET /streams`, `POST /stream/<id>/add` with the camera's RTSP address when the stream is not listed with it, `POST /stream/<id>/channel/0/webrtc` with the offer as base64 in the form field `data`, the answer base64 text) | 1 new viewer, ×20 (8 s apart: the server drops its idle source) | time from the first request to the first presented picture, with the shim's own calls apart: the listing and the add, and the offer's POST to its answer; CPU and RSS of the server's tree. go2rtc lists nothing so it adds (and replaces the stream) at every viewer, oxrtc lists the stream it made and adds it once. MediaMTX: no run, it has no RTSPtoWeb shim |
| HA02W | the same through the older RTSPtoWebRTC server's one request, `POST /stream` with `url` and `sdp64` (an ephemeral stream made for the address) | 1 new viewer, ×20 | HA02's figures on the older protocol. oxrtc only: go2rtc 1.9.15 answers `307` to `/stream/` and then `400`, MediaMTX has no such route: rows without verdict because the references cannot do it, each with its cause |
| HA02L | the `rtsp-to-webrtc` 0.6.1 client library itself (a venv of its own, `python -I`), one event loop | 50 sequential offers of a real browser's SDP | offers the library failed, the time of the whole offer (mean, P95, max), the client it picked, and the management path only a shim that lists its streams can take (`list_streams`, `update_stream`, `delete_stream`); CPU and RSS of the server's tree. go2rtc: no failure and an empty list, `update_stream` refused |
| HA02K | oxrtc's shim registry with `api.rtsp_to_web_max` 200 | 200 streams added, one more refused; 100 warm-up then 1000 add-and-delete cycles; an ephemeral stream's idle removal | the cap's status (`429` for an add, `503 too many shim streams` for an ephemeral stream), the server tree's RSS and open handles before and after the cycles (a growth past 25 MiB or 40 handles is an error), streams left behind (none), the ephemeral stream gone after `api.rtsp_to_web_idle_s`. oxrtc only: go2rtc has no registry (its add replaces a stream) and MediaMTX no shim |
| HA03, HA03M, HA03H, HA03S | the same camera, oxrtc's `#mode=webrtc`, `mjpeg`, `hls`, `snapshot` | 1 viewer, 6 cold starts each held 10 s | informational: first frame and glass-to-glass latency of each of oxrtc's own modes of one Home Assistant camera (a JPEG picture reaches the WebRTC viewer through the H.264 transcode). go2rtc 1.9.15 and MediaMTX 1.21.3 have no such modes |
| OV01 | 1, 16 and 64 `onvif://` sources of one fixture ONVIF camera (a Python SOAP device with WS-Security digest, Device, Media and Media2 answers, whose GetStreamUri points at the camera server's RTSP stream through a relay of its own) | every stream requested at once, 16 RTSP readers, one camera restart | time from each stream's first request to its first keyframe (median, P95, slowest), the SOAP calls and connections the CAMERA counts for each source (a count of the device, not of the server), idle CPU and RSS with the sources configured, CPU and RSS while 16 readers read, and the time for a new reader to get a keyframe after the camera restarts with another set of profile tokens and its RTSP stream on another port (the resolve refresh), with the SOAP calls that took. go2rtc 1.9.15 and oxrtc; MediaMTX has no ONVIF: its rows are "unsupported by the reference", neither a row oxrtc loses nor one it has no verdict on |
| OV02 | 1, 64 and 256 configured streams served as an ONVIF device (`/onvif/device_service`, the Media services) | the SOAP load client at 1, 16 and 128 requests in flight, 30 s each, GetProfiles, GetStreamUri, GetSnapshotUri and GetDeviceInformation | requests a second, median and P99 latency, errors by kind, CPU and RSS of the server's tree, the memory the load left behind, and a CORRECTNESS gate: an answer for a profile that does not exist (go2rtc makes an address up), a Media2 request answered with the Media1 body (go2rtc does that), and every sampled answer read by onvif-zeep-async 4.3.0's deserializer (a gate that did not run says so). Throughput of wrong answers is not throughput. The ONVIF credential rides every request: oxrtc checks it, go2rtc asks for none. MediaMTX: no ONVIF |
| OV03 | 1, 10 and 50 fixture devices answering a WS-Discovery Probe on the Hyper-V interface only (some with two XAddrs, one with `0.0.0.0`, one with a link-local IPv6 address) | one `GET /api/onvif` a size; for oxrtc alone, Probes at 200 a second for 10 s | time to the answer (go2rtc listens a fixed 5 s, oxrtc answers when the devices have stopped answering), devices found at an address a client can reach, entries with a wrong address, devices missing, duplicates, entries that were not the fixture's (counted, never named: the owner's LAN is never probed on purpose, and oxrtc's discovery must be pinned to the fixture's interface by a key or the scenario is not run). The responder row is oxrtc's alone (go2rtc holds no socket on port 3702, measured; MediaMTX has no ONVIF): Probes answered a second, CPU and RSS under the flood |
| WR01, WR01M | 2 H.264 1080p cameras (14.3 fps, GOP 69) PULLED over WebRTC (WHEP) from a go2rtc camera server (WR01) or a MediaMTX one (WR01M): camera 1 cold, camera 2 watched | on camera 1, 10 viewers one after the other, 12 s apart (longer than MediaMTX's 10 s `sourceOnDemandCloseAfter`, or its second viewer finds the pull still up); on camera 2, 1 viewer that stays | cold first frame of a pulled camera, decomposed from the viewer's side (POST to answer, to ICE connected, to the first track, to the first picture: a server that answers after its upstream is connected shows the pull in the answer, one that answers at once shows it after the first track), and the glass-to-glass latency of a pulled camera by frame code; CPU and RSS of the tree (`bench/scenarios/WR01.yaml`, F29 WQ2) |
| WR02S, WR02, WR02L | 1, 4 and 16 H.264 1080p25 cameras pulled over WebRTC from a go2rtc camera server | 1 WebRTC viewer on each camera, the first decoding the frame code | the cost of pulling: tree CPU, RSS, pictures delivered, freezes and dropped frames, tree CPU per picture delivered (`work.py`); the slope between the three sizes is the cost of one more pull |
| WR03 | 1 pulled camera | 20 WebRTC viewers | B06 with the camera pulled: one pull fanned out to twenty viewers (CPU, RSS, first frame, frames presented, freezes, latency) |
| WR04 | 1 pulled camera, the media crossing a relay that loses 1 percent of the datagrams, in both directions | 1 WebRTC viewer | pictures presented, waits over 1 s between two pictures, the longest wait (the worst recovery; a wait still running when the run ends counts), source pictures that never arrived, latency; the relay (`bench/clients/udp_impair.py`, F29 WQ3) counts every dropped datagram by kind and SSRC (`impair` of the run record) and the share it dropped is a row of its own, equal for every contender |
| WR04H | WR04 at 5 percent loss | 1 WebRTC viewer | the same rows as WR04 |
| WR05 | 1 pulled camera whose UPSTREAM (the camera server with its cameras) is stopped for 10 s then 60 s and started again on the same ports (`faults: {target: upstream}`) | 1 WebRTC viewer that reconnects as openIVR's live view does | R01's method with the pull's own WebRTC session cut: from the upstream's return to the viewer's next NEW picture (the frame code read) |
| WR06 | 1 pulled camera over go2rtc's WebSocket dialect (`webrtc:ws://.../api/ws?src=`) | 1 WebRTC viewer | first frame, latency, CPU and RSS for go2rtc and oxrtc; MediaMTX has no such dialect (its WebRTC source is WHEP only: `ws://` and `webrtc:` are refused as an invalid source, measured 2026-12-14): its run is not made and the cause is in the session's list of skips |
| WR07, WR07M | 1 pulled camera from a camera server whose WebRTC accepts TCP only (go2rtc `listen: <host>:<port>/tcp`, WR07; MediaMTX `webrtcLocalUDPAddress: ""`, WR07M) | 1 WebRTC viewer | what a pull over ICE-TCP does: the contender that cannot says so by name with the cause measured on its binary, never as a lost row |
| WR08 | 8 pulled cameras, the upstream stopped for 3 s and started again every 10 minutes (143 times) | 8 WebRTC viewers that reconnect, 24 h | S01's soak (`bench/soak.py`) for a pull that reconnects 143 times: RSS, handles and threads growth, delivery, recovery of every restart. Run once in the full session, not in the quick pass |
| W8 | 1 H.264, groups of 160 pictures (6.4 s), every keyframe held 600 ms by `bench/cams/stall_proxy.py` | 4 viewers in one browser | the XM cameras' stall without opening them (D70): frames presented and dropped and freezes per viewer, and the latency a viewer pays for it |
| W8T | W8's camera and its stall | 4 viewers of its H.264 transcode | the same through an encode, whose own keyframes are not the camera's (D70) |
| R01 | 1 | 1 | camera killed for 10 s, 60 s, 30 min: time from its return to its first NEW picture in the browser (the frame code read on every viewer: a frozen keyframe a server replays on the frozen browser's keyframe request is not a recovery, `run.recovery_ms`, since 2026-11-18) |
| R02 | 10 | 10 | all cameras drop together: reconnection storm |
| R03 | 1 | 4 WebRTC viewers, the first behind netem (2 % loss, 300 ms each way) | the other viewers unaffected; ready on Linux (the WSL2 lab, `bench/netem/run_r03.sh`), smoke-proven 2026-12-22, closing round not run (see "R03, the netem smoke") |
| S01 | 10 | 10 | 24 h soak: RSS, FDs, tasks, frames dropped |
| REC1, REC1T | 1 and 10 H.264 + AAC cameras (1080p25), recorded in 20 s segments of 1 s parts for 120 s | none: the recording is the load | the cost of recording (F19B2): tree CPU, RSS, private bytes, handles, threads, bytes and operations written a second, bytes on disk per source bit, first file's delay, segment length error, pictures recorded over pictures the camera made (the frame code decoded from the files), and the durability lag. Contenders: oxrtc, MediaMTX, go2rtc + the FFmpeg segment muxer (its own column) |
| REC2 | a tree of 1000 segments (100 minutes) built from one MediaMTX-written segment | `/list` cold and warm, the first byte of a 10 minute `/get` at the start and the middle, eight clients reading it at once | playback at scale (`bench/rec_client.py`): latency, time to first byte, bytes a second, CPU and RSS meanwhile. oxrtc and MediaMTX; go2rtc has no playback and its cells say so |
| REC3 | 1 camera recorded in 20 s segments of 0.5 s parts over a 1000-segment store | the server killed (kill -9) 13 s into a segment, ten times, restarted each time | what the file holds after the kill (opens, data lost against the part length), the time to write again and to `/list` the store |
| REC4, REC4S | 1 camera, 10 s segments deleted 30 s after they close (REC4), 3 s deleted after 12 s (REC4S: the plan's own, which oxrtc's `record.segment_seconds` of 10 or more refuses, so its run is an error and that is its row), 5 minutes | the directory polled every 100 ms | retention: files held (bounded), the age of each deleted file against the asked age, bytes on disk, CPU of cleaning |
| REC5 | 10 cameras recorded onto a 64 MiB tmpfs. **Needs Linux** (`mount`, as root) | none | what a server does when the disk fills: alive, still writing, log lines a second, CPU, space left free |
| S02 | 3 cameras recorded 24 h, 60 s segments deleted after 600 s | a `/list` and a `/get` of the newest 10 s every minute | the recording soak: S01's growth figures, the disk bound, every probe answered. The 24 h run belongs to the closing bench |
| X01 | 1 H.264 | 1 WebRTC + 1 RTSP reader on 127.0.0.1, started with each phase; the misbehaving clients on 127.0.0.2 and up | a load and limits test on loopback, against the bench's own instance of each server: idle and slow connections, 1 MiB requests, bursts of sessions left unfinished; whether the normal viewer and reader are still served, and the server tree's memory, CPU, handles and threads (`bench/scenarios/X01.yaml`) |
| H01 | 1 H.264 + AAC, a keyframe a second | hls.js 1.7.4 (dash.js 5.3.0 for oxrtc's DASH) in headless Edge, per variant (fMP4 Low-Latency, MPEG-TS, DASH) | HLS latency by frame code (mean, P95), first picture, frames dropped, the server tree's CPU and RSS - go2rtc `&mp4`, MediaMTX Low-Latency HLS, oxrtc |
| H02 | 20 H.264 + AAC cameras, none read before | one hls.js player a camera, one after the other, each started a second plus a spread of one group after the last | the HLS first picture of a cold camera: mean, P95, slowest, readers without a picture |
| H03 | 1 H.264 + AAC | 100 plain HLS readers (no browser; a session each) | server tree CPU and RSS, readers served, segments and megabytes each read |
| M01 | 4 cameras: H.264 + A-law 16 kHz, H.264 + Opus, H.265, H.264 + AAC | go2rtc's own player (`stream.html?mode=mse`, /api/ws) in headless Edge: a cold viewer, a second joining 7 s later | MSE first picture cold and joining, latency, frames dropped, sound decoded, CPU, per case; go2rtc and oxrtc (MediaMTX has no MSE) |
| M02 | 1 H.264 + AAC | `<video src=stream.mp4>`: a cold viewer, a second joining | first picture, latency, CPU; go2rtc and oxrtc |
| J01 | 1 H.264 | stream.mjpeg held by 1, 5 and 10 plain readers; one browser `<img>` | first picture, pictures a second after the first 3 s, the server's CPU and its FFmpeg's, Motion JPEG latency; go2rtc and oxrtc |
| J02 | 1 H.264, held by a preload | 20 frame.jpeg requests from a page | time to the picture and the picture's age by frame code (speed weighed against freshness); `start=next` (D60) an information variant; go2rtc and oxrtc |
| O01 | 1 | - | start-up to a 200 on the API and to the first RTSP DESCRIBE answered (5 starts); the binary's size |
| O02 | 0, 10 and 100 configured streams | none | resident memory of the idle tree (and threads, handles) |
| O03 | 1 H.264 (the substream) | 1,000 RTSP readers over TCP | server tree CPU and RSS, pictures delivered in one window for all readers, RTP packets lost (gaps in the sequence numbers), readers short, readers that could not play |
| PW1 | 1 browser camera by WHIP (headless Edge, the camera's own picture and beep as its fake camera and microphone: 1280x720, 25 a second, a keyframe a second, Opus; H.264 pinned, held to 2500 kbit/s) | 1 WebRTC (WHEP) | publisher: connect time (POST to connected), answer time, the rate the browser actually sent; viewer: first frame, glass-to-glass latency by frame code read against the publisher's own screen; the server tree's CPU and RSS, and per publisher (`bench/scenarios/PW1.yaml`) |
| PW2 | 10 browser cameras by WHIP (one Edge, ten connections) | 10 WebRTC + 10 RTSP readers | B04's method with the cameras publishing: tree CPU and RSS (per publisher too), pictures delivered, frames dropped, freezes |
| PW3 | 1 browser camera that leaves for 10 s (session DELETEd) and returns on the same stream | 1 WebRTC, reconnecting as openIVR's live view does | R01's method: from the publisher's new POST to the viewer's next NEW picture |
| PW4 | 1 browser camera through each server's OWN publish page (go2rtc `webrtc.html`, MediaMTX `/<name>/publish`, oxrtc's go2rtc-compatible page), H.264 pinned | 1 WebRTC | connect time from the page's own offer, first frame, latency, CPU; a contender with no page has no run |
| PW4U | PW4 with the codec left to the browser and the page | 1 WebRTC | what each server answers (VP8, AV1 or H.264) and what that costs |
| AA01 | 1 H.264 1080p 25 a second with A-law sound, cut for 10 s then 60 s; `always:` on (MediaMTX `alwaysAvailable`, oxrtc `always_available`; go2rtc has no feature: its freeze is the row) | 1 WebRTC + 1 RTSP reader that never reconnect | from the camera's stop to the first slate picture, from its return to its first new picture, the slate pictures shown, the longest wait for a new picture, decoder errors, connections lost (0 expected) (`bench/scenarios/AA01.yaml`, F24B2; ready: oxrtc's own row is the section once F24P2 wires it into the binary, until then oxrtc runs as it does without it) |
| AA02 | a camera that never started | 20 WebRTC viewers eight seconds apart | the first picture of a viewer of a dead camera, and the arrivals shown none (F24B2) |
| AA03 | 25 away streams | 1 WebRTC + 1 RTSP reader each | what a slate costs: tree CPU, RSS, handles and threads per stream and per delivered picture (F24B2) |
| AA03H | the same 25 away streams, `hold`, nobody reading | none | what a held stream costs with no reader: tree CPU, RSS, handles and threads per stream (F24B2) |
| AA04 | a flapping camera (up 10 s, down 10 s, nine times) | 1 WebRTC + 1 RTSP reader that never reconnect | camera pictures shown twice, decoder errors, the worst lip-sync offset in the 5 s after each return, the bytes a viewer received (F24B3) |
| AA05 | an FFmpeg RTSP publisher that leaves for 10 s and returns, six times (`ingest: rtsp`) | 1 WebRTC + 1 RTSP reader that never reconnect | AA04's figures across a publisher's life (F24B3); MediaMTX has `alwaysAvailable` on a publisher path |
| RM01 | 1 camera that PUSHES by RTMP (H.264 1080p25, GOP 25, no sound; one FFmpeg `-re -c copy -f flv`, the camera's own picture and frame code) | 1 WebRTC | publisher start to the first keyframe at the server's RTSP output (FFmpeg's own start included, the same for every server), the viewer's first frame, glass-to-glass latency by frame code against the emitter's clock, CPU and RSS of the server tree, CPU per delivered frame (`bench/scenarios/RM01.yaml`) |
| RM01A | RM01 with AAC sound in the FLV | 1 WebRTC | the same rows, scored on the picture only: neither reference converts AAC to Opus, so the browser receives no sound from them and a sound row would compare a server that drops the sound with one that does not |
| RM01P | RM01 with A-law sound in the FLV | 1 WebRTC | the same rows; go2rtc's FLV reader takes AAC only and ignores A-law, MediaMTX carries G.711: a sound row is "no verdict because the reference does not carry it", with that cause; oxrtc's native audio (D37) reaches the viewer |
| RM02 | RM01's publication, no sound | 1 RTSP reader (ffprobe counting packets) | delivery (packets a second, none lost), the harness's first keyframe at the output, CPU and RSS with no browser on the machine |
| RM03 | 50 cameras that push by RTMP (H.264 1080p25, no sound), `partial: true` | 50 RTSP readers, one a stream | tree RSS and CPU (per publication too), the readers' packets, how many publications the server took before refusing (`publications shown at the output`: a server that refuses some is a result, not an error), publisher restarts; the machine's whole CPU is read beside the server's as B05's notes say |

No browser viewer receives H.265: Edge 157 offers no H.265 in WebRTC, headless
or not (measured 2026-11-14). An H.265 camera is watched through the H.264
transcode, as openIVR's live view does, so B02 and B03 measure that path.

MediaMTX does not transcode: B02 and B03 run it with
FFmpeg spawned by `runOnDemand`, which is how a NVR would deploy it. That
difference is reported, not hidden.

## Measurements

- **CPU**: process tree CPU time per second of run (server + its FFmpeg
  children), normalized per core; on Linux also cgroup `cpu.stat`
  (`nr_throttled` first - see the Pi 5 lesson).
- **Memory**: RSS and private bytes of the tree, sampled each second; growth
  over the soak (S01: the closing hour against a baseline hour, with the
  handle and thread counts and each viewer's delivery, by `bench/soak.py`;
  the runbook and the pass criteria are in `bench/README.md`, "The 24 h soak").
- **First frame**: from the WHEP POST to the first decoded frame
  (`requestVideoFrameCallback`), in a headless Edge/Chromium.
- **Glass-to-glass**: the frame code read in the browser against the emitter's
  clock (calibrated once per publisher start), per frame; mean and P95.
- **Delivery**: `getStats()` each second - frames decoded/dropped, jitter
  buffer delay, packets lost; RTSP readers count frames with `ffprobe`.
- **Recovery**: time from the source's return to the next frame in the browser.
- **Recording** (F19B1 and F19B2, PLAN-F19-REC.md; the scenarios are listed above and their method is in
  `bench/README.md`, "The recording scenarios". The go2rtc column of these rows is go2rtc with the FFmpeg segment
  muxer beside it, since go2rtc has no recorder; a playback row's go2rtc cell says it has no route):
  files and bytes written, the delay before the first segment appears, the error between a
  segment's measured and asked length, bytes written per bit the source emits (near 1 is a
  straight copy), and the durability lag - how far the newest byte on disk trails the wall
  clock, polled every 100 ms while the run records (`bench/durability.py`). Three contenders:
  MediaMTX's own recorder, oxrtc's (`record:`/`playback:`, once landed), and `go2rtc_ffmpeg`
  (`bench/servers/ffmpeg_seg.py`) - an FFmpeg segment muxer on go2rtc's RTSP output, how a
  go2rtc user records in practice, go2rtc itself having none.

## HLS as a source (HS01, HS02)

The camera of these scenarios is an HLS origin (`cameras.origin: {kind: hls, ...}`, `bench/hls_keys.py`). One
FFmpeg per camera reads the camera's media at real time and has both outputs: the RTSP publication the emitter's
clock is read from, as in every scenario, and the HLS packaging (2 s segments, a window of 6, served by
`bench/hls_src/origin.py`, which logs every request). The latency is therefore against the instant the camera
emitted the picture, segment wait included. A server is read once a full window is listed.

| ID | Camera | Viewers | Measures |
|---|---|---|---|
| HS01 | 1 H.264 1080p 25 fps and AAC, MPEG-TS segments of 2 s | 1 WebRTC, 120 s | cold first frame (the source starts for the viewer), glass-to-glass latency, CPU, RSS, requests a second at the origin |
| HS02 | the same, fMP4 (CMAF) segments | 1 WebRTC | the same |

Contenders: `go2rtc` (its own reader), `go2rtc_ffmpeg` (`ffmpeg:<url>#video=copy`, its README's advice for HLS),
`mediamtx` (`sourceOnDemand: yes`), `mediamtx_always` (the source connected all along), `oxrtc` (its own reader) and
`oxrtc_ffmpeg`. A server that cannot read an origin is skipped with the cause, never counted as beaten: go2rtc's
own reader hands every segment to its MPEG-TS probe (no HS02 row of its own), and oxrtc's own reader is tried on
the binary under test (`servers/oxrtc_probe.py`, `hls_missing`) until it lands. In `bench/tables.py`
(`bench/hls_rows.py`) the native rows compare oxrtc with MediaMTX and with go2rtc at its best, row by row, of its
two paths; the `through ffmpeg:` rows compare oxrtc's and go2rtc's FFmpeg paths with each other.

No session of these scenarios is published yet.

## Harness (`bench/`)

```
bench/
  cams/            synthetic camera publishers (ffmpeg + frame code), media builder
  servers/         one adapter per contender: config generator, start, stop, health
    go2rtc.py  mediamtx.py  oxrtc.py  rust2rtc_gpl.py
  clients/         WHEP browser probe (Playwright), RTSP readers, preload driver
  scenarios/       one file per scenario ID, declarative
  sample.py        process-tree CPU/RSS sampler (psutil)
  run.py           interleaved runner: scenario × server × repetitions
  report.py        JSON → markdown tables with confidence intervals
  results/         raw output (git-ignored)
```

Since 2026-12-08 the harness also drives cameras that **publish into** the server
under test and RTMP and HTTP-FLV readers of it (`bench/README.md`, "Publication
and RTMP"), and, since 2026-12-13, **browsers that publish by WHIP** (PW1 to PW4U,
`bench/README.md`, "Browser publishers (WHIP)"). The RTMP ingest scenarios RM01 to RM03 (RM01A and RM01P are RM01 with AAC and A-law
sound) were each run once for 20 s on go2rtc and MediaMTX on 2026-12-15 to prove that they
measure (smoke runs, never reported); oxrtc was skipped for want of an RTMP listener (SRV3,
`servers/oxrtc_probe.py` asks the binary what it serves). RM04 and RM05 (readers) are listed
when each has run once.

How RM01 to RM03 are scored, by the rules above (six A B B A passes, 60 s windows, the quiet-machine
hook, each contender's build named in the session): the first-frame, latency, CPU, RSS and
delivery rows are scored won, tied, tied behind or lost by the bench's own verdict (a tie only
inside the noise of three or more A B B A passes, and listed); RM03's CPU and RSS belong to the D29
count as B04's do (fifty publishers are fifty cameras, not a stress row); `publications shown`
is higher-is-better and a contender that took every publication ties with another that did. A row
whose reference cannot do the thing (a sound it drops, a feature it lacks) is "no verdict because
the reference does not carry it", said with its cause, never hidden. The full runs are the closing
bench's, alone on the machine with every lane's code merged.

It reuses what the live bench of 2026-11-09 proved: one publisher process per
camera emitting main and substream together (two processes start apart and skew
every comparison), the calibration of the emitter's clock, the frame-code reader
in the page, and killing processes through `psutil` (a Git Bash `kill` misses the
real FFmpeg behind the Chocolatey shim).

## The decision

The report ends with a recommendation for openIVR, one of:

1. stay on go2rtc (oxrtc does not earn its maintenance cost);
2. switch to oxrtc (it wins the reference scenario and loses nowhere that
   matters to a NVR);
3. switch to MediaMTX plus FFmpeg (it wins, and the transcoding gap is worth
   closing in openIVR);

with the scenarios that decided it. Security is scored on the threat-model
table (controls present and tested), not on language.

## Session of 2026-11-17 (phase B and C, final)

go2rtc 1.9.15, oxrtc 0.1.0 (release build of `v0.1.0`) and MediaMTX 1.21.3 on the owner's Windows PC, one at a time, interleaved A B B A, three repetitions, full durations:

- **Real cameras** (`bench/results/final-real-2026-11-17`): RC1-RC4 on the owner's six cameras with openIVR's exact layout (`bench/scenarios/RC1.yaml` to `RC4.yaml`, source URLs read from openIVR's config at run time, never stored).
- **Synthetic** (`bench/results/final-synthetic-2026-11-17`): L01, R01, R02, B04, B05, B06. The ten runs scheduled last failed the first time because the session driving them expired (no process could be started); they were run again the same morning and the failed attempts are in `_failed-login-expired/`, not counted.

The two-way tables are generated by `bench/tables.py`. Decision: **option 2, switch to oxrtc**. It wins the reference rows (L01 55 ms against 435 ms for go2rtc and 106 ms for MediaMTX: measured while oxrtc's answer named a stream per track, which left the browser's lip sync off for oxrtc alone; since W1 names one stream the row is a tie with MediaMTX, 102 against 140 ms, and still one since W1b with lip sync on, 82.4 +/- 25.8 against 110.0 +/- 16.3, oxrtc the lower in each repetition; with `webrtc.lip_sync: false` it is won, 8.3 against 117.3 ms; roadmap M4 and D30; warm first frame of the XM cameras 0.2 s against 5.3-5.6 s; the server process 11 % of one core against 98 % with openIVR's full layout) and loses five rows that do not decide an NVR, listed in the roadmap as R46. Not run: S01 (24 h soak, nine days for three servers), R03 (the netem smoke of 2026-12-22 ran once, no verdict: see "R03, the netem smoke"), X01 (not implemented).

## Session of 2026-11-23 (round 1, the full bench again)

go2rtc 1.9.15, oxrtc 0.2.0 (release build of `fc106eb`, pinned for the round) and MediaMTX 1.21.3 on the owner's Windows PC with his NVR running, one at a time, interleaved A B B A, **six repetitions**, full durations; each run took the lanes' bench lock (no compiler and no other measured job beside it):

- **Real cameras** (`bench/results/real-2026-11-23-r1`): RC1-RC5 on the owner's six cameras (all six answered), RC5 being the real case (five Edge processes on openIVR's live grid, W6).
- **Synthetic** (`bench/results/synthetic-2026-11-23-r1`): B01-B07, L01-L03, R01, R02 (MediaMTX skipped in B07: it cannot express openIVR's layout). B02 and B03 were run again after `66eef36` (MediaMTX's synthetic transcode lacked openIVR's `-fps_mode passthrough` and repeated pictures); the first runs are in `_mediamtx-repeated-pictures-B02/` and `-B03/`, not counted.
- **Live mode** (`OXRTC_BENCH_LIP_SYNC=0`): `real-live-2026-11-23-r1` (RC5) and `synthetic-live-2026-11-23-r1` (L01, B07), for each mode against its peer (`bench/peers.py`).
- Two crashes (18:57, 22:13) and a reboot (23:40) cut a run each time; the cut scenario was run again whole, the partial runs kept in `_partial-*/`. After the reboots the owner's NVR used about half a core more: the B03 rerun saturated the machine for every contender (latency 9.5-13 s for all three), and the live-mode B07 is not comparable with the default one.

Scoreboard (`bench/scoreboard.py`), the D29 count: **352 rows, 106 won, 185 tied, 4 tied behind, 16 lost, 41 without verdict**; stress rows (B05, B06) 26: 14, 4, 2, 2, 4; the live-mode sessions apart, 106 rows: 27, 57, 2, 5, 15. L01 with lip sync on is won on both rows (79.3 +/- 3.7 ms against MediaMTX's 115.5 +/- 5.6, P95 105.8 against 136.6; go2rtc 480.3), which ticks W1b and W1c. The lost rows: the webcams' and the fan-out's FFmpeg CPU (RC1, RC4; oxrtc's encodes send 2 to 10 times go2rtc's bitrate), RC5's longest gap on camera_1 and frames dropped by the browser (the XM cameras' late keyframes), B03's and B07's FFmpeg memory and B07's tree CPU, B07's frames dropped, and L03's cold first frame; the list with the three values is in [PARITY.md](PARITY.md), "The bench". Not run: S01 (24 h soak, 18 days at six repetitions), R03 (the netem smoke of 2026-12-22 ran once, no verdict: see "R03, the netem smoke"), X01 (not implemented).

## Session of 2026-11-24 to 2026-11-30 (round 2, the full bench at equal bitrate)

go2rtc 1.9.15, oxrtc 0.2.0 (release build of `7ccd91f`, pinned for the round; the bench at `684726a`) and MediaMTX 1.21.3 on the owner's Windows PC, one at a time, interleaved A B B A, six repetitions, full durations, each run under the lanes' bench lock. Two changes from round 1, both the owner's (2026-11-24): every contender's H.264 transcode of a camera is held to the same bitrate (`bench/bitrate.py`, D29 amended: at least oxrtc's own round-1 mean, never oxrtc's lowered), and the owner's NVR was stopped for the measured runs (`nvr.py stop bench-round-2` 2026-11-24 15:37:22, back 2026-11-30 09:07:58; stopped again 09:11:57 for the reruns, back 14:53:51).

- **Real cameras** (`bench/results/real-2026-11-24-r2`): RC1-RC5; camera_12 (the ESP32) did not answer the first run of RC1 and RC2 and is "unreachable" there for all three.
- **Synthetic** (`bench/results/synthetic-2026-11-24-r2`): B01-B07, L01-L03, R01, R02 (MediaMTX skipped in B07).
- **Live mode** (`OXRTC_BENCH_LIP_SYNC=0`): `real-live-2026-11-24-r2` (RC5; camera_4 and camera_12 unreachable) and `synthetic-live-2026-11-24-r2` (L01, B07).
- Run again whole, the earlier runs kept aside in `_contaminated-*/` or `_partial-*/` and not counted: B04, B05, B06, B07, L01, L03 and R01 (a lane's F6P probes ran beside some runs before the lock was made exclusive on 2026-11-25), then B04, B05, B06, R02 and the live RC5 again on 2026-11-30 (two bench chains had alternated on the lock and a waiter took it after its time limit: the start and end times of every run file found kept runs measured beside another bench run), RC3 (the owner's reboot), the live L01, B07 and R01 (two unexpected stops of the PC, 2026-11-25 and 2026-11-29). The final check over 583 run files finds no counted run beside another.

Scoreboard (`bench/scoreboard.py`), the D29 count: **343 rows, 129 won, 159 tied, 3 tied behind, 9 lost, 43 without verdict** (round 1: 352, 106, 185, 4, 16, 41); stress rows (B05, B06) 26: 12, 7, 1, 2, 4; the live-mode sessions apart, 90 rows: 36, 31, 2, 6, 15. L01 with lip sync on is won on both rows (70.5 +/- 10.3 ms against MediaMTX's 110.6 +/- 5.5, P95 90.6 against 131.1; go2rtc 605.1). The lost rows: RC4's two fast webcams' FFmpeg CPU (go2rtc's encoder sent 24 and 26 kbit/s of the 1800 and 4000 imposed, oxrtc's 3719 and 7052: not at equal bitrate in fact), RC5's recorder rate of camera_1 and camera_2 (MediaMTX's recorder reads 14.5 and 14.6 pictures a second of cameras that make 14.3), RC5's frames dropped by the browser (the XM cameras' late keyframes), and B03's and B07's memory (tree RSS mean and FFmpeg RSS while every transcode runs; their CPU rows are won). Tied behind: RC4 camera_12's FFmpeg CPU, B04's frames presented and frames dropped. The list with the three values is in [PARITY.md](PARITY.md), "The bench". Not run: S01 (24 h soak, 18 days at six repetitions), R03 (the netem smoke of 2026-12-22 ran once, no verdict: see "R03, the netem smoke"), X01 (not implemented).

### P1 BENCHFIX (2026-12-01): the rows the bench itself had wrong

Five rules and three harness changes (D61; bench/README.md says how each is read):
a packet reader's rate is the packets that arrived in a window of wall clock (RC5's
recorder rows, lost to MediaMTX because its republished stream steps its dates back,
are ties); RC4's share of the source rate falls back to RC5's recorder for a camera
RC1 lacks; L01's lip-sync rows have a direction in the default mode only, the live ones
stay information; percent rows have a 0.01-point resolution floor, applied both ways;
B04 to B06 show the viewers' latency, mean jitter buffer and PLI as information rows;
a counted real session stops, naming the camera, when one of its cameras does not
answer (`--accept-silent-cameras` is the knowing exception, written into the session);
B07 gives MediaMTX openIVR's layout (`camera_N_src` native, `camera_N_rec` an FFmpeg copy
with Opus on demand, `camera_N` an FFmpeg H.264 1080p with Opus, the substream), so its
column is no longer "cannot express the layout". The session folders of this lane are
`p1-*-2026-12-01`; the figures are in the lane's report and in ROADMAP.md.

## X01, misbehaving clients (2026-12-02 and 2026-12-07)

A load and limits test on loopback, each server alone, at its default limits. "Served"
means that the normal viewer (a headless Edge on WHEP) and the RTSP reader started
during the phase both got their pictures or packets: at least 0.8 of the baseline's
pace and, for the viewer, never 2.5 s without a picture. Memory is the server tree's
largest growth during the phase and, where it matters, what stayed after it.

One run of oxrtc before D73 (0.3.0 at a042684, built with the GNU toolchain while MSVC
was gone from the PC), one after (`main` at bcd4150, MSVC release, session
`x01-after2`, under the machine's bench lock), two runs each of go2rtc 1.9.15 and
MediaMTX 1.21.3 (2026-12-02).

| Phase | oxrtc before | oxrtc after | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|---|---|
| 2000 silent HTTP connections, one address | served | served | served | served |
| the same, 16 addresses | **viewer refused** (384 connections held 30 s) | served | served | served |
| 2000 silent RTSP connections, one address | served | served | served | served, all 2000 kept 30 s |
| the same, 16 addresses | **reader refused** | served | served | all 2000 kept 30 s; **viewer lost in one run** (first picture 10.8 s) |
| 2000 silent ICE-TCP connections | served | served | served, kept 30 s | no such listener in the bench's configuration |
| life of a silent connection (API, RTSP) | 75 s, 60 s | 5 s, 5 s | 5 s, 5 s | 8 to 10 s, over 100 s |
| 200 requests sent a byte every 3 s | cut at 10 s | cut at 10 s | cut at 5 s | HTTP cut at 10 s, RTSP held the whole 40 s |
| 1 MiB requests, 10 of each kind | all refused, +3 to +4 MiB | all refused, +3 to +4 MiB | HTTP, RTSP and WHEP ones taken; the offers +49 MiB, 49 to 81 MiB kept; the WebSocket message unanswered | RTSP and WHEP refused, HTTP unanswered, +0 to +10 MiB (no WebSocket) |
| 600 WHEP offers never completed (10 a second), one address | **viewer refused**; 64 sessions | served; 64 sessions, 536 refused, +7 MiB | all 600 taken, +350 MiB kept; served in the second run (1) | served in the first run; **viewer and reader lost in the second** (582 offers unanswered) |
| the same, 16 addresses | **both refused**; 128 sessions | served; all 600 answered, an unfinished session giving its place to the next, +11 MiB (10 still held 12 s after), 8 % of a core | all 600 taken, +155 MiB kept, 43 % of a core; served in the second run (1) | served in the first run (238 % of a core); **both lost in the second** (565 unanswered) |
| 600 RTSP sessions that play and never read, one address | **both refused** | served; 66 taken, +91 MiB, given back | all 600 taken; served in the second run (1) | served |
| the same, 16 addresses | **both refused** | served; 68 taken, +97 MiB, given back | all 600 taken; served in the second run (1) | served |

(1) In go2rtc's first run the viewer is missing from all four bursts because the
browser probe wrote no output; that reads as a fault of the harness on that run, not of
go2rtc, and is not counted against it.

No server stopped or ceased to answer its API in any phase. Single gaps of 0.7 to 1 s
between two pictures appear in some of oxrtc's phases, the baseline included.

A first run after D73 (49bb101) still lost one row, the RTSP reader under offers from 16
addresses: the unfinished sessions held every one of the stream's 64 consumer places and
only RTSP readers could be asked to give one up. 3d3be0d lets such a session's place go
too; the table's "after" column is the run with it.

Not covered: clients that complete their handshake (ICE, or RTSP that reads) from many
addresses are ordinary consumers to every one of the three servers, and only the
configured limits and authentication bound them. These are single runs, so the rows say
what happened, not how often.

## Session of 2026-12-07 and 2026-12-08 (families H, M, J, O)

go2rtc 1.9.15, MediaMTX 1.21.3 where it serves the format, and oxrtc 0.3.0 built with
MSVC in release (`main` at `91e1220`; O01 and O03, the J01 rerun and one M01
repetition at `dc47021`, which adds D83's two keys, among other changes) on the owner's Windows PC, synthetic
cameras, one server at a time, A B B A, six repetitions, each block holding the lanes'
bench lock. The owner's NVR and browser ran during the night; the two runs a lock
handover made suspect were set aside and measured again. The session folders are
`fam-r3` and `fam-r4` (`bench/results/`, not tracked).

| Family | Result |
|---|---|
| H01 (HLS in a player, hls.js in Edge) | Low-Latency fMP4: oxrtc 497 +/- 117 ms behind the camera (P95 516), go2rtc 922 +/- 292 (1036), MediaMTX 2303 (2512): won; first picture a tie (1281 / go2rtc 1037 / 2260); server RSS 18.0 against 21.9 and 47.5 MiB: won. MPEG-TS: no verdict, go2rtc's segments are refused by hls.js (`fragParsingError`, 6 of 6 runs) and MediaMTX has no such variant; oxrtc 445 ms behind, first picture 226 ms. DASH (oxrtc only): 1956 ms behind, first picture 1646 ms |
| H02 (cold first picture, 20 readers) | mean 963 / go2rtc 776 / MediaMTX 1854 ms: a tie, oxrtc behind in the mean; **P95 lost**: 1404 +/- 100 against 1200 +/- 91 ms. Cause: hls.js starts a Low-Latency playlist only once the open segment holds PART-HOLD-BACK (two part targets and more) of parts, about 0.3 s after the keyframe with oxrtc's parts and 0.1 s with go2rtc's; shorter parts are the question left open by HLS1C (D47) |
| H03 (100 HLS readers) | all served by all three; CPU 12.9 against 37.2 and 19.6 % of a core, RSS 22.0 against 115.8 and 59.0 MiB: won (before D81 the memory row was lost) |
| M01 (MSE, go2rtc's player) | no row lost or tied behind: joining a running stream won for three of four codec cases (190 to 200 ms against 750 to 910), RSS won in all four (16 to 18 against 22 to 32 MiB), cold first picture and latency ties. MediaMTX has no MSE |
| M02 (`stream.mp4`) | join 451 against 1500 ms and RSS 15.5 against 21.7 MiB won; cold first picture and latency ties |
| M03 (MSE cold starts, twenty cameras a run) | every row a tie: H.264 with FLAC made from A-law 741 +/- 88 ms against 659 +/- 67 (P95 1165 / 1118), with Opus 581 against 589 (P95 1000 / 1048); no reader without a picture. oxrtc is behind in the FLAC mean, inside the noise, so the MSE sound start was not changed |
| J01 (`stream.mjpeg`) | first picture won at 1, 5 and 10 readers and in an `<img>` (about 0.9 against 2.7 s); pictures a second, CPU and the `<img>`'s latency ties; **tree RSS lost** at 1, 5 and 10 readers: 75.0 / 78.4 / 77.2 against 68.1 / 69.2 / 70.9 MiB. Cause: oxrtc's FFmpeg does not use go2rtc's `-fflags nobuffer` (D11), so it keeps the cached group of pictures it is sent at the join instead of throwing it away and waiting for the next keyframe; the same command with `nobuffer` takes go2rtc's memory to the tenth of a MiB (46.4 MiB resident and 57.6 private against 62.8 and 74.2, three starts each). That is the price of the first picture 1.8 s sooner |
| J02 (`frame.jpeg`) | time to the picture 78 against 785 ms: won; the picture's age a tie with oxrtc behind in the mean (605 +/- 71 against 282 +/- 409 ms): oxrtc answers from the cached keyframe by default and go2rtc waits for the next one (D60; with `start=next`, oxrtc's picture is 94 ms old after 570 ms) |
| O01 (start-up) | 95 against 166 and 183 ms to the API, 107 against 172 and 192 ms to the first `DESCRIBE`: won. Binary 17.1 against 20.6 and 54.7 MiB (information) |
| O02 (idle RSS) | 13.9 / 14.0 / 14.5 MiB with 0, 10 and 100 streams, go2rtc 17.5 / 17.8 / 20.0, MediaMTX 27.2 / 28.9 / 32.4: won |
| O03 (1000 RTSP readers) | all 1000 played by all three, no packet lost, the same pictures delivered; RSS 51.6 against 92.6 and 155.8 MiB won; CPU a tie (85 / 81 / 95 % of a core, oxrtc / go2rtc / MediaMTX). oxrtc needs `rtsp.max_connections` raised (D83): its default total is 256 |

Two rates this session first read were artefacts of the bench and are not rows any more:
a Motion JPEG reader's pictures a second held the pictures a server sends at the join
(25.5 a second of a camera that makes 25), and O03's packets delivered held that burst,
the extra seconds of the readers that connected first and each server's own way of
packetising. Both are counted in one window now, and both are ties.

## R03, the netem smoke (2026-12-22, NT3)

R03 is `needs-linux` in its scenario file (it does not run on Windows) and ready on Linux: the WSL2 lab
([`bench/netem/README.md`](../bench/netem/README.md)) runs it with the real rig, a synthetic H.264 1080p25 camera
(about 4 Mbit/s) and the browser probe, as root, with `bench/netem/run_r03.sh`. The three contenders are the Linux
builds (oxrtc 0.3.0 cross-built with zig, go2rtc 1.9.15, MediaMTX 1.21.3), FFmpeg is the static 8.1.4 build (the
Windows runs used 8.0.1), the browser Chromium 156 of the distribution. Four WebRTC viewers per run (copy, no
transcode): the first in the namespace behind 300 ms and 2 % loss each way, the other three beside it.

Smoke: one repetition of 45 s per server, in the order go2rtc, oxrtc, MediaMTX, the bench lock held after its 20 minute
wait with other lanes' compilers still running (so the figures are readings of one pass, not measurements; the
scenario is 120 s and six A B B A repetitions). Per viewer: first picture, pictures presented, latency to the camera
(frame code, mean and P95), RTP packets lost and NACKs sent (the browser's counters), freezes.

| Server | Viewer | First picture | Presented | Latency mean / P95 | Lost | NACK | Freezes |
|---|---|---|---|---|---|---|---|
| go2rtc 1.9.15 | shaped | 3324 ms | 54 | 909 / 1084 ms | 384 | 1566 | 7 |
| | other (3) | 352-375 ms | 643-730 | 609-640 / 690-717 ms | 0 | 0 | 0 |
| oxrtc 0.3.0 | shaped | 4651 ms | 400 | 770 / 931 ms | 411 | 1377 | 41 |
| | other (3) | 882-896 ms | 582-709 | 171-190 / 291-318 ms | 0 | 0 | 0 |
| MediaMTX 1.21.3 | shaped | 3930 ms | 396 | 776 / 929 ms | 4 | 1339 | 51 |
| | other (3) | 917-935 ms | 640-743 | 166-195 / 192-225 ms | 0 | 0 | 0 |

Proven: the lab works on the real path for all three servers (a Chromium in `oxn-viewer` reaches the server's lab
address through the shaped link and plays; the others play beside it; one record carries both; nothing is left in
the namespace), the shaping is visible in the browser's own counters (the shaped viewer's first picture 3.3-4.7 s
against 0.4-0.9 s, hundreds of lost packets and a thousand NACKs against none for the others), and the three servers
answer differently to a slow viewer: go2rtc's shaped viewer presented 54 pictures in 45 s (1.4 a second) where oxrtc's
and MediaMTX's presented about 400 (9.7-9.9 a second), and the other viewers of go2rtc sit at 0.6 s of latency (its
550 ms jitter buffer) against 0.17-0.2 s. Found and fixed on the way: Debian's FFmpeg 7.1 lacks the camera
publisher's `-readrate_catchup`, and Chromium refused the probe's same-origin fetch to the lab address (a page
fulfilled by Playwright's router is a public insecure context; the probe lifts the local-network checks when its origin
is not loopback).

Not proven, and what the closing round needs: (1) the full pass, six A B B A repetitions at 120 s under a bench lock
that actually keeps the machine quiet; (2) a control, the same run with the link clean, to show the other viewers
are unaffected by the shaped one (one was tried, `R03C` at 1 ms and no loss, and is void: it ran with the machine
loaded by other lanes, its unshaped viewers read 1.4-2.2 s of latency); (3) a browser that keeps up with 1080p
(the unshaped viewers present 13-17 of 25 pictures a second whichever server sends, software decoding in the
distribution), so that frames presented and dropped can be rows of this scenario; (4) the same figures on the
Raspberry Pi 5's kernel are out of scope (the lab is the PC's). No verdict is drawn from this smoke and R03 enters no
scoreboard count until the closing round.

The rows the closing round fills are made by `bench/netem_rows.py` (`bench/tables.py`, `bench/report.py`): "other
viewers" (first frame, latency mean and P95, frames presented and dropped, freezes) from the three unshaped viewers
alone, "slow viewer" (the same, its longest wait, and its lost and NACK counts as information) from the shaped one,
and the server tree's CPU and RSS. Until the review of 2026-12-30 the tables had no row for R03 at all and the
session report averaged the slow viewer with the other three.

### R03, the review's runs (2026-12-30)

Not a measurement either (other lanes' compilers ran beside them), same lab and binaries.

- One R03 pass of 30 s through the new rows. Slow viewer, go2rtc / oxrtc / MediaMTX: first picture 5.4 / 3.2 / 4.1 s,
  latency mean 1704 / 786 / 804 ms, pictures a second 0.7 / 12.3 / 12.2, longest wait 4633 / 700 / 683 ms, freezes
  1 / 24 / 28. Other viewers: latency mean 619 / 183 / 267 ms, P95 842 / 335 / 351 ms, nothing dropped, no freeze.
  MediaMTX's figures are a second launch: in the first one the harness gave its API and its WHEP listener the same
  port.
- The smoke's "4.7 s first picture" of oxrtc's slow viewer was one lost packet, not the server: with the delay and no
  loss (three passes of 15 s), POST -> answer was 1206-1464 ms for oxrtc, 1221-1463 for go2rtc and 1261-1408 for
  MediaMTX. The same passes show oxrtc's ICE about 200 ms later than both, from the order of its candidates
  ([ROADMAP.md](ROADMAP.md), R03).

## The rule (D29, 2026-11-17)

**Better than go2rtc and MediaMTX on every row.** A domain is claimed in the
README only when none of its rows is lost or tied behind; a lost row is a work
item ([ROADMAP.md](ROADMAP.md), M4), never a footnote. Each session's
RESULTS.md opens with its scoreboard (won, tied, tied behind, lost).

**The scoreboard** (`bench/scoreboard.py`, printed by `bench/tables.py` at the
top of what it writes; W6). Each row of a session's `results.csv` is one of:
**won** (oxrtc's interval clear of both others', on the better side), **tied**
(intervals overlap and oxrtc is among the best), **tied behind** (the best
overlap each other, oxrtc is clear of them on the worse side), **lost**
(another is better, clear of oxrtc), **without verdict** (an information row,
one run, fewer than two contenders, or oxrtc without a value). Three counts are
printed: the rows D29 counts, the stress rows apart (B05, B06), and all rows;
then every lost and tied-behind row with the three values. Every row names the
oxrtc mode its runs used (`oxrtc mode` in the CSV): lip sync on (the default),
live (`webrtc.lip_sync: false`), or 0.1.x, whose stream per track left the
browser's lip sync off. The session of 2026-11-17 reads, all rows: 28 won, 98
tied, 6 tied behind, 15 lost, 13 without verdict (160); the D29 count alone 20,
92, 5, 14 and 11 (`bench/tests/test_scoreboard.py` pins both on a copy of that
file).

**Repetitions (the owner, 2026-11-20: "6 passes pour tout le banc", six
repetitions for the whole bench; and 2026-11-21).** Every session that judges a
row against go2rtc or MediaMTX runs `--reps 6 --order abba` (the defaults of
`bench/run.py`): the full bench, an item's acceptance, the real case. A row is
judged on that session alone and never pooled with earlier sessions. Why: on
L01 with lip sync on oxrtc had the lower latency in 8 runs of 9, pooled 81.3
+/- 11.6 ms against MediaMTX's 107.2 +/- 7.8, and yet tied in 2 sessions of 3
at three repetitions (W1c review). A session that compares oxrtc with oxrtc
(native audio against FFmpeg's sound, a change against the build before it, a
key on against off, a pair session of `pair.py`) runs `--reps 3`.

**Each mode against its peer (the owner, 2026-11-20; D30).** A latency row
against go2rtc compares oxrtc in live mode (`webrtc.lip_sync: false`,
`OXRTC_BENCH_LIP_SYNC=0`), since go2rtc does not hold its picture for the
sound in openIVR's layout; a lip-sync row compares oxrtc's default against the
server that synchronises (MediaMTX). Every scoreboard row names the mode.

**Stress rows (D29 as amended by the owner, 2026-11-19).** The deployment is
bare metal in a home or a small site, two to five viewers at most. B05 (100
viewers in one browser) and B06 (50) are stress rows: run, reported and never
made worse, but outside the count, and never won by a server-side trick that
costs latency or lip sync in the real case. The real case to win is up to five
viewers, each in a browser process of its own, on openIVR's live grid (W6).

Every protocol added by M5 to M10 enters the bench with its own scenarios,
against whichever reference speaks it, before the milestone closes:

| Family | Scenarios | Against |
|---|---|---|
| H | HLS and Low-Latency HLS: glass-to-glass latency, first frame, CPU and memory per reader, 100 readers (H01, H02, H03) | MediaMTX (LL-HLS), go2rtc (HLS) |
| M | MSE and MP4 over HTTP: first frame, latency, CPU (M01, M02, M03) | go2rtc |
| J | MJPEG and snapshots: `frame.jpeg` time, MJPEG stream CPU (J01, J02) | go2rtc |
| P | Publishing: RTMP, WHIP and SRT ingest to a WebRTC and an RTSP reader (latency, CPU); WHIP's rows PW1 to PW4U are written and smoke-run against both references (2026-12-13: WHIPQ1), run in full by the closing bench; RTMP and SRT with their features | both |
| D | Recording to disk: CPU, memory, bytes written against bytes received; to write with the feature | MediaMTX |
| O | The process itself: start-up time, binary size, memory with 0, 10 and 100 idle streams, 1,000 RTSP readers of one stream (O01, O02, O03) | both |

The family scenarios (a scenario file with `family: {kind: ...}`, driven by
`bench/family_run.py`; their clients and what each records are in
[bench/README.md](../bench/README.md)):

| ID | What it does |
|---|---|
| H01 | one 720p H.264 + AAC camera nobody else reads, played 30 s a variant in headless Edge: Low-Latency fMP4 (go2rtc `&mp4`, oxrtc, MediaMTX; hls.js 1.7.4), MPEG-TS (go2rtc, oxrtc), DASH (oxrtc with dash.js 5.3.0, an information row). Latency by frame code (mean, P95, the first 8 s left out), first picture, frames dropped, the server tree's CPU and RSS |
| H02 | twenty cameras nobody has read, one hls.js player each in turn: the cold first picture (mean, P95, slowest) and the readers without one |
| H03 | a hundred plain HLS readers of one camera for 30 s: the server tree's CPU and RSS, the readers served |
| M01 | go2rtc's own MSE player over `/api/ws` on four cameras (H.264 + A-law made FLAC, H.264 + Opus, H.265, H.264 + AAC): first picture cold and joining, latency, frames dropped, CPU and RSS |
| M02 | `stream.mp4` in a `<video>`: the same figures |
| M03 | M01's cold start sixty times a session (twenty cameras a run, FLAC and Opus), since six starts a case cannot tell a quarter of a second from a keyframe's luck |
| J01 | `stream.mjpeg` held by 1, 5 and 10 readers of an H.264 camera: CPU of the server and of its FFmpeg, first picture, pictures a second after a reader's first 3 s (a server that keeps the camera's last group of pictures sends it at once, which is not the stream's pace), a browser `<img>`'s latency |
| J02 | `frame.jpeg` twenty times on a held camera: the time and the picture's age by its frame code; oxrtc's `start=next` as a second variant |
| O01 | five starts: to a 200 of the API and to the first RTSP DESCRIBE answered; the binary's size as information |
| O02 | the resident memory of an idle server with 0, 10 and 100 configured streams |
| O03 | a thousand RTSP readers of one stream for 30 s: CPU, RSS, pictures delivered in one window for all readers (packets are not comparable: each server packetises as it likes), packets lost, readers that could not play |

MediaMTX has no MSE, no progressive MP4 of a live stream, no Motion JPEG
output and no snapshot route: M, J rows have go2rtc and oxrtc only.

The other servers of the field ([PARITY.md](PARITY.md), "The field") join a
session when they run on the bench's machine and the owner has agreed to the
download of their binaries.

