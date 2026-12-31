# Parity and beyond

What go2rtc and MediaMTX do, what the other servers of the field do, where
oxrtc stands on each line today, and the milestone that closes each gap.
The goal (owner, 2026-11-17): **oxrtc is the union of the two, in Rust, and
measures better than both on every row of the bench**. This file is the list
that goal is checked against; [ROADMAP.md](ROADMAP.md) holds the work items
(M4 to M10) and [BENCHMARKS.md](BENCHMARKS.md) the measurements.

Read from the sources, not from memory: go2rtc at `990f4de` (2026-11-05, version
1.9.15, MIT) and MediaMTX at `ed7d6ea` (2026-11-17, MIT), their READMEs, module
documents and reference configuration. Nothing of their code is copied: a
behaviour is re-implemented from the protocol's specification and from what
the reference server answers on the wire.

**Status words.** `done`: in a release, with a test. `partial`: works for the
case named. `M4` ... `M10`: planned in that milestone. `never`: refused, with
the reason. A row is closed only by `done` or `never`.

## The field

| Server | Language | What it is best at | What oxrtc takes from it |
|---|---|---|---|
| go2rtc | Go | cameras: dozens of sources (RTSP, RTMP, ONVIF, HomeKit, vendor protocols), every browser format (WebRTC, MSE, HLS, MJPEG), two-way audio, one stream from several sources, Home Assistant | its whole camera-facing surface and its HTTP/WebSocket API, so that everything built for go2rtc works unchanged |
| MediaMTX | Go | a media router: publish and read in every protocol (RTSP with UDP and multicast, RTMP, SRT, WebRTC WHIP/WHEP, LL-HLS, Media over QUIC), recording and playback, authentication per path, metrics, hooks, hot reload | its publish side, its operations features and its protocol depth |
| SRS | C++ | RTMP/HTTP-FLV/HLS at scale, WebRTC, SRT, origin and edge clusters, DVR, GB28181 | HTTP-FLV, the cluster idea (read replicas), DVR semantics |
| ZLMediaKit | C++ | the widest protocol matrix of the Chinese surveillance field (GB28181, RTP proxy), per-event web hooks, MP4 on demand | web hooks as the safe form of hooks; GB28181 is listed, not planned |
| OvenMediaEngine | C++ | sub-second delivery at scale: WebRTC and LL-HLS with adaptive bitrate, built-in transcoding | LL-HLS as a first-class output; renditions (ABR) |
| Janus, mediasoup, LiveKit | C, C++/Node, Go | selective forwarding for conferences (simulcast, data channels, rooms) | nothing now: a conference SFU is another product; WHIP/WHEP is the common ground |
| Monibuca, lal | Go | plugin servers: RTMP, RTSP, HLS, HTTP-FLV, WebRTC, GB28181 | nothing they have that the two references lack |
| RTSPtoWeb, webrtc-streamer | Go, C++ | the smallest RTSP-to-browser bridges (WebRTC, MSE, HLS) | the proof that the bridge alone is a product: oxrtc's default run must be as simple |
| xiu, live777 | Rust | Rust servers: RTMP/HLS/HTTP-FLV/WHIP/WHEP (xiu), a WHIP/WHEP SFU with RTP and RTSP bridges (live777) | the Rust comparison point for the bench (same language, same allocator questions) |
| neolink, Scrypted, Frigate | Rust, TS, Python | vendor bridges (Reolink Baichuan), HomeKit Secure Video, an NVR that embeds go2rtc | the vendor protocols users ask a gateway for; Frigate is a consumer of the go2rtc API |

What the field has that neither reference has, and where it goes: MPEG-DASH
(M5, with HLS: same fMP4 segments), HTTP-FLV in and out (M6, with RTMP),
adaptive renditions (M7, through the transcoder), read replicas (M7: a stream
can be another oxrtc), GB28181 (`never` for now: no user of this project has
it; reopened on the first request).

## Sources (the server pulls)

