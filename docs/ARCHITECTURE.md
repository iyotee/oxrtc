# Architecture

## The shape

```
              ┌──────────────────── apps/oxrtc ─────────────────────┐
              │  config · wiring · signals · logging                   │
              └──────┬──────────────┬──────────────┬───────────────────┘
                     │              │              │
   control plane  ┌──▼───┐       ┌──▼──────┐    ┌──▼──────────┐
   (auth always)  │ api  │       │ webrtc  │    │ rtsp-server │  egress
                  └──┬───┘       └──┬──────┘    └──┬──────────┘
                     │  subscribe / preload / snapshot │
                  ┌──▼────────────────────────────────▼──┐
                  │                 core                 │  no I/O
                  │ Hub · Stream · Slot · Channel · GOP  │
                  └──▲────────────────▲──────────────────┘
                     │ ProducerSink   │
       ┌──────────┴─┐  ┌────────┴───┐  ┌─┴──────────┐
       │ rtsp-client│  │ http-client│  │   ffmpeg   │  ingress
       │  (retina)  │  │  (hyper)   │  │ (confined) │
       └────────────┘  └────────────┘  └────────────┘
```

Ingress crates implement `SourceFactory`/`SourceDriver` and publish frames into
a `ProducerSink`; a client that dials this server and publishes (RTSP
`ANNOUNCE`, RTMP, WHIP, SRT) gets a sink of its own through the core's ingest
registry ("Ingest" below). Egress crates `subscribe` to a `Stream` and receive `Event`s.
Neither side knows the other; the core is the only meeting point. A relay
(`stream:`, or a loopback URL of our own RTSP port) is not ingress: it is an
alias the core resolves when a consumer subscribes (below).

Two crates are shared by the protocol crates rather than being protocols:
`crates/net` (the camera clients' TCP connect and TLS) and `crates/depacketize`
(RTP to frames, with retina's depacketizers and a byte cap on the access unit
in progress): the RTSP client's cameras and the RTSP server's publications
depacketize through the same `TrackDepacketizer` (D26).

`crates/audio` (`oxrtc-audio`, W5, D37) is a third helper, with no I/O and no
dependency on the core: G.711 A-law and mu-law (`g711.rs`, checked against
FFmpeg for every code and every sample), L16 (`pcm.rs`), a windowed-sinc
polyphase resampler between 8, 16, 32, 44.1 and 48 kHz (`resample.rs`: 16
zeros a side, Kaiser beta 8.6, aligned on its input; 86 to 88 dB from the
ideal on two tones, as FFmpeg's `aresample`), the G.722 encoder and decoder
(`g722.rs`, bit for bit FFmpeg's), the G.726 encoder and decoder at 16, 24, 32 and 40 kbit/s in both packings
(`g726.rs`, its arithmetic in `g726_core.rs`, bit for bit FFmpeg's, D163), a bounded WAV stream reader (`wav.rs`,
fuzzed: `fuzz/fuzz_targets/wav_stream.rs`; the ADPCM codecs: `audio_adpcm.rs`), libopus' encoder through the
`opus` crate (`opus.rs`, feature `opus`, on by default) and `transcode.rs`,
which chains them: frames of one sound in, 20 ms packets of another out,
dated on the input's clock.

`crates/mp4` (`oxrtc-mp4`, M5 F1, D38) is a fourth: a fragmented MP4 writer
with no I/O, which depends on the core (its `TrackInfo` and `Frame` in, bytes
out) and on `oxrtc-audio` (the G.711 and L16 decoders it packs the PCM family
with); since F19S2 it also reads recordings (`read/`, D156) and so depends on `oxrtc-recstore` for the `mtxi` box. MSE over `/api/ws` and MP4 over HTTP use it (F3, D40; F4, D42: `oxrtc-api`
depends on it, still on neither WebRTC nor FFmpeg), through one subscription
and muxer of the API's (`crates/api/src/fmp4.rs`, below); HLS, DASH and
recording (F6, F19) are to be written with it ("Fragmented MP4" below).

`crates/mpegts` (`oxrtc-mpegts`, M5 F6) is a fifth: an MPEG transport stream
writer with no I/O, on the core alone (its `TrackInfo` and `Frame` in, 188-byte
packets out), for HLS's MPEG-TS segments and later `stream.ts` (F14), and, since TSDMX1,
a public incremental demuxer (bytes in, programs, streams and PES out) that SRT,
HLS as a source and every MPEG-TS reader share. The `AudioSpecificConfig` both
writers read is parsed once, in the core (`crates/core/src/aac.rs`: the MP4
writer's `esds` and codec string, the TS writer's ADTS headers).

`crates/rawfmt` (`oxrtc-rawfmt`, F14, RAWF1) is a sixth: raw byte streams as
sources (a TCP socket, an HTTP body, a pipe, a file, an ingest), with no
sockets of its own: a pure sniffer, the `RawReader` contract, a `Registry` of
readers by format and the `Pump` that turns any `AsyncRead` into tracks and
frames on the core's `ProducerSink`. It depends on the core and on tokio's
`io-util` only; `oxrtc-http-client` and the sources of the other F14 steps
depend on it, as the protocol crates do on `oxrtc-mpegts` and `oxrtc-audio`
("Raw byte streams" below).

`crates/rawnet` (`oxrtc-rawnet`, F14, RAWNET2) is another: sources that
**listen**. `rtp://` and `udp+rtp://` are the first, `udp://` and `udp+mpegts://`
(MPEG-TS over UDP, RAWNET3) the second (RAWNET4 and RAWNET5 add RTP carrying
MPEG-TS, Unix and TCP sockets). It depends on the core, on `oxrtc-net` (the UDP
socket and the listener registry of RAWNET1), on `oxrtc-depacketize` (the one RTP
path), on `oxrtc-rawfmt` (the pump and the raw-format readers) and on `oxrtc-mpegts`
(the transport-stream source), never on another protocol crate.
`sdp.rs` is a bounded SDP reader (media, `rtpmap`, `fmtp`, `c=`, `source-filter`),
`spec.rs` the plan of a source (the URL, `?source=` and `?interface=`, the
`#sdp=` or the `#video=`/`#audio=` shorthands, `#audio_port=`, the options),
`codec_table.rs` the encodings it maps with the ratchet of `oxrtc_core::carry`,
`receiver.rs` the state machine of a socket (header check, payload-type
demultiplexing, the sender lock, the reorder window, counts, the
packets-a-second ceiling, the jitter; no clock and no socket in it), and
`source.rs` the run: bind through `ListenerRegistry`, read datagrams, hand them
to the receiver, depacketize what comes out in order and publish. The MPEG-TS source (RAWNET3) is `udp_spec.rs` (the plan: address,
`?source=`/`#source=`, `#program=`, `#probe=`, `#format=`, the bounds), `sender.rs`
(the lock on the first sender that sends whole transport-stream packets, released after
2 s of silence, and the packets-a-second ceiling; no clock and no socket in it),
`queue.rs` (the datagrams between the socket and the pump, bounded in bytes, read back as
one byte stream several datagrams a read), `ts_reader.rs` (`TsSource` under the `RawReader`
contract the pump reads, with the demuxer's numbers shared for `GET /api/streams`) and
`udp_source.rs` (the run: bind, lock, queue, and `Pump::run` with the format forced to
MPEG-TS, so that the frames reach the sink through the one path every raw source takes).
The `RawnetFactory` is registered in `apps/oxrtc/src/app.rs` with the registry and
buffer of `sources:`. The fuzz targets are `rtp_sdp`, `rtp_receiver` and `udp_source`
(`fuzzing.rs`, `fuzzing_udp.rs`, `fuzzing_tests.rs`). The interarrival jitter moved from `crates/rtsp-client` to
`crates/depacketize/src/jitter.rs` so that both read it from one place.

`crates/auth` (`oxrtc-auth`, F20, from A2) is a seventh: the authentication
engine's pure parts, with no socket and no dependency on a protocol crate, which
the API and the binary use and the protocol crates do not. Its first modules
are `credential.rs` (`Secret`: what a user's `pass:` is kept as and how a line
is read, with the bounds on a hash's work), `hashing.rs` (the lines
`oxrtc auth hash` prints, the Digest keys and the dummy an unknown user is
checked against) and `verify.rs` (`Verifier`: constant-time checks for the
cheap kinds, Argon2 and bcrypt on the blocking pool behind a gate of
`min(cpus / 2, 4)` permits with a 2 s wait, then `Busy`); `fuzzing.rs` is the
harness of the `auth_credential` target. D139 holds the forms a `pass:` takes
and what MediaMTX 1.21.3 does with each.

### Authentication: how a listener plugs in (F20A1, F20A3, D198)

The contract is `oxrtc_core::auth` (`crates/core/src/auth.rs`, `auth/request.rs`,
`auth/grant.rs`, `auth/ipnet.rs`): no I/O, no protocol, no new dependency. A
listener reads what its protocol carries into an `AuthRequest` (the action, the
stream name, the protocol, the client's address, the `Credentials` it sent:
none, a user and password, a token, a Digest response, or the name a trusted
proxy asserted) and calls `Authorizer::authorize`. It never compares a
credential itself. The answer is a `Grant` (the user, an end, what it may do:
`allows(action, path)` without asking again, `expired()` to select on, a
generation) or a `Denied`:

| `Denied` | what the listener does |
|---|---|
| `ask_credentials` | no credential was sent and one could pass: sends its challenge (`Authorizer::challenge(protocol)` says Basic, Digest, Bearer) and counts nothing |
| `kind: Credentials` | a credential was refused, whatever the reason: waits `pause` (250 ms), answers 401 (RTSP 401, RTMP and SRT rejected) |
| `kind: Banned` | the address failed too often: answers at once, 429 with `Retry-After` on HTTP, the connection closed elsewhere, no pause |
| `kind: Unavailable` | a backend, a key set or the hashing gate could not answer: 503 with `Retry-After` |
| `kind: Expired` | a token, a link or a grant is past its end |

A long session (HLS, WHEP, a WebSocket, an RTSP read) ends at `Grant.expires_at`
and asks `Authorizer::is_current(grant)` every 5 s. `oxrtc_core::authz`, the
synchronous publish-or-read question of the ingest admission, still exists
beside it and is replaced by an adapter over this trait when the listeners are
wired (F20A5, F20P1).

A worked example, the API (`crates/api/src/authz/gate.rs`): it asks
`routes::resolve` what the request needs (an action, a stream name, a protocol),
reads `Authorization` or the session cookie into `Credentials`, asks the
authorizer (`identify`, or `authorize` for a request with none), checks every
need against the grant and turns a `Denied` into `401` after its `pause`, `429`
or `503`. RTSP follows the same shape in F20P1 (the request's URL names the
stream, DESCRIBE, SETUP and PLAY are `Read`, ANNOUNCE and RECORD `Publish`, the
challenge is `Authorizer::challenge(Protocol::Rtsp)`).

A new listener does three things in the commit that adds it: its row in
`LISTENERS` (`apps/oxrtc/tests/listeners.rs`), its probe in
`apps/oxrtc/tests/auth_matrix.rs` (a `testkit::Probe` on its own wire, replacing
its stub), and, for a route of the API, its row in `authz/table.rs`.

`crates/auth` implements the contract for the internal method: `pattern.rs`
(`""`, a name, `~regex` in the dialect of `oxrtc_core::paths`, a glob; 1024
regular expressions in all), `permission.rs` (`{action, path, except,
protocols}`, `Rules` as a grant's scope), `user.rs` (`UserSpec` as the file
wrote it, roles expanded, `User` built; `any`, `proxy_only`), `engine.rs`
(`Engine`: the first user that fits the address, a permission and a proof lets
the request through; a dummy hashing for an unknown user; `replace` keeps
unchanged users' generations; `explain` for the dry run), `digest.rs` (RFC 2617
and 7616) and `legacy.rs` (`api.username`/`api.password`, `api.token`,
`rtsp.username`/`rtsp.password`, `rtsp.local_auth: false` and
`api.allow_unauthenticated` as users, and `implicit_user` for the lanes that add
keys), `config.rs` (the `auth:` section read from YAML, MediaMTX's spellings
included) and `assemble.rs` (users built, the start-up refusals, the legacy keys
read from the file's root). `oxrtc auth check` (`apps/oxrtc/src/cli_auth_check.rs`)
runs one request through the engine built from a file. Fuzz targets: `auth_cidr`,
`auth_pattern`, `auth_config`.

The listener kit (F20P3, `crates/auth/src/testkit.rs`, feature `testkit`,
never in a build of the server) is what a protocol's tests are held to: a
fixture `auth:` section, ten ways of asking (seven principals and three ways of
being nobody), a decision table written by hand over ten targets, the `Probe`
trait (one attempt on the protocol's own wire) and `run`, which lists every
attempt that does not give the table's outcome. The `jwt` and `http` principals
are in the table and are skipped until the method chain checks them.

`jwt/` (F20X2, D155) is the `jwt` method's verification half: `token.rs` splits a compact JWS under its size bounds,
`alg.rs` names the algorithms and the key family each needs, `key.rs` builds keys (PEM through `pem.rs` and `der.rs`, a
JWK's numbers, a shared secret) and never lets one change family, `verify.rs` is the signature check by aws-lc-rs,
`claims.rs` reads the payload (through `json.rs`, a reader that refuses a repeated key) into an `Identity`, and `mod.rs`'s
`Verifier` runs them in that order with a bounded memory of verified tokens. It reads no clock and opens no socket: the
caller passes `now` and the keys.
`jwt/jwks.rs`, `jwt/keyset.rs` and `jwt/discovery.rs` with `transport.rs` (F20X3, D216) give it keys from a JWKS: `jwks::parse` reads a document (128 KiB, 64 keys, strict JSON, a key skipped with a reason that never quotes it: encryption, no `verify`, private members, another family's `alg`, a short RSA key, an `oct` from an open source), `KeySet` fetches it through the `HttpTransport` trait (the binary implements it with F20X1's one-shot client; this crate opens no socket) at first use, every `refresh_s`, at once on a token its keys cannot verify but at most every `refresh_min_s`, keeps stale keys to `max_stale_s`, backs off 1 s to 60 s after a failure (503, not 401), reads a `jwks_file` by its length and time, and follows `issuer_discovery` to a `jwks_uri` on the issuer's own origin; `state()` is what `GET /api/auth` shows (no key material) and `refresh_now()` is `POST /api/auth/jwks/refresh`.

`http_backend.rs` (F20X4) is the `http` method: an `Authorizer` that posts MediaMTX's ten keys (`http_payload.rs`, built as MediaMTX builds them) through `HttpTransport::post_json` and reads the answer (`http_reply.rs`: a 2xx allows, an unreadable or past `expireAt` refuses, 5xx and network errors are 503). `http_config.rs` reads `auth.http`; `http_cache.rs` reuses answers only when a cache time is set (keyed by an HMAC of the whole question but the session id); at most `max_in_flight` questions are in flight and 64 more wait. The grant covers the one action, stream and protocol that were asked and ends at `expireAt`. `crates/http-client` gained `HttpCaller::fetch` (the whole body up to a limit, with `ETag` and `Location`) for it and for the JWKS.

`crates/rtsp-tunnel` (`oxrtc-rtsp-tunnel`, F13T1, D82) is a seventh: RTSP carried
over WebSocket and over HTTP (the QuickTime tunnel), as state machines on bytes
with no socket, no clock and no dependency on the core, for the RTSP client and
the RTSP server both ("RTSP tunnels" below). The client reads through it
(`rtsp-client/src/tunnel.rs`, F13T2); the server does not yet (F13T3). Its two
`pump` modules (feature `io`) are the only part that meets a connection.

`crates/flv` (`oxrtc-flv`, F10, FMT1 and FMT2) is an eighth: FLV, the format
RTMP messages and HTTP-FLV bodies both carry, with no I/O, on the core and on
`crates/codec` (the MP3 frame header). The RTMP crate and the API use it, so
that one place knows the format ("FLV and RTMP" below).

`crates/onvif` (`oxrtc-onvif`, F18 OVA1, D97) is a ninth: a sans-I/O ONVIF
codec (XML, SOAP, faults, WS-Security `UsernameToken` with its nonce cache
and the device's clock; the typed Device, Media and Media2 messages of OVA3, each a unit struct implementing `op::Operation` in four directions, over one profile model, with `uri` for the address surgery; the Imaging, PTZ and Events messages of OVA5 (D257): `ptz` with `ptz_presets`, `ptz_nodes` and `ptz_types`, `imaging` with `imaging_settings`, `events` with `notification`, `topic_set` and `wsn`, `topics` (what a topic means) and `duration` (the one `xs:duration` reader, the client crate included); the WS-Discovery messages landed in OVA4: `wsd` (`Datagram`, six messages, both dialects), `wsd_device` (`DiscoveredDevice`), `scope` (ONVIF scopes) and `match_rules` (the `MatchBy` rules and type matching), the bounded tree keeping each element's own `xmlns` declarations (`tree::resolve_qname`)), with no dependency on the core, like `crates/mp4`. It is the one
shared helper this gap adds: `crates/onvif-client` (the camera-facing
`onvif://` source and the API's ONVIF routes), `crates/onvif-server` (oxrtc's
own ONVIF device) and `crates/wsd` (WS-Discovery's sockets) each depend on it
and never on one another, as the protocol crates depend on `crates/mpegts`
and `crates/audio` ("ONVIF" below, once the gap's other streams land; D97 is
pending the owner's answer to whether a further helper crate should share
code between protocols this way at all, question 1 of the plan).
`crates/recstore` (`oxrtc-recstore`, F19 S1, D88) is a helper crate: the on-disk
contract of a recording and the store over it, with no network, no write and
no dependency on the core. `PathTemplate` reads MediaMTX's `record.path` (`%path %Y %m %d %H %M
%S %f %z %s`, its rules and bounds), encodes and decodes a segment's path,
and escapes a stream name only where the target platform's file system
would read the part of the path it makes as something else (`.`, `..`, a
trailing dot, a device name, two names one case apart); `Mtxi` reads and
writes MediaMTX's `moov/udta/mtxi` box; `walk()` looks through a recording
tree within bounds, never following a link below the root. F19 W2's `FileSink`
writes the segments this crate names. `Store` (F19S3, D248) is the reading side:
the segments under the templates, their headers read through a `Probe` (the
fMP4 one, `Mp4Probe`, is in `oxrtc-mp4`, which depends on this crate and not
the other way) - at most 100 000 kept, by path, size and time, 8 files read at
once -, what each stream weighs (kept up to date by `opened`, `closed` and
`removed`, the recorder's calls), a rate-limited `warm_up`, and the spans of a
list (`concatenate`, `clamp`: MediaMTX 1.21.3's own rules, measured). Its calls
block: an asynchronous caller makes them from a blocking thread.

`crates/playback` (`oxrtc-playback`, F19P1, P2) is the other end of the same
tree: what a playback request asks and what answers it, with no HTTP type, no
socket and no file. `query` reads the query of `list` and `get` as MediaMTX
1.21.3 reads it (its words for each refusal), `WallTime` and `duration` read
RFC 3339 and Go durations, `answer` and `answer_streams` write the bodies (the
`/list` array byte for byte, and the control API v3 shapes of
`GET /api/recordings` and `/segments` with oxrtc's fields beside them), and
the `Catalog` trait is what the store (F19S3) implements: `knows`, `list`,
`get`, `streams` and `segments`. `crates/api/src/recordings/` serves the routes
over a catalog, `playback_server.rs` the same two routes on `playback.listen`.

`crates/record` (`oxrtc-record`, F19W1) is a feature crate, not a protocol: it
reads the core's streams as any consumer does, writes with `oxrtc-mp4` or
`oxrtc-mpegts`, and
has no socket and no protocol knowledge ("Recording" below). Since F19W2 it
names and writes files through `oxrtc-recstore` (`file.rs`: `FileSinks`, one
`FileSink` per recorder; `splice.rs`: the `udta/mtxi` box put into `moov`;
`events.rs`: `RecordEvent` on a broadcast bounded to 256, the oldest dropped).
`muxer.rs` is the one place that knows the container (F19W3, D249): `Muxer` is
`oxrtc-mp4`'s writer (one per segment) or `oxrtc-mpegts`'s `StreamMux` (one per
run, its packets gathered into parts), so the segmenter, the recorder and the
file sink are the same for both.
`apps/oxrtc/src/record.rs` builds the manager when `record.enabled` and
`App::shutdown` closes the open segments (durations written) before the hub
stops.

`crates/rest` (`oxrtc-rest`, F28 cld1, D89) is the third helper crate (beside
`crates/net` and `crates/depacketize`) and the one the cloud vendors share: the
bounded HTTPS client their REST calls go through (`GET`/`POST`/`PUT` with a
JSON, form or raw body, `PATCH`, `DELETE`, `OPTIONS` and any method; certificate verification on unless the
client is built with the `TlsMode` of a pin or `#insecure` (WHEP's, F29 WH2, D174; a vendor's never is); one deadline over
the head and the whole body; a 1 MiB body cap; a per-client limit on requests in
flight; same-origin redirects keep `Authorization` and cookies, another origin
gets neither, or a `RedirectPolicy` that stays on the same host; a jar of 64 cookies of 4 KiB scoped by host, path and `Secure`). The WHEP source of `crates/webrtc` is its second user.
It depends on `crates/net` and on no protocol crate, so a vendor crate that
uses it still depends on the core and the helpers alone. Its counterpart in the
core is `token_store.rs` (the `TokenStore` trait: a vendor's rotated token,
by namespace and key, no I/O); the binary's implementation is
`crates/api/src/token_store.rs` (`FileTokenStore`, written through the
configuration file's own patch code when `api.allow_config_write` allows). No
vendor crate uses either yet (cld2 and cld5 are the first).

The core also holds the census of long-lived tasks (`tasks.rs`: `spawn_named`, `track`, `census`, the runtime's
numbers; 4,096 listed at most), the panic counter (`panics.rs`: a hook that counts and remembers where, never what)
and the list of FFmpeg processes (`children.rs`, filled by `oxrtc-ffmpeg`'s one start point), which
`GET /api/stack` (`crates/api/src/stack.rs`) and `GET /api/v1/diagnostics` (`crates/api/src/diagnostics/`: `zip.rs`,
`mask.rs`, `sections.rs`; F21D4, D221) read.

`crates/diag` (`oxrtc-diag`, F21D1, D108, F21D2, D152, F21D3, D170) is the span
profiler, the optional native sampler and the pprof encoders: a `tracing` layer, a bounded table, three renderers and the
heap profile's encoder (`heap.rs`: owner chains and the bytes each holds, over
the protobuf half in `proto.rs` that the span profile shares), with no socket
and no `unsafe`. The routes that serve it are `crates/api/src/debug_routes.rs`. It depends on the core and on `tracing-subscriber`
only; the span sites (`prof_span!`) live in the core and the protocol crates,
which depend on `tracing` alone, never on `oxrtc-diag` ("Profiling" below).

`crates/metrics` (`oxrtc-metrics`, F21O2, D121 and D122) writes `/metrics`:
families and series under a cap, Prometheus text 0.0.4 and OpenMetrics 1.0.0,
MediaMTX 1.21.3's families name for name, the `type=` and per-session filters,
and the cache that lets concurrent scrapes share one render. It depends on no
other crate of oxrtc (the observatory's `MetricSink` and `SessionRecord` of
F21O1 reach it through the binary's adapter, F21O3), on `tokio`'s `sync` only
and on `flate2` with its pure-Rust backend; no socket, no `unsafe` ("Metrics
exposition" below).

`crates/tplink` (`oxrtc-tplink`, F28 tpl1) is a ninth: the Tapo and Vigi
session layer (Digest, the Key-Exchange header's AES-128-CBC key and IV, a
bounded multipart-with-headers reader for the device's parts), on `oxrtc-core`
and `oxrtc-net` alone, no dependency on MPEG-TS or the ingest registry. It is
not yet an ingress crate: tpl2 registers `tapo://` and `vigi://` as
`SourceFactory`s over an incremental MPEG-TS demuxer (C-TS) and wires it into
the shape above ("Tapo and Vigi" below).

`crates/codec` (`oxrtc-codec`, F30 CDC1, D114) is a helper crate, beside `crates/net`,
`crates/depacketize` and `crates/rest`: the bitstream parsers of the codecs, pure
functions over bytes. It depends on `oxrtc-core` and `bytes` only, does no I/O, and
holds one module per codec (`vp8`, `vp9`, `av1`, `mpeg4v`, `mpeg12v`, `mpa`, `ac3`,
`latm`, `klv`, `flac`), each empty until the step of F30 that owns it fills it (WEB2, AUD5;
MPG2 has filled `mpeg4v`, `mpeg12v`, `mpa`, `ac3`, `latm` and `klv`, D133, with `startcode` as the
one scanner of the two video parsers), so that the three codec streams add files to the crate and never
lines to a shared one. Its rules are the workspace's, stated in its crate doc: total
(no panic on any bytes), bounded (every loop), honest (`None` or an error for what
it does not understand). `fuzzing.rs` is the harness of the `codec_params` fuzz
target: any bytes through the constructors of `CodecParams` and `Codec::parse`.
`fuzzing_mpeg.rs` is the harness of `codec_mpeg_headers`: every MPEG parser on arbitrary bytes (D133).
The parsers are checked against `ffprobe` on the MPG1 fixtures (`crates/codec/tests/mpeg_oracle.rs`).
WEB2 (D153) filled `vp8`, `vp9` (with `vp9/superframe.rs`, `level.rs`, `tracker.rs`) and `av1` (with `av1/obu.rs`,
`sequence.rs`, `frame.rs`, `config.rs`), plus `vpcc` (the `vpcC` box, written and read) and `webvideo` (their error type
and subsampling names): frame tags and key frames, VP9 uncompressed headers, superframes and the level estimate, AV1 OBUs,
sequence headers and temporal units, `av1C` and the RFC 6381 strings. `fuzzing_web.rs` is the harness of
`codec_web_video`; the parsers are checked against `ffprobe` and `trace_headers` on the WEB2 clips
(`crates/codec/tests/web_video_oracle.rs`, made by `bench/web_video/fixtures.py`).

**The codec seams (F30 CDC2, D154).** Every place that decides per codec is a table or a registry, one file per
codec family, so that the codec streams add files and a registration line and never an arm of a shared match: the RTSP
client's `codec_table.rs` (rtpmap name and static payload type to codec), `crates/depacketize/src/own.rs` (the `FrameRtp`
trait and its `REGISTRY`: `own/vp8.rs`, `own/vp9.rs` and `own/av1.rs` since F30 WEB3 (D193) and the MPEG families of MPG3 (D195: `own/{mpeg4v,mpeg12v,mpa,ac3,latm}.rs`, with `picture.rs` for the picture loss rule, `clock.rs` for the dates and `fmtp.rs`), with `own/run.rs` for the rule they share, a gap
in a picture; asked once retina has no depacketizer; the `max_frame` cap and the loss accounting stay in
`TrackDepacketizer`), `crates/rtsp-server/src/packetize/` (the `Payloader` trait, `Family` rows: `h26x`, `aac`, `samples`,
`opus`, `jpeg`, and since F30 MPG4 (D251) `mpeg4v`, `mpeg12v`, `mpa`, `ac3`, whose frames are checked with `oxrtc-codec` first, with what `sdp.rs` reads for `a=fmtp`, the static payload type and `ANNOUNCE`: the text first goes through `oxrtc_depacketize::sdp_repair`, the one list of what real SDPs get wrong, shared with the camera client, D233), `crates/webrtc/src/codecs/` (the
one table between oxrtc's codecs and str0m's: payload chooser, offer reader, answer configuration, WHEP client, microphone),
`crates/mp4/src/entries/` (sample entries), `crates/mpegts/src/es/` (the `Elementary` trait and its four families),
`crates/api/src/codecs.rs` (go2rtc's SDP name, MediaMTX's label and the MSE `codecs=` families) and
`crates/ffmpeg/src/native/table.rs` (the native sound transcode). Each crate exports `carries(Codec) -> oxrtc_core::Carry`
(`crates/core/src/carry.rs`) built from a carried table and an unsupported table with a reason; one test per crate runs
`assert_every_codec_listed` over `Codec::ALL`, so a codec added to the vocabulary fails every crate that has not listed it,
by name. `docs/CODECS.md` (CDC3, D190) is held to those functions by `apps/oxrtc/tests/docs_codecs.rs`: the same trait of answers
per column, plus three more that the matrix needed (`oxrtc_mpegts::reads` for what `TsSource` turns into tracks,
`oxrtc_rtsp_server::accepts_publish` and `oxrtc_webrtc::peer_accepts` for what a publisher or a peer may send), and
`crates/api/src/outputs.rs` (`serves(Output, Codec)`), where the lists `stream.mp4`, MSE, HLS and `stream.ts` ask a stream for
are kept once (they were written in the route and ended up different). `crates/api/src/ffname.rs` is the name `/api/streams`
gives a track (`codec_name`: FFmpeg's, as go2rtc's JSON writes it).

`crates/slate` (`oxrtc-slate`, F24 G1, D135) is a helper crate for always-available streams, on the
core, `oxrtc-audio` and `oxrtc-mp4` only (no network, no FFmpeg): `template.rs` (the slate's text, `%name %since
%elapsed %time %cause`, bounded to 256 bytes), `font.rs` (an original 7 x 9 bitmap font), `canvas.rs` (a bounded
4:2:0 BT.709 picture, the text laid out centred in up to 4 lines) and `audio.rs` (silence of every sound codec a slate
carries: G.711, L8, L16, L24, G.722, Opus, AAC-LC, MPEG audio layers II and III, one shared frame per track at the codec's natural cadence). The
`h264/` (F24 G2, D171) is the H.264 slate: `sps.rs` reads the camera's SPS, `params.rs` writes the slate's own SPS and PPS at
its profile, level and size, `picture.rs` writes the IDR picture and the skipped P picture, `dc.rs` the macroblock of flat quadrants (Intra16x16 DC, exact at QP 16: the background and the text `layout.rs` puts on the 8-pixel grid; other macroblocks are `I_PCM`), `cavlc.rs` its few codes,
`update.rs` writes the P picture that changes the text (the macroblocks that differ, the rest skipped), and `run.rs` is the `GapRun` (`H264Slate`: pictures at the stream's rate, a keyframe each group carrying the text of its moment, the `%elapsed` line and a new cause as small P pictures, pts from the picture count; D212); `text.rs` is what a slate says
for each cause (and the clock line). The JPEG and file generators and the maker follow in the same crate (F24 G4 onward).

`crates/hooks` (`oxrtc-hooks`, F23 HKA1) is a helper crate, beside `crates/net`: the
web hooks (`docs/HOOKS.md`). The binary and the API depend on it, no protocol crate does.
Today it holds the vocabulary the rest of F23 codes against: `kind.rs` (`EventKind`, the
catalogue, defined once by a macro so the names and `ALL` cannot drift; a name is never
renamed, only added), `event.rs` (`HookEvent`, the envelope, and `EventFactory`, which owns
the process's `seq` and `boot_id`, makes 32-hex ids from the operating system's random
source and caps `data` at 16 KiB, flagging the truncation), `rfc3339.rs` (the timestamps,
no date crate) and `mediamtx.rs` (MediaMTX 1.21.3's thirteen hooks, their variables and
type strings mapped onto the catalogue). A test holds `docs/HOOKS.md`'s Events table to
`EventKind::ALL` and to `mediamtx.rs`. No I/O, no command is ever run. F23 HKA2 adds the
configuration side: `select.rs` (`StreamSelector` over the paths programme's `PathPattern`,
so a `~expression` is the same linear-time regular expression as everywhere, 256 bytes and
64 entries at most; `EventSelector` over the catalogue, a name no event can match is
refused), `template.rs` (a template parsed once into segments, in a url, header, json,
form or text context, with the filters `raw`, `json` and `url` and MediaMTX's `$MTX_*`
spellings; unknown names are listed in the error), `render.rs` (the values a template
reads), `url.rs` (`HookUrl`, displayed as scheme, host and port only: the URL is a secret;
`UrlTemplate`), `secret.rs` (`whsec_` base64 or raw text), `config.rs` (`Endpoint`, every
limit of a rule checked at load, every error naming a key and never a value), `sugar.rs`
(the per-stream `on_*` keys compiled into rules) and `section.rs` (`HooksConfig`, the
section as a whole: environment variables read at load, the self-delivery check). F23 HKA3
adds the delivery engine (D231): `queue.rs` (one bounded queue per endpoint, the order of a
stream kept across a retry, expiry and `drop_oldest`/`drop_new`), `guard.rs` (the token bucket
and the circuit breaker), `retry.rs` (what an answer means, the jittered backoff, `Retry-After`
as seconds or a date), `sign.rs` (Standard Webhooks, HMAC-SHA256 through aws-lc-rs, already
linked through rustls), `deliver.rs` (the request an endpoint's rule makes of an event or a
batch), `scrub.rs` (what of a receiver's answer may be kept), `stats.rs` (counters by outcome
and by drop reason, a ring of 200 deliveries), `watch.rs` (the events the engine makes itself:
keepalive, unwatched, source failed and recovered, on the caller's clock), `transport.rs` (the
`Transport` trait and `CallerTransport`, one `HttpCaller` per endpoint), `engine.rs` and
`worker.rs` (`Engine::emit` takes a few short locks and wakes a task, it never waits for a
receiver; one task per endpoint). The core's emission waits for F21O1's bus (no second bus is
built); `Engine::emit` is what the binary's adapters call (HKA4). `crates/http-client` gains
`oneshot.rs`: `HttpCaller`, one request with a body and the start of its answer, with no
redirect, no credential, a deadline over the whole call, an answer read up to 64 KiB, a pool
of 4 kept connections per origin and errors that never quote the address. F23 HKB3
adds `translate.rs` (MediaMTX's `curl`/`wget` command lines as endpoints, D263) over
`split.rs` (`shellquote.Split` and `os.Expand`, no process), `curl_line.rs` (the options
carried over or refused) and `curl_args.rs` (one argument with its variables).

`crates/logsink` (`oxrtc-logsink`, F22LG1) is a tenth: the log's pure pieces, with
no oxrtc crate and no tokio in its graph (`std` and `tracing-core`'s `Level`
only): the bounded one-line builder every sink shares (`line`: a control
character becomes a space, a message is cut at 2 KiB, a value at 256 bytes,
sixteen fields at most), the bounded, lossy queue to a writer thread
(`queue`; one per sink, F22LG3), the `Sink` a queue writes to with its reopen and its own notices (`sink`), the file with built-in rotation (`file`, `rotation`: the pure plan of renames), the four layouts of a line (`format`: `text`, `color`, `json` and
`jsonl`, every piece of an event handed to the caller's scrubber first, so no
sink shows a credential another hides; F22LG2) and the time they show
(`time`: an instant and its zone's offset as `HH:MM:SS.mmm`, an epoch number
or RFC 3339, by calendar arithmetic with no time library; its `fuzzing`
module holds the harness of the `log_line` target and an independent reader
of the JSON layouts). The binary's `apps/oxrtc/src/logging/` is the rest: `modules.rs`
is THE module table (the names `log.<module>` takes, and the targets each
one owns: `oxrtc_api::hls` is `hls`, `oxrtc_api::mp4` and `fmp4` are `mp4`,
`oxrtc_api::mjpeg` is `mjpeg`, the rest of `oxrtc_api` is `api`; a test fails
when a workspace crate that depends on `tracing` has no module), `filter.rs`
holds the levels and the one tracing layer that applies them to every sink at
once (so the console, the file and the `GET /api/log` ring see what passes and
nothing else), swapped whole through a reload handle by `LogHandle::apply` while
the server runs, `layer.rs` reads an event into a line in the layout in force, and `style.rs` holds that layout and the time (`log.format`, `log.time`: one atomic every event reads, set by `LogApplier::apply` with the levels, colour decided from the terminal, `NO_COLOR` and, on Windows, `WT_SESSION` or `TERM`). `sinks.rs` holds the sinks in force (`log.output`, `log.destinations`, `log.file*`: F22LG3): each destination has a queue and a writer thread of its own (`writer.rs`), an event is written to every queue by the `Fanout` the formatter writes through, a reload keeps the sink of a destination that did not change, opens the new ones before it changes anything (a file that cannot be opened is a failed prepare) and drops the old ones on a thread of their own; `SIGUSR1` asks every sink to reopen its file (`main.rs`).

## The core (`crates/core`)

- **Vocabulary** (`media.rs`, `codec_params.rs`, `codec_params_check.rs`, F30 CDC1,
  D114): `MediaKind` (video, audio and, for the code that asks for it, `Data`:
  `MediaKind::ALL` is video and audio, `MediaKind::WITH_DATA` the three), `Codec`
  (every codec oxrtc names, 25 of them: the eight it carries, VP8, VP9, AV1, MPEG-4
  Part 2, MPEG-1/2 video, G.722, G.726, MPEG audio, AC-3, E-AC-3, FLAC, L8, L24, KLV
  and the three pass-through names), `CodecParams` (one variant per codec that needs
  out-of-band facts, built by constructors that refuse nonsense and rechecked by
  `validate`), `TrackInfo` (with `validate` and `sample_rate`) and the clock
  contract (`Codec::clock_rule`: video and KLV at 90 kHz, Opus 48 kHz, G.722 and
  G.726 8 kHz with G.722's sound at 16 kHz, MPEG audio 90 kHz with its sample rate
  in the params, the rest at their sample rate). Naming a codec carries nothing: a
  crate that does not carry one answers "unsupported" with a reason that names
  the step which will.

- **Gap filler** (`gap.rs`, F24A1): the contract of a slate for a stream whose source is away, and nothing
  else - no I/O, no codec knowledge beyond `TrackInfo`. `GapMaker` (`supports(codec)`, `open(&GapRequest)`)
  is what the application hands the hub, once, with `Hub::set_gap_maker` (`apps/oxrtc/src/gap.rs`, F24P2: the H.264 slate and the silences as one run; `Hub::set_gap_resolver` is the section's answer for a stream nobody `set_gap`-ed, and `keep_holds` reads the `hold` streams as `preload:` does) (as `set_h264_transcode`: the
  core knows no encoder); it opens a `GapRun` (`tracks`, `poll(elapsed, out)`, `next_due`, `update`) that
  produces `GapFrame`s in each track's own clock. `GapConfig` is one stream's `always_available` section
  (defaults: 500 ms after, 2000 ms connect, 1000 ms minimum slate, 1280x720, `#202020` on `#e0e0e0`, 64
  generators at once) with `check()` holding every bound (text 256 bytes, picture 16x16 to 8192x4320, 1 to 30
  fps, file 64 MiB, image 16 MiB, `file` and `tracks` exclusive); `GapCause` is why the slot is away
  (`connecting`, `away`, `refused`, `failed`, `forced`). `NoGapMaker` makes nothing. A hub with no maker
  behaves as before.
  In the channel (`channel_gap.rs`, D130) `gap_begin(tracks)`, `gap_publish(frame)` and `gap_end()` make the
  slate a second producer of the same channel: its frames go through the same queues, cached group and timelines
  but never move `last_frame`, the cadence, the picture rate, `frames`, `bytes` or `rejected`; `Channel::reset`
  keeps a running slate; the driver's `set_tracks` is held and its sound kept (4 MiB, 2 s), and its first video
  keyframe (first frame without video; first frame with `Item::Discontinuity` after 3 s) ends the slate and tells
  the source's tracks. A minimum length (`gap_begin_for(tracks, min)`,
  `GapConfig::min_slate`) holds a source that comes back sooner: its first keyframe and what follows are kept (the
  same 4 MiB and 2 s) and the first frame after the minimum, or the slate's controller at that instant
  (`gap_release`), makes the cutover from the held keyframe on.
  The slot's side is `slot_gap.rs` and `slot_gap_control.rs` (F24A2, D159). `Hub::set_gap(stream, Some(config))`
  gives a stream its `GapConfig` (checked; the same one again changes nothing; `None` takes it away; 4096 streams
  at most); the hub keeps the configurations, the maker and the count of generators running (`GapHub`, one
  per hub; `Hub::gaps_running`). A slot made by the hub knows its stream's name (`GapLink`); the first demand on it
  starts one task (`control`) that lives while demand lasts and is cancelled at the last release, with no grace.
  The task reads the supervisor's facts (the failure count, the state, `last_frame`, the last run's last delivery
  kept past the channel's reset, the cause of the last error, `Slot::set_present` for a passive source,
  `Slot::set_forced`) and decides with the pure function `decide`: away at once when forced or when the source
  stopped for a reason retrying cannot fix; `after` (500 ms) from the first failure since it last delivered; `connect`
  (2000 ms) from the demand when it never delivered (`after` when it was known to be failing as the demand began);
  `quiet` without a frame while it lives (default: the larger of 2 s and four times its longest gap, at most its
  stall timeout). The cause is the last error's (`Auth` is `refused`, `Unsupported` and `Declined` are `failed`, else
  `away`; `connecting` before any delivery) and a change is passed to the generator (`GapRun::update`). The shape
  is the stream's configured tracks, else what the source declares, else the last list it announced in this
  process (`Channel::last_shape`, never from a slate), else H.264 alone; a video codec the maker cannot make becomes
  `codec` or H.264, a sound it cannot make is dropped. The task publishes what the generator has due (1,024 frames
  a poll at most, 5 ms to 1 s between polls) and stops it when the channel cut over, when the stream lost its
  configuration; `always_available.max_active` generators run at once over
  the hub (beyond it: today's behaviour, said once, asked again each second). A slot with no tracks yet whose slate
  has a shape it is sure of (configured, or the source's last list) offers it, so a viewer is not made to wait for the
  probe deadline for a codec it already knows.
  The operator's maintenance slate (F24P3, D215; `gap_force.rs`): `Hub::force_gap(stream, Some(GapForce { text, lasts }))`
  gives a stream the cause `forced` on a healthy source, `None` lifts it, `Hub::forced_gap` reads it. The hub keeps
  it by stream name (`ForcedSet`, 4096 at most, text 256 bytes without a control character, `lasts` from 1 s to 24 h
  with a timer task aborted when the entry is replaced or lifted; `Hub::remove` forgets it), and a stream with no
  `always_available` entry is given the default `GapConfig` for as long as it is forced, the operator's text being
  its `forced` text. The controller reads it with its other facts, so it needs a reader to run, as any slate does;
  while it runs, the source's frames neither end it nor are kept (`Channel::gap_force`: they still count for the
  watchdog and the cadence, so a source that dies behind it is still restarted), and lifting hands the stream back at
  the source's next keyframe as from any slate (its text stays "maintenance" until then), at once when the source
  never spoke and is not away. A text sent while one runs is read when the next slate starts. `SourceSnapshot::gap`
  (`GapSnapshot`: active, cause, since, the slate's own frames, bytes and runs, the maintenance slate set) and
  `StreamSnapshot::{available, online}` (MediaMTX's two words: a slate makes a stream available, only a source that
  delivers makes it online) are the one definition the listings read.
  The switch is made invisible in both directions (F24A3, D169). The slate's frames are dated from its origin (the
  instant `gap_begin` ran: `received = origin + pts`, not the moment the generator was polled), so every track of a
  slate shares one origin and a sound and its picture start together; the channel keeps where each slate track got to
  (`Tail`: its latest time and the step between its last two frames) and at the cutover hands the timelines
  `Timelines::finish_after(end)`, `end` being the latest of those times plus one step (40 ms at least). The first
  anchor the source makes is moved to `end` when the wall clock would put it sooner, by at most 250 ms
  (`MAX_FINISH`: a slate of 4 pictures a second or more is finished whole, Motion JPEG at 1 a second is cut short),
  and the anchors of every other track move by the same amount, so a sound that arrived before the picture it goes
  with keeps its offset; one delay, used once, forgotten by the next restart. A source of another shape than the
  slate tells its consumers once (the track list itself: an RTSP reader goes on when kinds, codecs and rates are the
  same and ends otherwise, a WebRTC session `set_tracks`, MSE and MP4 write a new init segment, HLS and DASH a
  discontinuity) and the log says it once per change (`stream garden: tracks changed from the slate (h264 -> h265)`,
  `SlotGap::shape_change`: the same change at the next outage is not repeated); a source that returns with fewer
  kinds ends the sound as any new track list does. The slate's group is the channel's cached group while it runs, a
  consumer joining then starts at its keyframe at once, one joining after the cutover gets the live keyframe and none
  of the slate (the list change clears the group), and a consumer that falls behind loses slate frames as it loses
  live ones and resumes at the next slate keyframe. A source that returns and fails again within the cutover wait
  (`min_slate`) has its held frames dropped (`reset_beside_gap`) and the slate goes on.
  The file's section is `crates/api/src/config/always.rs` (F24P1; the value parsers are in `always_keys.rs`):
  `AlwaysSection` (the section's keys as defaults, one `AlwaysEntry` per `streams` selector, an entry's keys over
  them, `tracks`/`file`/`image` replaced as one unit), `AlwaysSection::load` (reads each named file once, size
  checked before the read, an error naming the key) and `LoadedAlways::gap_config(name)`, which gives a stream
  its `GapConfig`. The paths `file` and `image` are part of what `PATCH /api/config` may not change
  (`config_file.rs`, `read_paths`).

- **Hub**: named streams. `upsert` with identical sources is a no-op (viewers
  keep watching - go2rtc tears the stream down and cuts them); a different
  source list **replaces the list in place** (D67): the `Stream` (its
  consumers, its derived streams) is the same object, the new list is built
  first and swapped under the hub's write lock (`Stream::replace_sources`,
  the list is an `Arc<Vec<Source>>` a reader takes whole, never edited), a
  source of the old list that the new one also holds (same spec) is kept
  running with its channel and cached group of pictures, the others are shut
  down (`Slot::shutdown` cancels the slot's `retired` token, which the
  readers of its routes watch: they resolve their media again among the new
  sources and resume at the next keyframe), and a new slot inherits the
  timeline of the ones it replaces. Only `remove` closes a stream and ends its
  subscriptions with `Closed`.
- **Stream**: an ordered list of **slots**, one per source. A consumer's `Want`
  (video and/or audio, codec lists) is resolved per kind: the first slot that
  offers an accepted codec wins. An egress that reads which codecs its client
  takes (a WebRTC offer, an MSE codec list) makes its `Want` with
  `Want::preferred`, in the one order every egress shares
  (`oxrtc_core::PREFERENCE`: H.265, H.264, VP9, AV1, VP8, MPEG-4, MPEG-1/2; Opus, AAC, G.722, MPEG audio, AC-3, E-AC-3, FLAC, G.711, L24, L16, L8, G.726; a reader still gets only what its `Want` lists). Offers come from the running connection's
  tracks, else from the driver's `declared()` output, else the slot is probed.
  A `Want` has a third wish, `data` (`MediaKind::Data`: KLV, metadata), which is
  `Skip` in `Want::all()` and in every query that does not name `data`
  (`?data`, `?data=klv`), so an egress that does not ask for it never sees a
  data track. Selection, the subscription's track list (video, audio, data) and
  its reselection after a source swap carry the third kind; a slot offers `Yes`
  for it only when its running or declared tracks hold one. In the channel a data
  unit is a keyframe of its own, never part of the cached group of pictures nor of
  the group's byte count, and larger than `Limits::max_data_unit` (64 KiB) it is
  refused, counted (`Counters::data_refused`, and in `rejected`); in a consumer's
  queue it counts its bytes and its age like any frame, and is not held back
  by the picture's wait for a keyframe (D234).
  A slot that only declares, with another candidate after it, is started and
  passed over at its first failed attempt, as go2rtc falls through its sources
  (openIVR's de-duplicated sound transcode exits for audio it cannot
  de-duplicate; the plain transcode after it serves). A sole candidate keeps
  its chance until the deadline: a camera may refuse one connection and take
  the next. A source that reads this server (an `ffmpeg:` of a stream or of
  the relay URL: `SourceDriver::local`) does not: its failure is this
  server's own answer, which a retry repeats. Every wait shares one deadline,
  `probe_timeout` (8 s) from the subscribe call. A subscription that has no
  track at that deadline and a source still starting (none has failed) goes on
  waiting to `first_track_timeout` (28 s from the call), once: FFmpeg probing
  a camera that sends a picture a second takes 20 s, and go2rtc waits that out
  (D27). A source that fails an attempt is given up at once: a camera that
  refuses the connection is still answered at the probe deadline, one that does
  not answer at all when its connection attempt fails (15 s, 16 s measured on
  an unreachable camera) and at the latest at 28 s. Both are under the egress deadlines:
  WHEP's answer and RTSP's `DESCRIBE` wait 29 s, and openIVR gives a WHEP
  offer 30 s.
- **Alias** (`local.rs`, `select.rs`, D14): a `stream:<name>?<query>` source,
  and a loopback RTSP URL on our own port, which the RTSP factory turns into
  one. It has no driver, channel or supervisor. At selection it stands for
  the sources of the stream it names, the consumer's wish narrowed by its
  query (`?video` passes no sound), so the candidates of a media are a flat
  list - openIVR's `camera_N` sound is `camera_N_rec`'s transcode itself -
  and the consumer reads the upstream source's own channel, GOP cache and
  timeline: no copy, one backoff, one idle grace. The name is looked up at
  each selection (a stream named before it exists is read once it does). A
  subscription watches the streams its routes were resolved through, and
  the sources of those routes: a source stopped for good (it left its
  stream's list when `Hub::upsert` replaced the sources in place, D67; the choice
  again is `reselect.rs`: new sources that do not answer yet are waited for, a
  further replacement restarts it, and only sources that hold nothing the reader
  reads end it, D189) or a
  stream removed, and those routes are resolved again in the subscribed
  stream and reach what is there now (frames resume on a keyframe; a
  swapped-in source's clock goes on after what the source it replaces had
  reached, `Timelines::inherit`); one removed, or nothing
  serving there any more, the subscription ends with `Closed` when it reads
  nothing else, and otherwise goes on with its other media and asks for the
  lost ones again every `backoff_max` (a camera's picture is not ended with
  the stream that lent it its sound, which may come back). `Hub::upsert`
  refuses a stream through whose aliases one media would come back to it
  (`SpecError::Cycle`, checked under the write lock, each media followed
  apart with its wish narrowed by the queries on the way: `a`'s sound read
  from `b` and `b`'s picture from `a` is no cycle). Resolving one media
  enters a stream again only with another wish or from nearer the top, lists
  a source once per wish, and follows at most `MAX_ALIAS_DEPTH` (8) aliases
  in a row, `MAX_CANDIDATES` (64) candidates and `MAX_ALIAS_VISITS` (256)
  streams entered. A listing shows an alias as the source it reads there (`reads`),
  with the tracks it passes.
- **Slot**: demand counting and the supervisor. First demand starts the driver;
  last release stops it after `idle_grace` (5 s, `api.idle_grace_ms`), or
  `transcode_idle_grace` for a driver whose runs transcode
  (`SourceDriver::transcodes`: an FFmpeg that encodes, not one that only
  copies a camera; 0, `api.transcode_idle_grace_ms`, D36), and a source that fails with no
  demand left is not retried through that grace (the next demand starts it at
  once). A run that fails, ends, produces
  nothing for `connect_timeout` or nothing more for `stall_timeout` is
  restarted. A source that has shown its cadence is restarted sooner
  (`cadence.rs`, D34): the channel keeps the longest gap between two frames
  of a connection, across connections, and the watchdog cuts a source silent
  for four times that gap, at least `silence_floor` (10 s), at most its stall
  timeout, which also holds until 8 gaps spanning 10 s are seen
  (`SourceError::Silent`); a source that reads this server (`local()`) keeps
  its stall timeout, its silence being its input's. The delay before the next
  attempt is `retry.rs`'s: a source that dropped after a healthy run (one
  that delivered for `healthy_after`) is asked again every `quick_retry`
  (500 ms, jittered to 375 ms) for `quick_retry_for` (2 min) while each
  attempt fails in under `cheap_attempt` (2 s) and its driver's attempts are
  connections (`SourceDriver::cheap_attempts`: the RTSP and HTTP clients, not
  FFmpeg), so that a camera back from an outage is read within half a second
  of its return (R01, R02); a peer that answered and refused
  (`SourceError::Busy`: an RTSP status other than 401 and 404, an HTTP status
  other than 404) keeps the backoff. Otherwise: exponential backoff with ±25 % jitter, capped at
  `backoff_max` (5 s: a camera that comes back is retried within 5 s; 30 s
  cost 18 s of recording after a 60 s outage in the bench's R01); backoff
  resets after `healthy_after` of good media. Refused credentials have their
  own, slower one (`auth_backoff_initial` 30 s doubling to
  `auth_backoff_max` 10 min): a changed password retried every 5 s would lock
  the account of a camera that counts failed logins, for every client. A run
  its peer declined with a client error (`SourceError::Declined`: an HTTP or
  RTSP 4XX, read from FFmpeg's `Server returned 4...`) has a slower one too
  (`declined_backoff_initial` 5 s doubling to `declined_backoff_max` 60 s),
  but only while the source has delivered nothing since its demand began: the
  sound transcode of a webcam with no microphone is declined at every run for
  as long as a viewer asks for its sound, and at 5 s that was two FFmpeg runs
  per camera every 5 s. A source that delivered keeps the fast backoff. A
  source whose last attempt was declined and that is waiting out that backoff
  is passed over by a new consumer (`Slot::declined_and_waiting`): it would
  not be asked before the backoff ends, and RC2's webcam viewers waited up to
  the 8 s probe deadline for it (D36); a source that is idle again is tried
  once. FFmpeg's
  context addresses (`[rtsp @ 000001f97d146600]`) are left out of its error
  lines, so two runs of the same failure read the same and the retry warning
  is said only when the error changes and at attempts 2, 4, 8...
- **Channel**: one producer, many consumers. Each consumer has a **queue of
  its own** (`queue.rs`, D15) that carries track lists and frames in order,
  the frames shared by `Arc`. It is bounded by bytes (each item's payload
  plus `ITEM_OVERHEAD`, so tiny frames are bounded too) and by the age of
  its oldest item, by the consumer's class (`ConsumerTag::class`):
  `Limits::live_queue` (8 MiB, 2 s: WebRTC viewers, stills, preloads, and the
  RTSP readers that say `queue=live`; `webrtc.queue_*` bounds all of them) or `Limits::recorder_queue` (32 MiB, 10 s: RTSP
  readers, a segmenter or a sound transcode; `rtsp.queue_*`). An RTSP reader is a
  recorder unless its URL says `?queue=live` (D18: a detector that shows
  what it reads, and the `ffmpeg:` driver's own read of a stream for a
  `#video=` transcode with no `#audio=`; the class is listed as `queue`); a viewer's `User-Agent` and a reader's are kept, cleaned
  and bounded, in the consumer's tag (`ConsumerTag::user_agent`) and listed
  by `/api/streams`. The producer
  enforces the budget when it publishes: beyond it, the queue keeps what follows its latest keyframe if that fits (the
  consumer resumes at once, not at the camera's next keyframe up to 6 s
  away), else drops every frame (the latest track list is kept); a source
  without video loses its oldest frames. The consumer gets `Discontinuity`,
  its video resumes on a keyframe, the drop counts in its `dropped`, and it
  is logged (`consumer fell behind its queue budget`, a warning for a
  recorder, debug for a live consumer, at most once per 10 s per consumer
  with the count). The channel also keeps the **current GOP** (up to
  `gop_cache_bytes`, `api.gop_cache_mib`): a new subscriber receives it
  first, so it decodes at once, and a viewer's keyframe request is answered
  from it (below). A group that outgrows it is dropped from the cache until
  the next keyframe, and said once per source (a warning with the group's
  size and the bound; nothing else shows it). The hub's `Limits` come from
  the file (`apps/oxrtc/src/app.rs`, `hub_limits`): the streams' own in
  `api:` (D16), each queue budget in its egress's section, every key left
  out at its default.
- **Timeline** (`timeline.rs`, D12): every published frame's `pts` is put on
  one timeline per track before any consumer sees it, so every egress reads
  the same time. A source's own timestamps restart with each connection
  (retina counts from each session, a transcoder from 0); on the timeline each
  **run** of a source is anchored to the wall clock - its first frame of a
  track is placed at when it was received, counted from the hub's epoch, one
  time base for every source of the hub - and keeps the source's own steps
  within the run (a camera that delivers in bursts keeps its regular timing).
  A step back of more than 1 s, or forward of more than 10 s beyond the wall
  clock between two frames, is a restart inside the run, anchored again. No
  time is more than those 10 s ahead of its frame's arrival: a source whose
  clock runs fast in smaller steps is held there, and so is the lead a run
  ends with (a transcode through the cached GOP) when the next is anchored
  after it, which quick restarts would otherwise add up. An
  anchor never lands at or before the track's latest time while a consumer
  is attached, so a reader across a restart never goes back. A relay reads
  the frames of the stream it names, so it has that stream's time. The
  timelines outlive the source's connections and its track lists (a new list
  continues each kind, converted to its clock rate; an RTSP reader, described
  in the old rate, is ended instead and describes again).
- **Decode times** (`Frame::dts`, TSDMX4, D265): frames come in **decode
  order**; `pts` says when a picture is shown, `dts` (only when it differs:
  B-frames) when it is decoded, `Frame::decode_time()` whichever applies. The
  timeline places the *decode* time (`Timelines::place`) and keeps `pts` as far
  ahead of it as the source wrote (a decode time after the presentation time,
  or more than 10 s before it, is dropped), so the sound keeps its offset to
  the picture and no time used for order goes back. Everything that orders,
  paces or times frames uses `decode_time()`: the pump of the raw sources, the
  MP4, HLS, `stream.ts` and recording writers (`push_decoded`: composition
  offsets and DTS come out as the source wrote them), the recorder's
  interleaver, the WebRTC replay. Only what says when a picture is *shown*
  (RTP timestamps of the RTSP and WebRTC outputs) uses `pts`. A source that
  knows its decode times sets them: MPEG-TS (PES DTS), FLV and RTMP
  (composition time), HLS segments. RTP sources (RTSP, WebRTC) do not say
  them: their frames carry `pts` only.
- **Subscription**: merges one or two slots (e.g. video from the camera, Opus
  from a transcoder) into one event sequence. The first event is always
  `Tracks`; frames that arrive before every route is resolved are held
  (bounded) and released in order. A route whose source fails an attempt
  before delivering tracks is given up for that first list, so a camera
  without a microphone, whose sound transcode exits at once, still plays at
  once; the list goes out with what is resolved at the deadline otherwise.
  A subscription with nothing resolved ends with `SubEnd::NoTracks`: at the
  deadline, or at once when every route failed and reads this server (a
  preload of a sound that cannot exist answers 500 in milliseconds, and
  openIVR then holds the video). A given-up route keeps its source's demand,
  so a sound that fails for a moment can still join; a route whose source was
  DECLINED (`SourceError::Declined`, a 4XX) before it resolved is let go
  instead, before the first list and after it (checked every second while a
  route is unresolved), as go2rtc tries such a source once per consumer:
  kept, the sound transcode of a webcam with no microphone ran again every
  few seconds for as long as anyone watched it. A decline is said once per
  source at info until the source delivers, then at debug.

- **Parameter sets** (`bits.rs`, `h265.rs`, W7): the bit reader of a
  parameter set's RBSP (emulation prevention removed, every read checked), and
  an H.265 SPS's general profile, tier and level (`sps_profile_tier_level`),
  read once for the MP4 sample entries (`oxrtc-mp4`) and for the WebRTC
  answer's `profile-id`, `tier-flag` and `level-id` (`oxrtc-webrtc`); the
  `mp4_writer` fuzz target checks the two readings agree.
- **Recovery points** (`sei.rs`): whether an H.264 or H.265 SEI says a decoder
  can start there (a stream refreshed a stripe at a time has no IDR), one rule
  for the MPEG-TS access units (`oxrtc-mpegts`) and the bare byte streams
  (`oxrtc-rawfmt`).
- **The output memory budget** (`memory.rs`, `host_memory.rs`, D45): one
  `MemoryBudget` on the hub that every queue of an HTTP or WebSocket reader
  draws from (`ConsumerTag::pooled`), sized from what the host gives the
  process (the cgroup - the tightest of its own group and its parents, a group's
  use read as its working set, its inactive page cache left out - `/proc/meminfo`,
  or the application's reading of the physical memory), read again every 5 s
  by the application. A pooled queue's bound is the smaller of its class's and its share, never below its stream's
  last group of pictures (`Channel` counts them; a stream with no picture has
  none, so no floor); a push that would overfill
  the budget first makes the reader furthest behind skip to its next keyframe
  (`make_room`, no queue's lock held: the registry, then one queue at a time).
- **What a video reader decodes and what it gets instead** (`video_receiver.rs`,
  `h265_receiver.rs`, `video_fallback.rs`, `h264_transcode.rs`; D44, D57, D253):
  `VideoReceivers` holds the H.265 receivers of a WebRTC offer or an MSE codec
  list (`HevcReceiver`: profile space, profile, tier and level, the annex E
  string read by `from_codec_string`, fuzzed as `hevc_codec_string`) and the VP9
  and AV1 profiles it names (a level is no ceiling for those two).
  `video_fallback::subscribe` is the one subscription path the WebRTC egress,
  MSE, `stream.mp4`, `stream.ts` and HLS use: a camera's picture whose profile
  the reader does not take goes to the stream's next source without that codec,
  and a reader whose wish names no codec the camera sends
  (`video_fallback::TRANSCODED`: H.265, Motion JPEG, VP8, VP9, AV1, MPEG-4,
  MPEG-1/2) but takes H.264 gets the stream's transcode made on demand
  (`h264_transcode.rs`): the derived stream `h264`, its sound the stream's own
  (`stream:<name>?audio`, an alias) and its picture the source the application
  gives the hub (`Hub::set_h264_transcode`: `ffmpeg:<name>#video=h264`,
  `ffmpeg.video_fallback`), made knowing the camera's picture track (the binary
  reads its size, `oxrtc_mp4::picture_size` then `oxrtc_codec::picture::size`,
  and asks x264 one thread per 1920x1080 of it with `#threads=N`), the camera
  held by a subscription to that track until the transcode has its tracks. The
  application makes none for a codec the RTSP relay FFmpeg reads does not
  serve (`oxrtc_rtsp_server::carries`): such a reader, and one with the
  fallback off, gets what it got before. A source that never delivered a track
  is not asked a second time.
- **The gate of a source** (`gate.rs`, D129, F23 HKC1): `SourceGate`, set once on the
  hub (`Hub::set_gate`), is asked by a source's supervisor before each attempt of its
  driver (`before_start`, the state `waking` meanwhile, at most 60 s, cancelled with
  the demand) and told once the supervisor ended (`after_stop`); `policy(stream)`
  gives the stream's start timeout (what its readers wait for tracks) and
  `close_after` (the idle grace of its sources). No I/O here: the web-hook engine
  of `oxrtc-hooks` implements it.
- **A stream's demand told to the application** (`demand_events.rs`, D232, F23 HKC2):
  `DemandObserver`, set once on the hub (`Hub::set_demand_observer`), hears
  `demand(stream)` when the stream's consumers go from 0 to 1 (a reader or a
  preload; the sources of a stream count into one clock, made by the hub) and
  `undemand(stream, reason)` once they stayed at 0 for the stream's close-after
  time (the gate's `close_after`, else the sources' idle grace): `idle`; at once
  with `timeout` when a reader of a gated stream gave up waiting; `closed` when the
  stream is removed. A reader back inside the time cancels the `undemand` and
  announces nothing. The event is told before the gate is asked and the `undemand`
  before the source stops, as MediaMTX orders `runOnDemand` and `runOnUnDemand`.
  `oxrtc-hooks::demand::DemandEvents` turns both into `stream.demand` and
  `stream.undemand` on the engine.
- **JPEG pictures** (`jpeg.rs`, M5 F5, D46): what every Motion JPEG egress reads
  from a picture's markers (ITU-T T.81 annex B) - its size and whether it
  carries Huffman tables (`header`), the standard tables of annex K.3 written
  into one that has none (`with_huffman_tables`; the RTSP server's `huffman.rs`
  reads the same tables from here), whether a still is encoded again before it
  is served as a file (`wants_encoding_again`, go2rtc's `FixJPEG` rule), the
  shape a still is asked in (`Shape`, `Rotate`), and `Splitter`, which cuts
  FFmpeg's `-f mjpeg` byte stream into its pictures whatever the reads, a broken
  picture dropped and the next read, nothing held past its limit (fuzzed as
  `jpeg_split`, whose checks are `jpeg_invariants.rs`).
- **Derived streams** (`derived.rs`, `Hub::derived`, D46): a stream made from a
  stream by a source of its own, kept with it under a key (`mjpeg`:
  `ffmpeg:<stream>#video=mjpeg`, the Motion JPEG transcode of a stream with no
  JPEG source), the same one for every caller so that its readers share one
  source; an ordinary slot run on demand (started by its first reader, stopped
  after its idle grace by the last), out of the hub's list, closed with its
  stream (a removed stream ends its derived readers; a stream whose sources are replaced keeps its derived streams and their readers, D67), its source and readers
  shown in the stream's listing; four keys a stream at most. A derived
  stream may read the sound of its stream through an alias beside its own
  source (`Hub::derived_with`, the H.264 transcode), which the listing does
  not show twice.

Frames are access units; H.264/H.265 payloads are length-prefixed NAL units,
validated on publish. Timestamps are in the track's clock rate, on the
timeline above; `Frame::received` is when the frame entered oxrtc, kept
through relays.

### A source that is another source: `FactoryCtx::child` (contract C-CHILD, N-HASS HASIMP2)

A driver whose address is computed while it runs (a Home Assistant camera whose file holds an `rtsp:` URL, a vendor camera with a rotating token) builds
the driver of that address with `ctx.child(&spec)` and runs it with its own sink and its own cancellation token: the child's failure is the parent's
error, and a parent that is stopped (its token, or its run dropped) stops the child with it. The child is built by the same factory as any source, so every
check of that factory applies and a scheme with no factory (`exec:`, which the project does not have) cannot come out of a file. Bounds: three levels
(`MAX_CHILD_DEPTH`), a spec already being built above is a cycle, a `stream:` or any other alias is refused (the hub never runs one), a hub that is
gone is refused. Every message names `SourceSpec::redacted()`; the chain a context keeps is hashes, so `Debug` of it holds no address. A driver calls
`child` at each run to follow an address that changed. Test: `crates/core/tests/child.rs` (nine).

## Data path and copies

A camera frame is allocated once (by the depacketizer) as `Bytes` and shared by
`Arc` with every consumer, through every relay too: one channel and one GOP
cache per source, never one per relay (each consumer's queue holds pointers
to the same frames) (`a_relay_hands_on_the_upstream_frames_themselves`).
Egress packetizes per consumer (RTP for RTSP, str0m for WebRTC). There is no
decode in the pass-through path.

**Cameras over TLS** (`rtsps://`, D20): retina reads from a TCP socket of its
own and has no TLS, so `third_party/retina` is retina 0.4.22 with one hook,
`SessionOptions::connector`: the connection a session reads from is made by the
caller. `crates/rtsp-client/src/tls.rs` is that caller for an `rtsps` source:
it connects (`crates/net`, which the webcams' `https` shares: every address of
the name in turn, the families alternating), runs the rustls handshake within
four fifths of the source's stall timeout, and hands retina the secured
stream. retina asks the same connector for the fresh connections of a
background TEARDOWN, so no plain socket is ever opened to a camera named
`rtsps`. A certificate is not checked unless the source says `#verify`.

**Tunnels** (F13T2, D134): the same hook carries a source whose RTSP goes
through a WebSocket or an HTTP tunnel. `crates/rtsp-client/src/tunnel.rs` is the
connector: it dials the tunnel's host (over `tls.rs`'s connection for `rtsps+...`
and `wss`), asks for the tunnel with `oxrtc-rtsp-tunnel`'s codecs, answers a `401`
once from the URL's user information (Digest when offered, Basic else, never
before it is asked), refuses a redirect, and hands retina the end of a pipe that
`rtsp-tunnel`'s pumps feed. `target.rs` decides without any I/O which tunnel a
source asks for: the four schemes `rtsp+ws`, `rtsps+ws`, `rtsp+http`,
`rtsps+http` (the WebSocket on `/`, the HTTP tunnel on the URL's path), or
`rtsp://...#transport=ws://[user:pass@]host[:port]/path` (go2rtc's, the
subprotocol `binary`).

**What a source says of itself** (F13C1, D74): `SourceDriver::detail` returns a
`SourceDetail` (the peer's address, the protocol and transport in go2rtc's words,
media packet, loss, control packet and jitter counters), polled when a stream is listed and cut to a
bounded text; the core knows no protocol, `crates/api/src/info.rs` turns it into
go2rtc's `protocol` and `remote_addr` on a producer and oxrtc's `transport`,
`rtp_packets`, `rtp_lost`, `rtcp_packets` and `jitter_ms` on a source (`crates/rtsp-client/src/jitter.rs`: the RFC 3550 interarrival jitter of each set-up stream, the mean of them, over TCP as over UDP). `crates/rtsp-client/src/options.rs`
reads how a camera source is read (`#transport`, `#media`, `#backchannel`, `#any_port`; the
file's `rtsp.client.transport` is the default) without any I/O. A source read over UDP (F13C2, D140) sets up
its sockets from `rtsp.client.udp_ports`, asks the OS for `udp_read_buffer_kib` of buffer, sends the RTCP
receiver reports retina's `ReceiverReportPolicy::Always` writes (loss and jitter counted on arrival) and puts
each stream's packets in order in retina's patched UDP path (`third_party/retina/src/client/udp_reorder.rs`: a
bounded sans-io buffer; datagrams are checked for the server's address, the SSRC and the payload type first);
`Session::udp_stats()` feeds `SourceDetail::udp`, and the lost packets are said in the log at most once every 5 s. `#transport=auto` (F13C3, D144) is `crates/rtsp-client/src/auto.rs` (the connection: UDP first, the same SETUP again over TCP on a 461, a TCP session opened beside a silent UDP one after `udp_grace_ms` with the first to deliver kept, UDP given up after `udp_silence_ms`) and `transport.rs` (what a source remembers: TCP for a minute, doubling to an hour while UDP keeps failing, forgotten after a UDP session of 30 s; sans-io on tokio's clock); `SourceDetail::fallback` says why the connection is not on UDP.
It refuses what
is not done yet naming its step; `rtspx://` is TLS never checked (the same
connector as `rtsps`, port 554). retina's `Session::peer_addr` (the fifth patch of
`third_party/retina`) is where the driver learns the address it is connected to.

**Reconnecting to a camera** (D25, amended 2026-11-24): a new session waits for the TEARDOWN of the previous one (retina's `SessionGroup`): `SILENT_STALE_WAIT` (100 ms) while nothing is known of the camera, `MAX_STALE_WAIT` (1 s) once it has answered within a wait, and not at all once it has not (silent); a connection that fails after a wait shorter than the full one takes the full wait back (`crates/rtsp-client/src/stale.rs`).

**Webcams** (`crates/http-client`, D19) enter as Motion JPEG: a driver per
`http(s)://` source reads `multipart/x-mixed-replace` (or one JPEG per
request) and publishes each picture as a keyframe of a `Codec::Jpeg` video
track at 90 kHz, never decoded. A viewer cannot play it (no WebRTC codec
list names JPEG), so the stream a viewer opens lists an `ffmpeg:` transcode
after it, which reads the webcam back over the RTSP server like any reader:
the RTSP egress packetizes the JPEG as RTP/JPEG (RFC 2435: `jpeg.rs` reads
the markers of each picture for its size, chroma layout, quantization tables
and restart interval and cuts the scan at the payload budget; the tables go
in the first packet of every picture; a scan coded with Huffman tables of its
own is coded again with the standard ones by `recode.rs` on `huffman.rs`'s
tables (`oxrtc_core::jpeg`'s annex K tables), lossless and without decoding the picture). A picture RFC 2435 cannot describe
is dropped at that point, not earlier: `frame.jpeg` and the other consumers
still see it. A JPEG picture carries no frame rate, and few cameras write
one in their H.264 or H.265 parameter sets: the `DESCRIBE` of a video track
says its rate (`a=framerate`, from the channel's `PictureRate`,
`crates/core/src/picture_rate.rs`: the newest 15 gaps between the dates of
the video track's pictures - their timestamps in the track's own ticks, not
their arrival, so a burst is not a pace - told after three, so that one
pause is not one either). The grid the dates sit on comes first, whatever
the codec: the coarsest step every date is a whole number of from the
first, within a tenth of it, judged as FFmpeg's own guess judges it - a
camera that stamps 25 slots a second and fills one in three is said 25, a
webcam of 30 a second whose pictures come evenly is said 30 (the whole
number of pictures a second when the dates fit one), which is what that
guess read; dates only near their slots are believed from a full window of
fifteen gaps. With no grid, a coded track says its median gap, and a Motion
JPEG track dated as it arrives its rate, however fast (`rate_interval`: the
mean of the gaps that are no pause, at most four times the mean of the
others, said as a whole number of pictures a second within 2.5 % of one, and
nothing above 120 a second, pictures that arrived together; the owner, 2026-11-20,
D36: a 30-a-second webcam on an uneven minute, which FFmpeg's guess reads
nothing of, is said 30 where its median read 26 to 29). The relay's `ffmpeg:`
transcodes of a stream read by name read it with `-fpsprobesize 0` when
FFmpeg is 8.0 or later (the first to read `a=framerate`; `caps/` asks
`ffmpeg -version` once, with the six listings): FFmpeg's own guess read 20 pictures (20 s on a
webcam of one a second). Such a reader says what it is (`source=ffmpeg:` in
its query), and its `DESCRIBE` is held until the pace is known, 4 s at most
and never past its FFmpeg's own timeout less a second, the source's start
counted (`pace.rs`; the timeout is the source's `#timeout=`, else the
`ffmpeg.timeout` template, which the binary hands the server as
`RtspServerConfig::transcode_timeout`): its FFmpeg encodes at the rate that answer says, and with none
said x264 is told 90000 pictures a second - half the bits on the owner's
H.265 cameras (D36). For a Motion JPEG track that pace is its rate once a
connection of the source has shown a second of pictures (`RATE_SETTLE`,
`PictureRate::settled`): a webcam over HTTP hands its first pictures over at
half its rate while its connection opens (the owner's 30-a-second webcam:
15.4 a second from its first three gaps), and the first transcode of a webcam
nothing held was told that rate and coded twice the bits it was given (D36,
M4 fix round 2). An `https` connection that ends with no TLS `close_notify` ends the
data, as in Go (`eof.rs`): small cameras end a body with no length by closing
their socket.

Neither egress keeps a backlog of its own: each reads its subscription only
when it can send, so a consumer that cannot keep up leaves its frames in its
core queue, under its class's budget, and nowhere else. The RTSP connection
takes the next event only while its write queue (`outbox.rs`) holds less
than 1 MiB and has places left beyond the 8 kept for responses; the writer
wakes it after each write. A reader that pauses (a segmenter rotating its
file, a process descheduled) thus has its 10 s or 32 MiB, and the write
queue never drops a frame for its size. A WebRTC session reads nothing until
ICE and DTLS are connected: what comes meanwhile waits in the live queue
(the session's own queue of 512 frames is gone). One that takes longer than
2 s to connect finds its queue cut, often with no keyframe left in it (the
cached group it started from is not in the queue): it resumes from the
cached group of pictures (below) instead of waiting for the camera's next
keyframe, which on a stream it cold-started left it with nothing to show
(`a_session_that_connects_past_its_budget_resumes_from_the_cached_gop`).

Both egresses send the timeline as their RTP time (plus a random offset for
RTSP) and have no continuity logic of their own. The RTSP egress precedes each
track's first packet with an RTCP sender report dated by that frame's
`received` - a frame of the cached GOP by when it entered oxrtc, not by when
the reader got it - and derives every later report from that one along the
timeline, not from when the last packet left. A first frame the reader's queue
drops takes its report with it, and the next frame of that track goes after a
report of its own; a periodic report dropped with a frame goes with the next. WebRTC hands str0m the frame's
`received` as its wall clock, and str0m reports from the last frame written.

**oxrtc as an ONVIF device** (`crates/onvif-server`, GAP F18 stream C, `OVC1`
and `OVC3`, D199) is a sans-socket service core: `DeviceService::handle` takes
one `Request` (method, target, headers, body, peer, time) and returns one
`Response`, so the same code serves the API's `/onvif` routes and the own
listener (`onvif.listen`) and is fuzzed with no network. `auth.rs` decides
before any operation runs: the ONVIF `PRE_AUTH` operations answer anyone,
everything else needs one of WS-Security (`PasswordDigest`, or `PasswordText`
while `onvif.allow_password_text`), HTTP Digest (`digest.rs`, RFC 7616, MD5
and SHA-256) or Basic, and `limits.rs` counts failures by address (the /64 of
an IPv6 peer) and answers 429 once 10 fall in 60 s. The crate does not know
axum: `crates/api/src/onvif.rs` defines the `OnvifDevice` trait with its own
`OnvifRequest` and `OnvifResponse` (the API depends on no protocol crate),
registers `/onvif*` outside the API's credential middleware (the device has
its own credential, `onvif.username`/`password` else the API's) and serves the
own listener on the API's `serve_with_limits`; `apps/oxrtc/src/onvif_device.rs`
adapts the two and builds the device from the configuration. The Media
services (OVC2) are not written: `GetServices` lists the Device service only.

**ONVIF device control** (`crates/onvif-client`, GAP F18 stream B, `OVB1`,
in progress) is the SOAP over HTTP(S) transport to one camera's ONVIF
services: `SoapTransport` reuses one connection per device, sends one
envelope at a time (`http.rs`), and bounds a device the way a hostile peer
is bounded elsewhere in oxrtc rather than a well-behaved one that merely
failed - a connect is given `CONNECT_TIMEOUT` (5 s), a whole exchange
`TOTAL_TIMEOUT` (15 s: go2rtc's `pkg/onvif/client.go` sets its `http.Client`
timeout to `time.Second * 5000`, which lets a stalling device hold a source
for 83 minutes), an answer is read only up to `MAX_BODY_BYTES` (1 MiB), and
at most `MAX_IN_FLIGHT` (4) callers are admitted per device at a time, a
later one told the device is busy rather than queued without bound. Exactly
one redirect is ever followed: a same-host upgrade from `http` to `https`;
a redirect to another host, or a second redirect of any kind, is refused as
a hostile answer, not retried. `Reply` carries the status, the
`WWW-Authenticate` challenges and the body of an answer whatever its status
(`SoapTransport::send`; `post` is the thin wrapper that maps a status to a
`SourceError`). `httpauth.rs` is the HTTP layer of the authentication ladder:
`HttpAuth` answers a `401` with HTTP Digest (MD5, SHA-256) or Basic through
`http-auth` (Digest preferred when both are offered), keeps the answered
challenge so the next request carries its `Authorization` without a `401`
round trip, answers a stale nonce once from the new challenge, and turns a
challenge answered and refused again into `SourceError::Auth` after exactly
one retry; a `401` with no challenge, or with one nobody here speaks, is
handed back for the ladder's WS-Security step. `Credentials` prints
redacted. `xaddr.rs` is the host rule for the addresses a camera announces
(D107). The rest of the ladder (`GetSystemDateAndTime`, WS-Security
`PasswordDigest`, `PasswordText`) and service discovery
(`GetServices`/`GetCapabilities`) are not in this crate yet: they need the
typed SOAP and WS-Security messages of `OVA1`/`OVA2`/`OVA3`, not landed
(`docs/ROADMAP.md`, `OVB1`). `OVB2` adds the `onvif://` and `onvifs://` source on top of that: `spec.rs` reads go2rtc's spelling (`onvif://user:pass@host:port?subtype=<token or index>&snapshot`) plus `#profile=`, `#resolve=connect|once`, `#timeout=N`, `#verify` and `#insecure`; `uri.rs` turns the address the camera answers into the source to run (only `rtsp`, `rtsps`, `http` and `https`, the host the user wrote whatever host the camera named, the camera's own user information replaced by the user's, the fragments passed on as go2rtc passes them); `driver.rs` asks the camera at each run (`#resolve=once` keeps the first answer) and runs what `Delegate::build` returns, so the media path and the backoff are those of `rtsp://` and `http://`; `source.rs` holds the two seams, `Resolver` (what the camera is asked: the session of `OVB1`, not yet built) and `Delegate` (`apps/oxrtc/src/onvif.rs`, over the registry's RTSP and HTTP factories). The scheme is not registered in the binary until a `Resolver` exists. Like `http-client` and `rtsp-client`,
`OVB3` adds what the source does with the camera's answer. `choose.rs` picks the profile from the typed `Profile` of `oxrtc-onvif` (this crate now depends on it, a codec crate with no I/O): a token or an index names one profile, as go2rtc reads `subtype` (an index counts the camera's own list, a profile with no video is a refusal that says so), and `#profile=main|sub|best|lowest|h264|h265|mjpeg` gives a ranked list the resolver walks when a camera refuses `GetStreamUri` for one (`main` and `sub` put H.265 last, since a browser plays the others untranscoded; ties go by bitrate, then the camera's order; a size the camera did not give is never the smallest). `#token=` is always a token, whatever it looks like. `#profiles=all` is not a driver's: `choose::expand` turns it into one `#token=` source per video profile (32 at most) when the stream is added (`OVB4`'s `/api/onvif`). `uri.rs` applies the host policy (D200) to the answered address and `quirks.rs` holds what real cameras do with it (`Timeout` and `InvalidAfterConnect`, which make `#resolve=once` ask again when the camera says the address will not serve a second connection, and the Profile T audio-output hint that turns `#backchannel` on). The resolver itself, which `Resolved` is the answer of, is still `OVB1`/`OVB2`'s remainder.
this crate depends on `oxrtc-core` and `oxrtc-net` only, never on another
protocol crate, even where the connection glue duplicates a few lines of
theirs.

## WebRTC: the paths to a viewer

`crates/webrtc` answers each offer with every path it has, and str0m's ICE
picks one:

- **Host candidates** on one UDP socket shared by every session
  (`webrtc.listen`, every interface address plus `webrtc.candidates`). A
  datagram is routed to its session by its route (how it arrived - this
  socket, a relay, a TCP connection - and the peer's address); from a route
  no session knows, only a binding request is taken, handed to the session
  whose ICE user name fragment it names (`registry.rs`, a map), which
  learns the route if its `Rtc` accepts it. Anything else from an unknown
  route is dropped: a stranger's datagram is parsed once whatever the
  session count. A session keeps 8 routes: a STUN message it accepts on a
  route makes that route its newest, and past 8 it forgets the one its peer
  checked least recently, so the pair in use (consent-checked every few
  seconds) is never the one forgotten. A response to one of
  our own checks from a route not yet learned is dropped too: this server
  is always the controlled agent, so the nominated pair's route is learned
  from the peer's own check, and a triggered check answers the rest.
- **ICE-TCP passive candidates** (RFC 6544) at the same addresses, on a TCP
  listener at the UDP port: one connection per peer, frames of RFC 4571,
  claimed by the session whose `Rtc` takes its first frame.
- **A server-reflexive candidate** per `stun:` server of
  `webrtc.ice_servers`: the shared socket's address as that server sees it,
  asked through the shared socket at startup and every five minutes.
- **A relayed candidate** per `turn:` URL: one allocation each, shared by
  every session, on a UDP socket of its own or, for `?transport=tcp`, on one
  TCP connection of its own (the relayed side is UDP either way; D13, D21).
  The TURN client is Sans-I/O (`turn/allocation.rs`, as str0m is); a task per
  server drives it (`turn/driver.rs`) over a link that is a socket or a
  connection (`turn/link.rs`: over TCP the stream is cut into messages by
  `stun::Framer`, TURN's framing with no length in front, a message beyond
  16 KiB read past not held), re-allocating
  after a failure with the core's jittered backoff (`turn/retry.rs`). A peer's data from the relay enters
  the same dispatch as the shared socket's,
  marked as arrived on the relayed address; a session's datagram leaves by
  the route of its source candidate (`socket.rs`: a TCP candidate's
  connection, a relayed candidate's TURN server, else the shared socket).
  Permissions for the IPs an offer lists are asked for while it is
  answered, so the viewer's first checks pass the relay.
- **The servers can be replaced while the server runs** (`PUT /api/webrtc/ice`,
  `WebRtcServer::set_ice_servers`, D22), because a TURN credential rotates and
  restarting the process would cut every recording and every viewer. A relay
  (`turn/driver.rs`) is one allocation made with one credential and never
  changes it; a new credential is a new relay beside the old one
  (`turn/servers.rs`, `IceServers::replace`). The new one, once it holds an
  allocation, retires the ones it replaces: they are no longer offered to a
  new session nor given permissions, but stay in the table the sessions'
  datagrams are routed by (`relay_for`, by relayed address), so a session
  keeps the path it was offered. A janitor (`reap_loop` in `server.rs`) stops
  a retired relay, which releases its allocation, once its grace has passed
  and no session has a route through its relayed address
  (`Registry::uses_relay`). A STUN server is a probe with a stop of its own and
  is added or removed in the same call.
- **A TURN pair that is generated** (`username: AUTH_SECRET`, D162). The entry's
  `credential` is a shared secret, not a password: `turn_rest.rs` makes, for each
  allocation, the user name `<expiry>:<20 characters of a-z0-9>` (the expiry 24 h
  ahead) and the base64 of its HMAC-SHA1 under the secret, and `turn/wanted.rs`
  puts the pair where a plain credential would be, so the allocation, its
  retirement and the replacement above are unchanged. An allocation keeps its
  pair while more than half of its day is left (a replacement that changes
  nothing makes nothing new); `renew_loop` in `server.rs` wakes when the first
  pair is half spent and replaces the servers as `PUT /api/webrtc/ice` would,
  so a new allocation holds before the old one is retired and no viewer is cut.

**The session resource** (`resource.rs`, R45, D23). Each answered offer is a
resource, `Location: /api/webrtc/<id>` (under the path a reverse proxy names
in `X-Forwarded-Prefix`, `resource::forwarded_prefix`, D52), `<id>` being 128 random bits in hex
(`getrandom`) that the registry maps to the session (`Registry::by_resource`,
filled at `register`, emptied at `retire`). `PATCH` (`WebRtcServer::trickle`)
reads an `application/trickle-ice-sdpfrag` body (`parse_fragment`: its
`a=ice-ufrag`, at most 16 `a=candidate` lines) and hands the candidates to the
session's `Rtc` under its lock (`add_remote_candidate`, panics contained as for
datagrams), then asks the TURN relays for permissions for their addresses, as
for an offer's. A user name fragment other than the one the session knows is an
ICE restart (`restart.rs`, D256): the offer str0m answered, kept by the session
(`Session::with_offer`), is answered again with the new credentials
(`accept_offer`: ICE starts over, DTLS and SRTP go on), the session takes its
new local user name fragment (`Registry::rename`) and the `PATCH` answers `200`
with the server's fragment. A session takes 64 trickled candidates since its last
restart and 64 restarts in all. A publisher's session does not end when ICE says
disconnected: it waits for the restart until `session_idle_timeout`; its data
channel's line is refused in the answer (`ingest/rewrite.rs`). `DELETE`
(`WebRtcServer::close`) cancels the session's token and waits (2 s at most) for
its `ended` token, which `session::run` fires through `Shared::retire` as soon as
it has dropped its subscription: by then the consumer has left the stream's
listing, the session no longer counts against `max_sessions` and
`max_sessions_per_ip`, and its id answers `404`. The ICE-TCP connections of the
session stay until the closing messages are out (`unregister`). The API crate
knows none of this: its `WebRtcAnswerer` trait carries `answer`, `trickle` and
`close`, and its router the two routes (`crates/api/src/resource.rs`);
`/api/ws` signals the same sessions over a socket ("go2rtc's WebSocket API"
below).

A session with host candidates only is ICE-lite; one with a reflexive or
relayed candidate is full ICE, controlled (the browser controls).

**One MediaStream per session** (`msid.rs`, W1, D30). A browser builds one
`MediaStream` per stream id of the remote description. str0m names every
media line of an answer on its own (ids drawn per line, or the ids of the
offer's line when it has some) and has no call to choose them for an answer,
so `one_stream` rewrites them in the answer's text before `POST /api/webrtc`
returns it: every `a=msid:` and every `a=ssrc:<ssrc> msid:` of a media line
(the picture's SSRC and the SSRC of its retransmissions alike) name the
session's stream, 128 random bits in hex drawn per session, and a track
`<stream>-<n>`, `n` being the line's position; `a=msid-semantic: WMS` lists
that stream alone. Every other line is kept byte for byte, a refused line
names no stream, and no id an offer sent comes back as the server's. One
stream is also what a browser synchronises: it holds the picture for the
sound, 60 ms with a regular sound and 0.6 s on a real camera whose sound
stalls before W1b; since, about 40 ms of sound in L01 and 0.46 s on that
camera, and none with `webrtc.lip_sync: false` (below; D30 has the
measurements). The
rewrite reads text str0m serialised from a remote offer, so it has a fuzz
target (`answer_streams`) with its proptest twin.

**A page's microphone** (`mic.rs`, `mic_offer.rs`, `mic_sdp.rs`, `mic_ingest.rs`,
M6 F12B1, D68). The offer's sending lines are read with its receiving ones
(`OfferedCodecs::mic`): the first audio line that only sends is the
microphone, any other line that only sends is refused, and an audio line that
sends and receives carries the microphone when none only sends. The answer
decides, beside the viewer's subscription, whether the microphone can reach a
speaker (`Stream::talk_formats`, the choice of `choose`: the speaker's own
G.711 or Opus passed through, else Opus through the hub's adapter) and writes
that into the offer's text before str0m reads it (a refused line is port 0 and
out of the bundle) and into the answer's text before it is returned (the
microphone's line lists one codec and names no stream). The session reads the
line's `MediaData` in `Sender::poll`, checks it (`Ingest`: 1200 bytes, twice
real time, a clock that cannot leap) and hands it to a task that opens the
speaker at the first packet (`Stream::open_talk`) and feeds its
`TalkHandle`; the task ends, and the speaker is let go, with the session. A
session with no subscription (a microphone alone) is a session whose
`Subscription` is absent.

The protocol surface (F12B2, D208). `answer_resource_with` takes the reason a
caller refuses the line for one offer (`api.allow_talk`, read at every request
by the API and handed down through `WebRtcAnswerer::answer`'s `talk_off`);
the page's place among its address's pages (`talk.max_per_ip`, a
`PerIpLimit`) is taken with the first packet and held until the line ends. The
API's `Answered::mic` (`MicAnswer`) is the line's outcome in the API's own
words: `apps/oxrtc/src/backends_talk.rs` turns the WebRTC server's `MicOutcome`
into it, with a task that carries each `MicState` across as a `TalkState`.
`/api/ws` (`ws/conn.rs`) keeps the receiver beside the socket's other work and
writes each state as a `talk` message (`ws/message.rs`); the line's listing as
a consumer (`talk/webrtc`, the page's `remote_addr` and `user_agent`) is the
core's.

**A publisher's session** (`ingest/`, F11 WHIPE2, D179). `WebRtcServer::accept_publisher(&Ingest,
&PublishRequest, offer, user_agent)` answers a WHIP offer on the server's shared socket, the ICE-TCP listener and
the demux by ICE user name, and registers the session as a publisher's (`Session::publisher`: counted apart from
the viewers' `max_sessions`, never given away to a viewer's offer). The order, so that a refusal changes nothing:
`Ingest::check` (credential, name), the size and media-line bounds, a place in `Publishers`
(`ingest/limits.rs`: `max_publishers`, `max_publishers_per_ip`), the offer read (`offer.rs`: the lines that send and
the codecs this server receives on them, in its own order) and rewritten (`rewrite.rs`: refused lines written
refused, `sendrecv` and no direction written `sendonly` so that the answer receives), str0m's answer made from the
pulled source's answerer configuration (`client/codecs.rs::ACCEPTED`), then `Ingest::claim`. The session task
(`session.rs`) drives the `Rtc`, hands each unit str0m reassembled to `client/frames.rs::Publisher` (the same one
a pulled WebRTC source uses), asks for a keyframe on
the pulled source's schedule while the picture has not started (and when a reader asks, `KeyframeRequests`), spends the publisher's
byte budget (`rate.rs`) and ends on a DELETE, the publication taken away (`PublishLease::closed`), the handshake
timeout, silence, or too long over the rate; the lease is dropped first so the stream's readers are told at once.
The fuzz target `whip_offer` (`fuzzing_whip.rs`) reads any bytes as an offer.

**What a publisher's media is worth** (`ingest/feed.rs`, `ingest/stats.rs`, F11 WHIPE3, D202). `session.rs` keeps the
loop and the end; `feed.rs` is what the `Rtc` gives the session (the reassembled units, str0m's statistics event once a
second, the keyframe requests) and `stats.rs` is what the listing reads of it. `WebRtcServer::publishers() ->
Vec<PublisherStats>` lists every publisher's session (id, created, remote, user agent, stream, state
`connecting|connected|publishing`, bytes, packets, lost, jitter, round trip, requests sent, keyframes, the picture's
size read from its SPS by `oxrtc_mp4::picture_size`, its rate, the codecs, and a `TrackStats` per media line); the
counters are `client::session::Shared`'s, read through `client::stats::Reception` (str0m's receive statistics): one
implementation of jitter, round trip and requests for the pulled source and the publisher. Sound and picture are dated
on one timeline by `client/timing.rs` (the sender reports of each line, believed up to 2 s, slewed a tenth at a time:
the pulled source's rule, D12); `client/frames.rs::Publisher` also drops an empty unit (counted, no gap), drops a unit
over `Limits::max_frame_bytes` (a picture of them waits for a keyframe), and announces the track list again when a
keyframe carries other parameter sets (a camera switched, a screen share resized: the readers are told). The answer
carries `b=AS:<publish_max_mbps * 1000>` in each picture section (`rewrite::cap_video`).

**The sound of a session starts at its connection** (`session.rs`
`Sender::stale`, W1, D30). The subscription is attached when the offer is
answered and read once ICE and DTLS are up. The picture that waited is sent
(nothing decodes without its keyframe); the sound that entered oxrtc before
the connection is not, and is counted (`stale_sound` in the line a session
ends with). Sent in one burst it started the browser's audio buffer as deep as
the connection was long (164 ms in Edge on loopback), the buffer came back
down only to the top of the band it tolerates (about 90 ms, against about
45 ms for a stream that starts empty), and since the picture and the sound
are one stream the browser holds the picture for the sound: that depth was
the picture's latency.

**The sound's clock, and the bound** (`pace.rs`, `session_sound.rs`, W1b,
D30). The pacing described here is off by default since the review of W1b
(`Playout::pace_sound`): it moved the sound's wait from the browser to the
server without shortening it and cost 2.7 times the CPU of a viewer; the
clock and the bound below work without it, an on-time frame then being
written as it came. A camera's sound does not arrive as it was sampled: FFmpeg and most
cameras deliver 20 ms frames in pairs every 40 ms, and a camera on a poor link
stops for a second and then delivers that second at once. A browser's audio
buffer follows the worst lateness it sees, and since the picture and the sound
are one stream it holds the picture as long. Per sound track a session sends,
`SoundClock` learns the stream's clock from the frames (the earliest arrival
of the last 2 s against the frames' own times) and gives each frame the
instant it leaves: held, 40 ms at most (`MAX_HOLD`), so that the pairs leave
20 ms apart; a frame later than the hold leaves at once; a frame further behind
the clock than `webrtc.max_sound_late_ms` (400 ms by default) is not sent and
is counted (`late_sound` in the session's last line), unless the source is
that late in nearly every second (the lowest fifth of its last 30 s: a source
that delivers a second at a time is not cut). The frames wait in a queue of
64 at most (`Held`), the session's loop wakes for the next one, and a frame is
dated in the sender reports when it leaves, so the browser's lip sync sees the
sound as it is sent. The timer's own lateness is logged (`pace_overrun_ms`),
and the hold twice: the longest (`sound_hold_ms`) and the mean over every frame
(`sound_hold_mean_ms`), which is what the sound's path costs - in lip sync the
picture's latency too. The hold covers the worst per-second lateness of the
last 30 s, so on the bench's camera it sits at its bound: 38 ms on average in
L01, where the pairs alone ask 20.
The picture is not paced.

**The sound dated after its picture** (`webrtc.sound_lag_ms`, 20 ms by
default, `session_sound.rs` `picture_lead` and `dated`, W1c, D30). A browser
synchronises a session's two tracks from their RTCP sender reports - each
says "this RTP time is this wall clock" - and holds the picture until the
sound of the same date plays. With lip sync on, a session that sends a sound
dates its sound that many milliseconds after the picture that arrived with
it: the browser plays the sound that far behind the picture and shows the
picture it was holding that much sooner. Only the difference between the two
datings exists for the browser, and it is written as the picture dated
earlier than it arrived, the sound when it arrived: str0m takes no date in
the future (its sender report would carry RTP time 0 until the clock passed
it). `Sender::write` is the one place a frame is handed to str0m, so the
live frames, a replayed group of pictures and a paced sound are dated alike.
Nothing is moved with lip sync off, for a session that sends no sound, or at
`0`; 40 ms is the most a session is given. The browser adds its own share:
it stops moving the picture once it is within 30 ms of its target, which
leaves the sound about 10 ms behind the picture whatever the server does
(Edge, L01), and the lag adds to that: on the mean of a session's runs, by
the beep heard against the flash seen, at 20 ms the sound is about 23 to 31
ms behind its picture, at 25 about 44, at 30 about 62; a single run reads up
to 30 ms from its session's mean (D30 decision 6 and its review). The same
holds in openIVR's layout, where the sound a viewer gets is the camera's
transcoded to Opus by FFmpeg: the transcode does not put it further behind
(W1c review, 2026-11-20).

**Lip sync off** (`webrtc.lip_sync: false`, `negotiate.rs` `with_playout`,
W1b, D30). The answer then accepts the `playout-delay` header extension the
browser offers on its video line (Chromium does; an offer without it gets
none), and every picture carries a delay of 0 to 0: the browser shows each
picture as soon as it is decoded instead of holding it for the sound. The
answer still names one stream.

**A source whose keyframes come late** (W8, D70). The hub reads how late each
source's keyframes arrive (`core/src/keyframe_lateness.rs`, once per source
however many watch it): each picture's arrival minus its time on the hub's
timeline, a keyframe late by what that is greater than both the picture's
before it and the least over the pictures of the next 2 s of the source's
clock (a source that restarted shifts every picture alike and reads none, and
so does what is sent faster than real time on a new connection), the last 4
keyframes kept for 60 s at most, one comparison per picture.
A source that encodes another stream's pictures (an `ffmpeg:<stream>` with a
video codec, `SourceDriver::remakes`) is read with that stream's keyframes too:
the camera's late keyframe is a late picture of the encode, rarely one of its
keyframes (`Subscription::keyframe_lateness`). While the latest was late by
more than 300 ms a WebRTC session's pictures (`webrtc/src/lateness.rs`)
carry `playout-delay` asking the browser to hold them as long, a whole 50 ms,
at most `webrtc.stall_hold_ms` (500, the owner's answer of 2026-12-01): with
lip sync on a floor (min the hold, max the browser's own 10 s, so the sound's
hold still adds as always), with it off the hold to the hold in place of 0 to
0. After the keyframes are on time again the pictures carry 0 for the
browser to come down, and a source that never stalled carries nothing (lip
sync on) or 0 to 0 (off) exactly as before W8. The answer accepts the
extension whenever the offer names it (`negotiate.rs` `with_playout`), since
the first stall is not known when it is written. The bench's W8 reads a
synthetic camera through `bench/cams/stall_proxy.py`, which holds every
keyframe and releases the pictures behind it at once, for all three servers.

**H.265 on the camera's profile, tier and level** (`hevc.rs`, W7; D41, D44). The
offer's codecs choose the source (`OfferedCodecs::want`: H.265 before H.264),
and `parse_offer` keeps what each H.265 payload type receives as an
`oxrtc_core::h265_receiver::HevcReceiver` (32 types at most): str0m's reading
of its `profile-id`, `tier-flag` and `level-id` when all three are given, else
its profile (Main without one) and the `level-id` the line writes, if any
(`written_level_id`): an absent level is no ceiling. The rule and the
subscription are the core's, which MSE calls too: `video_fallback::subscribe`
reads the camera's SPS once the subscription has its tracks, and when no
receiver takes it (`HevcReceiver::takes`: the same profile space; its
profile, or one the camera's compatibility flags name, or any Main picture
for a Main 10 receiver (H.265 A.3.3); a tier no higher; a
level no higher than one named) the same wish without H.265 is subscribed
to, which picks the stream's next source (openIVR's H.264 transcode), the
first subscription held until that one has tracks so the camera is not let
go in between; a stream with no such source gets its H.264 transcode made
on demand (D57), and so does an offer that lists no H.265 of a stream whose
only picture is H.265 (Edge, Firefox), where it got the sound alone; with
`ffmpeg.video_fallback: false` the camera's H.265 is sent anyway, and the
offer without H.265 gets the sound. `negotiate.rs` tells str0m the
camera's own numbers (`add_h265`) in place of `enable_h265`'s Main, level
6.0, so str0m matches the offer's payload type of that profile (Main 10 is
not Main) and the answer names the camera's level (str0m answers the lower
of the two); a camera sent though no payload type takes it, or whose SPS is
not known yet, is told as the offer's first H.265 payload type, which str0m
matches (`hevc::answered`). Chrome 136+ offers Main and Main 10 at level 6.0 when the
machine decodes H.265 (Edge 157 offers none); the owner's XM cameras are
Main, level 5.0.

**An offer that shares no codec with the stream** (`mismatch.rs`, D43). One
refusal for `POST /api/webrtc` and `/api/ws`, which both answer through
`WebRtcServer::answer_resource`: `WhepError::NoMatchingCodec` carries go2rtc's
words, the stream's codecs then the offer's (`streams: codecs not matched:
video:H264 => video:VP8`), the offer's read by `parse_offer` from every
receiving line (`OfferedCodecs::named`). An offer whose video line lists no
codec this server sends subscribes for the stream's picture in any codec
(`OfferedCodecs::answer_want`): a picture comes, the offer is refused before a
session is made; none (a stream of sound alone), the sound is answered and
`negotiate.rs` answers the video line on the offer's own VP8, VP9 or AV1,
nothing sent on it, so that a client that refuses a rejected line (aiortc)
still takes the answer.

**A session its viewer never reached** (`unreached.rs`, W7). `Peer::heard`
says whether any datagram or TCP frame of the peer reached the session. A
session that never connected ends `no packet from the viewer reached this
server` (or `ice never connected` when packets came) where str0m's `ice
disconnected` or the idle timeout said a connection was lost that never
existed, and a warning names the likely causes (a firewall, the answer's
candidates), at most once a minute for the process.

**Keyframe requests** (RTCP PLI or FIR, `replay.rs`, R24, D15). A browser
that lost a packet of the picture asks for a keyframe; oxrtc has no upstream
to ask (retina takes no RTCP feedback, a transcode neither) and the camera's
next one can be seconds away. The session is sent the source's cached group
of pictures again (`Subscription::cached_video`: its video from the last
keyframe to the latest frame), which brings the decoder to the present at
once. A browser drops a frame older than one it decoded, so the replayed
frames get RTP times of their own, evenly spread after the last time the
session sent and before where the next new frame is expected (the last
time of the group plus the track's last step), dated by the last frame's
wall clock for the sender reports; the queued frames the replay repeats are
skipped (`TrackOut::repeats`). A camera's steps vary: a new frame that
comes earlier than that last step would go back before the replay's last
time, so it is written one tick after it (`TrackOut::time_of`), until the
frames' own times are ahead again. A track that sent nothing yet replays with
the frames' own times. A cut of the session's own queue (`Discontinuity`) is
answered the same way, under the same interval, as if the viewer had asked.
Not replayed: the sound; a group that is not cached
(no keyframe yet, or larger than `gop_cache_bytes`), longer than 1000
frames, or with more frames than ticks to spread them over (logged at
debug). One replay per session per second (`REPLAY_INTERVAL`); requests in
between are answered together at its end, since a group costs up to
`gop_cache_bytes` to send.

A request is not always answered by a replay (W3, D35). A browser that
decodes more slowly than the camera sends (fifty viewers in one browser on
the bench, a weak machine) drops frames and asks with nothing lost on the
wire; a group written to it within one frame interval is a burst it drops
too, so it asks again (B06: 1.5 times the camera's frames received, twice
go2rtc's freezes). `Replays::answer` leaves the request to the camera - the
picture stops until the camera's next keyframe, since nothing sent before
it can be decoded - when that keyframe is due within
`CAMERA_KEYFRAME_SOON` (1 s; `KeyClock`, per video track of the session,
takes the step between the last two keyframes it saw as the next one's),
or when the viewer asks again within `BEHIND_AFTER_REPLAY` (2 s) of a
replay. A group whose interval is not known yet (fewer than two keyframes
seen) or long (the owner's cameras: 4.8 to 6 s) is replayed as before, and
so is one whose expected keyframe is late by more than a quarter of its
step (`KEYFRAME_LATE`: a source that restarted mid-group or an encoder's
keyframe at a change of scene made the step short, and the next keyframe
may be a whole group away). The
session's last line counts `keyframe_requests`, `replays`,
`keyframe_waits` (left to the camera) and `replayed_frames`
(`session_keyframes.rs`).

## go2rtc's WebSocket API (`crates/api/src/ws`)

`GET /api/ws?src=<stream>` (M5 F2, D39) signals the WHEP egress's sessions
over a WebSocket, as go2rtc does for Home Assistant, Frigate's cards and its
own player, and serves MSE over it (F3, D40): fragmented MP4 from
`oxrtc-mp4`, written by the socket itself from a subscription of its own. axum's own upgrade (its `ws` feature, over tokio-tungstenite) is
the only WebSocket code; the API crate still knows nothing of WebRTC: an
offer goes through `WebRtcAnswerer::answer`, a candidate through `trickle`
(as one `a=` line of a fragment), the session of an answer nobody could
receive through `close`.

| File | What |
|---|---|
| `mod.rs` | the route: the origin check (`OriginPolicy`, `api.origin`), the upgrade with its message, frame and write-buffer caps, the socket's two slots (`crate::slots::Slots`: the total and its address's), the listener told the connection now carries frames; `WsLimits` |
| `message.rs` | the parser of a text frame (`Incoming`: an offer in either dialect, a candidate, `mse`, `mjpeg`, `hls`, `mp4`, anything else ignored) and the messages written (`Outgoing`, the error's reason redacted); fuzzed (`fuzzing.rs`, target `ws_message`) |
| `publish.rs` | a `?dst=` socket is a publisher's (WHIPR2, D173): `target` (the role from the query, `src` first, `dst` an existing stream), `begin` (the offer to `PublisherAnswerer::accept` or `WebRtcAnswerer::answer`), `refusal`, and `trickle` / `close` for the backend of the session's role; the binary's `Publishers` (`apps/oxrtc/src/backends_publish.rs`, D252) hands the offer to `WebRtcServer::accept_publisher` through the publisher registry |
| `conn.rs` | one task per socket: its messages in order, the offer answered beside them (a cold source takes seconds while candidates arrive), candidates held until the answer, the socket's media (`media.rs`) written as it comes, the rate bound, pings and the idle bound, the server's stop; `hls` (an fMP4 HLS session opened by `crate::hls::open` in the list's codecs, answered with its master playlist, counted with the offers) |
| `media.rs` | what a socket streams beside its offers, one at a time and counted with them: an `mse`'s MIME type, init segment and fragments (`crate::fmp4`'s `Feed`), an `mjpeg`'s answer then one JPEG per binary frame (`crate::mjpeg`'s `Pictures`, opened beside the loop, cancel-safe), or an `mp4`'s `mse` answer then, per keyframe of the picture, the latest init segment and that keyframe's fragment as one file (the same `Feed`, its other fragments not sent; `mse::mp4_wish`, the list's video alone); an error before the player was told what follows leaves the socket, one after closes it |
| `mse.rs` | `mse`: the codec list to a `Want` and an H.265 entry (`wish`, the family of each name, then `Want::preferred`, the order WebRTC's offer uses too); the subscription and its muxer are `crate::fmp4`'s `Feed` (below) |

A session outlives its socket, as go2rtc's does (its player closes the
socket once WebRTC plays): the socket holds only the resource id of its last
answer, to route later candidates. An MSE does not: its subscription lives
beside the socket's loop (like the offer in flight, a branch polls it while
another uses the socket) and is dropped with it. Its queue is the core's
queue for that consumer: the socket writes a fragment before it reads the
next event, and its writer holds one message, so a slow reader backs up the
core's live budget, which drops and resumes at a keyframe (D40). The listener's `Progress` carries an
`upgraded` flag that `mod.rs` sets before the `101` is written, so that the
request-head clock (`HEAD_TIMEOUT`) no longer starts on the connection's
reads; its idle timeout still runs, and the socket's pings keep it from
firing. A `Shutdown` extension that `serve_with_limits` adds to every request
carries the server's stop to each socket, which the listener's graceful stop
does not wait for.

## MP4 over HTTP, and the feed MSE shares (`crates/api/src/{fmp4,mp4}.rs`)

`GET /api/stream.mp4` and `GET /api/frame.mp4` (M5 F4, D42) and MSE over
`/api/ws` (F3) write fragmented MP4 through one path: a `Feed`
(`fmp4.rs`), a subscription and its muxer, whose events become the MIME type
once, an init segment, then one fragment per frame. Each egress only
carries what it returns: WebSocket messages, or an HTTP body.

| File | What |
|---|---|
| `fmp4.rs` | `Feed` (subscribing, then the subscription's events through the muxer; cancel-safe for a socket's loop or a body's), `Wish`, `Step`; losses logged once per 10 s, named by the egress (`mse`, `mp4`) |
| `fmp4/container.rs` | what a muxer writes into, behind its one track choice: `Mp4` (`oxrtc-mp4`, one fragment per frame), `HlsMp4` (HLS's and DASH's: `Mp4`, each sample's end told to the window) and `Ts` (`oxrtc-mpegts`, one PES per frame, the program's tables when a segment asks), each saying which tracks it takes (`supported`), built once the tracks' configuration is there, giving its MIME type and codec strings, and whether a stalled source's gaps are closed in it (`CLOSES_GAPS_OVER`: HLS's two, over 1 s) |
| `fmp4/gaps.rs` | `Steps` (a track's step between frames, the shortest of the last eight, in the source's times) and `Gaps`: a gap of the whole source (no frame of any track) over the container's bound and three of its track's steps closed to one step, every track by the same shift, the shift told for the wall clock, opened again when a late track brings a frame that goes on from its own last one from before the frame that closed it (not a distance from it); one track's gap while another goes on kept (F6P and its review, D47) |
| `fmp4/muxer.rs` | (`MuxerOf<C>`, generic over the container) the events as an fMP4 reader takes them: the first video and audio track the wish takes, the MIME type once, `Init` per new track list of the same codecs, one fragment per frame from a keyframe (at the start, after a loss, after a refused picture), times moved so the reader's media starts at zero, the latest frame's time (what `duration` reads) |
| `mp4.rs` | the two routes: the query to a `Wish` as go2rtc reads it (`stream_wish`: `mp4`, `mp4=flac`, `mp4=all`, the `video`/`audio` filters, the default), `duration`, `filename` to `Content-Disposition`, the head (the feed until its first fragment, with the MIME type and init segment it is written under: tracks that come again before it, a camera's parameter sets in band other than its description's, replace both) then a `RawBody` (`rawout.rs`) over its `Fragments` producer, ended by a new init segment as well as the rules below; `frame.mp4`'s init segment and first fragment with their length; `Mp4Limits`; fuzzed (`fuzzing.rs`, target `mp4_query`) |
| `rawout.rs` | what the raw byte routes share (F14 TSOUT1): `asked` (the request to a consumer: stream, tag with class, start, address and `User-Agent`, `filename`, the server's stop), `slot` (one of the responses' bound, refusals named by kind), `filtered` (the `video` and `audio` filters narrowed to what a writer takes, a default when the query names neither: `stream.mp4`'s and the ones to come), and `RawBody<P: Producer>`: a chunked body the client pulls as fast as it reads, ended by `duration` (the media's own time, then the wall clock a second later), 75 s of silence, the server's stop, its client's going or its producer's word; no buffer beyond the piece written |
| `aac.rs` | `GET /api/stream.aac` (go2rtc's `audio/aac`): the head waits for the AAC track (`404` naming what the stream carries when it has none, `500` for a config ADTS cannot name), then the `Adtses` producer writes each access unit behind `oxrtc_core::aac::Adts`'s header, the one the MPEG-TS writer uses; fuzzed with `rawout`'s query reader (target `mp4_query`) |
| `ts.rs` | `GET /api/stream.ts` (go2rtc's `video/mp2t`): a `FeedOf<Ts>` (the subscription and `oxrtc-mpegts`'s writer behind the muxer HLS's segments use) whose head waits for the first picture, then the `Packets` producer writes each frame's PES with the PAT and PMT before it at the start, after every new track list, before each keyframe and after 100 ms of the video's media (a sound frame never counts the time); `StreamMux` (TSDMX3) replaces the writer when it lands |
| `ingest.rs`, `ingest_io.rs` | `POST /api/stream.ts?dst=` and `POST /api/stream?dst=` (go2rtc's HTTP ingest, F14 TSOUT3, D218): the request is admitted through the core's `Ingest` registry (protocol `http`, policy `streams`, the API's own authentication standing for the registry's: `apps/oxrtc/src/ingest.rs` `Gate`) and its body, read by `ingest_io::Paced` (the chunks as an `AsyncRead`, held to `api.ingest_max_mbit` by not polling until the bytes taken are due, ended after 15 s without a byte), runs through the raw-format `Pump` with the transport-stream reader (`oxrtc-rawnet`'s `TsReader`) into the lease's sink; `api.allow_ingest` is read at each request, `Slots` count `api.max_ingests` and `api.max_ingests_per_ip`; the routes are their own group in `routes.rs`, under no deadline and no body limit; `fuzzing_ingest.rs` the `ingest_query` harness |
| `slots.rs` | `Slots`: long-lived answers counted in all and per address (`/api/ws`'s sockets, MP4 responses, `stream.mjpeg`'s and `stream.aac`'s beside them under the same bound), refusals logged once per interval |
| `control_v1/mod.rs` | the native control API's routes (`/api/v1/info`, `streams`, `streams/{name}`, `.../restart`, `.../kick`, `listeners`, `limits`, F21C1, D99), merged into the quick routes behind the same authentication and cross-site guard; every answer snake_case JSON with `Cache-Control: no-store`, every failure MediaMTX's `{"status":"error","error":...}`, redacted |
| `control_v1/authz.rs` | the one seam every v1 route (and, later, `/v3`, `/metrics` and the profiler) asks permission through: `Action` and `allow`, today the `api.allow_*` keys, F20's to replace; `pace`, the rate of the routes that end something |
| `control_v1/page.rs`, `rate.rs` | `Page`: `page` from 0 and `per_page` 1 to 1,000, refused by parameter name and never by value (fuzz target `control_query`); `Kicks`: 30 a second per address, 4,096 addresses |
| `v3/mod.rs`, `paths.rs`, `forward.rs`, `uuid.rs` | MediaMTX's control API, runtime side, under `/v3` (F21C3, D177), merged by `routes.rs` when `api.v3` is on: `GET /v3/info`, `/v3/paths/list`, `/v3/paths/get/{*name}`, `/v3/paths/forward-dests/list\|get` (and the deprecated `/v3/paths/forward/...`), `/v3/paths/static-sources/get/{*name}`. The path item and the page are `paths_routes::one` and `page`, the ones behind `GET /api/paths`: one implementation, two mounts. `uuid::parse` is Go's `uuid.Parse` (its five forms, its refusals), the reader of every `:id` the session kinds will bind. The kinds (`/v3/rtsp/sessions`, `/v3/rtmp/conns`, `/v3/hls/muxers` ...) wait for F21O1's record: a kind that does not run is `404`, as on MediaMTX. Fuzz target `v3_path`; `scripts/v3_diff.py` replays 33 routes against MediaMTX 1.21.3 |
| `control_v1/streams.rs`, `tracks.rs`, `info.rs`, `listeners.rs`, `limits.rs` | a stream's item (MediaMTX's three states, sources, tracks with size, profile and level read from the SPS, consumers by kind, bytes), `Hub::restart`'s route, the build's facts, the connection pools the API bounds, every bound with its use |
| `config_v1/mod.rs` | `/api/v1/config/*` (F21G3, D189): the router merged in `routes.rs`, `Shared` (the keyed hash of the ETags, the history, the one lock a check and its change share), `ConfigError` (MediaMTX's error shape, or the `412` that also names the current tag), `Meta` (who, `?persist`, `?dry_run`, `If-Match`, `If-None-Match`), the body and media-type checks |
| `config_v1/model.rs`, `options.rs` | a stream's configuration object (`sources` as they run, redacted only in a view; strict keys) and its keyed-hash ETag; `StreamOption` and the `OPTIONS` slice, the one place a lane adds a per-stream setting (the regex path, always-available, recording, forwarding, hooks): today `preload`, held by the preload registry |
| `config_v1/write.rs` | `Turn`: the lock, the preconditions, `validate` (everything `Hub::check` and each option know before anything is touched), `apply` (the sources first, the one step that can still be refused, then the options), `persist` (the file's writer of `PUT /api/streams`), the history entry, the answer with its `ETag`; every writing route and the rollback go through it |
| `config_v1/streams.rs`, `history.rs`, `rollback.rs`, `validate.rs`, `merge.rs` | the routes of the object (list, read with `304`, `PUT`, `PATCH`, `DELETE`), the last 32 changes in memory (the stored form for a rollback, a redacted listing), `POST /rollback?to=n`, `POST /validate` (a stream object, or a file's text held to what `POST /api/config` would accept), and the bounded RFC 7386 merge patch (16 levels, 4,096 keys and items) |
| `authz/table.rs`, `routes.rs`, `names.rs` | what each route needs, as data (F20H2, D157): `ROWS`, one row per method set and pattern (`Need`: Public, Grant, Checks of action, protocol and where the stream name comes from, Capability, Socket, Own); `routes::resolve` reads a request against it (the stream names of a query, a path segment, the name a `PUT` derives, a listing) and `socket_message` does the same for a message of `/api/ws`; `names.rs` holds the actions and protocols until `oxrtc_core::auth` (F20A1) lands. Nothing enforces it yet (F20H1). `tests/authz_routes.rs` holds the table to the router both ways |
| `hooks.rs`, `hooks_model.rs` | the hooks engine's surface (F23 HKB1): `GET /api/hooks`, `/deliveries`, `/catalog`, `POST /api/hooks/test` and `/flush` over `HooksBackend` (`backend.rs`, which the binary implements over `oxrtc-hooks`); an endpoint's URL cut to scheme, host and port and every text redacted and bounded again here; `TestPace`: one test a second, 8 in flight |
| `ffmpeg_routes.rs` | `GET /api/ffmpeg/devices`, `/hardware`, `/files` and `/api/ffmpeg` (F16 FFAPI1, FFAPI2) over `FfmpegProbes` (`backend.rs`, which the binary implements in `apps/oxrtc/src/ffmpeg_probes.rs` over `oxrtc-ffmpeg`'s `HardwareProbe`, capability probe and `files.rs`): go2rtc's `{"sources"}` shape and its `404 no sources`; `Pace`: one probe of each kind at a time (`503`), a deadline per kind (`504`), a `?refresh=1` at most every 10 s; the hardware, device and summary routes are in the slow group (they start FFmpeg), the file walk in the quick one |
| `mediamtx_paths.rs`, `mediamtx_pages.rs` | MediaMTX's WebRTC URL layout (F11 WHIPR3, D224, `api.mediamtx_routes`): `/<name>/whip` and `/whep` (an offer to the publisher backend or the viewer backend, MediaMTX's `{"status":"error","error":...}` wording, `OPTIONS`, `405`), their session resources `/whip/<id>`, `/whep/<id>` (the sessions of `resource.rs`), and the pages `/<name>/publish`, `/<name>/` and the redirect `/<name>`; `usable` (the name grammar, minus the first segments the authorization table and the files of the interface use) and `rebase` (a page's copy with `<base href="../">` and its `<meta name="oxrtc-query">`) are the two pieces that keep a wildcard first segment from taking another route's place; `web::serve_page` serves the copy with `base-uri 'self'`; `login.rs` sends a browser with no credential to the root's `login.html` |
| `mediamtx_deep.rs` | MediaMTX's layout for a name with slashes (offers and session routes, through the router's fallback) and `/<name>/index.m3u8`, a `307` to the stream's own HLS session; its `deep` is read by the authorization lookup too (PE3, D244) |
| `talk_source.rs`, `talk_wire.rs`, `talk_play.rs`, `talk_routes.rs` | a sound played on a camera's speaker (F12C2, D213): `talk_source` reads the query of `POST /api/ffmpeg` and the `src` of `POST /api/streams?dst=` into one `Wanted` (input, origin, pacing, gain, duration; any `#` option outside a table is refused); `talk_wire` encodes the player's PCM in G.711 or L16 (`oxrtc-audio`'s tables), the speaker's own format; `talk_play` is the order (probe, player, line), the registry `Plays` and the task that carries PCM frames into the `TalkHandle`; `talk_routes` the routes (`POST /api/ffmpeg`, `GET` and `DELETE /api/talk`, and `play_into` for `POST /api/streams`), under `api.allow_talk`; `fuzzing_talk.rs` the `talk_query` harness |
| `crates/core/src/tts.rs`, `crates/ffmpeg/src/tts.rs`, `tts_files.rs`, `crates/http-client/src/tts.rs`, `apps/oxrtc/src/speech.rs`, `playback_backend.rs` | speech (F12C3, D262): the core holds the `TtsEngine` trait (one audio file for one phrase; a Wyoming voice implements the same), the checks of text, voice and language and the 16-phrase cache; `FliteTts` runs FFmpeg's `flite` on a private file (`textfile=`); `HttpTts` asks `talk.tts.url` through `HttpCaller`; `Speech` picks the engine (`flite` when FFmpeg has it, else the URL), keeps the phrases, and the audio is played by the same player from a private file that goes with the sound |
| `crates/ffmpeg/src/access.rs`, `paths.rs`, `protocols.rs` | what an `ffmpeg:` source may touch (F16 FFIN3, D203): `AccessPolicy` (`ffmpeg.allow_files`, `allow_devices`, `allow_screen`, `allow_listen`, all off, file only); `paths.rs` checks a file path (text refusals, Windows forms, canonical path under a root, `file:<path>` for FFmpeg, resolved again before each start, also used by `talk.media_dirs`); `protocols.rs` the `-protocol_whitelist` of each kind of input and the `-format_whitelist` of a local file; a plan carries the files and device nodes it opens, which `confine.rs` hands to `oxrtc-exec` as `--read` and `--device` |
| `crates/ffmpeg/src/args_assemble.rs`, `hardware/transform.rs`, `hardware/request.rs`, `filters/chain.rs` | `#hardware` (F16 FFHW3, D226): the pieces of an argument vector (`Recipe`, `Assembled`) joined for an engine or for software, go2rtc's `MakeHardware` on a `FilterChain` (`add`, `add_software`, `insert_first`, `has_prefix`, `rename`), what `#hardware[=engine]` asks (`Request`) |
| `crates/ffmpeg/src/files.rs` | the media files under `ffmpeg.allow_files` for `GET /api/ffmpeg/files`: three directories down, 1000 files, 2 s, links followed only inside their root, names that could not be a source left out, nothing read |

A body is a stream of chunks (`futures_util::stream::unfold`) that owns the
feed and the response's slot: hyper drops it when a write to the client
fails or the server stops, and the subscription ends with it. hyper pulls the
body only as fast as the client reads, so a slow reader backs up the core's
queue for that consumer, as for MSE: no buffer of the response's own grows.

**Where a reader starts** (D42 as amended, M5 D (5)). The core's consumer
carries a `Start` (`ConsumerTag::start`): `Cached` (every egress's default)
attaches each first route with the source's cached group of pictures, so
the first picture is that group's keyframe; `NextKeyframe` (`start=next` on
`stream.mp4`, `frame.mp4`, and on `/api/ws`'s URL for its `mse`) attaches
without it (`Route::attach`), and the route's own wait for a keyframe then
starts the reader at the first one after the request, as go2rtc starts
every consumer. A source change later resumes from the new source's cache,
whatever the start.

## Motion JPEG and stills (`crates/api/src/{mjpeg,snapshot}.rs`)

`GET /api/stream.mjpeg` and the `mjpeg` message of `/api/ws` (M5 F5, D46) read
their pictures through one `Pictures` (`mjpeg.rs`): a pooled subscription that
wants Motion JPEG alone, on the stream itself when one of its sources offers it
(an MJPEG camera, a configured `ffmpeg:<stream>#video=mjpeg`: its pictures
passed on, never decoded), else on its derived stream `ffmpeg:<stream>#video=mjpeg`
(`Hub::derived`, above: one FFmpeg for every reader of the stream), which the
`ffmpeg:` driver runs with its pictures on FFmpeg's standard output
(`crates/ffmpeg/src/pipe.rs`, cut by `oxrtc_core::jpeg::Splitter`), not
published back over RTSP: RTP/JPEG cannot carry sides over 2040 pixels nor
the tables FFmpeg writes. Each picture goes out with the standard Huffman
tables written in when it has none.

| File | What |
|---|---|
| `mjpeg.rs` | `Pictures` (the stream's own JPEG, else its transcode; losses logged once per 10 s); `stream_mjpeg`: the slot (shared with the MP4 responses), the head once the first picture is there (or the server's stop), then a body of parts (`part`: go2rtc's part headers and `Content-Length`, the next delimiter after each picture) ended by its client, the server's stop, the stream's end or 75 s without a picture |
| `snapshot.rs` | `frame.jpeg`: the query's shape (`width`/`w`, `height`/`h`, `rotate`) and `cache` (a Go duration, `go_duration`) read as go2rtc reads them, what cannot be read answered as go2rtc answers it (as if not given; a side past 7680 held to it) and handed to `unread.rs`; the picture made by the `Snapshotter` (the binary's FFmpeg stills, `crates/ffmpeg/src/stills.rs`: scaled then turned, a JPEG picture asked as it is passed on), kept for `cache` per stream and shape (`Stills`: 64 pictures, 32 MiB); `start` (D60): the latest keyframe by default, or with `start=next` the first one after the request (the stills subscribe with `Start::NextKeyframe`, 30 s at most for a keyframe in either case, `NEXT_KEYFRAME_WAIT`, then 10 s to encode: a source still starting has none yet), never served from the cache, holding an MP4 response's slot and ended by the server's stop - so the route sits with the slow ones and keeps its own deadline |
| `unread.rs` | the query values `frame.jpeg` and `stream.mp4` set aside as go2rtc 1.9.15 sets them aside (`Ignored`: the parameter, its value, what was done instead), `whole` the one reading of a count as go2rtc's `Atoi` (a `+` taken; the sides and `duration`), `mp4_not_done` `stream.mp4`'s `rotate` and `scale`, which go2rtc reads and this server does not yet (F4), named in one warning per route at most once per 10 s with the requests it stands for (`Unread`, over the core's `Refusals`), the value quoted with escapes and cut at 64 characters (D2, D46 amended) |

## HLS and DASH (`crates/api/src/hls/`)

`GET /api/stream.m3u8` and `GET /api/stream.mpd` (M5 F6, D47) open a session
of the client's own: a `FeedOf<Mp4>` or `FeedOf<Ts>` (the feed and muxer MSE
and `stream.mp4` use, with the same track choice and H.265 rule), driven by a
task of the session that writes each frame into its window; the session's
routes under `/api/hls/` read the window, waiting on it (a `watch` of its
changes) for a blocking reload or a part asked early.

| File | What |
|---|---|
| `hls/mod.rs` | `Hls`: the sessions by id (22 characters of base 62 from 16 random bytes), 64 and 16 per address, the requests waiting (`Slots`, 128 and 32 per address); `HlsLimits`, which the file's `hls:` section sets (`config/hls.rs`: `hls.max_sessions`, `max_sessions_per_ip`, `max_waiting`, `max_waiting_per_ip`, `max_wait_seconds`, `idle_seconds`, each over its default) |
| `hls/open.rs` | a session opened and fed, or the one its query shares joined (`Hls::join_or_open`, one lock over the lookup and the registration, D81) |
| `hls/routes.rs` | `stream.m3u8` (the query to fMP4 or MPEG-TS as go2rtc chooses, the session of the query opened by its first reader and joined by the rest, D81, once its codecs are known, go2rtc's master playlist), `stream.mpd` (the manifest of the query's one DASH session, read again by every reload, its segments under `<BaseURL>hls/</BaseURL>`; a new session's first once its window holds a segment and 0.5 s of media, a reader that has read the newest segment once the next is complete; `suggestedPresentationDelay` two segments and 0.5 s), the session's routes (`playlist.m3u8` with `_HLS_msn`/`_HLS_part`, `init.mp4`, `segment.m4s`/`.ts` by `n=` or by start `t=`, a part as `segment.m4s`/`.ts` with `p=` (the name the playlists give it, D53: the WebRTC Camera card's Home Assistant proxy forwards no other) or under its older name `part.m4s`/`.ts`, `manifest.mpd`), read with the id alone, `Access-Control-Allow-Origin: *` |
| `hls/session.rs` | `Session`: the window, the init segment, the codecs, the timer that closes a stalled source's open part at its target (`seal_deadline`), the wall clock of its zero (the hub's epoch on the wall clock plus the first frame's time), `wait` for a condition under a bound, the newest segment read (`served`, `at_live_edge`), `run`: the feed into the window (the TS tables before a segment and before an independent part), the window evicted to the session's memory share (`Held`, D45), ended after its idle time (never while a request waits on it), its feed's failure or the server's stop |
| `hls/window.rs` | `Window`: segments cut at a keyframe once 1 s long, parts at each keyframe and before a frame whose end would take the part past its target (`part_target`: 100 ms, or one picture of a camera slower than 10 a second, fixed once the first segment of the camera's own is complete), only the lead track's times cutting; an HLS session's first keyframe alone as segment 0 (`window_first.rs`); a part closed where its media ends after a gap, and at its target by the session's timer when the source stalls (`seal`, F6P), so that a segment lasts its parts, a keyframe late on the wire still starting its segment after the timer and taking the sound that came before it (F6P review); 7 segments, the memory share, never fewer than 2; the init segments its segments are read with (`init_segment`), the discontinuities that left it |
| `hls/window_cut.rs` | where a frame cuts the window (`Window::cut`): a segment at a keyframe once the one before is 1 s long (30 s or 32 MiB without one), a part at a keyframe and before a frame that would pass the part target, only the lead track cutting; a keyframe after a part of sound alone (opened after the timer closed one) still cutting |
| `hls/window_read.rs` | the window's reading side: segments whole or one track alone, parts, what is complete (`has`, `last_part`, `next_part`), a segment by its start (`at_millis`, DASH's `$Time$`), when a first playlist can be answered (`first_playlist_ready`: MPEG-TS with sound whose keyframe part holds none starts hls.js in a complete group of the camera's own, never in the first keyframe alone) |
| `hls/window_first.rs` | an HLS session's first keyframe as a segment of its own (D47, the owner's option (c); `Settings::hls`, off for DASH, whose segments are addressed by their start): complete as that keyframe is, its length the picture's own, the segment being written starting at the same keyframe again; for MPEG-TS its packets' continuity counters moved back (`oxrtc_mpegts::rewound`) so that segment 1, which starts with the same packets, runs on from them; for MPEG-TS with sound listed once a sound frame came and holding it (moved there, not copied: FFmpeg reading both segments got it twice), given up if the segment after it completes first, its bytes counted in the window's size (the session's memory share, D45) while it waits too; `only_first_alone` |
| `hls/part.rs` | `Part` (complete) and `OpenPart` (being written): each frame's bytes with whether they are the lead track's, so that a segment reads whole or one track alone (`Part::of`, DASH), and where its media ends (the container's sample ends in fMP4) |
| `hls/playlist.rs` | the text: go2rtc's master playlist, the media playlist (`TARGETDURATION` the longest segment rounded up, `PROGRAM-DATE-TIME` per segment, `MAP` per init segment (each segment's own, `init.mp4?i=`), `DISCONTINUITY` after a new track list and `DISCONTINUITY-SEQUENCE` once one has left the window, Low-Latency's `SERVER-CONTROL`, `PART-INF`, `PART` and `PRELOAD-HINT`), the dynamic MPD with its segment timeline (an adaptation set for the picture and one for the sound, each read alone: `track=video`, `track=audio`), its segments by start time (`$Time$`: FFmpeg reads `$Number$` as an index, D47); `rfc3339` |

## RTSPtoWeb's API (`crates/api/src/rtsptoweb/`, HASSHM1, D125)

`mod.rs` holds the settings (`api.rtsp_to_web`, `rtsp_to_web_max`, `rtsp_to_web_idle_s`; `ApiState::with_rtsp_to_web`) and the state the router
carries; `routes.rs` the handlers, merged into the router's quick and slow groups (so the API's body and
time limits, its cross-site rule and its authentication cover them) only while the key is on; `forms.rs` the
readers of ids, JSON stream and channel definitions and the base64 offer (bounded, fuzzed by
`rtsptoweb_forms`); `answers.rs` the `{"status", "payload"}` shapes; `registry.rs` the streams the shim made.
A registry entry is the shim's only while the hub's stream of that name still reads the source the shim set,
so an operator's `PUT` takes a stream over and an operator's stream is never edited or removed through
the shim. One background task sweeps the registry (every eighth of the idle time, 250 ms to 15 s) while it holds
a stream, starting at the first `add` and ending when it empties: a stream with no consumer for
`rtsp_to_web_idle_s` is removed from the hub. The offer goes through the `WebRtcAnswerer` of `POST /api/webrtc`;
the shim has no WebRTC of its own and creates no stream outside the hub's `upsert`.

HASSHM2 (D185) adds `offer.rs` (the offer route of RTSPtoWeb, moved there, and the older server's `POST /stream`,
`POST /stream/receiver/<id>`, `GET /stream/codec/<id>`: a form's address is a stream that already reads it or an
ephemeral `rtspw_<hash>` one added to the same registry), `batch.rs` (`/streams/multi/control/add` and `/delete`, each
stream through the registry's own `add` and `remove`) and `playback.rs` (the `hls` and `hlsll` addresses as `307`
redirects to `/api/stream.m3u8`).

## The rest of go2rtc's API (`crates/api/src/control.rs`, M5 F7)

The application's own routes, as go2rtc names them. `GET /api` answers the
go2rtc API version this server implements (`GO2RTC_API_VERSION`, 1.9.15)
with oxrtc's release as its build metadata, and the release again as
`oxrtc_version` (D48), the request's `Host`, the configuration file's path
and the RTSP server's address (`AppFacts`, set by the binary through
`ApiState::with_config_path` and `with_rtsp_listen`; `apps/oxrtc`'s
`Launch` carries the path from the command line to `App::start_with`).
`GET /api/schemes` lists the hub's registered schemes (`Drivers::schemes`).
`GET /api/openapi.yaml` serves `crates/api/src/openapi.yaml`, this server's own
OpenAPI 3.1 description (written for it, its version filled in at the
answer), which `crates/api/tests/openapi.rs` holds to the router both ways.

An `ffmpeg:` source that names its own stream (Home Assistant's camera
layout) is read through the relay, and the core's selection
(`crates/core/src/select.rs`, `transcodes_itself`) never gives a reader that
feeds a transcode (`ConsumerTag::feeds_transcode`, set by the RTSP server for
a query saying `source=ffmpeg:`) a stream's transcode of itself.

`crates/api/src/streams.rs` is `/api/streams` with every method go2rtc gives it
(`GET` with its probe, `PUT`, `PATCH`, `POST`, `DELETE`) and `/api/streams.dot`,
whose graph `crates/api/src/dot.rs` writes from the streams' snapshots.
`crates/api/src/info.rs` shapes each stream as go2rtc does (every source a
producer). The routes that change the server answer only as
`config::Permissions` allows (`api.allow_*`, `crates/api/src/config/
permissions.rs`; `ApiState::with_permissions`), refused `403` otherwise.

`crates/api/src/config_file.rs` is `/api/config`: the file named by
`ApiState::with_config_path`, read and written under one lock off the
runtime's workers; a write is parsed by `config::parse`, its API's
authentication built, its protected keys compared with the file's, then
written to a temporary file beside it and renamed. `PUT` and `DELETE
/api/streams` write their stream into the file under the same checks when
`api.allow_config_write` holds (`config_file::persist_stream`), the entry
edited in the text by `crates/api/src/config_patch.rs` (every other line and
comment kept), the parsed tree written instead when the text is not a
block-style `streams:`. `control.rs` also answers
`/api/log` from a `LogRing` (`crates/api/src/log_ring.rs`: the newest lines
within 1 MiB, each event go2rtc's JSON line), which the binary fills with a
second tracing layer beside the stdout one (`apps/oxrtc/src/logging/memory.rs`),
and `/api/restart` and `/api/exit`, which hand a `Command` to the binary once
their answer's body has been written (a body that sends it when it is
dropped). `apps/oxrtc/src/supervisor.rs` loops on it (`serve`: what stops it is the
caller's, one cancellation token, set by Ctrl+C or SIGTERM in `main.rs` and by
the service control manager's Stop in `service.rs`): a restart shuts the
`App` down, loads the file again and starts a new `App` in the same process
(from the configuration that ran before when the file's cannot start: a port
another program holds); an exit shuts it down and returns the code.

The command line (`apps/oxrtc/src/cli.rs`, D63) is go2rtc's: `-c` any number
of times (at most 16) makes a list of `config::Layer`s - a file, an inline
YAML or JSON text, a `key.sub=value` - which `config::load_layers` merges as
`PATCH /api/config` merges and reads as one document (`config/layers.rs`; one
file is read as it is); `main.rs` looks for `oxrtc.yaml`, then `go2rtc.yaml`,
when there is none and the first file is the one `Launch.config_path` names.
`--check` is `check.rs` (the parser of `POST /api/config?check`, `config::validate`,
and the listen addresses); `-d` is `daemon.rs`.
The keys the parser accepts are also data: `config/keys/` (`mod.rs`, one file per section, `not_read.rs`) is the registry, one `Key` per path with its `Kind`, default, secret mark, summary and `Reload`; `apps/oxrtc/tests/registry.rs` holds it to the parser both ways (every key the parser's match arms name is a row, every row's valid samples parse, every refused sample is refused naming the key and not the value) and `docs_configuration.rs` holds the page to it (F22KY1, D151).
The JSON Schema of the file is generated from the registry (`config/schema.rs`, with `schema_kind.rs` for what each `Kind` allows and
`schema_paths.rs` for one path of `paths:`, read from `paths_keys::KEYS`, the table the parser already reads): `oxrtc --schema` prints it,
`GET /schema.json` and `GET /api/schema.json` (`control::schema`, one `OnceLock` of text) serve it behind the API's credential, and
`docs/oxrtc.schema.json` is the committed copy `the_committed_schema_is_current` holds to the generator. `scripts/check_schema.py` (the
`jsonschema` library: every example of the documents, 39 mistakes, go2rtc's own documentation) and `scripts/check_schema_lsp.mjs` (the real
YAML language server over stdio) are the proofs that need a Python and a Node the repository does not depend on (F22KY2, D151).
Each FILE layer is read as `layers::read_expanded`: its `env:` section is learned from the raw text, then 
`${NAME}` and `${NAME:default}` are replaced (`config/expand.rs`: the grammar, the lookup in the order `env:`, 
`$CREDENTIALS_DIRECTORY`, the process, the limits; `config/expand_yaml.rs`: the line walk that writes each value as the 
scalar it stands in, D132) and every value found is registered in `oxrtc_core::secret_values`, which `spec::redact` 
and `SourceSpec::redacted` apply after their URL pass. An inline document and a `key=value` are not expanded. The check 
paths (`config::validate`, `parse_file_text`, the write-time check of `config_file.rs`) expand with a context that 
registers nothing. The fuzz target `config_expand` is `fuzzing_expand.rs`.
What was loaded can be shown and checked (F22LD3, D165). `config/provenance.rs` replays the merge on a tree of source numbers, so that
`LoadedTree` carries the source of every leaf (`provenance`) and the name of each source (`sources`); `config/print.rs` builds an
`Effective` from the merged tree (the registry's defaults filled in for what nobody set, then the secrets hidden: every registry row
marked secret, every `env:` value, and `spec::redact` over the rest), writes it as YAML with a trailing `# source N: ...` or `# default`
on each leaf, or as JSON with its provenance, and `refuse_masks` stops a load that meets `***` where a credential belongs;
`config/view.rs` is the cell (`EffectiveView`) the binary hands to the API (`Launch::effective`, `ApiState::with_effective`) and the
reload engine refreshes at each accepted reload, which `GET /api/config?effective` reads. `app.strict` (`config/app.rs`) and the
`is_strict_warning` of `layers.rs` make an unknown key or an unset `${NAME}` an error at the end of every load. `apps/oxrtc/src/check.rs`
is `--validate-conf` (the load, then what a start checks before it binds, then every stream's specs) and `main.rs` prints with
`--print-config`. The fuzz target `config_print` is `fuzzing_print.rs`.

The environment is the last piece of every load (F22KY3, D186). `config/secrets.rs` registers the bare credentials (`Text` rows marked `secret`) whatever source holds them. `config/overrides.rs` matches each `OXRTC_*` variable
against the rows of the key registry (a pattern per row: its literal head and tail, one wildcard for a name or an index),
`overrides_value.rs` reads the text by the row's `Kind`, `overrides_paths.rs` reads `OXRTC_PATHS_<NAME>_<KEY>` against the table
of `paths_keys.rs`, and `layers::load_layers_tree_with` merges one piece per key over the files, with the variable's name as the
source of its leaves. `apps/oxrtc/src/main.rs` lets a start with no file run on the environment alone. The fuzz target
`config_env` is `fuzzing_env.rs`.

### The configuration and the media routes of P7 (D69)

| File | What it does |
|---|---|
| `crates/api/src/config/preload.rs` | `preload:` (go2rtc's): name to query, read by `Want::from_query`; `App::start_with` hands it to `ApiState::hold_preloads`, which `Preloads::keep` runs as one task per entry (at most 8 asking at once, 2 s doubling to 60 s until held, ended by a release, a request or the stop). `PUT`/`DELETE /api/preload` write it back through `config_file::persist_preload` and `config_patch::patch_entry` (the streams' writer made generic over its section) |
| `crates/api/src/config/timeouts.rs` | the API's four deadlines and the RTSP server's three, and `rtsp.pkt_size`; `ApiTimeouts::{request, slow}` are the router's `TimeoutLayer`s, `serve_limits` the listener's, `check` holds them against one another and against `hls.max_wait_seconds`; the RTSP server's `RtspServerConfig` takes the rest, and `Packetizer::with_max_payload` the size |
| `crates/api/src/config/hls.rs`, `hls/window.rs` | `hls.segment_ms`, `hls.part_ms`, `hls.segment_count` become `HlsLimits::{segment, part, segments}`, which `hls::open` lays over the session's `Settings` (`Settings::cut_by`) |
| `crates/api/src/config/filters.rs`, `crates/webrtc/src/{filters,names}.rs` | `webrtc.filters` and the forms of `webrtc.candidates`: `Filters` choose the addresses `host_candidates` finds and advertises and `LocalCandidates::networks` the transports; `Extras` sorts the entries into addresses, names (resolved at `bind` and by `resolve_loop` every 5 minutes) and `stun:` (expanded at each answer from the STUN servers' mapped addresses, `Shared::local_candidates`); `socket::bind_udp_in` takes the UDP port of `udp_ports` |
| `crates/mp4/src/patch.rs`, `crates/api/src/mp4_picture.rs` | `stream.mp4`'s `rotate` and `scale`: the init segment walked as a box tree, the video track's `tkhd` matrix set, a `pasp` set or added (the boxes around it grow); the query's values read as go2rtc reads them, what it reads as nothing set aside and logged (`unread.rs`); and Safari's `301` to `stream.m3u8` |
| `crates/ffmpeg/src/raw.rs`, `raw_options.rs`, `y4m_out.rs`, `crates/core/src/raw_video.rs`, `crates/api/src/y4m.rs`, `apps/oxrtc/src/backends.rs` | `stream.y4m`: `RawVideo` (the stills' stdin feed, one process a reader, 4 at once) behind the API's `RawVideo` trait, its chunks written by `rawout::RawBody` under slots of their own (4, 2 an address). `oxrtc_core::raw_video::RawOptions` (shape, `PixelFormat`, `fps`, `max_pixels`) is what the query asks; `raw_options.rs` makes FFmpeg's `-vf` chain of it (rate, shape, the scale down to the pixel bound); `y4m_out.rs` is the one parser of the file (the header, then a `FRAME` walk by the header's frame size, fuzz target `y4m_header`), applied to FFmpeg's bytes as they pass (D225) |

The viewer routes go2rtc resolves with `GetOrPatch` (`/api/ws`,
`/api/frame.jpeg`, `/api/stream.mp4`) read their `src` through
`streams::get_or_patch` (`Query::stream_or_patch`, `ws::conn::Context::stream`):
the stream it names, or, while stream changes are allowed, the stream `name`
set to read it through the hub's `upsert`. `crates/api/src/cross_site.rs` is a
layer under the authentication: a request that may change the server (any
method but `GET`, `HEAD`, `OPTIONS`) from a page `api.origin` does not let open
`/api/ws` (`ws::OriginPolicy`) is refused `403`, and a `GET` whose
`Sec-Fetch-Site` names another site never sets a stream from its `src`.
`crates/api/src/cors.rs` is the outermost layer, above the authentication:
with `api.origin: "*"` it puts go2rtc's three `Access-Control-Allow-*`
headers on every answer (with `If-Match` allowed and a WHEP answer's
`Location`, `Accept-Patch` and `ETag` exposed, D55) and answers a CORS
preflight `204` itself (D54), except on `/api/config`, which it leaves
untouched (D56); with a list of origins it does the same for a page of a
listed origin, that origin echoed, and adds `Vary: Origin` to every answer
(D59); go2rtc's other values pass every request through untouched.
`crates/api/src/origins.rs` holds what both read (D59): `OriginPolicy` (the
four forms of `api.origin`, `allows` for the websocket and the cross-site
layer, `listed` for the CORS layer and a `GET`'s `src`), `Origin` (one
`scheme://host[:port]`, its default port and `*.` wildcard, the same reader
for the file's entries and a page's `Origin`, fuzzed with the policy:
`fuzz/fuzz_targets/origins.rs`, `fuzzing::origins`) and `Framing`
(`api.frame_ancestors`, the policy's `frame-ancestors` directive);
`config/origins.rs` reads both keys from the file, a single value or a list,
32 origins at most.

`crates/api/src/auth.rs` takes the request's `Authorization` (Basic or the
token) and, failing it, the web interface's session cookie (D58,
`crates/api/src/login.rs` and `session.rs`): `POST /api/login` and
`/api/logout` are merged outside the authentication with the login page's
files, and `GET /api/login` (whether the cookie names an open session, which
credentials a login takes; never `401`); the cookie is named by the port the
`Host` names (`session::cookie_name`); a login checks the credential in constant time, under `Logins`
(failures per address group and in all, per window; a login is counted as failed
when it is let in, before its body is read, and given back once it succeeded or
was no login, so that logins sent at once meet the count of the ones before them) and opens a session in
`Sessions` (bounded, idle and lifetime ends, constant-time lookup); the
cookie is taken only from a page of this server (`Sec-Fetch-Site`, or the
`Origin` without it); a navigation to a page without a credential is sent
`303` to `login.html` (where Basic is set and no ended session shows, `401`
Basic with a page that goes there when the prompt is cancelled); a page's own request is challenged `Bearer` (no
browser prompt). `ApiState::with_login_limits` sets the bounds
(`LoginLimits`); the cookie and the login body are fuzzed together
(`fuzz/fuzz_targets/login_request.rs`, `fuzzing::login_request`).

`Auth::Users` (F20H3, D220) puts the API's principals in an
`oxrtc_core::auth::Authorizer`: `auth.rs` hands the request to
`authz/gate.rs` (the middleware), which reads who it is (the `Authorization`
header, else the session cookie, else nobody), asks `authz::routes::resolve` what
the route needs and the grant whether it may (`Grant::allows_through`, by the
check's own protocol); `login.rs` identifies a login with
`Authorizer::identify`, any principal included, and `session.rs` keeps the
`Grant` in the session (`Sessions::open_with`, `lookup`), ended at its
`expires_at` or when `is_current` turns false; `streams::list` filters its
listing by the grant it finds in the request's extensions. The legacy
variants (`Credentials`, `Unauthenticated`) keep their own path unchanged.
`GET /api/auth/whoami` and the `user`, `actions`, `expires` of `GET
/api/login` say who the grant is.

## The path sections of the file (`crates/api/src/config/paths*.rs`, N-PATHS-REGEX PF1, D141)

`paths:` and `pathDefaults:` are read by five files, none over 470 lines.
`paths_keys.rs` is the table of keys: one line per key of MediaMTX 1.21.3's
`Path` struct (family, value kind, default, deprecation), plus oxrtc's four;
the parser, the closest-key suggestion, the defaults and the documentation test
(`apps/oxrtc/tests/docs_paths.rs`) all read it. `apps/oxrtc/src/paths.rs` (PF2, D196) is where `streams:` and `paths:` meet: `plan(config)` gives the streams to create, the names to hold from the start and the notes of what is read and not served yet; `App::start`, `check::check_config` (so `--validate-conf` and a reload candidate) and `add_streams` all use it, and it builds every source template with a sample name. `apps/oxrtc/src/paths_live.rs` (D250) runs the same `plan` over a change made through `/api/paths/config` and applies it to the hub. `paths_value.rs` reads a value
of each kind as MediaMTX does (the YAML 1.1 words `yes/no/on/off`, Go durations
with a day unit, sizes, the `forward:` and `alwaysAvailableTracks:` lists, the
word `<redacted>` refused). `paths.rs` is `PathsSection {defaults, entries}`,
each a `PathPartial` (the keys a file gave, a `Debug` that prints no secret),
the name rules and `effective()`, the merge of defaults and entry that falls
back to MediaMTX's default. `paths_rules.rs` is `path.go`'s `validate`, run on
that merge so an entry valid alone is refused if the defaults break it, with
MediaMTX's words. The corpus of 226 files and MediaMTX's verdict on each
(`scripts/paths_files.py`) is the contract. Nothing here reaches a stream: PF2
builds the table from it.

`paths_conf_json.rs`, `paths_store.rs` and `paths_config_routes.rs` (N-PATHS-REGEX PA2, D191) are the path configuration API.
`paths_conf_json.rs` writes a path's configuration as MediaMTX's JSON (every key with its value in force, the durations as Go prints them with a day
unit, the sizes as `bytefmt` does, secrets hidden) and reads a request body as Go's decoder reads it, then through the file's own value parser (`paths_value.rs`).
`paths_store.rs` is `AddPath`, `PatchPath`, `ReplacePath`, `RemovePath` and `PatchPathDefaults` as functions of a `PathsSection`, the whole result checked by
`paths_rules::check`, and the `PathsBackend` trait: `current()` and `update(next)` under one lock, the seam where the table is applied
and where PF5 will write the file; `MemoryPaths` applies nothing (the routes' tests), and the binary's backend is `apps/oxrtc/src/paths_live.rs` (D250): the start's `plan` read again, `Hub::set_paths`, the entries that are streams created, repointed, held or removed. `paths_config_routes.rs` has the routes, the switch, the Content-Type, the
bound and the pace per address; PA4's `/v3` mounts the same `submit`. Fuzz target `paths_body`.

`paths_table.rs`, `paths_resolve.rs` and `paths_resolve_routes.rs` (N-PATHS-REGEX PA3, D219) are the dry run. `paths_table.rs` is the one conversion of the file's
`PathsSection` to the core's `PathTable` (the typed fields from the keys they name, every other key a slot of its family, a text that may hold a credential a `Secret`),
with a cache that compiles the patterns once per version of the section; `paths_resolve.rs` asks that table what the hub will ask it and the hub's own `check` for
the sources, and answers the entry, the captures, the expanded sources (redacted), the settings, the keys not applied yet and the first reason a name is refused;
`paths_resolve_routes.rs` is `GET /api/paths/resolve` (the credential, 64 questions a minute per address, 1,024 bytes). The binary fills the hub's table with the same conversion (`core_table`, PC3).

## Reload: apply a changed file without stopping what it does not touch (`apps/oxrtc/src/reload/`, F22RL1, D109)

`POST /api/reload`, SIGHUP on Unix and the file watcher (F22RL2, D150)
ask one task - `reload::serve`, one per running `App`, started by
`supervisor.rs` next to the server and ended before it - to read the
configuration again. The API side is `crates/api/src/reload_routes.rs`: a
`ReloadHandle` holding the sending end of a channel of one, a one-at-a-time
flag (`409`), the time the last reload started (`429` with `Retry-After`
inside `app.reload_min_interval_ms`) and the ring of the last 16 reports
that `GET /api/reload` answers from; the engine never reaches back into the
API crate's state, and the API crate never sees the engine's types - the
report (`ReloadReport`) is the whole interface.

| File | What it holds |
|---|---|
| `reload/mod.rs` | the contract: `Component`, `Prepared`, `Change`, `Applied`, `Refusal`, `Trigger` |
| `reload/engine.rs` | `Engine::run`: load and validate the candidate, diff by key path, ask each component, report |
| `reload/plan.rs` | `leaves`, `diff` (the changed key paths of two merged documents) and `plan` (who answers for each); pure, the planned fuzz target |
| `reload/streams.rs` | `StreamsComponent`: `streams:`, file to file, through `Hub::upsert` and `Hub::remove` |
| `reload/limits.rs` | `LimitsComponent`: the nine limit keys of `api:`, `webrtc:` and `rtsp:` through `Hub::set_limits` (D147); the core holds its limits in one `LimitsCell` that the hub, every stream and every slot read |
| `reload/api_settings.rs` | `ApiSettingsComponent`: the credential, the `api.allow_*` permissions, `api.origin`, `api.frame_ancestors`, `api.web_ui`, `api.reported_version` through `oxrtc_api::SettingsHandle` (D187): one swap, a changed credential ends the web login sessions; `crates/api/src/live.rs` holds `Live<T>` and `Settings`, which every handler reads once at its top (`ApiState::settings()`) |
| `reload/log.rs` | `LogComponent`: `log.level` through the logger's `LevelSetter` |
| `reload/serve.rs` | the task: the channel, SIGHUP, the watcher's poll, the log line, the report ring |
| `reload/track.rs` | `Tracker`: the watcher's decision from stamps and times alone (no clock, no file system): settle time, the 10 s bound, the reload interval, a vanished file is no change; held by a proptest |
| `reload/watch.rs` | `Watcher` (the stamps of the `-c` files and of `$CREDENTIALS_DIRECTORY`, the content hash, the snapshot taken before a reload reads) and `WatchComponent` (claims `app.watch`, `app.watch_poll_ms`, `app.watch_settle_ms`) |

**The candidate** is read by `config::load_layers_tree` (every `-c` piece merged as a
start merges them, with the merged tree kept beside the typed `Config`), then
checked as a start checks it: `Auth::from_config` and `check::check_config` (the
listen addresses, the certificates, the transport this build does not do yet -
the function `--check` already ran, now shared). A candidate that fails any of it
changes nothing and is reported under the component `load`.

**The unit of change is the key path** in the merged tree, never the typed
`Config`: a mapping key is a dotted step, a list is one leaf. The engine keeps
the tree of the last candidate accepted (what the next is diffed against to find
who is asked), the tree the process started with (what an unclaimed key is
compared with, so that it stays "pending restart" in every report until the
file says what the server started with again) and, per component, the
`Config` it last committed against.

**The watcher** (`reload/watch.rs`, `reload/track.rs`, D150) polls: no event
dependency (`notify` is CC0 and `deny.toml` allows none; polling also survives a
Docker bind mount, a network file system and a Windows share mode). `serve`
sleeps `app.watch_poll_ms` between looks as one more arm of its `select!`, and a
look is a `spawn_blocking` of a few `metadata` and `canonicalize` calls. The
`Tracker` turns the stamps into `Idle`, `Waiting` or `Reload`; a reload is
asked only after the stamps stayed for `app.watch_settle_ms` (or 10 s of
continuous change), at most once per `app.reload_min_interval_ms`, and only if
the content hash moved. Every reload, whoever asked for it, takes a snapshot
BEFORE it reads and hands it to the watcher afterwards, so a write that lands
while the engine reads is a change at the next look and a reload by the API is
never repeated by the watcher. The settings are a `tokio::sync::watch` channel
that `WatchComponent` writes on commit: turning the watcher off or on in the
file takes effect after that reload.

### Contracts for other lanes

A part of the server that can take a change live implements `Component` and is
registered in `supervisor.rs` (`engine.register(Box::new(..))`):

- `prefixes()` lists the key paths it answers for (`&["streams"]`,
  `&["log.level"]`): a changed path equal to one, or under one at a `.`, is
  its own. The first registered component to claim a path has it alone; a path
  nobody claims is pending restart, never ignored and never half applied. A
  section a lane adds needs no code in the engine, only its component's
  prefixes.
- `prepare(&Change)` validates and builds; it has no visible effect, it is cheap
  when nothing moved for it, and it is safe to call again with the same
  candidate. `Change.old` is the configuration the component last committed
  against (the file's side of the delta - never the running state), `Change.new`
  the candidate, `Change.keys` the changed paths under its prefixes (its prefixes
  themselves on a retry). `Err` keeps the component exactly as it was.
- `Prepared::commit` makes it visible and cannot fail as a whole. A part
  refused (a stream no driver takes) is returned in `Applied.refused` with its
  key and a reason, the rest takes effect, and `Applied.baseline` says what the
  component is now at when that is short of the candidate (a refused stream
  stays at its old entry). A component whose last prepare or commit was
  refused is asked again at the next reload whether or not the file changed.
- Idempotence is the component's: `Hub::upsert` with the sources a stream already
  has changes nothing, which is why the API writing the file and then a reload
  reading it does not flicker; F10's publish diff and F19's recording manager
  register against this the same way.

Errors reach the report through `oxrtc_core::spec::redact`; a report names key
paths and never a value.

## The web interface (`crates/api/src/web.rs`, `crates/api/src/web/`, M5 F8)

oxrtc's own pages, written for it (go2rtc's were read for what an operator
does with them, never copied): plain HTML, one style sheet and plain scripts,
no framework, no build step, nothing fetched from another site, embedded in
the binary by `include_bytes!` (`web.rs`'s `ASSETS`). `web::router` gives
each file a `GET` route (`HEAD` with it) at go2rtc's page names and under
`/ui/`, merged into the API's router under its authentication and its
cross-site layer - but the login page, its script, the style sheet and the
icon (`Asset::public`), merged outside it (D58) - unless `api.web_ui: false`
(`ApiState::with_web_ui`).
Every answer carries the Content-Security-Policy of `content_security_policy`
(no inline script or style, no `eval`, the request's own host for `ws:` and
`wss:` when it is a plain authority, `frame-ancestors` from
`api.frame_ancestors`: `Framing::directive`, given to `web::router` once),
`nosniff`, `X-Frame-Options: SAMEORIGIN` and an `ETag` (FNV-1a of the bytes; `304` on `If-None-Match`). The pages
speak only to the API: what they show and do is what any client can (D50).

| File | What |
|---|---|
| `web.rs` | the files, their routes, their headers (the policy and the tag of any `Host` and `If-None-Match` fuzzed: `fuzz/fuzz_targets/web_headers.rs`, `fuzzing::web_headers`) |
| `web/login.html`, `login.js` | the login (D58): the token, or the user name and password, `POST`ed once as JSON to `/api/login`, never stored; straight on to `next` (a page name of this server only) when `GET /api` already answers; the wrong-credential and limit messages |
| `web/common.js` | `OX`: an element builder that writes text, never HTML; `api` (`fetch` with the server's words on a refusal, the login page on a `401`), *Log out* in the header where `GET /api` says `session: true`, the footer (`GET /api`: version, uptime, output memory, the file), `data-needs` (an element shown only where `GET /api`'s `allow` says the route answers, removed otherwise), the copy button (the clipboard API on a secure page, a selection otherwise), the polling that pauses while the page is hidden, the modal question (`<dialog>`) |
| `web/index.html`, `streams.js` | the streams (`GET /api/streams` each second): sources with their state, codecs and error, viewers, play (several at once, in the modes ticked), links, edit, delete; a row's cell written again only when what it shows changed (focus and open details kept); a source a slate stands in for carries a badge `slate: away 00:02:10` (the cause and a clock that runs by itself between two refreshes; `slate: forced (set)` for a maintenance slate waiting for a reader) and the stream a **Slate** button that asks for a message and a time (`POST /api/slate`) or, while one is set, **Lift slate** (`DELETE /api/slate`), behind `api.allow_stream_changes` like Edit and Delete (F24P3, D215) |
| `web/stream.html`, `session.js`, `player.js` | the player (`player.js`: the players, go2rtc's query; `session.js`: one attempt in one mode and what the browser can play): what the browser has is read once (`RTCPeerConnection`, `MediaSource` or `ManagedMediaSource` and the codecs `isTypeSupported` takes, `canPlayType` of HLS), never its `User-Agent`; WebRTC (WHEP: `POST /api/webrtc`, the resource deleted at the end), MSE (`/api/ws`'s `mse`, the buffer held near its live edge and trimmed), HLS (`hls.js` over MSE, the browser's own where it has no MSE), MJPEG (`stream.mjpeg` in an `<img>`), tried in that order (or go2rtc's `mode`, the n-th the n-th `src`'s, `webrtc/tcp` with the answer's UDP candidates left out, `mp4` as MJPEG), each until its first picture (30 s at most), the next on failure, the same again after a pause that grows to 15 s when one stops; the mode shown and forced by hand; a `src` that names no stream of this server played only once the operator clicks for it (its `/api/ws` and `frame.jpeg` would set a stream from it: a link of another site must not) |
| `web/hls.js` | `OXHls.Reader`: this server's fMP4 playlists read over MSE - the master's `CODECS`, the init segment, then each complete segment from the newest, the playlist read again at 0.4 of its target duration |
| `web/links.html`, `links.js` | every address of a stream (the player in each mode, WHEP, `/api/ws`, `stream.mp4`, `frame.mp4`, `stream.m3u8` in both forms, `stream.mpd`, `stream.mjpeg`, `frame.jpeg`, RTSP on the port `GET /api` gives, an FFplay line, the state, the probe, the graph), each with a copy button |
| `web/add.html`, `add.js`, `add_finders.js`, `add_virtual.js` | add or edit a stream (`PUT /api/streams`; a rename with `from=` then `DELETE` of the old name), a name another stream holds replaced only once the operator says so, a `derived` source (the MJPEG transcode) never offered as one of the stream's, the schemes this server reads, the probe of what was saved; `add_finders.js` (`OX.addFinders`, F16 FFAPI3) the Devices, Hardware and Files buttons over `GET /api/ffmpeg/devices`, `/hardware` and `/files` (a table with headers, the hardware rows as an OK or ERROR badge with FFmpeg's error text, a message for 403 naming the key, 404, 503 and 504, a Files button only where `GET /api/ffmpeg` says a root is named and this build reads a file (`inputs.files`), and a line saying which FFmpeg this is and its video encoders) and a Use that puts the row's source into the first empty field, the `...` of a hardware row selected; `add_virtual.js` (`OX.addVirtual`, `OX.virtualSource`) the test-pattern builder that writes `ffmpeg:virtual?video=testsrc&size=..&rate=..#video=h264` (and `#drawtext=` for the clock) in go2rtc's words; shown only where `inputs.virtual` is true (its clock only with `inputs.drawtext`); neither opens anything: the form's `PUT /api/streams` makes the stream |
| `web/config.html`, `config.js` | the file (`GET /api/config`), read only unless `allow_config_write`; Check (`POST /api/config?check`, the place of a parser's error selected), Save, Save and restart, read again, download; a line-number gutter |
| `web/log.html`, `log.js` | `GET /api/log` every 2 s, by level and words, newest first or not; clear, download |
| `web/net.html`, `net.js` | each stream's sources and viewers drawn in SVG (and as a list), `streams.dot` linked |
| `web/hooks.html`, `hooks.js` | the web hooks (F23 HKB2): a tab bar (Endpoints, Deliveries, Catalogue, Test; `role=tablist`, arrow keys, the tab in the `#fragment`) over `GET /api/hooks` every 2 s, `/deliveries` (while that tab is open), `/catalog` once and `POST /api/hooks/test`, `/flush`; every element built by `el()` and `textContent`, so a receiver's words are text; the Test form built once so a refresh does not wipe it; no hooks: a notice and a sample section |
| `web/paths.html`, `paths.js` | the paths page (N-PATHS-REGEX PA3): `GET /api/paths/table` (entries in lookup order, live streams placed in them) redrawn only on a change, the dry run's box (`GET /api/paths/resolve`), add, edit and delete through `/api/paths/config` when `allow.path_changes`; `links.js` adds the entry that serves the stream; text by `textContent` only |
| `web/recordings.html`, `recordings.js`, `recordings_timeline.js`, `recordings_parts.js`, `recordings.css` | the recordings page (F19B3): `recordings_parts.js` the pure half (RFC 3339 to milliseconds, spans merged, the local day, zoom and pan kept inside the day, the axis, where playing starts, the clip, the `get` address, a file name; read by `node tests/browser/recordings_parts.mjs`), `recordings_timeline.js` one SVG (spans, now, cursor, clip and two handles made once so a drag survives a redraw, wheel, pointer and keys), `recordings.js` the page over `GET /api/recordings`, `/list` (followed by offset while `Link` says there is more) and `/get` in a `<video>`; every element built by `el()` and `textContent`, relative addresses; proven in headless Edge by `scripts/recordings_page_proof.mjs` over `crates/api/examples/recordings_page_stand_in.rs` |
| `web/publish.html`, `publish.js`, `publish_capture.js`, `selftest.js`, `whip.js`, `whip_parts.js` | the browser as a camera (D106, D227): `publish.js` the form, the device lists (`enumerateDevices`, refreshed on `devicechange`), the settings, the state and the numbers each second, the explanation of an insecure page, and the life of a session (a camera, a screen or a microphone switched while publishing by `replaceTrack`, Mute picture and Mute sound by `track.enabled`, the screen wake lock, a capture a phone paused taken again when the page is back, a warning when a codec is listed and no picture leaves); `publish_capture.js` the sources (camera, microphone, screen asked first so its picker keeps the click, screen sound mixed with the microphone by an `AudioContext`) and the plain-words errors; `selftest.js` the self-test report a person copies (the browser, its codecs, what it supports, no device name); `whip.js` `OXWhip.WhipPublisher`: one offer after ICE gathering (2 s at most), `POST` as `application/sdp`, `Location` resolved and kept only for the endpoint's origin, `PATCH` of late candidates when `Accept-Patch` is said, `DELETE` on stop, failure and `pagehide`, redialled after 1, 2, 4, 8, 16, 30 s on a failure that is not a refusal; `whip_parts.js` the pure part (the codec order, `reorderOffer` - the offer's own m-line put in order for a browser whose transceivers have no `setCodecPreferences` -, `rejectedKinds`, the hints for each refusal, the RFC 8840 fragment, `summarise` of `getStats()`). The endpoint is fixed to this server's `api/webrtc?dst=` in `publish.js`. `web.rs` serves `publish.html` with its own `Permissions-Policy` and `media-src ... mediastream:` |
| `web/talk.js`, `talk_parts.js` | the player's Talk button (F12B3, D261): a connection of its own on `/api/ws?src=` with one sending audio line (the picture never restarts for it, whatever way it is watched), push-to-talk with the button or Space, a device chooser (`replaceTrack`), a level meter, a line fed by the server's `talk` messages; `talk_parts.js` is the pure part |
| `web/webrtc.html`, `webrtc.js`, `webrtc_parts.js`, `webrtc.css` | go2rtc's page names (F11 WHIPW2, D201): `webrtc.js` the page (one `RTCPeerConnection`, the camera, microphone or screen the `media` query names added `sendonly`, `video` and `audio` added `recvonly`, the WebSocket of `/api/ws` with the page's own query, candidates held until the offer has gone, a notice over the video, Try again); `webrtc_parts.js` (`OXMagic`) the pure part (`plan` of the `media` value, `pageLink` of `links.html`, `captureError`, `socketUrl`, `role`); the secure-page explanation is `OXWhip.secureNotice` of `whip_parts.js`, shared with `publish.js`. `links.js` adds the "WebRTC Magic" radio group and, for a stream with a `publisher:` source, the publish links; `streams.js` a Publish button on such a stream; `index.html` a "Camera from this browser" button; `add.js` a "Publisher stream" button. `web.rs` gives both `publish.html` and `webrtc.html` the capture `Permissions-Policy` (`CAPTURE_PAGES`) |
| `web/style.css`, `icon.svg`, `logo-light.svg`, `logo-dark.svg` | light and dark by `prefers-color-scheme` (the colours and logos of [BRAND.md](BRAND.md)), a phone's width (the tables as cards), visible focus, touch-sized targets on a coarse pointer |

`GET /api` gives what the pages need beside go2rtc's keys (`uptime_seconds`,
`allow`, `log`, `web_ui`: `control::info`); `POST /api/config?check`
runs a write's checks alone (`config_file::check`); a `PUT /api/streams`
source that is exactly the redacted form of one of the stream's (or `from`'s)
stands for it, its password kept (`streams::kept_secrets`), since the API
never shows a source's credential to the editor that sends it back.

## Fragmented MP4 (`crates/mp4`)

A `Writer` is built from a subscription's track list and gives an init
segment (`ftyp`, `moov` with one `trak` per track and `mvex`/`trex`) and media
fragments (`moof`: `mfhd`, one `traf` per track with samples - `tfhd` with
the base at the `moof`, a 64-bit `tfdt`, `trun` with each sample's duration,
size, flags and, when a decode time differs, its signed composition offset -
then one `mdat`). A new track list (a source that reconnected with other
parameter sets) takes a new writer.

| File | What |
|---|---|
| `writer.rs` | `Writer`, `Fragmenting` (every frame, per group of pictures, per duration with a cut at each keyframe), `Fragment` (independent or not, its `Span` on the core's timeline); `track_init_segment`, one track's init segment alone under its own id (DASH's adaptation sets) |
| `timing.rs` | decode times contiguous per track, durations that follow the source (D38) |
| `track.rs` | a track's sample entry, codec string and clock; a frame to a sample |
| `h264.rs`, `h265.rs` | the SPS fields the entries need, `avcC`, `hvcC`, `avc1.PPCCLL`, `hvc1.P.C.TL.B` |
| `aac.rs`, `opus.rs` | `esds` and the codec string from the `AudioSpecificConfig` the core reads (`oxrtc_core::aac`, shared with the MPEG-TS writer); a packet's duration from its table of contents and `dOps` |
| `flac.rs` | G.711 and L16 as FLAC frames of verbatim subframes, `dfLa` |
| `init.rs`, `fragment.rs`, `boxes.rs` | the boxes (the bit reader of the parameter sets and the H.265 profile, tier and level are the core's, `bits.rs` and `h265.rs`) |
| `reader.rs`, `reader_fragment.rs`, `fuzzing.rs` | tests and fuzz targets only: an independent reader of what was written, and the harnesses of `mp4_reader` and `mp4_writer` |
| `read/` (`mod.rs`, `init.rs`, `entry.rs`, `scan.rs`, `scan_part.rs`, `summary.rs`, `mvhd.rs`, `input.rs`, `cursor.rs`) | the production reader (F19S2, D156), public: `Init::parse`/`read` (`ftyp`+`moov`, 8 tracks, `mtxi`, each track's sample entry and its core `TrackInfo`), `Scanner` over `ReadAt` (every sample's place, a torn last part dropped, `valid_len`), `summarize` (duration from the parts), `patch_mvhd_duration`; written apart from the writer and from `reader.rs` |
| `fuzzing_read.rs` | the harness of `mp4_scan`: any bytes into `oxrtc_mp4::read` |

| Track | Sample entry | Codec string |
|---|---|---|
| H.264 | `avc1`, `avcC` (with the high profiles' chroma and depth) | `avc1.64001e` |
| H.265 | `hvc1` (or `hev1`), `hvcC` with the VPS, SPS and PPS arrays (complete for `hvc1`, not for `hev1`) | `hvc1.1.6.L120.90` |
| AAC | `mp4a`, `esds` | `mp4a.40.2` (the object type) |
| Opus (48 kHz, 1 or 2 channels) | `Opus`, `dOps` | `opus` |
| G.711 A-law, mu-law, L16 | `fLaC`, `dfLa` | `flac` |

Motion JPEG has no entry here. `supported` says what `Writer::new` takes, or
will once a missing configuration arrives (no Motion JPEG, no Opus beyond two
channels or off 48 kHz, no PCM beyond eight channels), so that an egress
keeping the tracks it says yes to never builds a writer that fails. Every input is a
camera's or a source's: the parameter sets are read with a bounds-checked bit
reader, a frame the box format cannot carry (length prefixes that do not add
up, an Opus packet with no valid table of contents, PCM that is not whole
samples, over 16 MiB, a composition offset beyond 32 bits) is refused with an
`Mp4Error` and changes nothing, and a fragment is closed before 4096 samples
or 32 MiB. Proven against a reader of its own (unit tests, two fuzz targets),
against FFmpeg (`tests/ffmpeg.rs`: ffprobe reads the codecs, one packet per
frame and the source's own times; ffmpeg decodes without an error; A-law as
FLAC decodes to FFmpeg's own A-law samples; B-frames keep their presentation
times) and in headless Edge's MSE (`tests/browser/mse.mjs`, by hand; the
crate's README).

## Raw byte streams (`crates/rawfmt`)

A raw source is a byte stream whose format nobody told, or somebody did
(`#format=`). `sniff(&[u8]) -> Sniff` is pure: `NeedMore(n)` (the input must
reach `n` bytes, more than it has and at most 64 KiB, before the verdict can
move), `Is(Format, skip)` (the format, and the junk to drop before the reader
takes the input) or `Not`. **A verdict never changes with more bytes**: the
rules run in order, each answering yes, no, "refused" or "more first", and a
unit test cuts every format at every byte to hold it. `sniff_at_end` is the
same when the input ended: what waited for more decides with what there is (a
file of one ADTS frame, of two TS packets).

| Format | Told by (go2rtc `pkg/magic/producer.go` takes less) |
|---|---|
| MPEG-TS, strides 188, 192 (M2TS: sync at 4) and 204 | `0x47` again one stride on, three times (go2rtc: any stream whose first byte is the letter G, so an HTTP error page and `GET` are MPEG-TS) |
| H.264 or H.265, Annex B | `00 00 01` or `00 00 00 01` (up to 8 zeros), then a parameter set (whatever follows it) or three NAL unit headers that are one codec's (go2rtc: four bytes exactly at offset 0 and an SPS or a VPS as the first unit, else "unsupported header"); an MPEG program stream (`00 00 01 BA`) is named, never taken |
| ADTS | `FF F1` or `FF F9` and three headers whose lengths chain with the same fixed fields (go2rtc: two bytes) |
| WAV, Y4M, FLV | `RIFF....WAVE`, `YUV4MPEG2` and a space or a line end, `FLV` version 1 with the reserved flag bits clear and a header length of 9 |
| Motion JPEG | `FF D8 FF` (up to 8 fill bytes) and a marker a picture opens with; or the same behind junk within 4096 bytes whose first segment ends where the next marker begins (go2rtc: the first `FF D8 FF DB`, however it came) |
| multipart JPEG | `--boundary` (a name with a letter, no space first; up to 4 line-end bytes before it, up to two more delimiter lines after it), then header lines until a `Content-` one, or none and a picture, within 1024 bytes |
| raw PCM (`pcmu`, `pcma`, `l16/rate/channels`) | never: by hint only |

What is named and refused at once, from its signature (`identify`): an HTTP
response or request, a banner (SSH, SIP, RTSP), JSON, a web page, a PNG, a
GIF, a ZIP, a PDF, an Ogg, MP4, Matroska, AVI, MP3 and the other media this
build does not read. The error says **what it was, never a byte of it**
(`the source answered with an HTTP response, not media`, `the stream is a ZIP
archive, which this build does not read as a source`): go2rtc prints the first
four bytes in hex, so whoever adds a `tcp://` source learns the banner of
whatever answered. The first bytes go to the debug log only.

A `RawReader` takes bytes in pieces of any size (`push`, then `finish`) and
appends `Unit`s: `Tracks` (when known, again when they change), `Frame`,
`Discontinuity` and `Note` (a resync, a dropped unit: counted). It says what
it holds (`held`, which the pump keeps the peak of) and how its frames are
dated (`Dating::Arrival` for a bare bitstream, dated again by a paced pump as
it publishes a frame it may have held back; `Dating::Stream`: `received`
follows the stream's own clock, from the first frame, never later than now, so
sound and picture keep the offset they were made with whatever bursts the
network delivered them in). `Registry` maps a format family to a factory
(`register`); the formats of RAWF4 to RAWF7 are added to
`Registry::builtin` as they land (it holds H.264 and H.265 since RAWF2, ADTS, WAV and raw PCM since RAWF3), FLV by
the RTMP lane from `apps/oxrtc`, and a format with no reader is refused as `flv
is not supported by this build`. A reader also says whether the pump should hold
its frames to the stream's own pace (`paced`, asked at every frame): a stream
whose rate is known (a VUI's, `#fps=`) is paced by default, so a file served over
TCP plays at its own speed, and one whose rate is not is never delayed.

`Pump::run(input, PumpSpec, &ProducerSink, CancellationToken)` reads 64 KiB at
a time into one buffer: the head until the sniffer decides (`probe_bytes` 64
KiB, `probe` 1 s from the first byte, `stall` while there is none), then the
reader, handed the head whole. It holds that read and the reader's own bytes
and nothing else. The stream's own silence is `SourceError::Stalled` (the
stall timeout after the last frame), a stream that ends is `Ended`, an unknown
or truncated head `Protocol` or `Unsupported` (media this build cannot read
is not retried), a reader's error ends the source after the units it made. With
`pacing`, media is never published more than 1 s ahead of the wall clock (a
finite file served over HTTP plays at its own speed; a live source is never
delayed; a clock that steps 10 s from the wall clock is placed again, counted).
`PumpCounters` (bytes, frames, resyncs, errors, skipped bytes, clock jumps,
peak held, the format) are what `GET /api/streams` will report: no source runs
the pump yet (RAWNET and the ingest routes do), so no counter shows there today.

**H.264 and H.265 byte streams (RAWF2, D178).** `annexb.rs` is the NAL scanner
(only the open unit is held; a unit over the bound is dropped with its first
bytes kept, so the verdict on it does not depend on how the reads were cut);
`access_unit.rs` says what each NAL unit is to its access unit (`classify`:
slice, parameter set, delimiter, SEI, or not kept: filler, end of sequence,
prefix and extension units, layers above 0) and builds the length-prefixed frame
(at most 4096 units, 16 MiB or the sink's bound); `sps_timing.rs` reads an SPS
as far as the VUI's `timing_info` (and the slice head's field flags);
`dater.rs` dates the pictures (a rate counted in half periods so that nothing
drifts, or the pace of arrival over groups of pictures read together);
`bitstream.rs` is the reader that ties them: parameter sets seen are announced
as the track at the first keyframe and again when they change, nothing is
published before a keyframe, and a stream joined mid-way, a picture over the
bound and a stretch lost all end the same way (wait for the next keyframe, the
time of what was dropped still counted). B-frames come out in decode order.

**ADTS, WAV and raw PCM (RAWF3, D209).** `adts.rs` cuts frames where the header
says and believes one only when the header after it agrees (three in a row at the
start, one once the stream is known, a whole last frame at the end of a file);
garbage between frames is skipped to the next header that confirms and counted,
the `AudioSpecificConfig` comes from `oxrtc_core::aac::config_of_adts` (the one
place that builds it from a header), and every frame is dated by the samples
before it (`Dating::Stream`). `wav_source.rs` wraps `oxrtc_audio::wav::Reader`
(the bounded header parser stays the only WAV parser) and `pcm.rs` reads
headerless G.711 and L16 by hint; both cut 20 ms frames through one `Chunker` dated
by sample count. All three are paced: a file served over TCP plays at its own speed.

**Motion JPEG with no HTTP head (RAWF4, D259).** `mjpeg.rs` reads pictures one
after the other through `oxrtc_core::jpeg::Splitter`, and multipart parts
through `multipart.rs` (moved here from `oxrtc-http-client`, which now depends
on this crate for it). The pictures go out as they came, each a keyframe, dated
by `#fps=` (then paced) or by the pace they arrive at.

| File | What |
|---|---|
| `annexb.rs`, `access_unit.rs`, `sps_timing.rs`, `dater.rs`, `bitstream.rs` | the H.264 and H.265 byte-stream reader (RAWF2); each with its `_tests.rs` |
| `mjpeg.rs`, `multipart.rs` | the Motion JPEG readers (RAWF4) and the multipart parser, which `oxrtc-http-client` reads its webcams with too; each with its `_tests.rs` |
| `adts.rs`, `wav_source.rs`, `pcm.rs` | the ADTS, WAV and raw PCM readers (RAWF3); each with its `_tests.rs`; `pcm.rs` also holds the 20 ms `Chunker` the WAV reader shares |
| `format.rs` | `Format`, the `#format=` hint (`parse_hint`, names and aliases, the PCM forms with `/rate/channels`), `family` |
| `sniff.rs`, `sniff_video.rs`, `sniff_adts.rs`, `sniff_multipart.rs` | the rules and the verdict; `sniff_tests.rs` |
| `identify.rs` | the name of what a stream is when it is not one this crate reads |
| `reader.rs`, `registry.rs` | `RawReader`, `Unit`, `Dating`, `ReaderOptions`; `Registry` |
| `pump.rs`, `pace.rs`, `counters.rs` | the pump, the stream clock against the wall clock, the counters |
| `fuzzing.rs`, `fuzzing_annexb.rs`, `fuzzing_mjpeg.rs` (and `_adts`, `_pcm`) | the harnesses of `fuzz/fuzz_targets/raw_sniff.rs`, `annexb_stream.rs`, `mjpeg_raw.rs` (and the sound ones) and their proptest twins (`fuzzing*_tests.rs`) |

## MPEG transport stream (`crates/mpegts`)

A `Writer` is built from a subscription's track list: one program, its PMT
on PID `0x1000` and a PID per track from `0x100` (FFmpeg's numbers).
`tables()` gives the PAT and the PMT, one packet each, what an HLS segment
starts with; `push` gives a frame's PES cut into packets, the presentation
time always, the decode time when it differs, on the 90 kHz clock moved 0.7 s
ahead (`TIME_OFFSET`, FFmpeg's `muxdelay`) so that the program clock
reference, carried on the first video track (else the first track) at each
of its PES as its decode time without that offset, never runs ahead of a
decode. Continuity counters run across calls, so a segment is the tables then
the bytes of its frames; times wrap at 33 bits, as every reader expects.

| File | What |
|---|---|
| `writer.rs`, `layout.rs` | `Writer` (`new`, `tables`, `push`, `push_decoded`, `pids`), `supported`: the HLS segment writer, unchanged byte for byte; `layout.rs` is what it shares with `StreamMux` (the tracks of a program, a PID and a stream id each, the PES of a frame) |
| `mux.rs`, `mux_types.rs` | `StreamMux`, the streaming writer (TSDMX3, D192): see below; `MuxOptions`, `MuxCounters`, `chunks` and `DATAGRAM` (1316 bytes, seven packets) |
| `es.rs` | a frame as its elementary stream: H.264 and H.265 in Annex B behind an access unit delimiter (unless the frame has one), the track's parameter sets before a keyframe that carries none; AAC behind an ADTS header from the core's `AudioSpecificConfig` reading; Opus behind its control header |
| `pes.rs` | the PES header, its times with their marker bits, its length (written for sound, 0 for video) |
| `packet.rs` | a PES cut into packets (the PCR and `random_access_indicator` in the first one's adaptation field, the last filled by stuffing), a table in one packet with its pointer field |
| `psi.rs`, `crc.rs` | the PAT and the PMT (an `Opus` registration and its extension descriptor for Opus), their CRC-32/MPEG-2 |
| `continuity.rs` | `rewound`: a copy of packets whose continuity counters, each PID's moved back by its packets with a payload, end just before the original's begin, so that the copy then the original read as one run (HLS's first keyframe alone, D47: FFmpeg read the same counters twice as lost packets) |
| `reader.rs` | tests and fuzz targets only: a reader of whole 188-byte packets, written apart from the writer (sync, counters, the tables with their CRC and version, each PES with its times, PCR and random access, every clock reference with its packet and discontinuity flag, the null packets); the demuxer below is the one of sources |
| `fuzzing.rs`, `fuzzing/demux.rs`, `fuzzing/source.rs`, `fuzzing/mux.rs` | the harnesses of `mpegts_reader`, `mpegts_writer` (the writer, then `StreamMux` through `mux_bytes`), `mpegts_demux` and `mpegts_source` |
| `source.rs`, `source_types.rs` | `TsSource`: the demuxer with a reader per stream; `push`, `finish`, `give_up_probing`, `select`; `SourceEvent`, `SourceLimits` (a sending picture stream with no frame yet waited for 8000 ms; probe 1000 ms and 5 MiB, 16 MiB a picture, 4096 units), `SourceCounters`; the tracks announced when every stream gave a frame or the probe ended, later streams added at the end |
| `es_read.rs`, `h26x_au.rs`, `h264_au.rs`, `h265_au.rs`, `h264_slice.rs` | the reader trait and `unsupported_codec` (the one table of streams not read yet); H.264 and H.265 access units cut by the codec's own picture rules from PES in any cut, the parameter sets kept and put in band ahead of every keyframe; the slice header fields H.264 compares |
| `aac_read.rs`, `audio_read.rs`, `clock.rs` | AAC in ADTS and in LATM (LOAS) cut across PES and dated by sample count; Opus behind its control header and G.711 on `0x90`/`0x91`; the 33-bit clock unwrapped against the last time of any stream, a jump closed up |
| `demux.rs`, `demux/sync.rs`, `demux/tables.rs` | `Demuxer`: `push`, `finish`, `select`, `programs`, `counters`; the alignment (strides 188, 192, 204), the packet loop, the PAT and PMT |
| `header.rs`, `section.rs`, `assemble.rs`, `sink.rs` | a packet's header and adaptation field; sections put back together from PSI packets with their CRC; a PES put back together from a PID's payloads (times with marker bits, declared and open length); the per-PID state (continuity, bytes held, counters, the PES waiting for the alignment to be confirmed) |
| `program.rs`, `events.rs` | `ProgramInfo`, `StreamInfo`, `StreamKind` (stream types, registration and DVB descriptors); `DemuxEvent`, `PesPacket`, `Limits`, `Counters`, `Selection`, `Refusal` |
| `testgen.rs` | streams made by hand (tables of any version, PES with and without a length, strides), for the demuxer's tests and fuzz harness |

| Track | Stream type | Elementary stream |
|---|---|---|
| H.264 | `0x1B` | Annex B, `stream_id` `0xE0` |
| H.265 | `0x24` | Annex B, `0xE0` |
| AAC (object types 1 to 4 of the core coder, a rate of the table, a layout by number) | `0x0F` | ADTS, `0xC0` |
| Opus (48 kHz, 1 or 2 channels) | `0x06`, registration `Opus` | the control header, `private_stream_1` |

G.711, L16 and Motion JPEG have no stream type here (go2rtc's TS writer takes
H.264, H.265 and AAC; MediaMTX's Opus too). A frame the format cannot carry
(length prefixes that do not add up, an empty sound frame, an AAC frame over
ADTS's 13-bit length, over 16 MiB, a negative time, a decode after its
presentation) is refused and writes nothing. Proven against the reader (unit
tests, two fuzz targets with their proptest twins) and against FFmpeg 8.0.1
(`tests/ffmpeg.rs`, on the MP4 writer's FFmpeg-encoded input,
`crates/mp4/tests/common`: ffprobe reads `h264`+`aac`, `hevc`+`opus`, AAC
alone, one packet per frame at its time with its keyframe flag; ffmpeg decodes
with `-xerror` and says nothing).

### The demuxer (TSDMX1, D75): the contract of every MPEG-TS reader

`Demuxer::push(&[u8], &mut Vec<DemuxEvent>)` takes the bytes of one stream in
any pieces (one byte, a datagram, 64 KiB) and appends what they complete; the
events are the same, in the same order, whatever the pieces
(`any_chunking_gives_the_same_events`, and a read of each FFmpeg stream whole,
byte by byte and cut in two at every offset that matters). `finish` closes the
PES still open (one of no declared length is whole when the stream ends) and
makes the next `push` a new stream (the tables are kept). It does no I/O and
never blocks: SRT (F15), HLS as a source, `tcp://`, UDP and HTTP MPEG-TS
readers feed it what they read and act on the events.

| Event | When |
|---|---|
| `Streams(ProgramInfo)` | the followed program's PMT is first read, its contents or version change, or the followed program changes (`select`, or the PAT naming it): its number, PMT PID, version, clock PID and each stream (PID, `stream_type`, `StreamKind`, registration descriptor, ISO 639 language and audio type, `component_tag`, every descriptor's raw bytes) |
| `Pes(PesPacket)` | a PES of a followed stream, whole: PID, `stream_id`, PTS and DTS as 33 raw bits (no wrap undone, no offset applied), the PCR of its first packet (27 MHz), `random_access_indicator`, and the elementary stream's bytes after the PES header |
| `Pcr { pid, value }` | a program clock reference on the followed program's clock PID (27 MHz) |
| `Discontinuity { pid, announced }` | packets of a followed stream are missing (`announced: false`: the continuity counters or the alignment show it, and the PES in progress on it was dropped) or the sender's `discontinuity_indicator` says the clock jumps (`announced: true`): a consumer needs a keyframe before it decodes on |
| `Refused { program, reason }` | the followed program cannot be read (`Refusal::Scrambled`: 32 scrambled packets in a row on a followed stream, `Limits::max_scrambled_run`); nothing of it is given until another program is selected or its PMT changes |

What it reads: packets of 188, 192 (M2TS: a four-byte `TP_extra_header` before
each) and 204 bytes (Reed-Solomon parity after each), told apart by the sync
byte (five in a row at one stride before it is believed; after a loss the three
at the stride it had are enough, five at another); a lost alignment drops every
PES in progress, is counted and told as a `Discontinuity` on each followed
stream; transport errors dropped; null packets skipped; the PAT with several
programs (program 0, the network, is never one) and every PMT, over several
packets, CRC checked, `current_next` honoured, versions followed (`select`:
`Selection::First` or `Number(n)`, `programs()` lists them all; First is the
first listed program, or the first listed one whose PMT has been read when
the first one's has not come in 32 PAT sections, kept once chosen); a PES put
back together from the packet with the start flag: closed at the next start when
it declared no length, as soon as its declared length is reached otherwise
(given once the next packet shows the alignment held, so that a byte lost in
its last packet never gives a PES made with another's bytes), pieces before the
first start dropped; a duplicated packet (the standard's one repeat) dropped, any
other break in a continuity counter a `Discontinuity`.

Bounds (`Limits`, each a counter in `Counters` and a test that hits it):
a PES 32 MiB, 32 streams followed per program, 64 programs listed, a section
4096 bytes, 64 MiB held in all (the PES and sections in progress, the PES
waiting to be confirmed and the bytes not yet decided on, checked after every
`push`), 32 scrambled packets in a row. `Counters` says what was seen and
dropped (packets, skipped bytes, sync losses, transport errors, null packets,
duplicates, discontinuities, CRC errors, bad and oversize sections, orphan
packets, bad PES, truncated PES, oversize PES, lost PES, ...). Proof:
`demux_tests.rs`, `demux_limits_tests.rs` and `demux_robust_tests.rs` (streams by hand: each rule, each bound, a byte lost or added at every offset),
`tests/demux_ffmpeg.rs` (FFmpeg 8.0.1 streams: H.264 with B-frames and AAC,
HEVC and Opus, the 192-byte layout, a 204-byte one, `-muxrate` padding,
`pat_pmt_at_frames`, two programs, two encodes joined: every PES's bytes, size
and times against ffprobe packet for packet), the fuzz target `mpegts_demux`
and its proptest twin.

`StreamMux` (`mux.rs`, TSDMX3, D192) is the writer of a stream that goes on (`stream.ts`, SRT, UDP, a recording,
forwarding); the `Writer` above stays what HLS segments are made of. `StreamMux::new(tracks, MuxOptions)` takes the
tracks the `Writer` takes (G.711 only with `MuxOptions::g711`, under go2rtc's types `0x90` and `0x91`: FFmpeg 8.0.1
reads neither) and gives, for each `push(track, &frame)` or `push_decoded(track, &frame, dts)`, whole packets: the
PAT and the PMT first at the start and again every `pat_period_ms` (100) of stream time and before every keyframe of a
picture track (`tables_at_keyframes`, FFmpeg's `pat_pmt_at_frames`); a clock reference at least every `pcr_period_ms`
(40) on the clock's track, in the first packet of its PES, or alone in a packet of its own (an adaptation field and no
payload, the continuity counter not moved) when pictures are sparse or a sound frame comes after a gap; the times of
every PES `muxdelay_ms` (700) ahead of the clock; `random_access_indicator` on a keyframe; the decode time when it
differs; `mark_discontinuity()` after a source restart (the PMT's version up one, the next clock reference flagged,
the tables before it) and the same flag, without a version change, for a time that jumps 30 s or more instead of
thousands of filler packets; `muxrate` null packets for a constant rate (counted from the last restart, at most
20 000 per call, the rest forgiven); `chunks(&bytes, 1316)` cuts a result into datagrams of whole packets that share
its bytes; `tables()` gives the tables on demand; `counters()` the totals. A refused frame (no such track, a decode
time after the presentation time, an empty AAC frame, a frame over 16 MiB) writes nothing and changes no cadence.
Proof: `mux_tests.rs` (cadences, restarts, jumps, refusals, rate, options, datagrams, a join at every packet),
`tests/stream_ffmpeg.rs` (FFmpeg 8.0.1: `-v warning -xerror` and `ffprobe -v warning` say nothing on H.264 with AAC,
HEVC with Opus and AAC alone, every pts, dts and keyframe flag equals `ffprobe -show_packets`, a constant rate of
4 Mbit/s measured within 5 %, a restart followed, and a reader that joins anywhere: this crate's source at 200 offsets
and FFmpeg at 6), the fuzz target `mpegts_writer` through `fuzzing/mux.rs`.

`TsSource` (`source.rs`, TSDMX2, D168) is the demuxer's other half: each PES goes to the reader of its stream, and
what comes out is the core's tracks and frames. The pictures of H.264 and H.265 are put together from the NAL
units, not from the PES (a PES may hold two pictures, or half of one); the audio is cut from the bytes of
successive PES as one stream; every time is on one axis (the 33-bit wrap and a jump closed up, the first time of the
stream is 0, an audio frame after the first in a PES is dated by its sample count). It does no I/O and has no
clock: the probe that waits for every stream is measured on the stream's own times, and `give_up_probing` is
the caller's timer. `unsupported_codec` is the one table of what is not read yet (MPEG-1/2/4 video, MPEG audio, AC-3,
E-AC-3, KLV, subtitles): F30 deletes a line and adds a reader. Proof: `source_tests.rs`, `source_audio_tests.rs`,
`tests/source_ffmpeg.rs` (FFmpeg 8.0.1 streams against `ffmpeg -c copy` and `ffprobe`), the fuzz target `mpegts_source`.

## RTSP tunnels (`crates/rtsp-tunnel`)

| Module | What it does | Bounds |
|---|---|---|
| `head.rs` | the HTTP/1 head that opens a tunnel, read from whatever has arrived; the bytes after it are the tunnel's. Requests strictly (CRLF, no folded line, no space before a colon), responses with a bare LF too | 8 KiB, 32 header lines |
| `websocket.rs` | the upgrade of both sides: the client's request, the check of the answer, the server's reading and its `101`; subprotocols `rtsp.onvif.org` and `binary` | the head's |
| `frame.rs` | frames written: the byte stream as whole binary messages of one frame each, masked by a client with the keys it is given | 64 KiB a frame |
| `decoder.rs` | frames read from reads cut anywhere: the payload appended as it arrives, control frames apart | 64 KiB a frame, 256 KiB a message, 139 bytes held |
| `quicktime.rs` | the `GET` and `POST` of the HTTP tunnel joined by `x-sessioncookie`, both sides | a cookie of 128 characters |
| `base64_stream.rs` | the `POST`'s endless body, padded between one request and the next | 3 characters held |
| `table.rs` | the halves a server holds until the other one comes, from the same address | 256 in all, 8 per address, 10 s |
| `pump.rs` | feature `io` (F13T2): a WebSocket tunnel run over a connection, the RTSP side an in-memory pipe of 64 KiB each way; one task decodes, answers pings with the latest pong only, pings a quiet line every 30 s, closes with a status code in both directions, ends with either side. A client masks every frame with a fresh key from the system's random source | 16 KiB a read |
| `pump_http.rs` | feature `io` (F13T2): the QuickTime tunnel the same way, `client` (the `GET`'s bytes raw, each write encoded on its own into the `POST`) and `server` (the opposite) | 16 KiB a read |
| `fuzzing.rs` | the harnesses of `ws_frames`, `http_tunnel_head` and `base64_stream` | |

The codec modules leave the sockets, the clock and the random bytes (the
upgrade's key, the session cookie, the masking keys) to the caller; `pump` and
`pump_http`, which the client and the servers share, take a connection that has
been upgraded and own it from there, drawing the masking keys themselves.
`tests/captures.rs` reads what
FFmpeg 8.0.1, MediaMTX 1.21.3 and go2rtc 1.9.15 were captured sending
(`tests/data/*.bin`, made by `scripts/capture_tunnels.py`), and `tests/peers.rs`
has the same programs reach `SETUP` through the codecs on the loopback (the
MediaMTX ones `#[ignore]`: CI has none). `crates/api`'s
`/api/ws` keeps tokio-tungstenite: it is a socket of its own behind hyper's
upgrade, where the tunnel is a byte stream under retina or the RTSP server
(D82).

## FLV and RTMP (F10)

FLV is what both of RTMP's media messages and HTTP-FLV carry (an RTMP message
of type 8, 9 or 18 is the body of an FLV tag), so it is a format crate of its
own, `crates/flv`, which the protocol crate of RTMP (`crates/rtmp`, the next
section) and the API use. What exists of it is the values both are described
with (FMT1, D85) and the reader (FMT2, D246); the writer is FMT4:

| Part of `crates/flv` | What it owns |
|---|---|
| `amf/mod.rs` | `read_items` (a message or a script tag as a list of values), `read_amf3_message` (RTMP types 17 and 15), `Limits` |
| `amf/value.rs` | `AmfValue`: where AMF3 has a type AMF0 has too, both read as one variant |
| `amf/amf0.rs`, `amf/amf3.rs` | the two readers (AMF3 behind AMF0's switch marker `0x11`, with reference tables of its own for each switch) |
| `amf/decoder.rs`, `amf/cursor.rs` | the bounds and the reference tables of containers |
| `amf/write.rs` | the AMF0 writer, for commands and `onMetaData`; AMF3 is never written |
| `fuzzing.rs` | the harnesses of `fuzz/fuzz_targets/amf_values.rs` and `flv_tags.rs` and their proptest twins (`fuzzing_tests.rs`, `fuzzing_flv_tests.rs`) |
| `demux.rs` | `Demuxer`: an FLV byte stream in reads of any size; a tag that lies whole in one read is sliced, not copied |
| `reader.rs`, `tag_media.rs` | `TagDemuxer::push_tag`: one tag (an RTMP message of type 8, 9 or 18 is one); the probe, the tracks, the frames |
| `header.rs` | the 9-byte file header and the 11-byte tag header |
| `legacy.rs`, `enhanced.rs` | the first bytes of a video or audio tag: the codec and the kind of packet |
| `config_record.rs`, `nal.rs` | `avcC` and `hvcC`; the NAL length prefix brought to four bytes and checked |
| `metadata.rs`, `timeline.rs` | `onMetaData`; 32-bit millisecond timestamps turned into one increasing line |
| `events.rs`, `error.rs` | `Event`, `Limits`, `Counters`; what ends a stream and what is refused by name |

The reader is sans I/O: bytes and the clock go in, `Event`s come out
(`Tracks`, then `Frame`s; `TracksChanged`, `Metadata`, `Refused`, `End`).
`Limits::default`: a tag of 16 MiB at most (a larger one is passed over as it
arrives), 5 s of probe for the second track, 8 MiB and 1,024 frames held during it, a
header of 64 KiB, 64 unknown tags in a row, one video and one audio track.

What a message may hold (`Limits::default`, each reached by a test in
`amf/tests/bounds.rs`): nesting 8 deep, 1,024 members a container, 64 KiB a
string (a long string up to the caller's cap), 4,096 values a message, 1,024
entries a reference table, and 256 KiB of text repeated by references. A
reference is charged as the value it repeats, depth included, and one to a
container still being read is refused. A declared length or count is checked
against the bytes left before anything is allocated. An error names the byte,
never a value.

## RTMP (`crates/rtmp`)

`oxrtc-rtmp` (M6 F10, SRV1, D86) is the protocol crate of RTMP, server and
client both: the two ends share the wire, where RTSP's server and client share
nothing. The wire is state machines on bytes with no socket and no clock; its
commands are read and answered by the server session (SRV2, D204), and
`server.rs` is the listener that puts both on sockets (SRV3, D247): the only
part of the listener that looks at a clock (the pull source, `source.rs`, CLI3, is
the client's). It takes a `connect`; `publish` and
`play` are refused until SRV4 and SRV5. The client's address book (`url.rs`, `client_tls.rs`,
CLI2, D92) is pure too - no socket - and depends on `oxrtc-core` for
`SourceSpec`'s notation and redaction, which every other driver's URL already
uses.

| Module | What it does | Bounds |
|---|---|---|
| `handshake.rs`, `handshake/` | both ends of the handshake: the plain form of the 1.0 specification and Flash Player 9's, signed with HMAC-SHA256 (`digest.rs`); a server answers in the form it was sent | 3073 bytes read and 3073 written a side; version 3 only, RTMPE refused by name |
| `chunk/reader.rs` | chunks to messages, from reads cut anywhere: header formats 0 to 3, ids of 1 to 3 bytes (2 to 65599), extended timestamps, Set Chunk Size and Abort applied | a message cap (longer ones read past), one budget for all partial messages, 64 chunk streams, chunk size 1 to 16 MiB, under 18 bytes left unread |
| `chunk/writer.rs` | messages to chunks, each message whole; formats 1 and 2 for what follows on a stream, format 3 for further chunks only | a message of 16 MiB less a byte |
| `message.rs` | the message types and the control messages 1 to 6 | |
| `flow.rs` | the acknowledgements and the answers a control message calls for | one acknowledgement a read at most |
| `url.rs` | `RtmpUrl::parse` for `rtmp`/`rtmps`/`rtmpx` (CLI2, D92): host, port (scheme default when absent), `user:pass@`, the application/key split (the whole rest of the path and query is the key, unlike go2rtc's one segment), `#app=`/`#key=` overrides, `#flashver=`/`#swfurl=`/`#pageurl=`, `tc_url()` and `play_path()`; `Display`/`Debug` go through `SourceSpec::redacted` | the key and any password never shown outside `redacted()`; `tc_url` never carries the key |
| `client_tls.rs` | the TLS policy of `rtmps`/`rtmpx` (CLI2, D92): verify a name by default, not an IP literal, never on `rtmpx`, `#verify`/`#insecure`/`#fingerprint=` override it; pure - `oxrtc_net::Tls` runs the handshake this decides (CLI3, CLI4) | `rtmp://` has no policy at all |
| `session/client.rs` | the client command layer of a player (CLI3): `connect`, `createStream`, `play` once, `SetBufferLength`, pings and acknowledgements; media, data and aggregate messages out as FLV tags; sans-I/O | a server's text cut to 512 characters; 4096 parts of an aggregate; nothing after an end or a refusal |
| `source.rs` | the pull source of `rtmp`/`rtmps`/`rtmpx` (CLI3), the one module of the crate with a socket: dial, TLS as `client_tls.rs` says, plain handshake, the two-connection authentication, tags into `oxrtc_flv::TagDemuxer` and `oxrtc_flv::publish` into the sink; a `connect` go2rtc cannot read is sent again without `fourCcList` | dial and TLS 10 s, a write 10 s, messages of the sink's frame limit, two authentication answers; connect and stall timeouts are the supervisor's |
| `challenge.rs` | the answer to an authentication challenge (CLI2, D92): `parse_rejection` reads the description of a rejected `connect` (Adobe `authmod=adobe`, Limelight `authmod=llnw`), `Challenge::answer` builds the query of the next `connect` (the user step, or the response: `base64(md5(base64(md5(user+salt+password))+opaque+nonce))` for Adobe, matching FFmpeg 8.0.1), `with_query` joins it to the application; pure, no socket | description 2 KiB, a value 256 bytes of printable ASCII with no `?` or `#`, a user without `& ? #` or a space; the password only hashed, never shown |
| `command.rs` | a command or data message as a `Command` (name, transaction, arguments) and a `Request` (one variant a command: `connect`, `publish`, `play`, `createStream`...), the `connect` object bounded (`ConnectInfo`, `fourCcList`), where a `play` starts (`PlayStart`, FFmpeg's milliseconds too) | text fields 2048 characters, 32 four-cc codes of 8, AMF within `oxrtc_flv::amf::Limits` |
| `reply.rs` | `_result`, `_error`, `onStatus`, `onFCPublish`, `\|RtmpSampleAccess` as messages, the status codes as constants, the chunk stream ids | descriptions chosen by the session, never the key |
| `names.rs` | how an address reaches a stream: candidates `app/key`, `app`, `key`, credentials out of the query, the rest the reader's wish | 128 characters a name, 2048 of query |
| `session/server.rs`, `session/answers.rs` | `ServerSession`: `on_message` to `Action`s (`Send`, `SetChunkSize`, `Event`, `Close`), the caller's answers (`publish_started`, `publish_refused`, `play_started`, `play_refused`, `stream_ended`), `received` for acknowledgements, `finish` for the streams to release | 4 message streams, 64 commands before the first publish or play, 64 unknown commands |
| `session/aggregate.rs`, `session/data.rs` | aggregate messages split onto the connection's clock; `@setDataFrame` and `onMetaData` | 256 messages an aggregate |
| `server.rs` | `RtmpServer::bind`/`run`: the accept loop, the total and per-address places, the silent-connection eviction, a 2 s shutdown grace | `rtmp.max_connections` 256, 128 per address (an IPv6 `/64` is one) |
| `server/conn.rs` | one connection: the handshake, then messages into a `ServerSession` and its actions out | 10 s for the whole handshake, 10 s from it to `publish` or `play`, 10 s a write; 64 KiB a message before `publish` |
| `server/registry.rs`, `server/stats.rs` | `ConnRegistry` (`list`, `get`, `kick`, for SRV8's routes) and the `Counter`s of `RtmpStats` (for the metrics page) | an entry lives as long as its place |
| `server/redact.rs` | what of a client's query may be listed: the values of `video` and `audio`, every other blanked | 256 characters |
| `fuzzing.rs` | the harnesses of `rtmp_handshake`, `rtmp_chunks`, `rtmp_url` and `rtmp_reject` | |

`tests/session.rs` drives the server session on a real socket: FFmpeg 8.0.1
publishes through it (every tag arrives as an event, in order) and plays from
it, go2rtc 1.9.15's `publish:` pushes into it, MediaMTX 1.21.3's
`source: rtmp://` pulls from it.

`tests/listener.rs` holds the listener to each of its bounds on real sockets and
puts FFmpeg 8.0.1 against it; `apps/oxrtc/tests/rtmp.rs` does the binary's
`GET /api` and `POST /api/restart`.

In the protocol modules the caller sets the deadlines. `tests/ffmpeg.rs` has FFmpeg publish into these
state machines and play from them, `tests/references.rs` go2rtc 1.9.15 and
MediaMTX 1.21.3 on the other end, and `tests/captures.rs` reads again what the
three were captured sending (`tests/fixtures/`).

## The documents and their tests (M5 F9)

The operator's documents are held to the code by tests, so that a key, a
route, a scheme or a default cannot change without the page that describes it:

| Page | Held by | What fails it |
|---|---|---|
| `docs/CONFIGURATION.md` | `apps/oxrtc/tests/docs_configuration.rs` | a key the parser accepts and the page does not list (every literal of the parser's match arms probed in every place a key goes), a key listed and gone, a default other than the crates' constant, a built-in template other than `oxrtc_ffmpeg::builtin_templates`, an example of any page that does not parse or warns |
| `docs/API.md` | `crates/api/tests/api_doc.rs` | an operation of `openapi.yaml` or of the router missing, one listed that the router does not answer or the OpenAPI file does not describe, a web interface file listed and not served or the reverse (`openapi.rs` holds the OpenAPI file to the router both ways) |
| `docs/SOURCES.md`, `docs/OUTPUTS.md` | `apps/oxrtc/tests/docs_examples.rs` | a stream of an example the binary's drivers refuse, a scheme table other than `GET /api/schemes`, an `/api/` address that is no route of API.md, an RTSP query the server's parsers refuse, a test named as proof that does not exist |

`docs/BROWSERS.md` and `docs/SECURITY.md` carry measurements and advice
with no test of their own: each line says whether it was measured, and where.
README.md, the pages above and the bench's numbers are rewritten at the end of
each milestone, never ahead of the code.

## Two-way audio (`crates/core/src/talk*.rs`, M6 F12A1, D66)

Sound sent TO a camera's speaker. The core holds the contract and no codec,
no protocol and no socket; the speakers (an RTSP camera's backchannel, then
the vendors') are protocol crates, the sources of sound (a browser's
microphone, a file or a text played on a camera) are other crates, and the
binary wires them through the hub like the H.264 transcode's hook.

| File | What it holds |
|---|---|
| `talk.rs` | the vocabulary: `TalkFormat` (codec, clock, channels, ptime), `TalkFrame`, `TalkError`, `Talker` (`formats(cancel)`, `open(format, TalkOpen)`), `TalkAdapter` and `TalkConverter` (what turns one sound into another, installed by the binary), `TalkWant`, `TalkLimits` |
| `talk_line.rs` | `TalkLine` / `TalkReceiver`: the bounded line between a sound source and a speaker's session, in bytes and in age, its sender never waiting; the oldest frames are dropped and counted |
| `talk_open.rs` | `Stream::talkers`, `talk_formats`, `open_talk`: which source, which format (the speaker's own format is passed through, else the adapter converts), `Hub::set_talk_adapter` |
| `talk_seat.rs` | what a source remembers of its speaker (the probe cache, the negative cache, who holds it) and what a line holds in the hub and in the stream's listing |
| `talk_task.rs` | the task that keeps a line open: input to converter to speaker, the session closed when idle and opened again by the next frame, the duration bound |
| `talk_testing.rs` | feature `testing`: `FakeSpeaker`, `SpeakerFactory`, `SpeakerFixture` and `conformance(make)`, the suite every speaker of every lane runs |

A **line** is a session of its own, never the session that reads the camera:
go2rtc reconnects the reading session when a consumer needs the speaker
(`pkg/rtsp/consumer.go` `AddTrack`), so every viewer of that camera sees a
break; here a talker connects on demand (`SourceDriver::talker()`, next to
`alias()` and `declared()`) and a viewer never notices. `open_talk` takes the
first source of the stream (an alias brings the speakers of the stream it
names) whose speaker takes a format the input can be, one line per source
(`talk.takeover`: `replace` ends the older line with `TakenOver`, as go2rtc's
`Play` stops the previous playback; `refuse` answers `Busy`), and returns a
`TalkHandle` that accepts frames of the INPUT's format. The line is listed as
a consumer of kind `talk/<origin>` (`ConsumerSnapshot::talk`: the source,
the input and speaker formats, packets and bytes given to the speaker, drops,
the converter's counts), and a source that has a speaker shows what it takes
(`SourceSnapshot::talk`). A talk line is no viewer: it does not count against
`max_consumers_per_stream` and does not keep a source running.

**Playing a sound** (F12C2, `crates/api/src/talk_*.rs`, D213) is the first producer of
frames for a line: the API asks the stream for what its speakers take (probe, cached),
starts the player (`AudioPlayback`, FFmpeg in the binary) at the rate of the first
speaker format it can encode itself (`pcma`, `pcmu`, `l16`), opens the line in that very
format (so no converter) and carries the PCM, encoded, into it, paced by the player. The
registry of sounds playing is the API's (`GET /api/talk`); the microphone path of F12B2
adds its lines to it.

Bounds (`Limits::talk`, the `talk:` section of the file): lines in the hub (8),
a line's queue on both sides of the converter (64 KiB and 500 ms: past either
the OLDEST frames go, counted), a duration (30 min for a microphone, 1 h for a
playback), 20 s without a frame (the speaker's session closes, the next frame
opens it again), 10 s to probe or open (abandoned after, and a cancelled open
ends within a second), a 60 s cache of what a speaker takes and a 10 min
negative cache of "no speaker". The core cannot decode or encode: with no
`TalkAdapter` only an input in the speaker's own format is accepted (go2rtc's
behaviour); `crates/talk` (F12A2) is the adapter the binary installs. It is a
third helper crate with the exception CLAUDE.md allows for `crates/net` and
`crates/depacketize`: protocol crates depend on the core only and receive the
adapter through the hub.

### The sound side: `crates/talk` (`oxrtc-talk`, F12A2, D207)

The adapter the binary installs in the hub (`talk.enabled`, default true): `AudioAdapter` implements the core's
`TalkAdapter` and builds one `Feeder` per line, wrapped as a `TalkConverter`. It depends on the core and on
`oxrtc-audio`, does no network I/O, and runs no FFmpeg for any format the audio crate has.

| File | What it holds |
|---|---|
| `codec.rs` | the formats a line reads (A-law, mu-law, L16 mono or stereo, Opus 48000 with one or two channels, G.722, G.726) and writes (the same, one channel), `input_spec` / `output_spec`, the decoder and encoder of each |
| `jitter.rs` | the reorder buffer: 5 frames or 100 ms behind a gap, 128 KiB, a duplicate dropped; adds nothing to sound that arrives in order |
| `feeder.rs` | the chain of one line, a synchronous state machine with the clock passed in: reorder, gap (concealed up to 2 s, a pause past it), decode, gain, level meter, resample, cut to the speaker's `ptime`, encode, queue (4 s, oldest dropped and counted), `FeederStats` |
| `pace.rs` | the pacer: a packet leaves no earlier than `talk.max_lead_ms` before its time; a stall re-sets the clock instead of releasing a burst |
| `levels.rs` | peak and RMS per 100 ms of what the speaker is given |
| `converter.rs` | `AudioAdapter` and `LineConverter`: the async `next()`, cancel-safe because every state change is in the synchronous calls |
| `fuzzing.rs` | the harness of the fuzz target `talk_feed` and its proptest twins |

The Opus decoder is in `crates/audio/src/opus_decode.rs` (`oxrtc_audio::opus::Decoder`): decode at any of libopus' rates,
a packet's duration read from its TOC and held to 120 ms before any sample is asked for, packet-loss concealment in spans
of at most 120 ms rounded to 2.5 ms, DTX packets counted; its fuzz target is `opus_decode`.

### The RTSP talker (`crates/rtsp-client/src/talk*.rs`, F12A3, D217)

`RtspDriver::talker()` is a handle (`RtspTalker`) on what the speaker's sessions share (`Speaker`: the source's
`CameraTarget`, its connector for `rtsps` and the tunnels, a `SessionGroup` of its own so that a speaker's torn-down
sessions are waited for apart from the reader's, and the `AuthGate` it shares with the reading session). `talk.rs` has the
probe (`formats`: one `DESCRIBE` with `Require: www.onvif.org/ver20/backchannel`, `lines_of` reads the `a=sendonly`
audio lines into `TalkFormat`s) and the taxonomy of answers (`talk_error`); `talk_session.rs` opens a line (`DESCRIBE`,
`SETUP` of the sending stream only, `PLAY`; the probe's session is kept 250 ms and a line opened by then goes on with it,
because go2rtc stops the speaker it started for the probe a moment after the connection closed, and a line that dials
again in between is accepted and silent) and runs it as one task: retina's session is split, one future reads the
camera's side (keepalives, RTCP, anything sent back) and one writes the line's frames as `SendingPacket`s, until the
line is closed, the core's token fires (the line was dropped, taken over or abandoned) or the camera ends the session;
dropping the session sends TEARDOWN. `talk_options.rs` reads `#backchannel`, `#talk_format`, `#talk_timeout`,
`#talk_transport`; `talk_gate.rs` is the shared memory of refused logins.

## WebRTC as a client: the contract (`crates/core/src/peer*.rs`, F29 WP1, D111)

A pulled WebRTC source (WHEP, go2rtc's WebSocket, a vendor's signalling) needs a
WebRTC **client** engine; the core holds only its contract, with no I/O, so the
source layer (F29 `whep`, `wsig`) and the vendor lanes (F28) code against one
type before and without the engine (`crates/webrtc/src/client`).

| File | What it holds |
|---|---|
| `peer.rs` | `PeerConnector::open(PeerConfig, ProducerSink, CancellationToken)` (reserves one of `webrtc.max_pull_sessions`, 16, `PeerError::Busy` naming the key past it); `PeerSession`: `offer(&[PeerMedia])`, `accept_offer(sdp)` (the answerer role), `accept_answer(sdp)`, `remote_candidate(line)`, `local_candidates()` (a bounded stream ending in `LocalCandidate::End`), `connected()`, `audio_out()` (a `Talker`), `data_channel()`, `stats()`; `PeerConfig` (ICE servers, `all`/`relay`, the three MediaMTX timeouts, UDP port range, address filters, bitrate cap); `PeerError`, whose six classes map one to one onto `SourceError` |
| `peer_testing.rs` | feature `testing`: `FakePeer`, a scripted connector that keeps the real one's cap, SDP and candidate bounds and role rule |

The engine behind it is `crates/webrtc/src/client` (`oxrtc_webrtc::WebRtcClient`,
WP1): one session is one str0m `Rtc` in a full ICE role, **one UDP socket of its
own** (never the server's shared one; any free port or one of
`webrtc.pull_udp_ports`) and one task that owns both; the handle a driver holds
only sends that task messages, and dropping it cancels the task, which closes the
socket (the place in `webrtc.max_pull_sessions` is given back at once, by the
handle).

| File | What it holds |
|---|---|
| `limits.rs` | the places: at most 16 sessions, the 17th `Busy` naming `webrtc.max_pull_sessions` |
| `admit.rs` | which candidates of the peer are dialled (D188): the class of each against the signalling host's, port 0, unspecified, multicast, names and the cloud metadata address refused, 64 a session, the SDP filtered before str0m reads it |
| `hosts_tests.rs` | tests of the local side: the loopback rule, `pull_ips`, `pull_interfaces`, `pull_networks` (the socket's family), `pull_udp_ports` and its exhausted-range refusal (D188) |
| `offer.rs` | what an SDP may hold before str0m parses it (64 KiB, 8 media lines), the codecs an offer lists, host candidate lines, a trickle message's bound |
| `codecs.rs` | the one table between the core's codecs and str0m's (F30's VP8, VP9, AV1, G.722 are one line each), and what an offer lists (D176): H.264 in packetization mode 1 first and one mode-0 line last, the caller's codec order kept, transport-cc, `nack`, `nack pli` and `ccm fir` without `goog-remb`, RTX for video, stereo Opus with in-band FEC, no RED, ULPFEC, comfort noise or telephone events |
| `engine.rs` | the `Rtc`, the SDP exchange of either role, what its events mean (connected, closed, lost, media, str0m's reception statistics), the handshake deadline, the keyframe requests (`keyframe.rs`) and what a sender report says (`timing.rs`) |
| `keyframe.rs` | when a picture is asked for (D176): at once when the peer's stream is known, every second for five requests and every 3 s after, a `FIR` on every other request from the third where the answer has `ccm fir`, at once again after a break, within two requests a second per line whoever asks (a consumer, a loss); sans-io |
| `timing.rs` | the dates of a line's frames: arrival places the first unit, the sender reports (RTCP SR) of every line align sound with picture by a slew of a tenth of the time, never backwards, a report more than 2 s from the arrival dates not believed, one of a sender that has sent nothing yet not read, an RTP jump of 10 s either way goes on from where the dates were |
| `relay.rs` | the TURN allocations (UDP, TCP, TLS) and STUN probes of one session, on the server side's `turn/` client (D241); the offer waits for them, `pull_stun_timeout_ms` at most |
| `tcp_active.rs`, `remote.rs` | ICE over TCP as the active side (D241): the connections to the peer's `tcptype passive` candidates, framed by `../rfc4571.rs` (shared with the server's listener `../tcp.rs`); 8 a session, 5 s to connect |
| `stats.rs` | `PeerSession::stats()`: `nack_sent`, `fir_sent`, `pli_sent`, `jitter_ms` and `rtt_ms` read from str0m's once-a-second statistics event, `bitrate_bps` from the session's byte count over each window |
| `io.rs` | the task: commands, datagrams and timers into the engine, the clock read again at every wake (R48) |
| `frames.rs`, `params.rs` | from str0m's access units to the stream's frames: the track list is announced when every negotiated line has delivered (video: a keyframe with its parameter sets) or 2 s after the first has; one timeline; video starts at a keyframe and waits for the next after a break; what waits for the list is bounded (256 frames, 8 MiB) |
| `session.rs` | the `PeerSession` handle |

The roles of DTLS follow str0m: an offering session is the DTLS client (the
answerer's `a=setup:passive`), an answering one answers an `actpass` offer
`passive` (the peer is the client). Not here yet: STUN and TURN, the address
filters and the admission of the peer's candidates (WP3, done), ICE over TCP and TURN (WP4, done),
sound sent to the peer and a data channel (WP5), RTCP feedback beyond the first
picture (WP2).

## WebRTC as a source: the source layer (`crates/webrtc/src/source`, F29 WH1, D103)

The layer between a source's text and the engine of the contract above. The
binary registers one `PullFactory` for `webrtc:`, `whep://` and `wheps://`.

| File | What it holds |
|---|---|
| `spec.rs` | the grammar: the address read once into a `PullOptions` (token, headers, pins, the three timeouts, trickle, ICE policy, candidate admission, media and codecs, ICE servers, client id) and the dialect it picks; an unknown fragment refused naming the ones read, `offer_media()` the lines an offer asks for in the core's codec order |
| `dialect.rs` | `Dialect` (connects: opens the session on the connector and runs its exchange), `DialectSession` (the media engine underneath, `close` at the peer, `ended`), `Signalled` (the usual one), `DialectRegistry` keyed by `DialectKey` (the address's transport and `#format=`), `Pending` stand-ins for the dialects whose steps are not built |
| `driver.rs`, `detail.rs` | `PullDriver`: one run is one session, the config built from the connector's defaults and the source's own, the handshake bounded, closed at the peer within 2 s on a stop and from a task when the hub drops a stalled run, listed as go2rtc's `http+udp` / `ws+udp` |
| `ice.rs` | `#ice_servers=<json>`, bounded, never quoting a value |
| `defaults.rs` | `PullDefaults`: the `PeerConfig` every session starts from (`webrtc.ice_servers`, the three `webrtc.pull_*_timeout_ms`) behind one shared handle, so `PUT /api/webrtc/ice` reaches sessions opened after it |
| `whep.rs`, `whep_wire.rs`, `link.rs` | WHEP as a client (F29 WH2, D174): `Whep` (the exchange: `OPTIONS`, the offer, the `Location` resource, trickle `PATCH`, `DELETE`), the pure readers of its HTTP (`whep_wire`: status classes, the answer, the `Location` authority rule, the sdpfrag of a candidate, the complete offer; `link`: `Link` headers as ICE servers, 8 at most) and the HTTP itself, `oxrtc-rest` (`crates/rest`, now with `PATCH`, `DELETE`, `OPTIONS`, a `TlsMode` and a `RedirectPolicy`); the fuzz targets `whep_link` and `whep_response_head` read the two readers |
| `ws_exchange.rs`, `go2rtc_ws.rs`, `go2rtc_ws_session.rs`, `signal/mod.rs`, `signal/go2rtc.rs` | the WebSocket signalling both dialects below share (F29 WS2, WS3, D197, D222): `ws_exchange` opens the socket (`oxrtc-net::ws`), sends the offer before any candidate, trickles candidates both ways (64 each), awaits the answer 10 s (holding what the server sends before it) and keeps the socket until the peer connection is up plus the dialect's linger, all against `signal::Envelope` (the encoders and the bounded decoder of one dialect); `Go2rtcWs` is go2rtc's WebSocket as a client (V1 offer, V2 with `#ice_servers=`, the socket closed at the connection, a server's `error` classed by whether waiting helps), `WsSession` is the driver's session (the engine's reasons and the server's `error` after the answer), `signal::go2rtc` the envelope codec of go2rtc's `{type, value}`; the fuzz target `ws_signal` reads both decoders |
| `kinesis.rs`, `signal/kinesis.rs` | Amazon Kinesis Video Streams' WebRTC as a viewer (F29 WS3, D222): `KinesisViewer` (`webrtc:wss://v-<id>.kinesisvideo.<region>.amazonaws.com/?X-Amz-...#format=kinesis#client_id=`; the client id is the fragment's, else the signed URL's `X-Amz-ClientId`, and a source with neither is refused at build naming `#client_id`; the socket stays 5 s after the connection) and the `{action, recipientClientId, messagePayload}` / `{messageType, messagePayload}` envelope with its base64 JSON payloads (a frame or payload cut short is skipped, a failed `STATUS_RESPONSE` is kept to say why no answer came, any other message type is ignored) |
| `http.rs`, `creality.rs`, `creality_wire.rs`, `milestone.rs`, `milestone_api.rs`, `milestone_session.rs`, `milestone_wire.rs` | The two HTTP vendor dialects of go2rtc (F29 WH3, D214): `http::Http` (the bounded client and the headers a session carries, taken out of `whep.rs` and shared by the three), `Creality` with `creality_wire` (the base64 JSON envelope and the sanitizer of the printer's answer, with its counter), `Milestone` (the exchange: login, session, answer given to the server's offer), `milestone_api` (the bearer and the one new login on a `401`), `milestone_session` (the `DELETE`, the token renewal and the candidate exchange that outlive the exchange) and `milestone_wire` (the documents, read and written without I/O). Fuzzed by `creality_envelope` and `milestone_json` (`fuzzing_vendor.rs`) |

## Paths: names, patterns, templates, the table and the hub's resolution (`crates/core/src/paths/`, N-PATHS-REGEX PC1 to PC3, D136, D137, D138, D194, D245)

MediaMTX's `paths:` model on oxrtc's streams (plan `PLAN-N-PATHS-REGEX.md`): a key is a plain name, a `~regex` or the
alias `all_others`; a name a client asks for that no stream has is matched against the table and, when an entry fits,
the stream is made from the entry's sources with `$G1`, `$MTX_PATH` and `$MTX_QUERY` filled in. No network and no
protocol here: PC1 is the names and patterns, PC2 the table of entries and what a new table asks of the streams, PC3 the
hub's resolution; the settings in force on a stream (PC4) are the next step, and the file fills the table
(`apps/oxrtc/src/paths.rs` through `oxrtc_api::core_table`, set at start with `Hub::set_paths`).

`Hub::resolve(name, Resolve{action, peer, query})` is what an egress calls **after** it authenticated its client:
the stream under `name` if there is one, else (for `Action::Read`) a new one from the entry the table finds, when that
entry has sources. Today RTSP `DESCRIBE` and the API's media routes call it (`crates/api/src/lookup.rs`: frame.jpeg,
MJPEG, the progressive and segment outputs, HLS, WebRTC, the WebSocket); every other route keeps `Hub::get`, which
never makes a stream. A made stream is *dynamic* (`Hub::origin`): counted against `api.max_dynamic_streams` and the
entry's `maxDynamic`, made at most 20 a second (40 at once) per client address, and removed by the sweeper once nothing
uses it for `sourceOnDemandCloseAfter` (at least 5 s). `PUT /api/streams` or the file writing that name makes it the
operator's, never swept. `Hub::set_paths` closes the dynamic streams whose entry is gone or whose sources changed.

| File | What it holds |
|---|---|
| `name.rs` | `StreamName` (a configured name, go2rtc's freedom: 1 to 256 bytes, no control character, `?`, `#`, `\`, no slash at an end, no dot segment, nothing under `_publish`), `ClientPathName` (a name a client made: MediaMTX's grammar and 256 bytes; always also a `StreamName`), `is_plain_name` (the old 1 to 128 of `A-Z a-z 0-9 _ . -`, kept for what becomes a file name as it is: the recorder, `validate_publish_name`) |
| `pattern.rs` | `PathPattern` (`parse("~^cam(\d+)$")`, `captures`, `is_match`, `groups`; bounds 1024 bytes, 32 groups, 1 MiB compiled, 250 nesting), `PathKey` (`Exact`, `Pattern`, `AllOthers` for `all`, `all_others` and `~^.*$`; `order`: patterns by byte order of their text, the alias last) |
| `golang.rs` | Go's `regexp` dialect on the `regex` crate: the rewrite of the pattern text (ASCII `\d \w \s \b`, `\Q..\E`, stray braces, named groups as plain groups, class corner cases) and the refusals (flags `u x R`, `\u`, lone `\1`, repeat counts over 1000 or multiplying over 1000, `a**`) |
| `template.rs` | `Template::parse` and `expand`, `PathContext{name, captures, query}`; `highest_group`, `placeholder_in_authority`; 4096 bytes in and out, `$MTX_QUERY` 1024 bytes, percent-encoded and only after a `?` |
| `conf.rs` | `PathPartial` (what an entry says: every field optional; `over` merges), `PathDefaults`, `PathConf` (`new(defaults, partial)`: MediaMTX's `newPath`, checked: `SourceKind` `Publisher` / `Sources(Vec<Template>)` / `Redirect`, `on_demand` yes/no/unset, delays, `max_readers`, `override_publisher`, `fallback`, `use_absolute_timestamp`, `source_fingerprint`, `allow_capture_in_host`, `capture_hosts`, `max_dynamic`, and the family slots); `ConfError`; 8 sources, 256 keys and 4096 values of slots, a delay of at most 366 days |
| `family.rs` | `Secret` (`Debug` shows `<redacted>`), `Family`, `FamilyValue` (a typed value that prints only its size), `Slot`; `Family::recreates` is the part of the classification a family owns |
| `capture.rs` | `CaptureHosts`: the machines a source made from a client's name may connect to (names, addresses, networks; never loopback, link-local, unspecified or multicast) |
| `table.rs` | `PathTable::build(defaults, entries)` (1024 entries, MediaMTX's refusals in its words), `find` (exact, patterns in byte order, the alias; a name no client could choose never reaches a pattern), `effective` (the entry's or the defaults' settings), `PathTables` (the holder: `current`, `swap`); `Found`, `Via`, `NotConfigured`, `TableError`, `EntryError` |
| `diff.rs` | `PathTable::diff(old, new) -> ReloadPlan`, `classify`, `Change` (`Unchanged`, `Hot`, `Recreate`), `EntryChange` (`Added`, `Unchanged`, `HotUpdate`, `Recreate`, `Removed`), `needs_rematch` |
| `route.rs` | `rtsp_target(path, query)` -> `RtspTarget` (N-PATHS-REGEX PE2, D205): what an RTSP request URI asks for, read by one function for the reader, the publisher and the credential check: the path percent-decoded once (a bad escape or non-UTF-8 bytes is no target), slashes at its edges dropped, the query kept as written; `stream_name()` checks the result as a stream name; `without_control()` is the path minus a trailing `trackID=N` or `streamid=N`, which a caller asks for only after the whole path found no stream; `split_route_tail(path, actions, session_actions)`: the name, action and session id of a web path in MediaMTX's layout, a name of several segments included (PE3, D244; fuzz `route_tail`) |
| `resolve.rs` | `Hub::set_paths`, `resolve`, `origin`, `dynamic_len`; `Action`, `Resolve`, `ResolveError`, `Origin`; `expand_sources` (the one place a source is built for a name, the dry run's too; a capture in the host only towards `captureHosts`). Lock order: the dynamic streams before the hub's registry |
| `gc.rs` | the sweeper, one task per hub, a 1 s tick, O(dynamic streams): a stream goes when it has no consumer, no source read through an alias and no publisher for its grace |
| `../rate.rs` | `TokenBucket` (the hooks' too) and `PerAddressRate`, one bucket per client address in a table of a bounded size |
| `fuzzing.rs`, `table_fuzzing.rs` | the harnesses of the targets `path_pattern`, `path_template`, `path_table` and `rtsp_target` |

`hub::validate_name` is `validate_stream_name`; `Hub::get` is unchanged and never creates. **For the lanes that
touch names**: the recorder (F19) and every protocol that publishes keep the plain rule until they move to
`ClientPathName` (PC5 for publishers); a recorder must refuse a stream whose name is not `is_plain_name` at its own
boundary, because the hub now accepts `a b` and `x:y`. A lane that needs a `~regex` matcher (F19's `record.streams`,
F20's permission paths) uses `PathPattern`, not a second engine; `crates/record/src/select.rs` still has its own
compile step and moves onto it when F19 next touches it. `crates/core/tests/data/pattern_corpus.tsv` and
`name_corpus.tsv` are MediaMTX's own verdicts (`scripts/paths_corpus.py`, `scripts/paths_names.py`); `find_golden.tsv` is 194 answers of two
real MediaMTX gateways to "which entry serves this name" (`scripts/paths_find_golden.py`: a publisher's ANNOUNCE, SETUP and RECORD per name,
`confName` read back from `/v3/paths/get`), asserted by `crates/core/tests/find_golden.rs`.

## Ingest: a client publishes into a stream (`crates/core/src/{ingest,ingest_types,ingest_lease,ingest_names,authz,publisher}.rs`, M6 F13P1, D80)

Every source so far is something oxrtc dials. A client that dials oxrtc and
sends media (FFmpeg's `-f rtsp`, an RTMP encoder, a WHIP page, an SRT
sender) needs the same three things whatever its protocol: a name to publish
under and a rule for who may, a hold on that name that a second client can
take over or be refused, and a sink the frames go into. They are in the core,
with no I/O and no protocol, so that RTSP (F13), RTMP (F10), WHIP (F11), SRT
(F15) and the authentication lane (F20) plug into one registry; a duplicate
of it is the one expensive mistake.

| File | What it holds |
|---|---|
| `publisher.rs` | the `publisher:` scheme: a source that nothing runs (`SourceDriver::passive`), `publisher:` in a file and `publisher:#ingest` for the one the registry adds; `PublisherId` (protocol, peer, user: bounded, one line), `PublisherSnapshot` |
| `ingest.rs` | `Ingest` (one per hub): `check` (policy, authorizer, name, resolver, no side effect), `claim` and `open` (both), `publishers`, `kick` |
| `ingest_types.rs` | `IngestConfig`, `PublishRequest`, `PublishRefusal`, `Admission` |
| `ingest_lease.rs` | `PublishLease` and `CloseReason` |
| `ingest_names.rs` | `validate_publish_name`, `PublishPolicy` (`off`, `streams`, `any`), `PathResolver` and its default `ByName` |
| `authz.rs` | `Authorizer` (`authorize(Action::Publish\|Read, protocol, path, peer, credentials) -> Verdict`), `StaticAuthorizer` (one publish credential, one read credential, loopback free or not), `Credentials`, `Secret` |

**How a protocol plugs in.** Four calls: build a `PublishRequest` (the
protocol's name, the path, the peer, the credentials it read off its wire);
`ingest.check()` at the request, which answers the protocol's refusal
(`Disabled`, `NeedCredentials`, `BadCredentials`, `Forbidden`, `BadName`,
`NoSuchStream`) with nothing claimed, so that a refused request never ends a
publication that is going on; `ingest.claim(admission)` once the media's
description is read (an `ANNOUNCE`'s SDP, an RTMP `publish`'s first
metadata), which answers `AlreadyPublishing`, `TooManyPublishers`,
`TooManyFromAddress`, `TooManyStreams` or `TooManySources` or a
`PublishLease`; then `lease.sink()` takes `set_tracks` and `publish` as any
driver's sink does, and the session selects on `lease.closed()` beside its
reads (it resolves with why: replaced, kicked, the stream removed) and drops
the lease when it ends. `Ingest::open` is `check` and `claim` in one.
A protocol that verifies a Digest response itself asks
`ingest.authorizer().secret(action, user)`.

**What a lease is.** Each client gets a source of its own (a `Slot` with its
own channel, counters and cached group of pictures) in the place of the
stream's `publisher:` source, never the one before it: a client replaced
mid-frame writes into a source nobody reads, and its counters are its own.
The stream's readers move onto the new source from its first keyframe on
the same timeline (`Stream::replace_sources`: how every source swap goes), so
an override is a reconnection to a reader, not an end. When the client
leaves, its source is swapped for an idle one: a reader of it is told
(`SubEnd::Closed`) unless the stream has another source to take it on (a
stream `[publisher:, rtsp://camera]` goes on with the camera: D14's order).
A stream with no `publisher:` source (a camera's) gets `publisher:#ingest`
after its own sources for the client and loses it when the client leaves;
under `PublishPolicy::Any` a stream that does not exist is made with it and
removed with it, whatever sources the resolver's template gave it (`Hub::remove_stream`, which leaves a stream made again
under the name alone), unless a file entry or an API `PUT` set the stream
meanwhile (`Hub::upsert` keeps the registry's source, and the same entry
again changes nothing). A source nothing runs never starts on demand, has no
watchdog (its client's protocol times its session out), and offers media
only while a client holds it: a reader of a stream nobody publishes into is
refused at once (`NoMatchingSource`), not after the probe timeout.

**Listing.** `SourceState::Publishing`; `SourceSnapshot::publisher` (protocol,
peer, user, age, whether the registry added the source). `GET /api/streams`
lists the source as a producer named by the client's protocol and, in
`sources[]`, with `state: "publishing"` and a `publisher` object; a source the
registry added is `derived`, so a client that sets the stream again from its
listing leaves it out. The web interface counts it as live (`OX.live`) and
colours it as a running source (`tests/web_ui_states.rs` holds the pages to
the core's list of states).

**Bounds.** `IngestConfig::max_publishers` (64) over every protocol,
`max_per_address` (16) by the `PerIpLimit` of every listener (a newcomer that
replaces a publisher of its own address takes its place over), `max_streams` of
the hub for a stream a client makes, `max_sources_per_stream` for the source
it adds; a name is checked before any of it. A name a client chose is 1 to
128 characters of `A-Z a-z 0-9 _ . -`, never begins with a dot (`.`, `..`,
`.hidden`) and never with `_publish`, the namespace of the one-time paths of
the server's own transcoders (a path with a slash, which the rule refuses,
could never be mistaken for one either). What a `PathResolver` returns is
checked the same way.

## Pushes: a stream published to a destination (`crates/core/src/{push,push_registry,push_task,secrets}.rs`, M6 F10 CLI1, D87)

The other direction of ingest: oxrtc dials a destination and writes a stream
into it. As with sources, the core knows no protocol: a protocol crate
registers a `PushDriver` per scheme (`Drivers::register_push`, beside its
`SourceFactory`), and RTMP (F10) and the forwarding of F25 share one registry.

| File | What it holds |
|---|---|
| `push.rs` | `PushDriver` (`schemes`, `check` with no I/O, `run` one connection), `PushSession` (`connected`, `subscribe`, `sent`, `cancelled`), `PushError`, `PushRefusal`, `PushLimits`, `PushSnapshot` |
| `push_registry.rs` | `Hub::add_push` / `remove_push` / `find_pushes` / `pushes` |
| `push_task.rs` | one task a push: run, say how it ended, wait, run again |
| `secrets.rs` | what an RTMP address hides in every listing, log and error, and `scrub` |

**A push is a consumer.** A driver connects to its destination, calls
`connected`, then `subscribe`s: from then the push is listed in the stream's
consumers (its protocol, the peer, the redacted URL), counts in
`max_consumers_per_stream`, holds the demand on the sources and draws from the
output memory budget. A destination that is down holds nothing, so an
on-demand camera is not kept open for it.

**It follows its stream's name.** Replacing the sources (`Hub::upsert`)
changes nothing for it. Removing the stream stops its run (the driver has
`PushLimits::goodbye`, 2 s, to say goodbye) and ends a push added while the
server runs; one the configuration declares (`PushOrigin::Configured`) waits
for the name, which `Hub::upsert` announces on a watch channel, so a declared
push may also be added before its stream exists.

**Retries** are `retry.rs`'s with their own ceiling: 500 ms doubling to 30 s
with jitter; refused credentials 30 s to 10 min; a refused publication, or a
stream the destination cannot take, 5 s to 1 min; a run that sent media to a
destination that held it for 10 s (`healthy_after`) starts them over. A stream
that gives no media (its camera is down) ends the run with that reason, which
stays listed until media is sent again.

**Bounds.** 8 pushes of one stream and 64 in all (`PushLimits`); the same
destination for the same stream twice is one push; a destination is a
`SourceSpec` (4096 bytes, no control character).

## ONVIF discovery: the WS-Discovery client (`crates/wsd`, F18 OVD1, D102)

The first piece of the ONVIF gap (`docs/plans/handoff-2026-11-15/oxrtc-programme/PLAN-F18-ONVIF.md`):
a protocol crate that finds cameras on the LAN with the OASIS WS-Discovery
1.1 `Probe`/`ProbeMatches` exchange ONVIF's Core discovery chapter uses. The
responder half (oxrtc answering a `Probe` and announcing itself, D164, `OVD2`)
lives in the same crate. The messages, their match rules and what a discovered
device is come from `crates/onvif` (`wsd`, `match_rules`, `wsd_device`, D236):
`crates/wsd` holds the sockets, what is merged, matched, limited and answered,
and no XML of its own.

| File | What it holds |
|---|---|
| `socket.rs` | `DiscoveryListener` (the receiving side, built on `oxrtc-net`'s `UdpListener` with `Interface::All`: no second multicast-join implementation), `MulticastSender` (the sending side `oxrtc-net` has none of: a socket bound to one interface's own address with `IP_MULTICAST_IF`, TTL and loopback delivery set through `socket2`), `sending_addresses_v4`/`sending_interfaces_v6` (the same interface selection `oxrtc-net::select_v4`/`select_v6` give a listener, reused for where to send from) |
| `collector.rs` | `Collector`/`Found`: merges answers by endpoint reference or by a shared `XAddrs` and gives each as `oxrtc_onvif::wsd_device::DiscoveredDevice` (name, hardware, kind; the addresses to try best first, an `0.0.0.0` or loopback host replaced by the sender, where go2rtc repairs `http://0.0.0.0` only and keeps one address), 1024 devices at most, 64 types, scopes and addresses each |
| `probe.rs` | `Probe::run(ProbeSpec)`: sends on every selected interface 3 times with a jittered 50-250 ms gap (the OASIS repeat schedule), reads every sender's own unicast port and, when asked, the multicast group for `Hello`, drops any answer whose `RelatesTo` is not the sent `Probe`'s own `MessageID` |
| `device.rs` | `DeviceEntry` (identity, scopes, where the device service listens) and the `XAddrs` it can honestly list for a prober or an interface |
| `subnets.rs` | The host's addresses with their prefixes: the choice of address and the spoofing guard (a source on no local subnet is dropped) |
| `limiter.rs` | `RateLimiter` (2 a second and 10 a minute per source, 50 a second overall, 4096 sources) and `Recent` (a repeated `MessageID` answered once) |
| `counters.rs` | What was answered and what was dropped, by reason |
| `responder.rs` | `Responder`: a datagram in, at most one `Reply` out; devices and addresses in, the `Hello`/`Bye` they call for out; no socket, no clock (D164) |
| `service.rs` | `ResponderService`: the group joined on the selected interfaces, answers sent after their jitter, `Hello`/`Bye` repeated, refuses to start with nothing reachable |
| `fuzzing_responder.rs` | The `wsd_responder` harness: datagrams from sources on and off the local subnets at moments the input chooses, with the limits written out as constants |
| `fuzzing.rs` | The `wsd_datagram` harness: a stream of `(source, datagram)` pairs decoded out of the fuzzer's bytes, fed through the codec and `collector.rs` the way the read loop does |

**Reused, not rewritten.** `oxrtc-net`'s `UdpListener` already joins a
multicast group on every up, non-loopback interface with the `SO_REUSEADDR`
handling port 3702 needs (it is shared with the host's own discovery
services): `DiscoveryListener` is built on it rather than a second
implementation of the same join logic. Only the send side — picking the
interface a multicast datagram leaves from (`IP_MULTICAST_IF`), which a
bound local address alone does not guarantee on every system — is new.

**What a discovery may do: list, never connect.** The answers are
unauthenticated UDP (`THREAT_MODEL.md`): a `DiscoveredDevice` is read text
for the operator or `GET /api/onvif` (`OVB4`, not yet wired), and nothing in
this crate opens a stream, a socket or a request from one.

## Tapo and Vigi (`crates/tplink`, F28 tpl1)

A library (plus its fake camera), not yet a registered scheme (tpl2 wires `tapo://` and `vigi://`
into `apps/oxrtc`). One raw TCP connection per session (`oxrtc_net::connect`;
no hyper, the wire is one request-response pair at a time), written and read
by hand:

| Module | What it holds |
|---|---|
| `config` | A session's typed configuration: host, port, brand (Tapo/Vigi), credentials, channel, subtype, device id, timeout |
| `digest` | The admin-account password a camera's challenge selects (the cloud-password MD5/SHA-256 hash, Vigi's XOR-table password encoding), and the CVE-2022-37255 unprovisioned-camera default key |
| `aes_cbc` | AES-128-CBC over the `aes` crate's block cipher, by hand (the IV restored before every part); a strict PKCS7 unpad that refuses a pad of `0`, over the block size, or over the plaintext's own length - go2rtc's own decrypter indexes the last byte unchecked |
| `headers` | A bounded `key: value` header-block parser, shared below |
| `head` | A bounded HTTP/1.1 response head reader: status line and headers, no body |
| `multipart` | A bounded multipart-with-headers reader for the device's stream parts (256 KiB a part, 8 KiB headers, 16 header lines, 4 parts buffered) |
| `request` | The JSON session request this crate sends (`preview`/`channels`/`resolutions`), and the `session_id` read back without a JSON parser |
| `session` | Dials, authenticates (Digest, `www-authenticate`'s `encrypt_type` choosing MD5 or SHA-256), derives the key/IV from the `Key-Exchange` header, and lets a caller open the preview stream and read decrypted parts |
| `fuzzing` | The harness of `multipart` and `aes_cbc` for `fuzz/fuzz_targets/tapo_stream.rs` and its proptest twin |
| `fake` | A Tapo/Vigi camera in Rust (feature `fake`, and this crate's own tests; never in a server build): Digest (the challenge with `opaque` and `encrypt_type`, the answer checked from the RFC), the `Key-Exchange` header, the client's JSON part, and the parts of a canned MPEG-TS encrypted under the exchange's key, in Go's four-dash multipart framing; it can refuse, go unprovisioned (`username="none"`), write a chosen padding byte or close after N parts |

Proven two ways. `session_tests.rs` plays a camera's wire side by hand over a
real `TcpListener` (the challenge, the 200 answer, decrypted parts, the error
classes). `tests/go2rtc_oracle.rs` runs the Rust fake camera against a client
written for real cameras: go2rtc 1.9.15 dials `tapo://` (cloud password MD5 and
SHA-256, `admin:<HASH>`, the unprovisioned default key, `?channel=`,
`?subtype=`, `?deviceId=`) and `vigi://` sources on it and FFmpeg reads what
go2rtc serves over RTSP (H.264 320x240, 30 frames decoded); then this crate's
session reads the same fake in every form and gets the canned MPEG-TS back byte
for byte. The oracle found nothing wrong in the session's wire; it measured
what go2rtc does with a bad pad (D96). The only camera-side facts not proven
against a real device are the ones no device was available for (the ROADMAP's
"real device limit").

## Home Assistant (`crates/hass`, N-HASS HASIMP1 and HASAPI1)

`oxrtc-hass` is a protocol crate (`oxrtc-core` and `oxrtc-net`, plus `serde_json`; never another protocol crate).
It holds the file side, no network, and the live client (D128, below): `files/` reads Home Assistant's `.storage` and turns every camera config entry into
a `Candidate` (D124). The later steps of N-HASS add the index, the resolver, the live API client and the
`hass:` driver to the same crate; `crates/api` never depends on it (a trait carries the listing).

| Module | What it holds |
|---|---|
| `files::storage` | The `.storage` envelope `{version, minor_version, key, data}`; `StorageFile` (the only three files that can be named), `read_file` (32 MiB cap, one re-read of a half-written file), `read_records` (streaming: a record is a byte range, its size is known before it is parsed; per-array caps, skipped and truncated counts) |
| `files::depth` | The JSON nesting depth, found on the bytes before anything is built |
| `files::config_entries`, `registry`, `lenient` | `ConfigEntry` (its `Debug` prints key counts, never values), the camera `Entity` and the `Device`; a field of the wrong type is no value, not a lost record |
| `files::adapters` | One row per domain: `generic`, `mjpeg`, `foscam` (each cites the Home Assistant `camera.py` lines it was read from) and `live`, the 20 integrations whose address is computed at run time; `url` is the few text operations (percent-encoding, user information) |
| `files::yaml_set`, `yaml_node`, `yaml_load`, `yaml`, `slug`, `adapters::yaml_ffmpeg` | The cameras written in `configuration.yaml` (D228): `FileSet` (`DiskSet` below one directory, a link out refused; `MemSet` for the fuzz harness), the YAML reader with a node and text budget and the merge key, the tags of Home Assistant resolved by `Loader` (`!secret`, the five `!include`s; 64 files, depth 4, 4096 cameras), `yaml_candidates` (the `ffmpeg` platform's last word of `input`, the entity id from Home Assistant's slug, the registry join on `unique_id`) |
| `files::candidates`, `model` | The join of entries, camera entities and devices into `Candidate { entry_id, domain, title, device_name, entities, kind: Static \| NeedsLive \| Unsupported, info }`; a static source is a `SourceSpec` (redacted `Debug`) |
| `fuzzing` (feature `fuzzing`) | `storage_bytes`, `entries_bytes`, `yaml_bytes` and `ws_message`, the harnesses of the `hass_storage`, `hass_entries`, `hass_yaml` and `hass_ws_message` fuzz targets and their proptest twins |
| `spec` | The three spellings of a `hass:` source and their options, each refusal named; `Target::Remote`'s token is a `Secret` |
| `settings` | `Settings`: the bounds and the trust (the connections, the sessions, the timeouts, the message cap, the ping), built by `apps/oxrtc/src/hass.rs` from the `hass:` section |
| `token` | `TokenSource`: a written token, or `hass.token_file` read at each connection (plain file, 4096 bytes, no path or token in any message) |
| `error` | `HassError` and its mapping to `SourceError`: a wrong token or a banned address is `Auth` (the slow backoff), a starting or stopping Home Assistant `Busy`, a rejected certificate `Unreachable` naming its cause, an unknown camera `Declined`, a redirect `Unsupported` |
| `ws::conn` | Home Assistant's framing (`auth_required`, `auth`, `auth_ok`/`auth_invalid`, numbered commands, results, events, ping/pong, a coalesced batch), parsed bounded and tidied |
| `ws::mux` | One task owns the socket: 64 commands in flight, 16 subscriptions, an answer within `command_timeout_ms`, a ping after 30 s of quiet and the connection ended when its pong is 10 s late, a message over `max_message_mib` ends it; a caller that gave up frees its slot |
| `api` | `HassApi`: `ping`, `camera/capabilities` (an unknown or switched-off camera is `NotFound`), the camera listing by `subscribe_entities` with a `camera` domain include, read once and unsubscribed, `get_states` as the fallback |
| `pool` | `Pool`/`Lease`: one connection per instance (address, certificate check, token source), reference counted, closed 30 s after the last lease, a dead one replaced by the next; `max_connections` instances; the ban-safe policy (a token refused three times for an address is not sent again until it changes) |
| `seam`, `index`, `resolve` | `StaticSources` (a name in, `Resolution` out: `Found` with its redacted `SourceSpec`, `NotFound` with near names, `Ambiguous`, `NeedsLive`, `Unsupported`, `Unavailable`); `HassIndex` (the last good reading of the three files behind a swap, a stat of them before any reading, one task per index every `hass.refresh_s` that ends with it, a missing or half-written file keeps the reading and warns once; `hass.entities` first); the key tables of `resolve::Table` (five rungs, exact then folded, 16384 keys) and `carried`/`with_options` (the options of a `hass:` source carried to the address) (HASIMP2, D184) |
| `static_run` | The decision of a run (files, live API or refusal) and the address run as a child source through `FactoryCtx::child` at each connection, its `detail` shown as the source's |
| `modes::webrtc_wire`, `modes::webrtc` | Mode `webrtc` (HASAPI3, D230): the pure readers of `camera/webrtc/get_client_config` and of the offer's events (bounded, tidy, fuzzed with `ws_message`), and the run of one session over the shared client engine through `PeerConnector` (`Peers`: the engine and the defaults a session starts from, read at each run): the offer sent whole, trickle both ways, `unsubscribe_events` from a guard on every way out; `HassApi` gains `client_config`, `webrtc_offer` and `webrtc_candidate` |
| `driver` | `HassFactory` (the `hass` scheme, no I/O at build; `with_files` puts Home Assistant's files behind it, `with_peers` the WebRTC engine) and `HassDriver` (the files first, then lease, resolve, capabilities, then the mode: `webrtc` for a camera that lists `web_rtc`; the other modes end `Unsupported` until HASAPI4 and 5; a place among `hass.max_sessions` is taken for a WebRTC session through `Pool::session`) |
| `fake` (feature `fake`) | The stand-in Home Assistant: a real WebSocket server with `camera/webrtc/*` (an answer by script, or the answer of a provider's `POST /api/webrtc?src=`: `fake_ha --provider URL --stream NAME`), with the ban, delays, silences, cuts, an oversize answer and a starting-up 503, a TLS certificate, the Supervisor's `/core/websocket` path and a close with code 1001; never in a server build |

The API crate holds the file's text (`config/hass.rs`, sixteen keys with ranges); `apps/oxrtc/src/hass.rs` reads the token file (first check), the Supervisor's token from `SUPERVISOR_TOKEN` and the CA
file and registers the factory. `crates/net/src/ws.rs` is the WebSocket client it stands on.

## Processes

One process. FFmpeg runs as child processes only when a transcode or a still
is needed, with an argument vector (never a shell), a cleared environment,
`kill_on_drop`, and its stderr drained into the log. A transcoder publishes its
output back into the local RTSP server on a one-time path token, except a
Motion JPEG one (`#video=mjpeg` alone, D46): its pictures come on FFmpeg's
standard output (`crates/ffmpeg/src/pipe.rs`, go2rtc's `output/mjpeg`), cut and
published by the driver itself, its token held only for the read credential of
the relay it reads.

**A sound transcode with no process** (W5, D37). An `ffmpeg:` source that
asks for one `#audio=` of Opus, G.711 or L16 from an input oxrtc reads
itself is decided native when the factory builds it
(`crates/ffmpeg/src/native/plan.rs`): a stream of this hub by name or by its
loopback RTSP URL, or an `http(s)` URL with no `#input=` but a template of
probing flags (openIVR's `dedup_input`). Its driver (`native/mod.rs`) wraps
FFmpeg's and answers everything the core asks as FFmpeg's would; its run
reads the input itself - a subscription of the hub, the sound alone, with a
recorder's queue (`native/stream.rs`, listed as the consumer
`native_audio`), or a `GET` through the webcams' HTTP client, which the
binary hands over as `AudioHttp` (`native/wav.rs`, `WavBodies` in
`apps/oxrtc/src/backends.rs`; no further than 10 s ahead of the wall clock, the
core's `MAX_LEAD_SECS`, so a server that sends faster than time waits on TCP) - and publishes what `oxrtc-audio`'s
`Transcoder` makes of it (`native/publish.rs`): the output's track, then a
packet every 20 ms, dated where its first sample was in the input and
received when that sample was (D12), never before the packet before it, and
published no sooner than that instant: the later packets of a camera's 64 ms
frame wait 20 or 40 ms, since
a WebRTC sender handed a wall clock in the future writes sender reports of
RTP time 0 (D37 "Corrected"). An input that is not G.711 or L16 (AAC,
Opus, a WAV of another coding, an answer that is not `audio/wav`) runs FFmpeg
in the same run, before anything is published, and an HTTP input found so is
FFmpeg's from the start of every later run (`NativeDriver::not_native`: the
server is opened once an attempt, not twice). `ffmpeg.native_audio: false`
builds FFmpeg's driver for every source.

**The audio player** (F12C1, D65). `AudioPlayer` (`crates/ffmpeg/src/play.rs`)
plays one sound: `PlayInput::classify` (`play_input.rs`, with `play_url.rs` for
the host of a URL) checks a text against the input policy before anything
starts, `play_args` (`play_args.rs`) is the fixed command line, `play_process.rs`
reads FFmpeg's standard output (or `play_native.rs` the WAV that oxrtc reads
itself, `ffmpeg.native_audio`), and `play_loop.rs` cuts the PCM into frames of
20 ms and hands them out on the clock (a file) or into a ring that keeps the
newest 200 ms (a live input). `FfmpegFactory::audio_player` shares the sources'
process cap. The API sees it only as the `AudioPlayback` and `PlaybackStream`
traits of `crates/api/src/playback.rs` (as it sees `Snapshotter`); the binary's
`Playback` (`playback_backend.rs`) maps the player's errors onto them (`Invalid`,
`Forbidden`, `NotFound`, `Busy`, `Failed`: the statuses F12C2's routes answer).
The talk adapter and the speakers (F12A) take the frames from there.

**Reading the relay with `rtsp.username` set (R28, D24).** The server asks every
reader for the operator's credential (`crates/rtsp-server/src/auth.rs`:
Digest or Basic, a nonce per connection, loopback included unless
`rtsp.local_auth: false`). An FFmpeg that reads the relay (an `ffmpeg:` source
naming a stream, or the relay's own URL) must not carry that password in its
argument vector, so `Publishers::register` issues each token a read credential
of its own, which `PublishHandle::read_credential` returns and the driver puts
in the input URL (`Plan::args_reading_as`) for that run only. It is live while
the handle is, and the publication itself needs none: the token is its
credential. The core, `oxrtc-ffmpeg` and the RTSP server meet only through
`PublishTarget`/`PublishLease`, as before.

FFmpeg dies with oxrtc, a crash or a `SIGKILL` included (D5, R13):

- **Windows**: each FFmpeg is in a job object that kills its processes when
  its handle closes, which the system does when oxrtc dies. FFmpeg starts
  directly.
- **Linux**: FFmpeg starts through `oxrtc-exec` (`apps/oxrtc-exec`, a second
  binary shipped beside `oxrtc`), which confines itself, then `exec()`s
  FFmpeg - the same process, so every restriction stays: `PR_SET_PDEATHSIG`
  (`SIGKILL`) and a check that its parent is still oxrtc (else it ran after
  oxrtc died and nothing would kill it); `PR_SET_NO_NEW_PRIVS`; `RLIMIT_AS`
  4 GiB (`ffmpeg.max_memory_mib`), `RLIMIT_FSIZE` 0, `RLIMIT_NOFILE` 256,
  `RLIMIT_CORE` 0 (each lowered, never raised: a lower limit oxrtc inherited,
  an operator's `ulimit -S` included, stays), niceness +2; a Landlock
  ruleset (R29). The workspace forbids unsafe code, so this cannot be a
  `pre_exec` hook in oxrtc itself.
  oxrtc-ffmpeg builds the wrapper's command line (`oxrtc_exec::Plan`, one
  definition read back by the wrapper) and the policy
  (`crates/ffmpeg/src/confine.rs`).

The Landlock ruleset (ABI v9 asked, best effort: an older kernel enforces
the rights it knows, `landlock=partial`; one without Landlock runs FFmpeg
with the rest, and oxrtc warns once at startup). FFmpeg may read and execute
beneath `/usr`, `/bin`, `/sbin`, `/lib*`, `/nix/store`, its own directory
(through a symbolic link too) and `LD_LIBRARY_PATH`; read the loader's files,
name resolution's (`/etc/hosts`, `/etc/resolv.conf`, `nsswitch.conf`...),
certificates (`/etc/ssl`, `/etc/pki`, `/etc/ca-certificates`), the time zone,
`/run/systemd/resolve`, its own `/proc` entry, `/proc/cpuinfo` and `meminfo`,
the CPU list in `/sys`, and `/dev/null`, `zero`, `random`, `urandom`, `full`;
open `/dev/null` for writing; connect to the name services' sockets
(`/run/systemd/resolve`, `/run/nscd`, `/run/avahi-daemon`). Nothing else:
not `/etc` as a whole (an operator may keep oxrtc's configuration there), not
`/proc` (oxrtc's environment), not `/home`, `/tmp`, `/var`, `/opt`; nothing
created, removed or renamed anywhere. Signals and abstract UNIX sockets are
scoped to the sandbox. Three of those need a recent kernel, and an older one
leaves them out (`landlock=partial abi=N`, the startup line names what is
missing, `Landlock::unenforced`): truncating a file FFmpeg can otherwise not
write (ABI 3, Linux 6.2), device ioctls (ABI 5, 6.10), and the signal and
abstract-socket scoping (ABI 6, 6.12) - below 6.12 a compromised FFmpeg can
signal oxrtc, which runs as the same user. The network is not restricted:
FFmpeg reads cameras and publishes back to oxrtc.

A source's plan adds to that, for its own run only (F16 FFIN3, D203): the
files it reads (`--read <file>`: the file by its own path, not its directory)
and the device nodes it opens (`--device <node>`: read, write and `ioctl`,
Landlock's `IoctlDev`, ABI 5; below it the plan-level check is all there is).
Both come from the source's `Plan` after `crates/ffmpeg/src/paths.rs` has
checked the path against `ffmpeg.allow_files`; a run's launch carries them
and nothing else of the file system opens. Proven on a Linux kernel with
Landlock by `oxrtc-exec`'s `a_named_device_...` tests and by a real FFmpeg
refused a file its plan does not name (`confine_tests.rs`).

A hardware engine needs the GPU (`crates/ffmpeg/src/hardware/access.rs`): a
probe of an engine, and a run of a source on it, also get its device nodes
(`/dev/dri` for vaapi, qsv and amf; `/dev/nvidia*` for cuda; `/dev/dxg` of a
Windows Subsystem for Linux; `/dev/video*` and `/dev/media*` for v4l2m2m;
`/dev/mpp_service`, `/dev/rga`, `/dev/dri`, `/dev/dma_heap` for rkmpp), `/sys`
and the driver's own files to read, and, for v4l2m2m and rkmpp, `/dev` to list
and not to read (`--list`: FFmpeg looks for `video*` there). Every other
FFmpeg keeps the sandbox above. FFmpeg's environment also keeps
`CUDA_VISIBLE_DEVICES`, `LIBVA_DRIVER_NAME` and `LIBVA_DRIVERS_PATH` (the
last one's directories readable). Without this every engine failed on Linux
under `oxrtc-exec` (measured on WSL's NVENC: "No device available for
decoder: device type cuda"). Proven with that GPU; VA-API, V4L2 M2M and RKMPP
are not proven on a board, and the user must still be in the `video` or
`render` group (a container: `--gpus` or `--device /dev/dri`), as for go2rtc.

`PR_SET_PDEATHSIG` fires when the *thread* that started the process ends,
not the process (prctl(2)). Every FFmpeg is therefore started from one
thread that never ends (`crates/ffmpeg/src/spawner.rs`), on every platform,
and awaited on the caller's runtime; a start from a runtime thread that then
idles out (a blocking-pool thread, after 10 s) would otherwise kill FFmpeg
with it.

On Windows FFmpeg is started with no console (`DETACHED_PROCESS`,
`crates/ffmpeg/src/console.rs`): `CREATE_NO_WINDOW` gave each one a console
of its own, a `conhost.exe` of 7 MiB beside it (56 MiB for openIVR's six
cameras, D36). A bare name (`ffmpeg`, the default) is looked up in FFmpeg's
`PATH` first (`console::program`, D60) and the file found there started by
its path. A launcher's (Chocolatey's `chocolatey\bin`, Scoop's `shims`), or a
name found nowhere in that `PATH`, keeps `CREATE_NO_WINDOW`: a launcher
detached opens a visible console for the FFmpeg it starts.

x264 is given two threads (`-threads:v 2` before the output; `-threads:v:N 2` for the
stream x264 codes alone in go2rtc's multi-codec mode) when an FFmpeg run's output
options name `libx264` and none of them nor the output template says a thread count
(`crates/ffmpeg/src/x264.rs`, D49): told nothing, x264 under `-tune zerolatency`
slices each picture over one and a half threads per logical CPU and spends a third to
two fifths of a transcode's CPU synchronising them (the owner's 1080p transcode: 38 to
43 % less CPU and 35 to 60 MiB less memory with two, on Windows and Linux alike). An
operator's `-threads` after the input, or `threads=`/`sliced-threads=` in `-x264-params`
or `-x264opts`, wins; a `-threads` before `-i` is the decoder's and says nothing of
x264's; no other encoder is touched. A source's `#threads=N` (1 to 64) gives that count
in place of two: the H.264 transcode of an H.265 camera (D57) says one per 1920x1080 of
the camera's picture, since a 3840x2160 camera falls behind real time on two
(`args_picture_tests.rs`).

At startup oxrtc looks for `oxrtc-exec` beside its own executable and runs it
once with `--check` (the same confinement, nothing run): `INF [ffmpeg]
confined (..., landlock=full)`, or `landlock=partial abi=4); not enforced by
this kernel: device ioctls (...), signal and abstract-socket scoping (...)`,
a warning for a kernel without Landlock,
an error if the wrapper refuses (every FFmpeg is then refused the same way,
as its source's error: confined or not at all). Missing on Linux, it warns
that FFmpeg runs unconfined and outlives a killed oxrtc, and starts FFmpeg
directly. A set-user-ID launcher of FFmpeg (snap's) cannot run under
no-new-privileges: use the distribution's FFmpeg or a static build.

**What the FFmpeg that runs can do** (`crates/ffmpeg/src/caps/`, F16 FFIN2).
`CapsProbe` (one per `FfmpegFactory`, a `OnceCell` as `version.rs` was, which it
replaces) asks the operator's `ffmpeg.bin` eight questions at once through the
same `Launch` as every FFmpeg (cleared environment, confined on Linux, a job
object on Windows): `-version`, `-encoders`, `-decoders`, `-filters`,
`-hwaccels`, `-devices`, `-protocols` and `-h demuxer=hls`, each bounded to 10 s and 256 KiB
(`hardware::run::read_stdout`, the reader the hardware probe already had). The
answer is `Caps`: the release word, its major, libavformat's `(major, minor)`
and the sets of names, read by hand in `parse.rs` (no crate; the encoder and
decoder lines by `hardware::run::parse_encoders`, shared with the hardware
probe) - a name is at most 64 bytes of letters, digits and `_ + - .`, a set at
most 4096, and a text that is no listing gives nothing. `Caps::has_encoder`,
`has_decoder`, `has_filter`, `has_hwaccel`, `has_indev` and `has_protocol` are
what FFIN3 to FFIN8 and the routes of FFAPI1 ask (`FfmpegFactory::caps()`).
Four decisions already hang on it. An input's `-extension_picky` is left out
for an FFmpeg whose HLS demuxer does not list it (6.1.1, Ubuntu 24.04's: it
refuses the whole command line, so no playlist played there). The relay's `-fpsprobesize 0` goes to an
FFmpeg of 8 or later (`reads_framerate`, as before). An input that starts with
`-re` is given `-readrate_initial_burst 0.001` in front of it on libavformat
60.16 and later (FFmpeg 6.1: its default 0.5 s burst skipped the first seconds
of a file; go2rtc 1.9.15 does the same, `pkg/ffmpeg`), never on an older FFmpeg
(it refuses the option) nor on one that did not say its libraries.
`Plan::args_reading_as` takes the `Caps` and applies both. And a source whose
command line names an encoder after its last `-i` (`-c:v libx264`, `-c:a:1
libopus`, `-vcodec`...) that `-encoders` does not list is refused, naming the
encoder and the release: with `SpecError::Invalid` when it is built once the
probe is read (building never waits for a process), with the non-retryable
`SourceError::Unsupported` when it runs (a source built before the probe, or an
FFmpeg that changed); a listing that could not be read refuses nothing. The
probe is asked at the first use (the first run of an `ffmpeg:` source, or
`FfmpegFactory::caps()`), never at start-up: an oxrtc with no `ffmpeg:` source
runs no FFmpeg at all, which `apps/oxrtc/tests/h265_to_h264.rs` counts. It logs
one info line (release, libavformat, the usual encoders, `no flite`, hwaccels)
and a warning for a missing `libx264` or `libopus`. A probe that could not read the
release is not kept: the next use asks again. Proven on this PC's 8.0.1 listings
(captured whole), reduced 7.1.5 and 6.1.1 ones, the installed FFmpeg of each CI
line (libavformat major = FFmpeg major + 54), a fake `ffmpeg` script without
`libx264` (refused at build, at run, and not for MJPEG), and the fuzz target
`ffmpeg_caps` with its proptest twins.

**The hardware probe** (`crates/ffmpeg/src/hardware/`, F16 FFHW1). Which video
encoders this machine's FFmpeg can really use is found by trying, as go2rtc
does (`internal/ffmpeg/hardware/hardware_*.go`): one second of `testsrc2`
through the engine's encoder to the null muxer, FFmpeg's exit code the
verdict. `engine.rs` holds the ten engines (go2rtc's `software`, `vaapi`,
`v4l2m2m`, `cuda`, `dxva2`, `videotoolbox`, `rkmpp`, and oxrtc's `qsv`, `amf`
and `mf`), the three codecs (`h264`, `h265`, `mjpeg`) and the probe lines per
platform - go2rtc's constants word for word, in its order, oxrtc's rows after -
with the order `#hardware` with no value will try them in (cuda, then dxva2 or
vaapi; v4l2m2m then rkmpp on ARM; videotoolbox). `run.rs` runs one probe: the
operator's `ffmpeg.bin` through the same `Launch` as every FFmpeg (confined on
Linux, in a job object on Windows), killed with its children at the limit (20 s;
go2rtc waits for ever), its error output read to 8 KiB and the rest dropped so
FFmpeg is never held on a full pipe, the reason the first four lines redacted
and cut to 200 bytes (FFmpeg prints the cause first). `probe.rs` is
`HardwareProbe`: at most two probes at once from a permit pool of its own (not
`ffmpeg.max_processes`), an encoder `ffmpeg -encoders` does not list answered
`ERROR` without starting a process, the answer kept 5 minutes (30 s when a probe
was killed: a busy machine is not a verdict), one probe shared by every caller
that arrives while it runs (a refresh joins it), the whole run cancelled with
its caller. H.265 is probed and chosen like the others (go2rtc skips it in its
automatic choice, "temporary disable probe for H265"). The probe is not
reachable from the wire through `GET /api/ffmpeg/hardware` (FFAPI1) and `#hardware` (FFHW3, below).

**`#hardware` in the argument pipeline** (`args_assemble.rs`, `hardware/{request,transform}.rs`,
`filters/chain.rs`, F16 FFHW3, D226). `plan()` cuts a source into pieces once (`Pieces`: the global
flags, the input, the encoder lines as text, a `FilterChain`, the output), joins them for software
(`Recipe::assemble(Engine::Software)`, what runs without `#hardware`) and, for a source with
`#hardware` and an encoder an engine can take, keeps them in a `Recipe` with the templates
`<codec>/<engine>` of each engine. The engine is chosen when the run starts, never at build (the probe
is a process): `FfmpegDriver::engine` takes the one the source names, or for `#hardware` alone
`HardwareProbe::auto_engine(codec)` (the factory's own probe, the one `GET /api/ffmpeg/hardware`
answers from; a whole-table answer still fresh is read, otherwise only the probes of this codec are run, in the
platform's order, stopping at the first that works, so the first viewer waits for one NVENC start and not for the
whole table, which on a busy PC outlasted the start timeout and was a 503), and `Plan::args_for(engine, ...)` joins the pieces again with
`transform::apply`, go2rtc's `MakeHardware` on the typed chain (flags in front of the input, `scale=`
renamed to the engine's own, an upload in front, the software pixel path for `drawtext`, a filter of
the operator's or a transpose where the engine has none). A filter the chain cannot rename is marked
software-only (`add_software`: a built-in layout, an inline `-vf`). A codec the engine has no
template for keeps the whole source in software. A forced engine whose encoder is not in this FFmpeg
is refused at build once the probe is read, at run before it, naming the engine and the encoder.

**Inline arguments** (`crates/ffmpeg/src/rawargs/`, `args_inline.rs`, F16 FFRAW1-FFRAW2, D167).
`Checker::raw(text)` and `Checker::input(text)` split a `#raw=` or `#input=` value with
`split::quote_split` and return the argument vector or the first thing wrong. `table.rs` is the 82 options (a
`Kind` each: flag, bounded int or float, size, bitrate, time, rate, word list, name, flag names, codec, map,
filter chain, pairs, agent, timeout, demuxer; a scope: output, input or both; a stream specifier where FFmpeg
takes one) and the list of those refused with the reason. `filter.rs` reads `-vf` and `-af` chains filter by
filter against 25 entries with typed options (positional first, then named) and `pan`; `drawtext` goes to the
FFHW2 builder. `expr.rs` is the expression grammar of `iw/2` and `trunc(ih/2)*2`; `time.rs` the strict numbers.
`args_inline.rs` is the plan's side: a template of the file first, a layout (`#raw=` only), then the checker, and
the `-vf` of an inline `#raw=` is taken out to join the plan's own filters. `fuzz.rs` is the harness of the target
`ffmpeg_rawargs`.

**The drawtext builder** (`crates/ffmpeg/src/filters/drawtext/`, F16 FFHW2).
go2rtc pastes a source's `#drawtext=<value>` into the filter graph as
`drawtext=<value>`; FFmpeg then reads the value as a filter graph, so it can
read a file (`textfile=` draws `C:/Windows/win.ini` onto the picture, measured),
reload one, name any font file, or end the filter with a comma and start another
(`movie=`, `drawbox=`). `DrawText::parse(value, &FontSet)` reads the value
instead and writes one `drawtext=` string back. `escape.rs` reads FFmpeg's two
levels of escaping as `av_get_token` does (level 1: the filtergraph, where an
unescaped `[ ] , ;` ends the filter - here it is refused, not obeyed; level 2:
the option string, where `:` and `=` split) and writes both back, trailing and
leading white space included. `keys.rs` is the table: 24 options each with the
type its value must have, and 14 more of FFmpeg's refused with the reason
(`textfile`, `text_source`, `reload`, `fontcolor_expr`, `enable`, ...). `expr.rs`
is the arithmetic of `x`, `y` and `alpha` (numbers, `+ - * /`, parentheses, a
table of names and of 20 pure functions; no `st()`, `ld()` or `rand()`; 120
bytes; written back with no spaces). `color.rs` has the 140 names FFmpeg 8.0.1
knows (every one run through it: eight CSS names are not among them) and
`#RRGGBB[AA]` with `@alpha`. `text.rs` reads the text as `drawtext` does (a
backslash makes the next character literal, a lone `%` is escaped) and allows
`%{localtime[:format]}`, `%{gmtime[:format]}`, `%{n}`, `%{frame_num}` and
`%{pts[:hms|:flt]}`, 200 bytes; the `strftime` format is held to the
conversions that the C libraries of Linux and Windows both print, the six that
differ (`%D %F %h %R %r %T`, which print nothing on Windows) are written out
with them (`%T` is `%H:%M:%S`) so the picture is the same on every system, and
`%e` and `%u` are refused; the colons of a format may be written either way.
`fonts.rs` is `FontSet`, the font files of `ffmpeg.fontfiles` (files or
directories, found once; the system's usual ones by default): a request names
a font by file name, name without extension or family, FFmpeg is always given a
`fontfile=` of the list (a confined FFmpeg never needs fontconfig, which prints
"Cannot load default config file" and whose `/etc/fonts` Landlock does not
list), and a family no file matches goes to FFmpeg as `font=` only where the
operator allows fontconfig. A go2rtc default is kept: with no `text=` the text
is `%{localtime:%Y-%m-%d %X}`. A value that is the name of a template of the
configuration file is the operator's own (D6) and is looked up by the caller
before this reads anything. The builder is not wired into a source yet: FFHW5
puts it behind `#drawtext=` on the software and hardware paths and adds the
`ffmpeg.fontfiles` key.

## Listeners: limits and deadlines

Every listener (the API, the RTSP server, the ICE-TCP listener) and the WHEP
session registry has a total and a per-address bound (`oxrtc_core::PerIpLimit`,
D9). A refusal at either bound is logged through `oxrtc_core::Refusals`: the
first one at once, the next ones at most once a second with their count
(`refused=`), so a connect flood cannot flood the log as well. The API's
total is the exception that refuses nothing: a connection over it waits in
the kernel's accept queue, and reaching it is logged through the same
throttle (`api: connection limit reached, new connections wait`, `reached=`).

Two clocks bound a peer's time, besides the size caps:

- **Silence** restarts at every byte: the API's 75 s idle timeout (reads and
  writes), the RTSP `session_timeout` (60 s).
- **A whole request** does not. RTSP: a message (request or interleaved
  frame) must arrive within `request_timeout` (10 s) of its first byte,
  counted from that byte, or from when the message before it was handled;
  beyond, `408` and the connection closes (`conn.rs`). API: a request's head
  must arrive within `HEAD_TIMEOUT` (10 s) of its first byte (`listener.rs`:
  the connection's reads start the clock after each answer, and the router's
  first layer stops it when hyper hands it the request; that layer also says
  when the router has its answer, since a `100 Continue` is a write that is
  not one, and what follows it is the same request's body); the body and the
  answer are under the routes' deadlines (10 s, 60 s for `/api/webrtc` and
  `/api/preload`). hyper's own `header_read_timeout` is not used: it needs a
  timer `axum::serve` does not install. ICE-TCP: a connection no session
  claims within 10 s is closed, then it lives as long as its session.

**Connections that say nothing** (X01, D73). A client that connects and sends no
byte has `FIRST_BYTE_TIMEOUT` (5 s) on the API and `first_byte_timeout` (5 s)
on RTSP, not the 75 s and 60 s of a connection that has spoken; and when a
listener is at its total, the oldest connection that has not sent a byte (and
is at least a second old) is let go for the client that is waiting
(`oxrtc_core::SilentLedger`: one entry a silent connection, removed at its
first byte, so the ledger is bounded by the listener's own total and a
connection that has spoken is never let go). A flood of silent connections
from many addresses, each under its per-address bound, used to hold all 256
slots of the API or RTSP server until their timeouts while the next client
waited in the accept queue or was closed on accept. The same holds for WHEP
sessions: at `max_sessions`, a session whose peer has never been heard from and
is at least 2 s old (`UNHEARD_MIN_AGE`) gives its place to a new offer. A stream
at `max_consumers_per_stream` gives away such a session's consumer place too, to
any newcomer, and else the oldest RTSP reader of the address that holds the most
places (`oxrtc_core::eviction`). A silent connection's socket is closed at once,
without the two-step close of an answer (`linger.rs`): it has no answer to
protect, and its slot is back for the client.

A WebSocket of `/api/ws` is a connection of the API's bounds and has its own
on top (D39): 128 sockets and 64 per address, 64 KiB per message, 50
messages a second, a ping every 20 s and 60 s of silence at most; once
upgraded, its frames start no request-head clock. A response of
`stream.mp4` or `frame.mp4` holds its connection for as long as it lasts
too, and has its own bound on top (D42): 64 at once and 16 per address, the
head within 60 s, 75 s without a fragment written at most for `stream.mp4`,
30 s for `frame.mp4`'s keyframe. A `stream.mjpeg` is counted with them (D46),
under the same 75 s without a picture, and a `frame.jpeg?start=next` while it
waits for its keyframe (D60: 30 s for it, 40 s in all).

The API closes a connection in two steps (D31, `crates/api/src/linger.rs`).
hyper answers as soon as a route has its answer and drops the connection when
the request's body was not read; closing the socket there resets a client
that is still writing, and a reset can destroy the answer it has not read.
So the dropped connection hands its socket to a task that ends the write side
and reads what the peer still sends, for at most `LINGER_TIMEOUT` (2 s) and
`LINGER_BYTES` (256 KiB), until the peer closes or the server stops. The
connection keeps its two slots (the total's and its address's) until the
socket is closed: a lingering connection is still counted.

## The edge: TLS, a Unix socket, a prefix, the proxies in front (D62)

Where the servers listen beyond a plain port, and who a peer really is.

- **`crates/net`** gains the server side of what it shares (still no protocol):
  `server_tls.rs` loads a certificate chain and a key (PEM text or a path, as
  go2rtc reads them; 256 KiB and 16 certificates at most) into a rustls
  `ServerConfig` and says which of the two is at fault without quoting
  either; `trusted.rs` is the list of trusted proxies (addresses and networks,
  64 at most) and `client_address`, which reads `X-Forwarded-For` (then
  `Forwarded`, then `X-Real-IP`) from the right, over at most 32 hops, up to
  the first hop that is not itself listed, and not at all for a peer that is
  not listed; `proxy_protocol.rs` reads (and, for the tests, writes) the PROXY
  protocol, versions 1 and 2, taking exactly its bytes. `fuzzing.rs` has the
  harnesses of the two fuzz targets (`proxy_header`, `forwarded_headers`),
  `testing.rs` (feature `testing`, dev-dependencies only) a self-signed
  certificate and a client that trusts it.
- **`crates/net/src/ws.rs`** (contract C-WS) is the one outbound WebSocket
  client: `ws://` and `wss://` over `connect` and `Tls`, on tokio-tungstenite's
  handshake and framing (the engine the API crate's `/api/ws` route already
  uses; a new direct edge, no new crate). One timeout covers the connect, the
  TLS handshake and the upgrade; the upgrade answer is read up to 64 KiB; a
  redirect is a refusal (`WsError::Status`), never followed, so a stored token
  stays with the host it was given for; a message or frame over `max_message`
  ends the connection (`WsError::TooLarge`); request headers are marked
  sensitive and no error quotes the URL or a header value.
- **`crates/net`, datagram sockets (F14 RAWNET1, D71)**: `udp.rs` is
  `UdpListener::bind(UdpSpec { addr, source, interface, rcvbuf_kib, reuse })`,
  a bound, non-blocking socket (socket2 for the options tokio does not reach,
  then `tokio::net::UdpSocket`) that hands out one datagram at a time
  (`recv`, a 65536-byte buffer; empty, cut and other-sender datagrams are
  counted in `UdpCounters` and left out), never sends, holds its port
  exclusively unless it is a multicast group's, asks for
  `sources.udp_read_buffer_kib` and reads back what the system granted;
  `udp_bind.rs` picks what the socket is bound to (the address as written,
  its scope id with it; a group's own address except on Windows, so that two
  groups on one port never mix; the address of the interface asked for when
  the spec's is unspecified), `udp_error.rs` is why a bind or a read failed;
  `multicast.rs` is the host's interfaces (`if-addrs`, link-local addresses
  included) and the membership of
  a group: IPv4 on the interface the route to the group leaves from, on a
  name, on an address or on every interface, source-specific
  (`IP_ADD_SOURCE_MEMBERSHIP`) when a source is named, IPv6 by interface
  index; `listeners.rs` is `ListenerRegistry`, the counted slots of
  `sources.max_listeners` that a listening source holds for as long as its
  socket. The `sources:` section (`crates/api/src/config/sources.rs`) reads
  the two keys; the sources that use the layer (`rtp://`, `udp://`) come with
  RAWNET2 and the RTSP client's and server's UDP transports.
- **`crates/api`**: the listener is generic over where connections come from
  (`listener.rs`: a TCP port or a Unix socket) and over what they speak
  (`tls_io.rs`: a TLS connection whose handshake is driven by its first read
  or write, so a stalled client holds its own connection only and never the
  accept loop, and is cut after `HANDSHAKE_TIMEOUT`, 5 s). `counted.rs`
  is the connection's clocks (idle, request head, the two-step close) and what
  the router is told of it (`PeerAddr`: the address it is counted under, the
  socket's own, whether it is TLS). `edge.rs` is the public surface
  (`serve_on`, `Binding`, `Edge`, `bind_unix`). A trusted proxy's connections
  are counted in the total alone; `forwarded.rs` is the first layer of the
  router and replaces the connection's address, for the request, by the client
  the proxy names, so every limit, the consumer listing and the log read the
  one address. `base_path.rs` mounts the router under the prefix (the prefix is
  taken off before routing, so no route is written twice) and `config/edge.rs`
  reads the keys.
- **`crates/rtsp-server`**: `accept.rs` is the accept loop of both listeners
  (plain and RTSPS). A peer that is not a trusted proxy takes its per-address
  slot at accept; a trusted one is counted in the total, writes a PROXY
  protocol header within 5 s, and takes the slot of the client it names; then
  a TLS listener handshakes within 5 s; then the connection (`conn.rs`,
  generic over the stream: `serve` takes any `AsyncRead + AsyncWrite` and a
  `PeerInfo` of `peer.rs` - the client's address, the address it reached,
  what carried it (TCP, TLS, later a WebSocket or an HTTP tunnel) and whether
  that is encrypted - so a wrapper of the socket touches no session) is the
  same for both. `talk.rs`, `talk_sdp.rs` and `talk_rtp.rs` are the back channel of a
  reading session (F12D2, D211): `talk_sdp.rs` reads `Require` (bounded, case-folded) and writes the
  `a=sendonly` audio lines of the speaker formats `Stream::talk_formats` found, `talk.rs` is the session's
  talk half (it sets one line up over TCP interleaved, opens `Stream::open_talk` at the first packet in a task
  of its own, keeps what arrives meanwhile, and ends the connection when the line ends), `talk_rtp.rs` reads
  the client's RTP, lengthens its clock and caps what is sent ahead of real time. `transport.rs` reads a `SETUP`'s `Transport` header whole into
  typed offers (its own parser, D78), takes the first offer in the client's
  order that `rtsp.transports` lists and the server runs, and writes the
  answer from numbers it chose; `reader.rs` and `recorder.rs` ask it, and
  refuse a track set up twice and channels that overlap.
  A client that publishes by name (F13P2, D182) takes `recorder_named.rs`:
  `ANNOUNCE` is judged by the core's `Ingest` (`RtspServerConfig::ingest`, built
  by `apps/oxrtc/src/ingest.rs` from `rtsp.publish*`), `auth_publish.rs` is the
  gate's publisher side (whose credential a request needs: `Scope`; the Digest
  or Basic check against `Authorizer::secret`), the stream is claimed at
  `RECORD` and its lease's end is watched beside the socket
  (`PublishLease::closed_owned`); the medias the server does not carry are
  tracks with no depacketizer (`recorder.rs` `Track`): set up, never read.
  `udp/` is RTP over UDP to readers (F13S2, D161): `mod.rs` binds one pair of
  sockets (`rtsp.udp_listen`, RTCP on the next port) and reads both,
  `table.rs` tells a session by the address of its connection and its
  `client_port` pair and believes a report only about the SSRC the server
  chose, `rtcp.rs` reads reports and goodbyes, `send.rs` is the paced,
  never-waiting sender fed by the reader's own bounded queue; `udp_leg.rs`
  is a session's half of it and `egress.rs` the packetizers and drop
  policy both transports share. A publisher over UDP (F13S3, D240) uses the
  same sockets and table: `udp/inbound.rs` takes its datagrams (source and
  SSRC checked, counted for the receiver report, queued bounded), `udp/receive.rs`
  sends it a report every 5 s, `recorder_udp.rs` is its session's half (the
  registrations, the queue, one `oxrtc_depacketize::Reorder` per track) and
  `recorder_dating.rs` places each track's first frame from the sender
  reports of the publisher, UDP or TCP.
- **`apps/oxrtc`** loads both certificates before it binds anything (a bad
  one stops the start naming its key), binds the listeners, and serves the API
  once per listener it has (plain, HTTPS, Unix), all with the same router and
  the same limits.

## Profiling (`crates/diag`, `crates/core/src/prof.rs`, F21D1, D108)

A hot path is marked with `oxrtc_core::prof_span!("name")`: a `tracing` span
of the target `oxrtc_prof` (`oxrtc_core::prof::PROF_TARGET`) at TRACE, entered
for the current scope and taking a string literal only, so a name is chosen in
the source and no request data reaches a profile. The core has no dependency
on `oxrtc-diag`: the macro is the whole contract, and the crate that reads the
spans is installed by the binary.

`oxrtc_diag::layer()` is a `tracing_subscriber` layer behind a per-layer
filter (`ProfFilter`) that accepts the target `oxrtc_prof` and only while a
capture runs. While none does, the filter answers every call site
`Interest::never`, which `tracing` caches in the call site: a disabled
`prof_span!` is `tracing`'s cached check (a couple of atomic loads: 4 to 9 ns
measured in a release build, `crates/diag/tests/cost.rs`) and no call into any
subscriber; while capturing a span costs about 1.2 µs. The cached
answer cannot follow the flag by itself, so `capture::start` and the end of a
capture call `tracing::callsite::rebuild_interest_cache` (twice per capture,
never on a hot path). `filter_fn` was tried first and cannot work: it caches
its first answer per call site for good, so a site reached once while no
capture ran would never be recorded.

A capture is `capture::start()` (a second one while the first runs is
`Busy`) and `CaptureGuard::stop()`, which returns the merged `SpanTable` and
the capture's duration. Each thread records into a table of its own
(registered once, behind a mutex nobody else touches until the capture ends),
so recording is never contended across threads; `stop` merges them. A table
holds 4,096 distinct span paths (`MAX_PATHS`); a path past that counts in one
`<overflow>` row, never dropped. A path is the chain of enclosing
`oxrtc_prof` span names, root first; spans of other targets (an HTTP request
span) never join it. A span is timed from its first enter to its last exit
(a span entered twice at once is timed once); the time a span stays entered
includes its children, so the table keeps that total and
`SpanTable::rows` derives the *own* time of every path (its total less its
direct children's totals), which is what a flame graph's width and pprof's
`flat` mean.

Three renderers read the table, all sorted so the same data is the same bytes:
`pprof::encode` (pprof's `profile.proto`, written by hand from the published
`.proto`, uncompressed, which `go tool pprof` reads: one sample per path,
`value = [own busy nanoseconds, count]`, `busy` the default sample type),
`collapsed::render` (`a;b;c N`, the input of `flamegraph.pl` and speedscope)
and `top::render` (a plain table, heaviest own time first, total and count
beside it). `wire` (tests and the fuzz harness only) is a reader of the wire
format and a structural checker of a profile, written apart from the encoder.

Why spans before a sampler: a sampling profiler needs signals or thread
suspension, i.e. `unsafe`, which the workspace forbids, and Windows, the
owner's platform, has no safe one at all; a native sampler for Linux and macOS
behind a feature is F21D3 (below).

### The native sampler (F21D3, D170)

`crates/diag/src/native.rs` is the part of the native sampler every build has:
`start_native(hz)` and `NativeCapture::stop()`, the `SamplerError`s, and
`table_from_stacks`, which folds sampled stacks (`Stack`: a thread's name, the
function names outermost first, a sample count) into the same `SpanTable` the
span profiler fills, so `pprof::encode`, `collapsed::render` and `top::render`
serve both with no second path. A stack is recorded on every one of its
prefixes (`SpanTable::record_stack`): an entry is inclusive of its children, and
`rows()` takes the direct children off to give each path its own time. A native
table keeps 16,384 paths (a span table 4,096: a stack puts one path per frame
depth), cuts a stack at 128 frames and keeps each function name once, leaked,
at most 32,768 of 200 bytes. The one capture slot (`capture::Slot`) is shared
with the span capture: the two never run together, and a native capture does
not turn the span call sites on.

`native_backend.rs` is the only code that knows `pprof` (the crate, Apache-2.0,
signal-based, Linux and macOS: `cfg(all(unix, feature = "sampler"))`,
`[target.'cfg(unix)'.dependencies]` and an optional dependency, so a Windows
build and a build without the feature carry none of it, checked on the built
file by `apps/oxrtc/tests/sampler_binary.rs`). It owns the profiler on a thread
of its own (`oxrtc-sampler`): the guard is never held across an `.await`,
stops the timer before the names of the functions are looked up, and a capture
dropped without a report stops without looking anything up. `profiling.sampler:
native` is refused by `ProfilingSection::auth()` when `unavailable_reason()` says
the build cannot sample, so `--check`, a reload and a start all say it with the
reason; the route (`debug_routes.rs`, `run_native`) looks the names up on a
blocking thread. `docs/PROFILING.md` says what to build and run, and what to use
on Windows, where no safe sampler exists.

### The endpoints and the heap profile (F21D2, D152)

`profiling:` (`crates/api/src/config/profiling.rs`) turns `/debug/pprof` on:
`debug_routes.rs` holds the routes and the one-capture-at-a-time rule
(`oxrtc_diag::start` is the process-wide flag; a second request is `429` with
the running capture's remaining time as `Retry-After`), `debug_query.rs` the
query (`seconds` bounded by `profiling.max_seconds`, pure, a fuzz target),
`debug_heap.rs` the memory accounts. The routes have a credential of their own
(`profiling.token`, or `username` and `password`: `Auth`, the API's own type,
built from a different section) and are merged outside the API's
authentication, on the API's listener or, with `profiling.listen`, on a
listener of its own that serves nothing else (`profiler_router`,
`apps/oxrtc/src/diag.rs`, the listeners' limits). `GET /api/v1/profile` is the
extra route, behind the API's credential.

The heap profile is not an allocator's: every bound the server keeps has an
owner that reports the bytes it holds. The core reports a stream's cached group
of pictures and the frames waiting in its readers' queues
(`crates/core/src/accounts.rs`, counts read under locks the hot path takes for
a moment: `Stream::memory`, `Hub::memory`), the output budget its bytes outside
any queue (`MemoryBudget::queued_bytes`; its `held` counts the queues too, so
the HLS windows are `held` minus the queues, never counted twice), the API the
log ring and the stills cache, and the binary the process's resident memory
(`ProcessProbe`: `/proc/self/status` on Linux, `sysinfo` elsewhere): what no
account claims is `process;unattributed`, so the total is the number `top`
shows. A reader's queue is counted per stream, not per reader (a channel
knows its queues, not whose they are).

The binary's subscriber (`apps/oxrtc/src/logging/mod.rs`, `build`) is
`registry().with(module filter).with(console.with_filter(not_profiled))
.with(log ring.with_filter(not_profiled)).with(oxrtc_diag::layer())`: the
module filter is global and lets the profiler's target through (the profiler's
own filter decides, per capture), and the two layers that read events keep the
profiler's spans out of themselves, so a capture does not make the console and
the log ring format a span nobody reads, and with no capture every per-layer
filter answers "never".

The span sites of F21D1 are the core's: `hub_publish` (a frame into a
stream, `Channel::publish`) with `timeline_map` and `hub_fan_out` under it,
`queue_push` under the fan-out (one per reader) with `queue_drop` (the frames
dropped to make room) and `memory_make_room` (the output memory budget's
skip of the reader furthest behind), and `subscription_deliver` (a queued item
becoming a reader's event); and the API's outermost layer, `api_request`, named
`api_request:<route template>` through `prof_span_of!("name", route = ...)`
(`crates/api/src/profiling.rs`: the template the route was registered with,
never the client's path, `<unmatched>` for no route). A name with a route is
interned (`oxrtc_diag::intern`: at most 512 leaked strings of 128 bytes, a
`;`, a space or a control character written `_`, the plain name past the
bound), the one place a span name is not a source literal. A span is decided
when it is created and recorded when it closes, so a future that lives for
hours (a source driver's whole run) cannot carry one: the unit of the source
driver loop is the frame it publishes. The sites in the protocol crates
(RTSP packetize, WebRTC session poll, MP4 and HLS muxing, FFmpeg native audio)
are not yet instrumented (one-line edits in crates other lanes own, made last).

## Concurrency

Tokio multi-threaded runtime. Locks are `std::sync` and never held across an
`.await`. Every spawned task is owned by a cancellation token: a slot's
supervisor, a WebRTC session, an RTSP connection. Shutdown cancels the root
token, closes the hub, and waits for the tasks with a deadline.

## The paths differential rig (`scripts/paths_diff/`, N-PATHS-REGEX PE1)

MediaMTX 1.21.3 is the oracle for oxrtc's paths: the rig runs every case of `cases/*.yaml` against a MediaMTX gateway
in front of a camera server and records what it did as one JSON golden per case in
`apps/oxrtc/tests/data/paths_golden/`; CI never needs MediaMTX. `scripts/paths_diff/README.md` is the operator's page.

| Piece | Role |
|---|---|
| `model.py` | the case format and its refusals (a typo in a case is an error), `{camera}` substitution, the golden's stable text |
| `rtsp.py` | a small RTSP client over interleaved TCP: `Reader` (DESCRIBE, SETUP, PLAY, held open, frames counted) and `Publisher` (ANNOUNCE, SETUP, RECORD) report what the server answered, `Location` included |
| `gateway.py` | one MediaMTX process: probed loopback ports, every other protocol off, atomic configuration writes, its control API, `--validate-conf`, its log reduced to the lines that are verdicts and masked |
| `camera.py` | the camera server (a second MediaMTX fed by FFmpeg copying `scripts/smoke_camera.h264`) and the requests it was asked, which is where `$G1` and `$MTX_QUERY` become visible |
| `runner.py`, `targets.py` | one case against one target (`MediamtxTarget`; oxrtc's follows the paths API): validate, start, probe each name, run the actions, stop |
| `record.py`, `diff.py`, `compare.py` | record the goldens (`--check` for drift); diff oxrtc against them, an expected difference written in the case with its decision number and an unexplained one failing |

`apps/oxrtc/tests/paths_golden.rs` holds the goldens to their shape in CI (a count, the M-facts pinned, an outcome class
per probe, no port, time or path of the recording machine) and is where the replay against oxrtc's parser and table
goes once PC1, PC2 and PF1 are on `main`.

## The Home Assistant app harness (`scripts/addon/`, F33 PR1)

A Home Assistant app run without Home Assistant, for the paths plain `docker run` cannot reach. `hassio_net.sh` makes the
Supervisor's bridge (`hassio`, 172.30.32.0/23); `supervisor_standin.py` answers at 172.30.32.2 what an app asks
`http://supervisor` (with the Supervisor's own access rules: no token 401, another token 403, `/network/info` only with
`hassio_api`) and forwards `/core/websocket` to the stand-in Home Assistant `crates/hass/examples/fake_ha.rs`;
`ingress_proxy.py` is the Ingress hop with the headers Core and the Supervisor send; `run_app.py` starts the app as the
Supervisor does; `probe.sh` runs bashio from the Home Assistant base image against it; `edge_pages.mjs` opens every web page
under the Ingress prefix. It is test tooling: nothing of it is in a release, and a stand-in is not the Supervisor
(`scripts/addon/README.md` lists where they differ).

## HLS segments (`crates/hls-media`, N-HLS-SRC HSFM1 to HSFM3, D142, D239, D255)

`crates/hls-media` (`oxrtc-hls-media`) is the media layer of HLS **as a source**: bytes of a segment in,
tracks and frames of the core out, no I/O and no task; the playlist engine (HSEN3, `crates/http-client`)
fetches and hands it bytes. It depends on `oxrtc-core` (and `oxrtc-mp4`, in tests, whose writer makes
init segments to read back) and `oxrtc-hls-playlist` (the `KeyMethod` of `EXT-X-KEY`); the MPEG-TS and
packed-audio arms plug in at HSFM4 and HSFM5.

| File | Holds |
|---|---|
| `atoms.rs` | the bounded cursor and the box iterator (64-bit sizes, size 0; a size under its header or past the input is an error and ends the walk) |
| `init.rs` | `Init::parse`: `ftyp`, `moov` with `mvhd`, each `trak` (`tkhd`, `mdhd` timescale and language, `hdlr`, `edts/elst`, the first sample entry), `mvex/trex`, `pssh` system ids |
| `entry.rs` | the sample entry: `Entry::{Avc, Hevc, Aac, Opus, Flac, Unsupported}`, `encv`/`enca` resolved to their original format, QuickTime `wave` followed to `MAX_DEPTH` |
| `nal_config.rs`, `audio_config.rs` | `avcC`, `hvcC` (NAL length size 1 to 4, the first SPS, PPS and VPS), `esds`, `dOps`, `dfLa` |
| `protection.rs` | `sinf`: original format, scheme (`cenc`, `cens`, `cbc1`, `cbcs`), `tenc` defaults |
| `unsupported.rs` | the one table of entries oxrtc recognises and does not carry, with the reason |
| `track_info.rs` | `InitTrack::track_info()`: the core's `TrackInfo` (clock 90 kHz for pictures, the sample rate for sounds), validated by the core, or the `Unsupported` |
| `segment.rs` | the top level of a media segment: each `moof` with where it starts, where the `mdat` data is (a box cut by a stall is clipped to what arrived and flagged), `emsg` counted, `styp`/`sidx`/`prft`/`free` and unknown boxes skipped, a size under its header ends the walk, at most `MAX_FRAGMENTS` (65536) `moof` |
| `moof.rs` | one `moof`: `tfhd` (every default, `base-data-offset`, `default-base-is-moof`, the legacy rule), `tfdt` v0/v1 (absent: the track's last end), `trun` in every flag combination (data offset absent, negative or explicit; per-sample duration, size, flags and composition offset; first-sample flags) with the `trex` fallbacks, `senc`/`saiz`/`saio` kept raw; at most `MAX_FRAGMENT_SAMPLES` (4096) a `moof` |
| `fragment.rs`, `fragment_state.rs` | `FragmentReader::new(&Init)` and `read(&Bytes)`: frames in decode order across the tracks of a `moof`, the per-track state a segment continues from (next decode time, parameter sets), `FragmentEvent::{Tracks, Frame, Encrypted, Skipped, Truncated}` and `ReadStats` |
| `sample.rs`, `rescale.rs` | the rewrite of NAL length prefixes of 1 to 3 bytes to the core's 4 (a 4-byte sample is not copied), the keyframe rule, the in-band parameter set scan; the 128-bit exact time conversion |
| `build.rs`, `build_frag.rs`, `fuzzing.rs`, `fuzzing_segment.rs` | writers of init segments and of fragments for tests, and the harnesses of the `cmaf_init` and `cmaf_segment` fuzz targets (feature `fuzzing` and tests only) |

The contract HSFM2 and HSFM3 build on: an `Init` has 1 to 8 tracks; a track the core can carry gives its
`TrackInfo` with the parameter sets of the entry (or none, for `avc3`/`hev1` or an entry without them,
which the first keyframe completes: `Entry::in_band`); the NAL length size of each video track is kept
(`Entry::length_size`) for the rewrite to the core's 4-byte prefixes; a track with `protection` needs
HSFM6 before its samples mean anything. D142 says what is read, ignored and refused.

HSFM2 adds `FragmentReader`: built from an `Init`, it reads the segments (or parts, or the concatenation of
parts) that follow it. Its contract for HSFM3: `Frame::track` indexes `tracks()` (the tracks the core carries,
in init order); `pts` and `dts` are on the core's clock for the track (90 kHz, the sample rate), converted
exactly (floor, 128 bits); `ReadFrame::ticks` is the decode time in the track's own timescale; a keyframe is
decided by the sample flags (non-sync bit, `sample_depends_on` 1 or 2) and by the NAL types for `avc3`/`hev1` and
where the flags say nothing; a changed in-band parameter set is a `Tracks` event before its frame (a set the
core refuses is counted, not applied); the samples of an encrypted track come as `Encrypted` runs with their
raw `senc`/`saiz`/`saio` for HSFM6; a segment cut by a stall gives the whole samples before the cut and a final
`Truncated`; what is emitted never exceeds the data of the `mdat` boxes (a `trun` that points several samples at
the same bytes is refused), a segment is 64 MiB, a sample 16 MiB.

HSFM3 adds what the engine calls, `SegmentReader::push(bytes, ctx) -> events` (`reader.rs`), one per
rendition. `sniff.rs` tells the container from the bytes; the `EXT-X-MAP` init of the context (or the `moov`
of a self-contained segment) makes the `FragmentReader`, and a new track list is a `Tracks` event only when
it differs; the edit list is applied to the reader's times; `clock.rs` puts every frame on one axis that
only goes forward (epochs at a discontinuity, announced or found, the tracks keeping their offset) and dates
it from `EXT-X-PROGRAM-DATE-TIME`. Its contract for HSEN3: push the segments and parts of a rendition in
playlist order with their media sequence number; `MediaFrame::track` indexes the last `Tracks`; `pts` and
`dts` are on the core's clock for the track, `media_time` is what a driver paces by; a segment under a key,
a transport stream, packed audio and subtitles come back as `Skipped` until HSFM4 to HSFM6 fill those arms
(D255).

## HLS playlists (`crates/hls-playlist`, N-HLS-SRC HSPL1 to HSPL3, D160, D258)

`crates/hls-playlist` (`oxrtc-hls-playlist`) is the playlist layer of HLS **as a source**: the bytes of a
playlist in, plain data out, no I/O, no clock, no task. The engine (HSEN3, `crates/http-client`) fetches,
this crate reads and answers. It depends on `oxrtc-core` (the `Codec` of the support table) and `thiserror`.

| File | Holds |
|---|---|
| `parse.rs` | `parse` / `parse_in`: what a body is (media, multivariant, HTML, binary, an IPTV channel list), the framing quirks (BOM, CR LF, a lone CR, no final line break); the refusal reasons are fixed texts that quote nothing |
| `media_parse.rs`, `media.rs` | the media playlist: segments with their map, keys (one per key format, in force until replaced), byte ranges (an omitted offset follows the previous range of the same resource), discontinuity, program date, gap, bitrate; date ranges with every attribute; vendor markers (`EXT-X-TWITCH-PREFETCH`, `EXT-X-CUE-OUT/IN`, `EXT-OATCLS-SCTE35`) listed with the segment they stood before; `Quirks` counts what was tolerated |
| `master_parse.rs`, `master.rs` | the multivariant playlist: variants, renditions, keyframe variants, session data and keys, content steering; `Master::single` makes the one-variant master of a media playlist given where a master was expected |
| `attr.rs`, `text.rs`, `time.rs` | the one attribute-list parser (quoted strings with commas, hex, decimal, `WxH`), line splitting, decimal seconds as microseconds, ISO 8601 dates |
| `define.rs` | `EXT-X-DEFINE` (`NAME`/`VALUE`, `IMPORT`, `QUERYPARAM`) substituted in both kinds; `Context` carries what a media playlist imports from its master and its own URL's query |
| `ll.rs`, `ll_parse.rs` | the Low-Latency tags: parts (with their byte ranges resolved), the open segment (parts and no `EXTINF` yet), preload hints, rendition reports, server control, `PART-TARGET`, `EXT-X-SKIP` |
| `tags.rs` | keys and date ranges, shared by both parsers |
| `window.rs`, `window_types.rs` | `Window`: the reloads of a live playlist merged, each segment and part once, by number (D258) |
| `reload.rs` | the query of the next reload (`_HLS_msn`, `_HLS_part`, `_HLS_skip`), the hold-backs, the join point |
| `trace.rs`, `fuzzing_window.rs` | recorded playlist traces read back, and the `hls_window` harness (tests and fuzzing only) |
| `codecs.rs` | `CODECS` read into families, and `codec_support`: the one table of what an HLS source carries |
| `select.rs` | `select`: the variant, the demuxed audio rendition, the redundant-stream backups and the failover list; `Overrides::from_options` reads `#variant`, `#bandwidth`, `#resolution`, `#audio`, `#video` |
| `write.rs`, `write_ll.rs` | `to_text` of both kinds: the canonical text, which reads back equal (the fuzz harness holds that) |
| `limits.rs` | every bound, as constants and as `Limits` |
| `fuzzing.rs` | the `hls_playlist` fuzz harness (feature `fuzzing` and tests only) |

The contract HSPL3, HSPL4 and the engine build on: a `Playlist` is `Media` or `Master`; a `Segment` carries the
`EXT-X-MAP` and the `EXT-X-KEY`s in force at it (shared, not copied), its byte range with the offset resolved
and its duration in whole microseconds; `Media::sequence_of` gives the media sequence number a default IV
needs; URIs are kept as written (HSPL4 resolves and redacts them); `Quirks` is what the engine may log once.
Limits: 8 MiB a body, 100 000 segments, 16 KiB a line, 64 attributes a tag, 1000 date ranges, 1000 variants
and 1000 renditions, 256 variables, 64 KiB a line once variables are expanded and 32 MiB of expansion in all.
D160 says what is read, tolerated and refused, and how a variant is chosen.

**The live window** (HSPL3, D258) is the engine's only view of a live playlist. It calls `Window::update` with each
reload and gets `Event`s in order: `Reset` (the origin restarted), `Missed(n)`, `Discontinuity`, `Part` as parts
are listed, `Segment` once it is whole (`complete_in_parts` says whether its parts were all given or the segment
itself is to be fetched), `Ended`. `Delta::changed` restarts the engine's stall clock; `stale` is an older copy
that was ignored. A refused reload (`CannotCover`, `DeltaRange`, `TooLarge`, `Sequence`) leaves the window as it
was: the engine reloads in full. It then asks `skip_request(age)` and `reload_query` for the next request,
`preload_hints` and `rendition_reports` for HSEN5 and HSEN6, and `join_point` where to start a live source.

## The HLS source engine (`crates/http-client/src/hls`, N-HLS-SRC HSEN3, D269)

The engine drives the three layers below it: the HTTP client fetches, `oxrtc-hls-playlist` reads the playlists,
`oxrtc-hls-media` reads the segments. One run is three loops joined by bounded channels; the first that fails ends the
run.

| File | Holds |
|---|---|
| `mod.rs` | `run`: the first playlist, the variant of a master, the loops; the fragments (`#start`, the variant options), what makes a URL or an answer HLS, the stall window |
| `load.rs` | one playlist request (parsed, or `304`), URI resolution against the URL that answered; only `http` and `https` |
| `follow.rs` | the reload cadence (half the target after a change, then longer up to the target), `If-None-Match` and `If-Modified-Since`, the `Window`'s events turned into one job a segment, the join point, the key in force |
| `feed.rs` | the segments in order, 2 in flight, their init segment and keys (kept for the run), 2 retries for a 5xx or a timeout, `SegmentReader::push` |
| `pacer.rs` | frames published at media speed; no media for the stall window ends the run |
| `driver.rs` | `SourceDriver`: a client per run, the codecs and target duration remembered from the last one |

Bounds: 64 jobs and 1024 frames between the loops, so an origin with an endless `EVENT` playlist is read at media speed
and holds about a dozen seconds; `Client` bounds each body and connection. `HttpFactory` builds the engine for a
`.m3u8` or `.m3u` path or `#hls`, and the webcam driver hands a playlist it finds to it.

## The HTTP client of an HLS source (`crates/http-client`, N-HLS-SRC HSEN1)

`fetch.rs` reads a webcam: one URL, one request after another. A source that reads many URLs (an HLS
playlist, its keys, initialisation sections and segments, from one origin or several) uses `Client`
(`HttpFactory::client(spec, ClientOptions, Option<UrlCheck>)`), one per source.

| File | Holds |
|---|---|
| `client.rs` | `Client` and `Request`: `get(url, request)` with redirects (5), the Digest/Basic answer kept for the next paths, `Authorization`, `#header=` and the cookie sent to the source's origin only, `Range`, `If-None-Match`, `If-Modified-Since`, the `UrlCheck` hook (HSEN2's SSRF policy), the status to `SourceError` mapping, counters (`Stats`) |
| `pool.rs` | `Budget` (the process-wide connection budget), per-origin (4) and per-source (8) permits held until a body is read or dropped, the idle connections kept for 30 s |
| `reply.rs` | `Reply` (status, `Head`, body read with `chunk()` or `bytes()`), `Kind` (the byte cap and default deadline of a playlist, key, init or segment), the stall timeout and deadline, `drain` of a response nobody wants |
| `ranges.rs` | `ByteRange`, `parse_content_range`, the slicer that cuts a part out of a `200` |
| `cookies.rs` | the jar |
| `policy.rs` | the address policy (D238): `Policy` (`sources.hls_allow_private_targets`, `#allow_private`) and `OwnEndpoints` (this server's listeners); a name is resolved once per connection (`oxrtc_net::resolve`), every address is classified (`oxrtc_net::classify`: `Public < Private < LinkLocal < Loopback`, IPv4 carried by mapped, NAT64, 6to4, Teredo and compatible forms included) and the connection (`oxrtc_net::connect_addrs`) goes only to the addresses a request may reach: those not more private than the playlist that named the URL (`Request::reference`, from `Reply::peer_class` of that playlist), and none of this server's own ports unless the playlist is on loopback. A connection kept in the pool is checked again at use; a redirect never reaches further in than the request that began it |
| `fuzzing/hls.rs` | the harness of the `hls_http_head` fuzz target |
| `fuzzing/target.rs` | the harness of the `hls_target` fuzz target |

## Releases

Two binaries ship: `oxrtc` everywhere, and on Linux `oxrtc-exec` beside it
(see "Processes"). `scripts/release_local.py` builds them for linux-amd64,
linux-386, linux-arm64, linux-armv7, linux-armv6, windows-amd64, windows-386,
windows-arm64, macos-arm64 and macos-amd64 (the ELF, PE and Mach-O headers of each
binary are read for the machine, the libraries and the floor it claims: `release_elf.py`,
`release_pe.py`, `release_macho.py`) and packs each
platform's archive (the Linux ones with `packaging/systemd/oxrtc.service`) with the
licences, the README, `THIRD_PARTY_NOTICES.txt` (cargo-about's report
rendered by `scripts/release_notices.py`) and a CycloneDX SBOM per binary;
`release.yml` runs it per platform (D17), and is what publishes a release, on
its tag; the script publishes nothing, and a tag that already has a release
(the fallback: built here because Actions could not run) is left alone by
the workflow, so the two never both publish (D33). The script first fetches
every crate of the lock file: the notices are made offline, from the whole
graph, the other platforms' crates included. A Linux binary built elsewhere is
checked by reading its ELF headers (`scripts/release_elf.py`), since it
cannot run there: glibc 2.35 is the floor, every loadable segment is aligned
to 64 KiB on arm64 (the Raspberry Pi 5's kernel uses 16 KiB pages), and no library outside glibc is
needed - aws-lc, the only C code (R15), is linked in. The Windows binary links
the C runtime in (`+crt-static`) and its PE imports are read the same way
(`scripts/release_pe.py`): Windows' own DLLs only, no `VCRUNTIME140.dll`. The 32-bit
ARM builds (D64) go through zig as linker and C compiler, and their ELF
attributes are read for the ARM level the archive claims
(`Tag_CPU_arch`). No build writes a path of its machine: rustc and the C
compilers map the checkout, cargo's and rustup's directories away
(`release_local.py`'s `build_environment`), and `scripts/release_paths.py` reads
every binary and archive for the builder's own paths and fails the build on
one.

### Packaging and services

`Dockerfile` makes the container images from the release archives alone (the
archive's checksum is read from `SHA256SUMS` first): a distroless `plain`
target and a Debian `ffmpeg` one, run as user 65532 from `/config`;
`release.yml` builds each for amd64, arm64 and arm/v7, runs each on its
architecture (`scripts/smoke_image.py`) before it pushes it to
`ghcr.io/<owner>/oxrtc`, and signs and attests assets and images. The process
a service runs is the console program's: `apps/oxrtc/src/supervisor.rs`'s
`serve`. `service.rs` (Windows only, the `windows-service` crate, no shell) is
`oxrtc service install|uninstall|start|stop|run`: the control manager's calls,
a log in a file (`logsink::file::FileSink`: 10 MiB, one predecessor) since a service has no
console. The systemd unit is a file (`packaging/systemd/oxrtc.service`), held
to what PACKAGING.md says by `scripts/tests/test_systemd_unit.py`.

## The metrics page (F21O3, D166)

`crates/api/src/metrics_route.rs` serves `GET /metrics` (and
`metrics_router` for a listener of its own); the page is built from three
places and written by `oxrtc-metrics` (below):

| Source | Where | What |
|---|---|---|
| The hub | `apps/oxrtc/src/observe.rs` (`HubSource`, the `MetricsSource` the API takes) | streams, sources, consumers, limits, the output memory budget; MediaMTX's paths and sessions as a `compat::Input` |
| The API | `crates/api/src/metrics_api.rs` (`ApiState::collect_api`) | requests by route template and status class, a latency histogram per template, in flight, the slots of sockets and responses, web sessions |
| The writer | `crates/metrics` | the families, the cap, the formats, the cache |

The credential is `config::own_auth`, the one rule `profiling:` follows too:
a token, a user name and password, or neither with `allow_unauthenticated`.
The page's credential is checked by the route itself, outside the API's
authentication, and a wrong one is counted in a `Logins` limiter of its own
(5 a minute per address group, then `429`). `cors::apply` is the one
cross-origin rule of the API and of this page, with the page's own list
(`metrics.origin`). oxrtc's own families are written first, so that when the
series cap cuts, it cuts the per-session rows a client creates and not the
numbers that say the server is in trouble. The API's request counters are one
layer outside everything but the profiler's span; it does nothing while the
page is off. Not yet: the sessions of F21O1's contract (the consumers are
listed as they are in the hub), the process and runtime numbers (F21O4), the
protocol collectors (F21O5), the log counter by level.

## Metrics exposition (`crates/metrics`, F21O2, D121, D122)

The crate has no idea what a session is. A collector hands a `Builder` a
metric name, a help text, a type, up to eight labels and a value; the builder
checks the names (`[a-zA-Z_:][a-zA-Z0-9_:]*`, labels without `:` or a `__`
prefix), cuts every label value at 256 bytes and replaces its control
characters, refuses a repeated label set, keeps at most `max_series` series
(20,000 by default, 200,000 at most; the ones past it are dropped in the order
they came and counted) and never fails: what it refused is two numbers,
`oxrtc_metrics_series_dropped` and `oxrtc_metrics_series_rejected`
(`Builder::account_for_losses`). `render` writes the finished `Page`:

| | Prometheus 0.0.4 | OpenMetrics 1.0.0 |
|---|---|---|
| Chosen by | the default, and any `Accept` that does not prefer the other | `Accept: application/openmetrics-text` with a `q` above `text/plain`'s (what Prometheus sends) |
| Counter | `# TYPE x_total counter`, sample `x_total` | `# TYPE x counter`, samples `x_total` and `x_created`; a "counter" whose name has no `_total` is `unknown` |
| MediaMTX's names | `gauge` or `counter` by field | `unknown` (MediaMTX writes them untyped) |
| Section comments | kept (`# Paths`, `# The remoteAddr label is deprecated.`) | dropped (OpenMetrics has no free comment) |
| End | the last line | `# EOF` |

`compat/` writes MediaMTX's page from an `Input` (paths, forward destinations,
and one `Record` per session or connection of a section) through a table
(`compat/table.rs`: for each section its prefix, title, labels, the rows as a
suffix, a float or integer, a gauge or counter, and the deprecated rows as
aliases of another suffix): a lane that gives oxrtc a kind of session adds
rows, not code. `query.rs` reads `type=` and the thirteen filters
(`path=`, `rtsp_session=`, `hls_muxer=`...) as Go reads a query string; a
filter written for a section shows that section only, as MediaMTX does.
`cache.rs` is `Scraper`: an async mutex around the build, a page kept
`metrics.cache_ms` for a format and query, 16 pages at most, gzip made once
(`gzip.rs`) for a page of at least 512 bytes. `negotiate.rs` reads `Accept` and
`Accept-Encoding`. The fuzz targets are `metrics_render` and `metrics_query`
(harnesses in `fuzzing.rs`). The endpoint, its configuration keys and its
credential are F21O3's.