| Source | go2rtc | MediaMTX | oxrtc today | Closed by |
|---|---|---|---|---|
| RTSP over TCP, Digest/Basic | yes | yes | done | - |
| RTSPS (TLS) | yes (`rtsps`, `rtspx`) | yes (`sourceFingerprint` pins a certificate) | done (`#verify`, `#insecure`, `#fingerprint=sha256:` as MediaMTX's pin, D67; `rtspx://` since F13C1, D74) | M6 |
| RTSP source options: `#media=video\|audio`, `#timeout` | yes | no (`rtspTransport`, `rtspAnyPort`, no track choice) | done (`#media`, D67; `#timeout`) | - |
| RTSP client options: `#transport`, `#media`, `#backchannel=0`, a file default `rtsp.client.transport` | `transport`, `media`, `backchannel` fragments | `rtspTransport` per path | done as options (F13C1, D74): `tcp`, `udp` (F13C2, D140: ports from a range, a bounded reorder buffer, receiver reports, `#any_port`), `auto` (F13C3, D144: UDP first, TCP on a 461 at once and on silence after a grace with a TCP session opened beside, remembered per source; MediaMTX's `automatic` waits 3 s and forgets, go2rtc has none), `#media`, `#backchannel=0` play, the other transports are refused naming the step that brings them (F13C4, F13T2) | F13 |
| What a source says of itself: protocol, peer address, transport, packet and loss counters in `/api/streams` | `protocol`, `remote_addr` on a producer | `/v3/paths/static-sources/get/<name>`: peer, transport, bytes, RTP and RTCP packets, lost, in error, jitter | done (F13C1, D74): `protocol`, `remote_addr`, and oxrtc's `transport`, `bytes`, `rtp_packets`, `rtp_lost`, `rtcp_packets`, `rejected`, `jitter_ms` (measured over TCP too, as MediaMTX does) | F13 |
| HTTP source options: `#header=Name: value`, `https` certificate pin | `#header` (several); no pin | no | done (`#header` up to 8, redacted, dropped across origins; `#fingerprint`, D67) | - |
| A stream's sources changed while it plays (`PUT`/`PATCH` `/api/streams`, a reloaded file) | consumers kept (measured, D67) | readers kept where it can (hot reload) | done: same stream, readers kept, a source in both lists keeps running (D67) | - |
| Home Assistant's mirrored/turned camera (`#raw=-vf hflip` and the three others it writes) | runs the text as FFmpeg arguments | - | done: built-in filter chains, no free argument (D67, D6 narrowed) | - |
| RTSP over UDP, UDP multicast | no (TCP only) | yes | no | M6 |
| RTSP tunnelled (WebSocket, HTTP) | WebSocket (client only) | WebSocket, HTTP (client and server) | client done (F13T2, D134: `rtsp+ws://`, `rtsps+ws://`, `rtsp+http://`, `rtsps+http://` and go2rtc's `#transport=ws://`, read from MediaMTX 1.21.3 and through a front to go2rtc 1.9.15); server: F13T3 | F13T3 |
| RTSP backchannel (two-way audio, ONVIF Profile T) | yes | no | no | M6 |
| RTSP server backchannel: a client that talks to a camera behind oxrtc (`Require: www.onvif.org/ver20/backchannel`, go2rtc's `?backchannel=1`) | `?backchannel=1` only, TCP | no | yes: both spellings, TCP interleaved, `551` for a tag nobody serves (D211, proven with retina and go2rtc as the clients; the camera end waits for F12A3) | M6 F12D2 |
| HTTP MJPEG (multipart), JPEG polled | yes | no (through FFmpeg) | done | - |
| HTTP/TCP raw streams: FLV, MPEG-TS, H.264/H.265 bitstream, ADTS, WAV, Y4M | yes | MPEG-TS (UDP), RTP (UDP) | partial: MPEG-TS over UDP (`udp://`, `udp+mpegts://`, F14 RAWNET3, D210) and RTP over UDP (`rtp://`, RAWNET2, D172); TCP, HTTP and Unix sockets follow in F14 | M6 |
| HLS as a source | yes (poor, by its own word) | yes | through FFmpeg (`ffmpeg:...m3u8`, proven on MPEG-TS, fMP4, AES-128, a master and an ended playlist, with its own `hls` template: D223) | native: M6 (HSEN) |
| RTMP pull | yes (H.264, AAC) | yes (with a `sourceFingerprint`) | yes (F10 CLI3): `rtmp`, `rtmps`, `rtmpx`, H.264 and H.265 (Enhanced RTMP), AAC, G.711, MP3, PCM, Adobe and Limelight authentication, a certificate pinned or checked by name; not yet AV1, VP9, Opus over Enhanced RTMP (F10 FMT5) | M6 |
| SRT pull | no | yes | no | M6 |
| WebRTC pull (WHEP, go2rtc WebSocket, vendor signalling: Kinesis, OpenIPC, Creality, SwitchBot, Wyze bridge) | yes | WHEP | partly: the three spellings, every fragment and the driver are read and listed (F29 WH1, D103); WHEP in full as a client (F29 WH2, D174: OPTIONS, Link ICE servers, bearer and Basic, trickle PATCH, DELETE, pin, bounded redirects), pulled from MediaMTX and go2rtc on the real path; go2rtc's WebSocket (F29 WS2, D197) and Amazon Kinesis as a viewer (F29 WS3, D222) are built; the other vendor dialects are not | M6 (WHEP, go2rtc WS), M8 (vendor) |
| Media over QUIC pull | no | yes | no | M10 |
| ONVIF (`onvif://`: profiles, stream URI, snapshot URI; discovery) | yes | no | no | M6 |
| FFmpeg: any input it reads (files, HLS, devices), transcoding, hardware encoders | yes | through hooks | partial: transcodes of a stream or an RTSP URL to H.264, Opus and Motion JPEG, on this machine's GPU with `#hardware[=engine]` (go2rtc's engines and lines, plus qsv, amf and mf: F16 FFHW3, D226) (`#video=mjpeg` alone, on FFmpeg's standard output, D46), templates, `#input=`, inline `#raw=` and `#input=` arguments read against an allow-list (D167; go2rtc runs them as written, and refuses any source with a space over its API); no file, device | M6 (R12) |
| A test pattern (`ffmpeg:virtual`) | yes | no | no | M6 |
| `exec:` (a program's output: pipe or RTSP) | yes | `runOnInit` / `runOnDemand` | never by default (SEC-007); **opt-in** with an allow-list of programs | M6 |
| `echo:` / `expr:` (a script or an expression that returns the URL) | yes | no | never by default; opt-in with `exec` | M6 |
| Local devices: V4L2, ALSA (Linux), DirectShow (Windows), Raspberry Pi camera | V4L2, ALSA native; others through FFmpeg/exec | Raspberry Pi camera native; others through FFmpeg | no | M6 through FFmpeg; native V4L2/ALSA M8 |
| HomeKit cameras | yes | no | no | M8 |
| Vendor protocols: Tapo/Vigi, Kasa, DVR-IP (XMeye), Bubble/ESeeCloud, GoPro, Doorbird, Hikvision ISAPI audio, TP-Link multitrans | yes | no | no | M8, one by one |
| Cloud camera families: Nest, Ring, Tuya, Xiaomi, Wyze (P2P), Roborock, Yandex, Ivideon, Flussonic | yes | no | no | M8, each decided on its own (accounts, terms of use, maintenance) |
| Cameras of a Home Assistant instance (`hass:`) | static import by entry title works, read once at start (oxrtc: title, entity id, names, unique id and entry id, an ambiguous key refused, followed as the files change - measured, D184; the cameras written in `configuration.yaml` too, with `!secret` and `!include`, which go2rtc does not read at all - measured, D228); the live `hass://` speaks `camera/web_rtc_offer`, which Home Assistant removed in 2024.11.0 (oxrtc's mode `webrtc` speaks the current `camera/webrtc/*` with the offer sent whole, Home Assistant's ICE servers and a data channel for Nest and Ring cameras, D230): against any release since it fails in 0.3 to 1.9 s with `hass: wrong response` and leaves the long-lived token in `/api/streams` (measured, D126) | no | no | N-HASS (D126) |
| The RTSPtoWeb / RTSPtoWebRTC routes of Home Assistant's `rtsp_to_webrtc` integration (`/streams`, `/stream/<id>/add`, `/info`, `/edit`, `/delete`, `POST /stream`), shipped by Home Assistant up to 2025.5.3 | partly: `add` answers, `/streams` is always empty, `info`, `edit` and `delete` answer 500 `SetRemoteDescription called with no ice-ufrag`, `POST /stream` is a 307 then a 400 (measured, D126) | no (404 on every route, measured) | HASSHM1 done (D125): the RTSPtoWeb routes are real - the shim owns the streams it makes (listed, edited, reloaded, deleted, capped by `api.rtsp_to_web_max`, removed after `api.rtsp_to_web_idle_s` with no viewer), refuses an id that names a stream it did not make instead of replacing it, every route behind the API's credential, the offer answered by the WebRTC egress of `POST /api/webrtc`; `api.rtsp_to_web: false` removes it; the `rtsp-to-webrtc` 0.6.1 library itself and headless Edge were run against it, and so was a real Home Assistant 2024.10.4 with its own frontend (the picture plays, HASSHM3). `POST /stream` (RTSPtoWebRTC) is HASSHM2's | N-HASS HASSHM1 (done), 2-3 |
| Another stream of the same server | yes | yes (`sourceRedirect`, proxy) | done (`stream:`, loopback URLs as aliases) | - |
| Several sources for one stream, the codec chosen by what the reader accepts | yes | no (one source per path) | done | - |
| On-demand sources (opened for the first reader, closed after the last) | yes | yes (`sourceOnDemand`) | done | - |

## Publishing to the server (a client pushes)

| Ingest | go2rtc | MediaMTX | oxrtc today | Closed by |
|---|---|---|---|---|
| RTSP `ANNOUNCE`/`RECORD` | yes | yes (TCP, UDP) | partial: the transcoders' own publications on loopback, and any authenticated client by name over TCP or UDP (F13P2, D182: `rtsp.publish`, Digest or Basic, FFmpeg proven end to end); UDP publication done (F13S3, D240: `RECORD` over UDP on the readers' socket pair, go2rtc answers `461`, MediaMTX accepts), SDP breadth F13P3 | M6 |
| Regular-expression paths: a `~pattern` key (Go's RE2 dialect, unanchored, `$G1` in the source, `all_others`), the names of streams (go2rtc's freedom for a configured name, MediaMTX's grammar for a client's) | no pattern (names `a/b`, `a b`, `x:y`, `ü` allowed) | yes (`paths:` keys, `~regex`, `all_others`, `$G1..`, `$MTX_PATH`, `$MTX_QUERY`; `$MTX_QUERY` pasted verbatim, `$G` allowed in the host) | in progress (N-PATHS-REGEX): PC1 done 2026-12-14 (D136 to D138): both name rules, the pattern engine agreeing with MediaMTX's validator on 472 patterns and 308 names (the differences listed), the substitution with the host, port and option holes closed, two fuzz targets; PC2 done 2026-12-22 (D194): the typed entry, the immutable table finding the entry of a name as MediaMTX does (194 answers of two real gateways agree), its load refusals in its words, a capture in a source's host refused unless `captureHosts` names the machines, `diff` recreating a stream only when its sources change (MediaMTX closes the path for `maxReaders`), the fuzz target `path_table`; PC3 done (D245): the hub makes a stream when RTSP or an HTTP media route asks for a name an entry serves, at most 256 of them (MediaMTX has no cap), 20 new ones a second per address, removed when unused (MediaMTX keeps every path a pattern made with a static source until a reload, measured); not yet: the settings in force (PC4), publisher paths (PC5), the other protocols' publishing routes | N-PATHS-REGEX |
| A named stream a client publishes into: a stream with no source (`streams: camera1:`, `source: publisher`), the publisher replaced by the next one or the next refused (`overridePublisher`), a policy for what a protocol may open, who may, a bound on publishers and on the streams a client makes | into a stream that exists, any number of producers | yes (any path, `overridePublisher`, `source: publisher`) | done in the core (F13P1, D80: `publisher:`, `Ingest`, `PublishPolicy` off / streams / any, `StaticAuthorizer`, `max_publishers`, `max_per_address`; a replaced publisher's readers go on with the newcomer, where MediaMTX ends them); RTSP is wired (F13P2, D182), RTMP, WHIP and SRT are not yet | M6 |
| RTMP publish (OBS, cameras, GoPro), enhanced RTMP codecs | yes (H.264/AAC) | yes (AV1, VP9, H.265, H.264, Opus, AAC...) | no | M6 |
| HTTP-FLV, MPEG-TS, MJPEG `POST` | yes | no | no | M6 |
| WebRTC WHIP (OBS, browsers), browser camera/screen publish | yes | yes | no | M6 |
| SRT publish | no | yes | no | M6 |
| Media over QUIC publish | no | yes | no | M10 |

## Outputs (a client reads)

| Output | go2rtc | MediaMTX | oxrtc today | Closed by |
|---|---|---|---|---|
| WebRTC, WHEP | yes | yes | done (session resource, trickle, ICE-TCP, TURN UDP/TCP) | - |
| TURN with time-limited credentials (a shared secret, coturn's `use-auth-secret`) | no (static credentials) | `webrtcICEServers2` with `username: AUTH_SECRET`, a pair per session handed to the browser | done (F20P2, D162): `username: AUTH_SECRET` and the secret as `credential` give each allocation MediaMTX's pair (expiry 24 h ahead, 20 characters of `a-z0-9`, base64 HMAC-SHA1, measured equal field for field), renewed half-way without cutting a viewer; MediaMTX hands its pairs to the browser as well (`clientOnly`), oxrtc hands no ICE server to a browser | - |
| WebRTC over the go2rtc WebSocket API (`/api/ws`) | yes | no | done (F2, D39: both of go2rtc's dialects, candidates both ways, the session outliving its socket; go2rtc's player and Home Assistant's client library checked) | - |
| One MediaStream for the picture and the sound of a session | yes | yes | done (W1, D30: one stream id per session, a track per media line) | - |
| An H.265 camera to a viewer that cannot decode H.265 (a WebRTC browser without it: Edge, Firefox; an MSE page that lists none) | sound only: the picture answered `inactive` (Home Assistant then falls back to its own HLS), unless the operator writes `ffmpeg:<camera>#video=h264` beside the camera | no picture and no sound: the offer refused `400 codecs not supported by client` | done, better than both (H265T, D57): the camera's H.264 transcode made on demand, one FFmpeg per camera shared by every such viewer, stopped with the last, the sound the camera's own; headless Edge 158 on a 720p25 H.265 camera: 1280x720 decoded at 25 pictures a second, first picture 2.7 s cold (median of 7; 2.2 s on an H.264 camera), 15-18 % of a core and 57 MiB for the encoder; Home Assistant 2026.11.3's own WebRTC player shows the picture in 2.7-3.4 s where go2rtc gives sound and its HLS fallback shows it in 11.3 s; `ffmpeg.h265_to_h264: false` turns it off | - |
| RTSP (TCP interleaved), codec filters in the query | yes | yes | done | - |
| RTSPS server (`rtsp.tls_listen`, with a certificate and a key) | no | yes (`rtspsAddress`, `serverKey`, `serverCert`, `rtspEncryption`) | done (D62: a second listener on the same readers and bounds, a handshake cut at 5 s, MediaMTX's never on RTSPS; `ffprobe` and `ffmpeg` read `rtsps://` from it on the release build, as from MediaMTX; VLC 3.0.23 opens `rtsps://` from neither) | - |
| RTSP server's transports switch (`rtsp.transports`) | no (answers `461` to anything but TCP) | yes (`rtspTransports`) | done (D78, D161): the first offer of the client's `Transport` list that the key lists and the server runs, `461` when none; `tcp` and `udp` run (`udp` needs `rtsp.udp_listen`), `multicast` (F13S4) is refused at start naming the step | F13S4 |
| RTSP server over UDP to readers (`rtsp.udp_listen`, `rtsp.udp_max_payload`, `rtsp.udp_buffer_kib`) | no (`461`) | yes (`rtpAddress`, `rtcpAddress`, `udpMaxPayloadSize`) | done (D161): one shared socket pair, media only to the connection's address, a report believed only about the stream it was sent, a keyframe paced; UDP publishers F13S3, bench RS01 F13S9 | F13S3 |
| RTSP multicast, several audio tracks, `default_query` | `default_query`, several tracks | multicast | no | M6 |
| MSE: fragmented MP4 over WebSocket | yes | no | done (F3, D40: the browser's codec list picks the sources as a WebRTC offer does, the camera's own H.265 included; one fragment per frame from the cached keyframe; go2rtc's player in headless Edge) | - |
| MP4 over HTTP (progressive), one-frame MP4 (`frame.mp4`), timed clips (`duration=`) | yes | playback server only | done (F4, D42: go2rtc's `mp4`, `mp4=flac`, `mp4=all`, filters, `duration` on the media, `filename`; from the cached keyframe; FFmpeg and headless Edge's `<video src>` play it); `rotate`, `scale` and Safari's `301` to HLS as go2rtc writes them, matrices read back from its init segments (P7, D69) | - |
| HLS: MPEG-TS and fMP4 | yes (non-standard, by its own word) | yes | done (F6, D47): standard segments cut at keyframes, AAC carried; hls.js 1.7.4 271 +/- 13 ms behind the camera on oxrtc's fMP4 and 273 +/- 11 on its MPEG-TS, against go2rtc's fMP4 497 +/- 7 (its MPEG-TS refused by hls.js, `fragParsingError`) and MediaMTX's 675 +/- 50 (Low-Latency) and 6056 (`mpegts`), 1 s groups, six runs each A B B A; 6.4 s groups about 170 ms ahead of go2rtc's fMP4 (F6P); a camera with AAC sound (FFmpeg's, five AAC frames a packet; four runs A B B A, the F6P review): oxrtc's fMP4 422 +/- 63 and MPEG-TS 460 +/- 178 against go2rtc's fMP4 833 +/- 345 and MediaMTX's 2293 +/- 173 (Low-Latency) and 5056 +/- 1846 (`mpegts`), the sound decoded in every run - hls.js had no sound buffer on oxrtc's MPEG-TS with sound from `aed4802` to `8c06ade` (D47). **The first picture** (HLS1C, the owner's option (c), D47 as amended 2026-12-01: an HLS session's first keyframe is a segment of its own): on cold cameras, twelve runs each A B B A, 1 s groups oxrtc 823 +/- 295 ms (fMP4) and 897 +/- 213 (MPEG-TS) against go2rtc's 720 +/- 305 and MediaMTX's 1509 +/- 267, 6.4 s groups 3959 +/- 1768 and 2982 +/- 1319 against 3636 +/- 2095 (go2rtc showed no picture in 2 runs of 12) and 10140 +/- 1942 - the same as go2rtc within the spread, ahead of MediaMTX (before: 1880 and 9427). **Still behind go2rtc after the keyframe**: 0.32 s against 0.1 s (a Low-Latency start needs `PART-HOLD-BACK` of parts; go2rtc's segment is whatever it holds when the keyframe comes); MPEG-TS with sound waits for a group of its own as before; FFmpeg's first frame waits for the second keyframe (12.8 s with 6.4 s groups, as MediaMTX; go2rtc 3 to 4.5 s) - the owner's question in D47 | - |
| Low-Latency HLS | no | yes | done (F6, D47): parts of 100 ms in fMP4 and in MPEG-TS (MediaMTX's 200 ms, fMP4 only), `PART-HOLD-BACK` 0.2 s that a stalled source no longer moves (MediaMTX 1.21.3's grows to 12.9 s after a 5 s stall), one freeze the stall's length after it (oxrtc 4.8 s fMP4 and 4.4 s MPEG-TS, go2rtc's fMP4 4.4 s, MediaMTX 12.3 s; F6P) | - |
| MPEG-DASH | no | no | done (F6, D47): the HLS session's fMP4 segments, a set for the picture and one for the sound, addressed by `$Time$`; FFmpeg 8.0.1 reads each segment once with no warning, dash.js 5.3.0 plays 2.4 s behind the camera with no picture dropped (two segments and 0.5 s of delay; F6P); not chunked (low-latency) DASH | - |
| MJPEG (multipart), JPEG snapshot (`width`, `height`, `rotate`, `cache`) | yes | no (FFmpeg hook) | done (F5, D46): `stream.mjpeg`, the `mjpeg` socket message, `frame.jpeg` with all four; a stream with no JPEG source encoded by one shared FFmpeg, where go2rtc serves it nothing; the cached keyframe at once by default (71 to 74 ms against go2rtc's wait for the next one), `start=next` for go2rtc's fresh picture, as new as its (D60); `hardware` not yet (R12) | - |
| MPEG-TS over HTTP (`stream.ts`) | yes (H.264, H.265, AAC; tables once, no clock reference) | no (HLS's `.ts` segments only) | done (F14 TSOUT2, D183): the same bytes of the stream's own codecs, Opus too, the tables before every keyframe and every 100 ms, a clock reference on each picture, the cached group of pictures at once; interim: through the HLS writer, which has no B-frame decode times, no discontinuity mark and no PMT version (`StreamMux`, TSDMX3, replaces it) | - |
| HTTP ingest (`POST /api/stream.ts?dst=`, `POST /api/stream?dst=`) | yes (any body, no bound, both senders producers of the stream) | no | done (F14 TSOUT3, D218): the same two routes through the core's ingest registry, off unless `api.allow_ingest`, one publisher a stream, 8 in all and 2 an address, a ceiling of 100 Mbit/s a sender, 15 s idle; FFmpeg's chunked push read back over `stream.ts` and RTSP; bench TS06 is TSOUT6's |
| ADTS audio (`stream.aac`) | yes (AAC sources; `500 codecs not matched` otherwise) | no | done (F14 TSOUT1, D76): the stream's AAC as it came, `404` naming what the stream carries when it has none | - |
| Raw video (`stream.y4m`, YUV4MPEG2) | yes in name: `200` with no body for a stream that is not raw, and for `#raw` (measured on 1.9.15) | no | done (P7, D69; F16 FFRAW3, D225): one FFmpeg a reader on any stream's pictures, 64 at once and 16 an address, `width`, `height`, `rotate`, `format` (go2rtc's `raw/` names), `fps` and `start`, a constant-rate file whose header says its rate, bounded by `api.y4m_max_pixels` and `api.y4m_max_fps`, every byte checked as a YUV4MPEG2 file; `#video=raw` as a source is refused with the route named | - |
| `preload:` (streams held from the start) | yes (1.9.11) | no (`sourceOnDemand: no` per path) | done (P7, D69): read at start, asked again until held, written by `PUT`/`DELETE /api/preload` as go2rtc writes it | - |
| HLS segment and part lengths, segment count | no | `hlsSegmentDuration`, `hlsPartDuration`, `hlsSegmentCount` | done (P7, D69): `hls.segment_ms`, `hls.part_ms`, `hls.segment_count` | - |
| Deadlines of the servers, RTP payload size | no (`rtsp.pkt_size` only) | `readTimeout`, `writeTimeout`, `rtspSessionTimeout`, `udpMaxPayloadSize` | done (P7, D69): seven deadline keys and `rtsp.pkt_size`, bounded and held against one another | - |
| Candidates by name and `stun:port`, `webrtc.filters` | yes | `webrtcAdditionalHosts`, `webrtcIPsFromInterfaces*`, `webrtcLocalUDPAddress` | done (P7, D69): names resolved every 5 minutes, `stun:port` from the STUN servers, the six filters (`turns:` is R43's) | - |
| The command line: `-c` repeated, `-v`, `-d`, no flag, `--validate-conf` (`--check`), `--print-config`, `--strict` | yes | `--validate-conf`, no repeat | done (P7, D63, F22LD3) | - |
| MPEG-TS over HTTP, ADTS, Y4M, FLV over HTTP | yes | no | no | M6 |
| RTMP play | yes | yes | no | M6 |
| SRT read | no | yes | no | M6 |
| Media over QUIC read | no | yes | no | M10 |
| HomeKit (cameras exported to Apple Home) | yes | no | no | M8 |
| ONVIF server (streams discoverable by an NVR) | yes | no | no | M6 |
| WebTorrent, ngrok and pinggy tunnels, ASCII art | yes | no | no | `never` for the third-party tunnels (a server that opens itself to the Internet through a company's relay is the opposite of this project's default); ASCII: `never` |

## Pushing elsewhere

| Feature | go2rtc | MediaMTX | oxrtc today | Closed by |
|---|---|---|---|---|
| Publish a stream to RTMP/RTMPS services (YouTube, Twitch, Telegram) | yes (`publish:`, `POST /api/streams`) | yes (`forward:`) | partial: `publish:`, go2rtc's route, `GET`/`DELETE /api/publish`, retries, limits and hidden keys (D87); the RTMP pusher itself is not in yet | M6 |
| Forward a stream to another server (RTSP, RTMP, SRT, WebRTC) | RTMP | yes | no | M7 |
| Play a file or a live stream on a camera's speaker (`POST /api/streams?dst=&src=`) | yes | no | no | M6 |
| Two-way audio from the browser's microphone | yes (WebRTC) | no | done: WebRTC (`/api/ws`, WHEP), a Talk button on the player with push-to-talk, a device chooser and a level meter; the server says why a camera cannot be talked to (F12B1-B3) | - |

## Codecs

| Codec | go2rtc | MediaMTX | oxrtc today | Closed by |
|---|---|---|---|---|
| H.264, H.265 | yes | yes | done (RTSP, WebRTC) | - |
| M-JPEG | yes | RTSP, recording | done (HTTP in, RTP/JPEG out) | - |
| AV1, VP9, VP8 | no | yes | no | M8 |
| MPEG-4 Video, MPEG-1/2 Video | no | yes | RTSP in done (F30 MPG3, D195: MP4V-ES, MPV, the layer or sequence header put ahead of every intra picture, a loss waits for the next one); out, containers and the browser fallback still open (MPG4 to MPG8) | M8 (out) |
| Opus, G.711 (PCMA, PCMU) | yes | yes | done | - |
| AAC (MPEG-4 audio) | yes | yes | partial: carried over RTSP, and in MP4 over MSE (F3) and HTTP (F4) | M5 (HLS), M6 (RTMP) |
| G.722, G.726, MP3, AC-3, LPCM, FLAC | MP3, PCM | yes | MPEG audio, AC-3, E-AC-3 and AAC in LATM read over RTSP (F30 MPG3, D195; MediaMTX has no E-AC-3); L16 carried; a G.722 encoder and decoder and a G.726 one (four rates, both packings) in `oxrtc-audio` (bit for bit FFmpeg's), no G.722 or G.726 track yet (F30 AUD2, AUD3) | M8 |
| PCM family packed as FLAC for MP4/MSE/HLS | yes | FLAC in MoQ, RTMP, HLS | partial: MSE and MP4 over HTTP (F1, F3, F4) | M5 (HLS) |
| G.711 resampled to 8 kHz for WebRTC, PCM to PCMA | yes, in process | no | done (W5, D37): G.711 and L16 to Opus, G.711 or L16 in process, no FFmpeg; AAC and other inputs still through FFmpeg | - |
| KLV and other data tracks | no | yes | no | M8 |

## API and integrations

| Surface | go2rtc | MediaMTX | oxrtc today | Closed by |
|---|---|---|---|---|
| `GET /api`, `/api/streams` (GET, PUT, DELETE), `/api/preload`, `/api/frame.jpeg`, `POST /api/webrtc` | yes | - | done | - |
| `/api/streams` `PATCH` and `POST` (`src`/`dst`), `/api/streams.dot`, `/api/schemes` | yes | - | yes; `POST` pushes a stream (D87, no protocol takes a push yet) and answers `501` for a source played into a stream until F12 (F7, D48) | M5 |
| `/api/config` (GET, POST, PATCH), `/api/restart`, `/api/exit`, `/api/log` | yes | - | yes, each off until the file allows it (`api.allow_*`); restart in process, on Windows too, back on the configuration that ran when the file's cannot start (go2rtc goes on without the listener it cannot bind); exit answered first; refused to a page of another site (go2rtc and MediaMTX take its form: measured) (F7, F7 review, D48) | M5 |
| A viewer's `src` that is a source (go2rtc's `GetOrPatch`: `/api/ws`, `frame.jpeg`, `stream.mp4`) | yes | no | yes, under `api.allow_stream_changes`; an `rtsp://` link to an own stream only on the own RTSP port, a named stream already reading the source left as it is (F7 review, D48) | M5 |
| `/api/ws` (WebRTC, MSE, HLS, MJPEG over one WebSocket) | yes | - | yes: WebRTC (F2, D39), MSE (F3, D40), MJPEG (F5, D46), HLS (F6, D47), `mp4`'s keyframes as files (M5 D2, D42 as amended): go2rtc's player in `mode=mp4` (its one unbound call bound) showed oxrtc's first picture as soon as go2rtc 1.9.15's (615 +/- 190 ms against 662 +/- 203, four passes A B B A, D2 review) | M5 |
| `/api/stream.mp4`, `.m3u8`, `.mjpeg`, `.ts`, `.flv`, `.aac`, `.y4m`, `/api/frame.mp4` | yes | - | partial: `stream.mp4`, `frame.mp4` (F4, D42), `stream.mjpeg` (F5, D46), `stream.ts` (F14 TSOUT2, D183), `stream.aac` (F14 TSOUT1, D76: go2rtc's `audio/aac` ADTS of the AAC track as it came; a stream with none `404` naming what it carries where go2rtc answers `500`; the response bounds shared with `stream.mp4`) | M5, M6 (`stream.flv` to come) |
| `/api/onvif`, `/api/hass`, `/api/homekit` | yes | - | no | M6, M8 |
| `/api/ffmpeg/hardware`, `/api/ffmpeg/devices` | yes | - | `hardware`: yes, go2rtc's rows and order, kept 5 minutes, `?refresh=1` at most every 10 s, a second caller `503` (F16 FFAPI1, FFHW1); `devices`: the route and its `403` gate (`ffmpeg.allow_devices`), the list itself is FFIN6 and FFIN7's | F16 |
| `/api/ffmpeg/files`, `/api/ffmpeg` (oxrtc's own, for the web interface) | - | - | yes: the media files under `ffmpeg.allow_files`, and what this FFmpeg is and what the file lets it touch (F16 FFAPI2) | F16 |
| A control API of its own: configuration, paths, sessions listed and kicked, per protocol | - | yes (v3) | partial: `/api/streams` shows sources and consumers; `GET /api/paths` lists the runtime paths with MediaMTX's fields (N-PATHS-REGEX PA1, D148: the keys of `/v3/paths/list` and `get`, held to goldens recorded from 1.21.3; the three times wait for PC6) | M7 (native API v1, R7) |
| Paths API: list and get the runtime paths, paged, with source, tracks and readers | - | yes (`/v3/paths/list`, `get`) | partial: `GET /api/paths[?name=]` in MediaMTX's notation (PA1, D148); `/v3/paths/list`, `get`, `forward-dests` and `static-sources` are served under `/v3` too (F21C3, D177: the same function, a differential run against 1.21.3); the configuration CRUD is PA2 (`/api/paths/config`, D191: MediaMTX's semantics and words, a failed change changes nothing, secrets hidden, off unless `api.allow_path_changes`; the table is not yet applied to the streams, PC4), the dry run and `/v3` are PA3 and PA4 | N-PATHS-REGEX, F21C3 |
| OpenAPI description | yes | yes | yes, oxrtc's own at `GET /api/openapi.yaml`, held to the router by a test (F7) | M5 |
| Web interface: streams, links, players, add a stream, configuration editor, log, connection graph | yes | no (a read page per path) | yes, oxrtc's own (F8, D50), at go2rtc's page names: the streams live with each source's state and error and each viewer, the player, every link with a copy button, add, edit (a source's password kept when it is left as shown) and delete, the file viewed and edited with a check by oxrtc's parser before it is saved, the log by level and words, the connections drawn, the add page's Devices, Hardware and Files finders and a test-pattern builder (go2rtc's two buttons, plus the files and the pattern, each offered only where this build reads such a source - `GET /api/ffmpeg`'s `inputs`, the file and test-pattern sources themselves being F16 FFIN4 and FFIN5; F16 FFAPI3); behind the API's credential with a strict Content-Security-Policy, `nosniff` and a same-origin frame rule (go2rtc 1.9.15 sends none of the three on its pages and answers them to any method: measured), light and dark, a phone's width, the keyboard; `api.web_ui: false` turns it off. A `src` that names no stream (a source) plays only once the operator clicks for it: go2rtc's player has the server read any address a link of another site puts in its query (F8 review). Proven in headless Edge on the release build (`f8-work/ui.mjs`, `f8-review-work/review.mjs`). go2rtc's own pages still run against oxrtc's API (F7) | M5 |
| A JavaScript player that picks WebRTC, MSE, HLS or MJPEG by what the browser can do | yes (`video-rtc.js`) | per-protocol pages | yes, `stream.html` (F8, D50): detected from what the browser has, never its `User-Agent`, in that order or go2rtc's `mode`, the next tried when one fails, the mode shown and forced by hand, HLS read over MSE where the browser has MSE (Edge's own HLS plays neither go2rtc 1.9.15's playlists nor oxrtc's: measured); go2rtc's `video-rtc.js` element itself is not served | M5 |
| Home Assistant core `go2rtc` integration (a go2rtc server HA talks to) | native | no | yes, through its client library `go2rtc-client` 0.4.0 running the integration's calls (F7, D48): the version check, `/api/schemes`, the camera set as `[source, ffmpeg:<camera>#audio=opus]`, the offer over `/api/ws` playing (146 video frames, 256 audio packets in 5 s), the second offer finding the stream set, preload, snapshot, the WHEP offer in JSON; Home Assistant 2026.11.3 itself run against oxrtc and go2rtc 1.9.15 alike (M5 real clients, COMPATIBILITY's "Home Assistant and its cards"): the integration loaded, both cameras set, its frontend's WebRTC player playing an H.264 camera with sound, and an H.265 camera's picture through the transcode made for Edge (D57; go2rtc: sound only, Home Assistant's HLS fallback), its snapshots in a median 81 ms against go2rtc's 2244 ms | M5 (F7, real clients) |
| Home Assistant add-on | yes | community | no | M9 |
| WebRTC Camera custom component, Frigate, Advanced Camera Card (clients of the go2rtc API) | yes | no | go2rtc's player, which the WebRTC Camera card embeds, plays from oxrtc (F2, F3, F5, F6, F7); the card's integration's requests (`/api/ws?src=<camera URL>&name=<entity>`, `frame.jpeg?src=<poster URL>`) answered since the F7 review (`GetOrPatch`); the WebRTC Camera card v3.6.1 and the Advanced Camera Card v8.2.0 run inside Home Assistant 2026.11.3 in headless Edge (M5 real clients): every mode and provider that plays from go2rtc 1.9.15 plays from oxrtc, and three more do (the card's `mjpeg`, the Advanced Camera Card's `image` and its `go2rtc` provider's `mjpeg`); two fixes on the way (D53 HLS parts through the card's proxy, D54 CORS under `api.origin: "*"`). Frigate not run (Docker does not answer on this PC) | M5 (tested against each; Frigate open) |
| openIVR | replaced by oxrtc since v2026.11.17.1 | no | done | - |

## Operations

| Feature | go2rtc | MediaMTX | oxrtc today | Closed by |
|---|---|---|---|---|
| YAML configuration, go2rtc's keys | yes | its own | partial: the subset of [COMPATIBILITY.md](COMPATIBILITY.md); the reading of the file (several sources, `${NAME}`, a check that starts nothing, the effective view, strict) is done (F22LD1 to F22LD3, D63, D132, D165) | M5 to M7, key by key |
| `${ENV}` substitution with defaults, systemd credentials | yes | env overrides (`MTX_...`) | done (F22LD2, D132): `${NAME}` and `${NAME:default}` in every file source with go2rtc's grammar and lookup order (`env:`, `$CREDENTIALS_DIRECTORY`, the process), structure-safe, names checked, every value a secret; the `MTX_*` overrides are `OXRTC_<SECTION>_<KEY>` (F22KY3, D186): from the key registry, read last, an unknown name warned about, an error that names the variable and never the value | F22KY3 |
| Several `-c` files and inline overrides | yes | no | partial: several `-c` (files, `{...}` inline, `key.sub=value`, a quoted segment for a dotted stream name) merged in order (D63), `OXRTC_CONFIG`, the default search of MediaMTX's places plus beside the executable, a missing file skipped with a warning (D110) - `${ENV}` defaults, provenance per key and the real-path comparison with go2rtc over the twelve merge cases are not done yet | F22LD1 |
| JSON schema for editors | yes | no | yes: generated from the key registry, `oxrtc --schema`, `docs/oxrtc.schema.json`, `GET /schema.json` and `/api/schema.json`, checked with the real YAML language server and `jsonschema` (F22KY2, D151) | F22KY2 |
| Reload without dropping readers | through the API | yes (file watched), but any change to the log level, the API or the path manager recreates every path, and a file that does not parse exits | in progress: `POST /api/reload` and SIGHUP read the file again and apply `streams:` (file to file, readers of an unchanged stream untouched) and `log.level` live, per component, with a report of key paths; a bad file changes nothing; every other key is named pending restart (D109); also through the API (`PUT /api/streams`). The file is watched by polling (`app.watch`, on by default, D150): one reload per save whatever the writer, a half-written file never parsed, a `touch` no reload, a vanished file no reload, a bad save one report (MediaMTX reloads on a `touch` and exits on a bad or half-written save, measured). The API's own settings are live (F22RL3, D187: the credential, the `api.allow_*` permissions, `api.origin`, `api.frame_ancestors`, `api.web_ui`, `api.reported_version`; one snapshot per request; a changed credential ends the web login sessions and keeps open media sessions; MediaMTX applies only its user list live and closes its API listener for the origins). Not yet: the other keys live (F22RL4, F22RL5), the proof against the references (F22RL6) | M7 (F22RL3 to F22RL7) |
| Log: levels per module, JSON | yes | levels, destinations (stdout, file, syslog) | levels per module (`log.<module>`, applied live), go2rtc's text, colour and JSON lines and MediaMTX's structured line (`log.format`, `log.time`, applied live); sinks: stdout, stderr and a file with built-in rotation and reopen on `SIGUSR1`, one queue and thread each, a file that cannot be opened refuses the start (`log.output`, `log.destinations`, `log.file*`, F22LG3); syslog, journald and the API: F22LG4 to F22LG6 | M7 |
| Authentication: users, per-action and per-path permissions, by address | one user for the API, one for RTSP | yes (internal, hashed passwords, HTTP, JWT) | one user or token for the API, one for RTSP; **never open by default, loopback included** | M7 (R7) |
| Recording to disk (fMP4, MPEG-TS), retention | no (`stream.mp4?duration=`) | yes | partly: fMP4 (D206) and MPEG-TS (D249, each file starting with the tables, half MediaMTX's container overhead on the same camera) are written; retention, runtime control and B-frame decode times are not | M7 |
| Playback of recordings (list, get) | no | yes | no | M7 |
| Always-available streams (a placeholder while the source is away) | no | yes | no | M7 |
| Hooks (commands on connect, ready, read, record) | `exec`, `echo` | yes | never by default; opt-in commands with the `exec` allow-list, and **web hooks** (an HTTP call, no command) by default | M7 |
| Metrics (Prometheus) | no (JSON stats, connection graph) | yes | yes: MediaMTX's families and filters, oxrtc's own, OpenMetrics, a scrape credential of its own, a series cap (F21O3, D166); process, runtime and protocol numbers follow (F21O4, F21O5) | M7 |
| Profiling endpoint | `/api/stack` | pprof | yes: `/debug/pprof` (profile, heap, threadcreate, cmdline), own credential, off by default (F21D2, D152) | done |
| What the server is doing (`/api/stack`) | a goroutine dump of what its skip list leaves, `Total: N, Skipped: M` (measured on 1.9.15: `Total: 7, Skipped: 7` with no stream) | no (the goroutine profile of `pprof: yes`) | yes: `GET /api/stack` names its tasks (kind, label, age), the threads with CPU seconds, every source's state and last frame age, the FFmpeg processes and the panic counter, ending `Total: N tasks, M threads`; `oxrtc_panics_total` and `oxrtc_tasks{kind}` on the metrics page (F21D4, D221) | done |
| A support bundle for a bug report | no | no | yes: `GET /api/v1/diagnostics`, a zip with the configuration, versions, listeners, limits, stack, metrics and the last 2,000 log lines, no secret and no user name, addresses only on request (F21D4, D221) | done |
| Absolute timestamps routed (NTP, `PROGRAM-DATE-TIME`) | no | yes | partial: one wall-clock anchored timeline per track (D12), not exported | M5 (HLS), M6 (RTSP sender reports) |
| TLS on every listener (HTTPS, RTSPS, RTMPS), Unix socket, a base path, CORS | HTTPS, Unix socket, base path, CORS | yes | partial: CORS (`api.origin`: go2rtc's `*`, D54-D56, and a list of origins as MediaMTX's `apiAllowOrigins`, each echoed with `Vary: Origin`, D59); HTTPS (`api.tls_listen`, `tls_cert`, `tls_key`), RTSPS (`rtsp.tls_listen`), a Unix socket (`api.unix_listen`) and a base path (`api.base_path`), go2rtc's keys and MediaMTX's `rtspsAddress` (D62); RTMPS with RTMP (the RTMP item) | M7 |
| The client behind a reverse proxy: per-address limits, logs, listing | `X-Forwarded-For` copied into a consumer's text, believed from anyone, counted nowhere (it has no per-address bound) | `apiTrustedProxies`, `rtspTrustedProxies` (and the PROXY protocol on RTSP) | done, as MediaMTX (D62): `api.trusted_proxies` (`X-Forwarded-For`, `Forwarded`, `X-Real-IP`, the right-most untrusted hop) and `rtsp.trusted_proxies` (PROXY protocol 1 and 2); every limit, the listing and the log count the client; an unlisted peer's headers are never read | - |
| The web pages framed by other sites | any site (no header, measured) | any site (no header, measured) | this server's own pages by default, and the sites `api.frame_ancestors` lists (`*`: any), D59 | - |
| Preload (keep a stream open) | yes | `sourceOnDemand: no` | done | - |
| Stats per connection | yes | yes | done (JSON) | - |

## Distribution

| Item | go2rtc | MediaMTX | oxrtc today | Closed by |
|---|---|---|---|---|
| One static binary | yes | yes | done (`oxrtc`, plus `oxrtc-exec` on Linux) | - |
| Targets | Windows (amd64, 386, arm64), Linux (amd64, 386, arm64, arm, armv6, mipsel), macOS (amd64, arm64), FreeBSD | Linux (amd64, armv6, armv7, arm64), Windows, macOS | windows-amd64, windows-386, windows-arm64, linux-amd64, linux-386, linux-arm64, linux-armv7 (Raspberry Pi 2 and later, 32-bit system), linux-armv6 (Pi Zero and 1), macos-arm64, macos-amd64 (macOS 11 and later; not notarized); not FreeBSD and mipsel (F34) | F34 (FreeBSD, mipsel left) |
| Docker images, several architectures, FFmpeg inside | yes | yes (with and without FFmpeg, Raspberry Pi) | `ghcr.io/iyotee/oxrtc`: plain (distroless) and `-ffmpeg` (Debian 13, FFmpeg 7.1), linux/amd64, arm64, arm/v7, built from the release archives, run on every architecture before they are pushed, signed (D64) | done (F32) |
| Home Assistant add-on repository | yes | no | no | M9 |
| Run at boot: systemd unit, Windows service | documented | documented | a hardened unit in the Linux archives (`DynamicUser`, read-only system, system call filter, the configuration as a credential) and `oxrtc service install\|uninstall\|start\|stop` on Windows (boot, restart on failure, `LocalService`, a rotated log file): the unit run under systemd and read by systemd-analyze security (1.5 OK), the Windows service built and tested, its install-run-remove cycle waiting for an administrator prompt (D64) | done (F35) |
| Signed releases, SBOM, third-party notices | no | no | SBOM and notices; every archive, `SHA256SUMS` and image signed keylessly with Sigstore (no key to keep), `cosign verify-blob` in SECURITY.md; no builder's path in a binary, checked on every build (D64) | done (F35) |
| Distribution packages (Alpine, AUR, Nix, Homebrew, Scoop...) | community | community, OpenWrt | no | after 1.0 |

## Security posture (kept, whatever is added)

| | go2rtc | MediaMTX | oxrtc |
|---|---|---|---|
| Administration API with no credential | open on the LAN by default; loopback and Unix-socket callers always trusted | open to `any` user by default (publish, read); the API limited to loopback | refused: every call authenticated, loopback included (SEC-001) |
| Running commands | `exec:`, `echo:` sources, reachable through the API | hooks in the configuration file | no path by default (SEC-007); `exec` and hooks exist only behind `exec.allow_paths`, and never from the API unless the file allows it |
| The transcoder | an FFmpeg child | an FFmpeg child (hooks) | an FFmpeg child confined on Linux (no new privileges, limits, Landlock), killed with the server |
| Memory | unbounded queues in places | bounded write queue per reader | every buffer bounded by bytes and time (CORE-002) |
| Parsers | - | - | fuzz targets with proptest twins in `cargo test` (SEC-010) |
| Supply chain | - | - | `cargo deny`, `cargo audit`, SBOM per release |

Everything this file plans is added **inside** that posture: a new listener
has per-address limits and timeouts, a new parser has a fuzz target, a new
feature that can run a program or reach another host is off until the
configuration file names what it may do.

## The bench (the other half of the goal)

Families H, M, J and O (HLS, MSE and MP4, Motion JPEG and stills, the process itself),
2026-12-08, against go2rtc 1.9.15 and, where it serves the format, MediaMTX 1.21.3, six
repetitions A B B A ([BENCHMARKS.md](BENCHMARKS.md), the session): **146 rows, 27 won,
66 tied, 0 tied behind, 4 lost, 49 without verdict** (information rows, and the MPEG-TS
HLS rows, where neither other server gave a picture). Lost, go2rtc / oxrtc / MediaMTX:

| Scenario | Row | go2rtc / oxrtc / MediaMTX | Class |
|---|---|---|---|
| H02 | cold first picture, P95 of 20 readers (ms) | 1200 +/- 91 / 1404 +/- 100 / 2262 +/- 48 | lost (go2rtc); hls.js's Low-Latency start waits for more parts of the open segment than go2rtc's playlist asks it to (D47, the part target) |
| J01 | server tree RSS with 1, 5 and 10 readers (MiB) | 68.1, 69.2, 70.9 / 75.0, 78.4, 77.2 / no such output | lost (go2rtc), 3 rows; oxrtc's FFmpeg keeps the cached pictures it starts from (D11), which gives the first picture 1.8 s sooner |

Ties where oxrtc's mean is the worse one, inside the noise: H01 first picture of
Low-Latency fMP4 (1281 against 1037 ms), H02 mean and slowest first picture, M01 and M03
cold starts with FLAC made from A-law, M01 frames dropped with Opus (5.8 against 2.2),
J02's picture age (D60), O03's CPU (85 against 81 % of a core), M02's cold start and several
latency and CPU rows within 1 or 2 ms and 1 or 2 % of a core.

Scoreboard of the full bench of 2026-11-24 to 2026-11-30 (round 2;
go2rtc 1.9.15, oxrtc 0.2.0 at `7ccd91f`, MediaMTX 1.21.3, six repetitions A B B A,
oxrtc in its default mode, every transcode held to the same bitrate, the owner's NVR stopped):
the D29 count **343 rows, 129 won, 159 tied, 3 tied behind, 9 lost, 43 without verdict**; the
stress rows apart (B05, B06; D35) 26: 12 won, 7 tied, 1 tied behind, 2 lost, 4 without verdict;
the live-mode sessions apart 90: 36, 31, 2, 6, 15. The rows still lost or tied behind, go2rtc /
oxrtc / MediaMTX (mean +/- the 95 % half-width):

| Scenario | Row | go2rtc / oxrtc / MediaMTX | Class |
|---|---|---|---|
| RC4 | camera_5: its FFmpeg children's CPU (% of one core) | 9.01 +/- 0.83 / 13.5 +/- 0.5 / 13.2 +/- 1.1 | lost (go2rtc); go2rtc's viewers received 23.9 kbit/s of the 1800 imposed in all six runs, oxrtc's 3719, MediaMTX's 1261; per picture no difference (4.52 / 5.01 / 6.54 ms) |
| RC4 | camera_11: its FFmpeg children's CPU | 9.14 +/- 1.31 / 15.4 +/- 1.6 / 14.5 +/- 2.1 | lost (go2rtc); 26.5 / 7052 / 4001 kbit/s of 4000 imposed; per picture no difference (go2rtc, oxrtc) |
| RC5 | camera_1, camera_2: recorder frames read per s | 14.22 / 14.30 / 14.52; 14.28 / 14.29 / 14.62 | lost (MediaMTX), 2 rows; the cameras make 14.3 a second, MediaMTX's recorder reads more than that |
| RC5 | frames dropped by the browser per viewer | 1.42 +/- 0.94 / 14.8 +/- 3.4 / 13.6 +/- 4.7 | lost (go2rtc), as in round 1 (the XM cameras' late keyframes); live mode 1.37 / 18.5 / 23.7, its freezes 1.86 / 14.2 / 3.24 |
| B03 | server tree RSS (mean); FFmpeg children's RSS while every transcode runs (MiB) | 1092 / 1519 / 2785; 1085 / 1549 / 2836 | lost (go2rtc), 2 rows; B03's CPU rows won (682 against 824 and 864 % of a core while every transcode runs) |
| B07 | server tree RSS (mean); FFmpeg children's RSS while every transcode runs (MiB) | 1280 / 1438; 1232 / 1371 (MediaMTX not run) | lost (go2rtc), 2 rows; B07's tree CPU (724 against 836) and CPU per delivered frame now won |
| RC4 | camera_12: its FFmpeg children's CPU | 6.09 / 7.55 / 7.80 | tied behind (881 / 2497 / 924 kbit/s; per picture won) |
| B04 | frames presented (fps); frames dropped (browser) | 11.34 / 10.49 / 10.86; 948 / 989 / 953 | tied behind, 2 rows |
| B05 (stress) | frames presented (fps); frames dropped | 4.49 / 3.73 / 6.67; 1216 / 1685 / 382 | lost (MediaMTX), outside the count |
| B05 (stress) | freezes (browser) | 59.7 / 68.1 / 49.7 | tied behind, outside the count |

Since round 1: RC1 camera_5's FFmpeg CPU and CPU per picture, RC4's FFmpeg children's CPU, B07's
tree CPU and CPU per delivered frame went from lost to won; RC4 camera_5's CPU per picture, RC5
camera_1's longest gap, B07's frames dropped and tree RSS max, and L03's cold first frame from
lost to tied; RC5's freezes, L01's sound concealed and B06's frames dropped from tied behind to
tied. B03's tree RSS mean and RC5's two recorder rates went from tied to lost, B04's frames
presented from tied to tied behind.

M4 fix round 2 (2026-11-30):
**RC4's webcam rows** had two causes. oxrtc's first transcode of a webcam nothing held was told the rate of
the webcam's first three gaps, which its connection opens at half its rate (the owner's camera_5: 95, 65 and
35 ms, 15.4 a second of its 30), and coded twice the bits it was given for as long as it ran (3529 kbit/s of
1800 cold on the release build, 1882 warm); the rate is now waited for until a second of pictures (D36
amended; cold after the fix 1850 of 1800, camera_11 4047 of 4000). And go2rtc's transcodes sent 24 and 26
kbit/s of the 1800 and 4000 imposed: not at equal bitrate, so by the owner's rule of 2026-11-24 the bench now
leaves each run under 80 % of the rate (or of the best contender's median run when nobody reaches it) or over
125 % of it out of a camera's transcode verdicts (`bench/equal_bits.py`, D29 amended, and its review: runs,
not contenders' means). Round 2 read again with that rule, no run changed: 130 won, 155 tied, 2 tied behind,
7 lost, 49 without verdict (RC4 camera_5, camera_11 and camera_12 without verdict - oxrtc's 3719 and 7052 of
1800 and 4000 were its cold-start defect -, RC1 camera_2 and RC5 camera_11 won, RC5 camera_5 tied: go2rtc's
three runs at the rate). L01 after the change (3 reps A B B A): no row lost
or tied behind, oxrtc the lowest mean on each. Not changed, with the cause measured from round 2's files:
**RC5's recorder rate** - the reader counts packets within 180 s of the stream's dates, and MediaMTX's
recorder stream (the bench's FFmpeg copy republisher) dates pictures back by about 0.8 s (41 to 302 non-monotonic
dates per run and camera, none under go2rtc and oxrtc): 2571-2573 packets in its run with the fewest, as oxrtc's
2571-2591, and 2597-2668 with 135-302; a reader counted on the wall clock is the fix, made by P1 BENCHFIX (D61: the packets that arrived in a window of wall
clock; RC5 in live mode read again on 0.3.0, 6 repetitions A B B A: camera_1 14.26 / 14.29 / 14.31 and camera_2 14.28 /
14.33 / 14.32 a second, go2rtc / oxrtc / MediaMTX, ties). The default mode, read again the same way (17 of 18 runs; the
machine was shared with other lanes' builds, so the runs that began at 90 % CPU or more give no figure, D61 rule 9):
camera_1 14.6 +/- 0.5 (n=4) / 14.2 +/- 0.3 (n=5) / 14.0 +/- 0.9 (n=5) and camera_2 14.5 +/- 0.6 / 14.3 +/- 0.1 / 14.1 +/- 0.9,
ties. Those are conditions the owner's bar does not call a quiet machine: they stand as ties, not as the final figures
(RC4 and B07 of the same lane ran under the same conditions; see ROADMAP.md, P1 BENCHFIX, for what is finished).

The full bench of 2026-11-23 (round 1;
go2rtc 1.9.15, oxrtc 0.2.0 at `fc106eb`, MediaMTX 1.21.3, six repetitions A B B A,
oxrtc in its default mode): the D29 count **352 rows, 106 won, 185 tied, 4 tied
behind, 16 lost, 41 without verdict**; the stress rows apart (B05, B06; D35) 26: 14
won, 4 tied, 2 tied behind, 2 lost, 4 without verdict. The previous session
(2026-11-17, 3 repetitions) read 142 counted rows: 20, 92, 5, 14 and 11. Round 1's
rows lost or tied behind, go2rtc / oxrtc / MediaMTX (mean +/- the 95 % half-width):

| Scenario | Row | go2rtc / oxrtc / MediaMTX | Class |
|---|---|---|---|
| RC1 | camera_5: its FFmpeg children's CPU (% of one core); per picture (ms) | 10.0 / 11.8 / 13.7; 3.35 / 3.95 / 4.61 | lost (go2rtc), 2 rows |
| RC4 | camera_5: its FFmpeg children's CPU; per picture | 7.7 / 12.3 / 10.5; 3.86 / 4.53 / 4.88 | lost (go2rtc), 2 rows |
| RC4 | camera_11: its FFmpeg children's CPU | 7.8 / 13.5 / 12.4 | lost (go2rtc) |
| RC4 | its FFmpeg children's CPU (all) | 106.1 / 122.1 / 128.6 | lost (go2rtc); over equal running time 125.4 / 127.0 / 139.5, no difference |
| RC4 | camera_12: its FFmpeg children's CPU | 3.3 / 5.2 / 3.8 | tied behind |
| RC5 | camera_1: longest gap between frames (ms) | 744 / 1095 / 2261 | lost (go2rtc) |
| RC5 | frames dropped by the browser per viewer | 1.6 / 13.9 / 13.6 | lost (go2rtc) |
| RC5 | freezes (browser) per viewer | 3.6 / 10.0 / 6.1 | tied behind |
| B03 | its FFmpeg children's RSS while every transcode runs (MiB) | 1634 / 1805 / 3431 | lost (go2rtc); two causes measured 2026-11-24: go2rtc's FFmpegs wait, small, for a keyframe for 20 s, and every oxrtc FFmpeg holds 14 MiB more (187 against 173.7) from the first time oxrtc cuts its 2 s input queue on this saturated machine; the tree's private bytes are oxrtc's lower (2980 against 3040-3150) |
| B07 | frames dropped (browser); tree CPU (%); tree RSS mean and max (MiB); tree CPU per delivered frame (ms); FFmpeg RSS while every transcode runs (MiB) | 0.0 / 18.4; 726 / 757; 1314 / 1566 and 1383 / 1598; 17.3 / 17.8; 1253 / 1498 (MediaMTX not run) | lost (go2rtc), 6 rows |
| L03 | first frame, cold (ms) | 2455 / 2705 / 2746 | lost (go2rtc); **no difference (oxrtc, go2rtc) since 2026-11-24** (M4 fix round 1, D25 amended): 2429 / 2405 / 2666, 3 reps A B B A |
| L01 | sound concealed (browser, % of the samples) | 0.00 / 0.02 / 0.00 | tied behind; a three-way tie in the M4 fix round 1 review's run (`m4f1r-L01`, 3 reps A B B A: 0.01 / 0.00 / 0.00), where the latency mean is won again (79.8 +/- 12.0 against MediaMTX 118.6 +/- 23.3) |
| B04 | frames dropped (browser) | 874.5 / 920.7 / 868.6 | tied behind |
| B05 (stress) | frames presented (fps); frames dropped | 4.84 / 4.39 / 7.84; 1308 / 1731 / 499 | lost (MediaMTX), outside the count |
| B05 (stress) | freezes (browser) | 65.6 / 69.3 / 53.8 | tied behind, outside the count |
| B06 (stress) | frames dropped (browser) | 966.4 / 967.5 / 936.1 | tied behind, outside the count |

M4 fix round 1 (2026-11-24):
**L03** was one offer of twenty (offer 5: go2rtc 115 ms, oxrtc 4910), its answer held a
second by the stale-session wait, which missed the keyframe go2rtc caught; fixed (D25
amended) and tied, oxrtc lowest. **B03's memory row** has two causes (the M4 fix round 1 review, full-length
runs with a per-process sampler): go2rtc's FFmpegs wait about 20 s, small, for the
camera's next keyframe, which oxrtc's decode at once from the cached group (D11); and on
this machine, 100 % busy under all three servers, no H.265 transcode keeps up, oxrtc cuts
each FFmpeg's input queue once it is 2 s old (59 cuts in 120 s) and resumes it at a
keyframe, and from its first cut each FFmpeg holds 14 MiB more for good (187 MiB against
go2rtc's 173.7; ten FFmpegs of ten, each within one sample of its first cut). Over the
tree, oxrtc's private bytes are the lower (2980 against 3040-3150 MiB, round 1), so the
row is lost on FFmpeg's working set only, at a load at which no transcode keeps up.
P3 FFMEM (2026-12-06, D79) tried the levers on the real path - the backlog after a cut handed back at four times its pace with a 128 KiB outbox, and one or two decoder threads - and none moved the FFmpeg's working set beyond the spread of the unchanged build (172-187 MiB at the end for every variant on a machine at 100 %; its private bytes 200-215 against go2rtc's 243-274): the rows stay lost, nothing changed. On a calm machine the decoder given one thread does lower them (B07's tree RSS 1130 against 1475 MiB, one run each), and on a saturated one it shows fewer pictures (12.7 against 13.6 a second, 3 runs each), so it is not merged (D84). **B07's memory rows**: equal at equal work on a calm machine (157-158 MiB a video
transcode for both, after go2rtc's 20 s ramp), round 1's lower go2rtc state not
reproduced. **B07's frames dropped**: they follow the browser's keyframe requests (0, 1 and
2-7 PLIs: 0-3, 13-18 and 24-36 dropped, the six runs of round 1), which come within 0.2 s of a connection that was sent
the cached group in one burst; the price of a first picture 4 s sooner, a decision left
open. **The webcams' CPU rows**: x264 told the camera's rate (D36) codes 2 to 10 times
go2rtc's bits; a lead by code alone, measured offline, is x264's sliced threads (a third
of a 704x480 encode's CPU), not taken yet.

M4 optimisation pass (2026-11-24, D49):
every CPU and memory row of the real case oxrtc did not win was its FFmpeg children's, and the largest cost inside them was
x264's sliced threads (24 on this 16-thread PC, a third to two fifths of a transcode's CPU). x264 is now given two threads
when no template says a count. **B02** (`--reps 3 --order abba`): tree CPU 67.3 +/- 11.2 % of a core against 99.8 and
99.6, FFmpeg's CPU while it runs 66.6 against 97.6 and 93.1, its RSS 80.5 against 83.3 and 216.8 MiB - six rows tied (five
behind) now won - and the latency 96.4 +/- 6.2 ms against 101.0 and 689.9, tied with oxrtc lowest where it was tied
behind. **RC5** (`--reps 3 --order abba`, five cameras, the machine 58-65 % busy): the FFmpeg children's CPU while every
transcode runs won (120.7 +/- 3.0 against 155.8 and 178.2), their CPU, CPU per frame and RSS tied with oxrtc lowest (126.9,
2.58 ms, 344 MiB against go2rtc's 150.4, 3.07, 402), camera_2's FFmpeg CPU per picture won, camera_1's and camera_2's FFmpeg
CPU tied lowest; the webcams' FFmpeg CPU stays tied behind by hairs (camera_5 14.65 against 14.09, camera_11 16.76 against
16.70), their viewers getting five and seven times go2rtc's bitrate (D36).

**RC4** (`--reps 3 --order abba`, five cameras, the machine 60-70 % busy): camera_1's and camera_2's FFmpeg CPU won (49.3
and 48.1 % of a core against go2rtc's 64.0 and 61.3), the children's CPU while every transcode runs won (128.7 against 165.5
and 181.0) and per delivered frame (1.91 against 2.79 and 2.80 ms); their run-mean CPU tied with oxrtc lowest (126.7 against
148.0; lost in round 1), their RSS tied lowest (341.5 against 386.4 MiB; tied behind); the webcams' FFmpeg CPU went from lost
to tied behind (camera_5 14.47 against 11.94, camera_11 15.93 against 12.04), the lowest of the three per picture (6.77
against 8.08 and 9.08 ms; 8.30 against 9.00 and 10.03) at five and eight times go2rtc's bitrate.

**RC1** (`--reps 3 --order abba`, five cameras): every FFmpeg row tied with oxrtc the lowest (the children's CPU 116.0
against 149.9 and 177.1; camera_5's 13.0 against 15.0, lost in round 1); the tree's CPU won (133.4 against 279.7 and 205.0).
camera_4 delivered nothing in two go2rtc and two MediaMTX runs, so its rows and those over all cameras are to be read again.

What these rows share: the CPU and memory rows are FFmpeg's (oxrtc's server
process is the cheapest of the three wherever the tables give it apart: RC1, RC4,
RC5, and per delivered frame in B02, B03 and B07), and oxrtc's webcam encodes send
its viewer 2 to 10 times go2rtc's bitrate (RC4 camera_5 1704 against
326 kbit/s); the RC5 rows are the XM cameras' keyframes arriving 0.4 to 0.9 s late,
which go2rtc's deeper browser buffer bridges (in live mode against go2rtc's live
session both read no difference). L01's latency, won on both rows with lip sync on
(79.3 against 115.5 ms, P95 105.8 against 136.6), closed W1b and W1c.

The session of 2026-11-17 (160 rows, go2rtc 1.9.15, oxrtc 0.1.0, MediaMTX 1.21.3)
read, as `bench/scoreboard.py` reads it since W6: **28 rows won, 98 tied, 6 tied
behind, 15 lost, 13 without verdict**; the D29 count alone (B05 and B06 left out
as stress rows, D35) 20 won, 92 tied, 5 tied behind, 14 lost, 11 without verdict.
Its lost rows and ties-behind were M4's work list, each with its hypothesis:

| Rows | What loses | First hypothesis (to measure before any change) |
|---|---|---|
| R01, R02 | recovery after a 10 s outage 7.1 s (go2rtc 5.4 s); after 20 s 4.3 s (MediaMTX 2.3 s) | **won since W2 (2026-11-18, D34)**: confirmed - the silence was noticed at the stall timeout (15 s) and the retries spaced up to 5 s; now 2.1 s, 1.2 s and 1.1 s after 10, 60 and 20 s (with the 10 s floor of the review; 1.1, 0.8 and 1.2 s with the first 5 s floor), against 5.5 s for go2rtc and 14.4, 8.7 and 4.2 s for MediaMTX (12.5 and 2.5 s for MediaMTX when its lone first new picture counts: the bench's rule waits for the next code to confirm it). The recovery is now counted to the first NEW picture (the old rule counted a frozen keyframe replayed on a keyframe request) |
| L01 | glass-to-glass latency with lip sync on: won in this session (a stream per track, the picture never held), a tie with MediaMTX since W1 (2026-11-17), when one stream per session made the browser hold the picture for the sound as it does for both references | **the mean won in one acceptance session of two since W1c (2026-11-20, D30 decision 6)**: the sound dated 20 ms after its picture (`webrtc.sound_lag_ms`, inside the owner's 45 ms): 70.0 +/- 11.5 ms against 104.8 +/- 17.7, then 95.4 +/- 47.2 against 110.2 +/- 24.1; the P95 a tie in both (96.7 against 133.6, 115.0 against 133.0), oxrtc lower in 5 runs of 6. What is left is the browser's own sound buffer, which wanders 30 ms between runs for either server; lip sync off (`webrtc.lip_sync: false`) wins both rows (8 ms) |
| B04, B05, B06 | more frames dropped and more freezes in the browser with 16 cameras or 50 viewers | **B04 tied since W3 (2026-11-18, D35); B06 tied on frames dropped and freezes, and its frames presented tied in the builder's session (11.61 against 12.38 and 11.36) but LOST to go2rtc in the review's (2026-11-19, 3 reps abba: 12.20 +/- 0.37 against 13.76 +/- 0.68; MediaMTX 12.56) - the browser decodes as many of oxrtc's frames (14.3 a second per viewer against 14.4-14.8) and shows 15 % fewer of them, every viewer getting each frame in the same instant where go2rtc's per-viewer lip-sync hold (6 to 200 ms) spreads them**: confirmed - the replay of R24 to a viewer already behind (its viewers received 1.3 to 1.8 times the camera's frames); pacing and timestamps were not the cause (nothing lost on loopback, RTP times are the source's steps). A request is now left to the camera's keyframe when it is near. **B05 still lost to MediaMTX** (4.98 frames presented a second against 9.55): its uneven sending makes the browser hold each picture 628 ms, which lets the decoder keep up; a playout-delay floor for the viewers that keep asking won B05's frames dropped against go2rtc but not MediaMTX, and lost B04's freezes, so it was withdrawn (D35). **Since 2026-11-19 B05 and B06 are stress rows** (the owner: two to five viewers at most, each in a browser of its own; D29 as amended, D35): still run and never made worse, outside the count of rows to win; the real case, five browsers on openIVR's live grid, is W6's scenario |
| RC1, RC4 | FFmpeg children: more memory than go2rtc's (616 against 476 MiB), more CPU than MediaMTX's (218 against 127 % of a core) | **RC1 no longer lost to go2rtc since W4 (2026-11-20, D36; 3 reps abba on the reviewed binary, a calm machine)**: no console host beside each FFmpeg on Windows (8 x 7 MiB) and no 20-picture rate guess (28 MiB a webcam transcode): the children's memory 546 +/- 9 MiB against go2rtc's 536 +/- 4, **tied behind by 10 MiB** (W5), the tree's 605 against 621 won; **since W5 (2026-11-21, D37; 6 reps abba, the owner's NVR running, camera_4 and camera_12 disabled by him, so four cameras): the children's memory WON (378.2 +/- 7.9 MiB against 420.0 +/- 8.2; the two sound FFmpegs gone), the children's CPU tied (236.9 +/- 9.5 against 233.0 +/- 6.4: the sound FFmpegs were 1 to 2 % of a core each, the rest is the x264 transcodes, W6)**; the FFmpeg CPU of the three Motion JPEG cameras **tied behind** go2rtc's by about 5 % at equal encoding (go2rtc re-encodes each JPEG in its own process, 104 % of a core against 15: the tree is 275 against 348). **RC4: four run-mean rows LOST to go2rtc** (the two fast webcams' FFmpeg CPU 56.3 and 54.9 % against 42.9 and 39.0, the children's CPU 219.7 against 173.6 and memory 554 against 423 MiB): its transcodes show their first picture 39 to 46 s into the 120 s run (oxrtc's 6 to 9 s) and are charged for less running time; over the second minute the children cost 221 % against 235 and 541 MiB against 524 - open, W6 (equal running time). MediaMTX's lower children CPU in RC1 (141 against 258) is confirmed as less work (25 of 30 pictures to the recorder): W6, then W5 for the sound's FFmpeg. **Since W6 (2026-11-21) the contenders do the same work**: MediaMTX's webcam path dated its pictures 1/25 s apart (its recorder read 25 of camera_5's 30, and nothing of camera_4's one a second); they are now dated as they arrive, and a webcam's recorder stream is relayed with no FFmpeg; one RC1 repetition reads the camera's rate on every reader of all three (29.97-29.98 for camera_5) and the same tracks. The encode level is each contender's (oxrtc tells x264 the camera's rate on every start since W6, D36; go2rtc and MediaMTX let FFmpeg guess), so the tables give each viewer's bitrate beside the CPU. RC4's run-mean rows read over equal work (`bench/work.py`, W4's acceptance session): the webcams' FFmpeg CPU per picture no difference (30.9 and 24.3 ms of a core against 25.2 and 24.0), the children's CPU while every transcode runs no difference (232 against 233 %), their memory then lost (588 against 543 MiB, a build with the sound FFmpegs W5 removed) |
| RC5 (the real case, since W6, 2026-11-21) | frames dropped by the browser, 16.1 +/- 3.9 per viewer with lip sync on (go2rtc 0.06, MediaMTX 20.0) and 13.4 in live mode; the browser's freezes in live mode, 20.1 +/- 0.8 against go2rtc's 10.0 +/- 3.7 (6 repetitions A B B A, camera_1, camera_2, camera_12, 15 viewers in five Edge processes) | **measured, not yet fixed (W8)**: each XM keyframe, every 6.37 s, reaches go2rtc and oxrtc alike 0.4 to 0.9 s late (the camera's stall); the browser holds 0.2 s of oxrtc's video (about none in live mode, `playout-delay` 0) against 0.3 to 0.6 s of go2rtc's, so the stall is a freeze in oxrtc's tiles. Won meanwhile: first frame 835 ms against 5301 and 5219, the server's CPU and memory |
| RC2, RC3 | the tree's CPU and memory with nothing held; memory between sequential viewers | **won since W4 (2026-11-20, D36)**: confirmed - a transcode now stops with its last consumer and a camera keeps its 5 s (`api.transcode_idle_grace_ms`, `api.idle_grace_ms`): RC3's tree 4.5 +/- 1.8 % of a core (a tie with go2rtc's 6.5 +/- 0.8, oxrtc lowest; MediaMTX 42.3) and 30.8 MiB against 66.3 and 243; RC2's 28.8 % and 87 MiB against 62.6 and 139 (MediaMTX 90 and 553) |
| RC1, RC2, RC3 | first frame of the MJPEG webcams through the H.264 transcode (warm 2.3 s against 0.7 to 1.0 s) | **won since W4 (2026-11-20, D36)**: both confirmed - FFmpeg read 20 pictures to guess the frame rate before it opened its input (the relay now announces the rate and its own transcodes skip the guess, with FFmpeg 8 or later), and the warm viewer waited for the webcam's declined sound transcode to sleep out its backoff (such a source is now passed over): warm 283 +/- 38 and 283 +/- 61 ms against go2rtc's 870 and 999 and MediaMTX's 631 and 771, cold 662 and 677 against 1230 and 1539, 1154 and 1354, RC1 392 and 444 against 867 and 986; the one-a-second webcam 0.35 to 1.7 s where all three took 20 s. With FFmpeg 6.1 or 7.1 the guess and its wait stay |

The rule from here on is in [BENCHMARKS.md](BENCHMARKS.md): a release claims a
domain only when no row of it is lost, and every new protocol of M5 to M10
enters the bench with its own scenarios against whichever reference speaks it.
