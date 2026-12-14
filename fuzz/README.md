# Fuzzing

cargo-fuzz targets for the code that reads the network. The crate is its own
workspace (libFuzzer needs a nightly compiler and sanitizer flags the main
workspace is never built with); `rust-toolchain.toml` stays pinned, and a
dated nightly is named on the command line.

| Target | What it feeds | Harness |
|---|---|---|
| `rtsp_request` | bytes on an RTSP connection, cut into reads of a chosen size: requests, interleaved frames, keep-alives | `oxrtc_rtsp_server::fuzzing::rtsp_stream_bytes` |
| `sdp_announce` | an `ANNOUNCE` body, then each kept track into its depacketizer | `fuzzing::sdp_announce` |
| `sdp_describe` | any track list through `DESCRIBE`'s SDP and back through `ANNOUNCE`'s parser | `fuzzing::sdp_roundtrip` |
| `depacketize` | RTP packets from a publisher into the H.264, H.265, Opus, G.711, L16 and AAC depacketizers | `fuzzing::depacketize_bytes` |
| `packetize` | frames through this server's packetizers and back through the depacketizers | `fuzzing::packetize_bytes` |
| `jpeg_frame` | a JPEG file, or a scan behind valid headers (with the standard Huffman tables or tables of its own, coded again), through the RTP/JPEG reader, the fragments and the packetizer, and back through the depacketizer | `fuzzing::jpeg_frame` |
| `authorization` | the parameters of an `Authorization: Digest` header, the way a reader sends them: quoted and bare values, escapes, commas inside quotes; read, written out and read again | `fuzzing::authorization` |
| `wav_stream` | a WAV stream as an HTTP server sends it (openIVR's sound de-duplicator): the header with its chunks, then the samples, cut into reads of a chosen size; the header read within 4 KiB, less than one sample frame held after it, the same format and samples whatever the reads | `oxrtc_audio::fuzzing::wav_bytes` |
| `multipart` | a webcam's `multipart/x-mixed-replace` stream, cut at a chosen read size and in one piece | `oxrtc_http_client::fuzzing::multipart_bytes` |
| `whep_offer` | a WHEP offer, the SDP a remote browser writes: its microphone line (the first audio line that only sends: Opus, PCMA and PCMU, each once), every other line that only sends refused by position, the refusal written into the text and read by str0m again with exactly those lines disabled and the viewer's codecs unchanged, and the same text cut to one codec on a line | `oxrtc_webrtc::fuzzing::whep_offer` |
| `mic_rtp` | the packets of a page's microphone as a script (codec, spacing, clock, size, payload): at most 1200 bytes, an Opus packet states a duration of 120 ms or less, the sound taken never above a second and twice the time that passed, the clock never back, every packet counted once; its proptest twins are `any_packets_keep_the_microphones_bounds` and `packets_close_to_a_browsers` | `oxrtc_webrtc::fuzzing::mic_rtp` |
| `turn_datagrams` | what a TURN server (or a spoofer of its address) sends the TURN client: datagrams, answers to its requests in flight, ChannelData, with data sent and time passing | `oxrtc_webrtc::fuzzing::turn_datagrams` |
| `turn_stream` | what a TURN server sends over TCP, where nothing marks a message's end but its own header: the byte stream cut into reads of any size, the same messages whatever the reads, each taken by the allocation, nothing buffered beyond one message, a longer one read past | `oxrtc_webrtc::fuzzing::turn_stream` |
| `ice_url` | a `webrtc.ice_servers` URL | `oxrtc_webrtc::fuzzing::ice_url` |
| `sdp_fragment` | the body of a `PATCH` on a WHEP session resource (`application/trickle-ice-sdpfrag`): its user name fragment and its candidate lines, at most 16 | `oxrtc_webrtc::fuzzing::sdp_fragment` |
| `answer_streams` | an SDP answer as str0m serialises it from a browser's offer, through the rewrite that names one stream for the session: its `a=msid`, `a=ssrc ... msid:` and `a=msid-semantic` lines, whatever an offer made str0m write after an id | `oxrtc_webrtc::fuzzing::answer_streams` |
| `mp4_reader` | any bytes into the fragmented MP4 reader the writer's tests use (`crates/mp4/src/reader.rs`), as an init segment and as a fragment: 64-bit sizes, `tfhd` and `trex` defaults, every base data offset rule, two samples sharing a byte refused; every sample's bytes within the input | `oxrtc_mp4::fuzzing::reader_bytes` |
| `mp4_writer` | tracks (H.264, H.265, AAC, Opus, G.711, L16; parameter sets and AAC configurations taken from the input), a fragmenting and frames of every shape through the fragmented MP4 writer, read back by that reader: decode times contiguous across fragments, each accepted frame's bytes, composition offset and flags as given, FLAC frames with their sync and CRC, the fragment's independence and span as its samples say | `oxrtc_mp4::fuzzing::writer_bytes` |
| `mpegts_reader` | any bytes into the MPEG-TS reader the writer's tests use (`crates/mpegts/src/reader.rs`), as they are and with each packet's sync byte set: the tables with their CRC, the counters, each PES put back together, never more payload than input | `oxrtc_mpegts::fuzzing::reader_bytes` |
| `mpegts_demux` | any bytes into the public incremental MPEG-TS demuxer (`crates/mpegts/src/demux.rs`), as they are and with each packet's sync byte set behind real tables, read whole and in pieces with small bounds (`Limits`): the same events whatever the pieces, the bytes held within `max_held_bytes` after every call and none after the end, never more payload than input, no PES over its bound; and a stream written from the input (PAT, PMT, video and audio PES with and without a declared length, at the stride 188, 192 or 204) with packets lost, repeated, flagged with a transport error and padded with null packets: only PES that were written whole, in order per PID, and all of them when nothing was damaged | `oxrtc_mpegts::fuzzing::demux_bytes` |
| `mpegts_writer` | tracks (H.264, H.265 with and without parameter sets, AAC with a configuration from the input, Opus) and frames of every shape through the MPEG-TS writer, the tables asked anywhere, read back by that reader: whole packets, counters unbroken, each accepted frame one PES on its track's PID at its time (33-bit) with its bytes at the end, a refused frame writing nothing | `oxrtc_mpegts::fuzzing::writer_bytes` |
| `ws_message` | a text frame of `/api/ws` (go2rtc's WebSocket API): a frame taken as a message is JSON read whole, an offer in either dialect carries the value it was sent with, a candidate is one line without `a=`, an `mse` codec list makes a wish of known codecs of the right kinds, each once, and every message written from what was read is JSON that parses back to the same fields | `oxrtc_api::fuzzing::ws_message` |
| `mp4_query` | the query of `/api/stream.mp4`, `/api/frame.mp4` and `/api/stream.aac` (the raw routes' shared reader `rawout::filtered`, `start`, `stream.aac`'s wish): the wish made of it asks only for codecs the MP4 writer takes, each once and of its media's kind, never any codec; `duration` is the whole seconds given; every `filename` makes a `Content-Disposition` whose quoted name holds no quote, backslash, slash or control character, at most 128 characters, and whose `filename*` decodes back to that name | `oxrtc_api::fuzzing::mp4_query` |
| `hevc_codec_string` | an H.265 entry of an MSE codec list (ISO/IEC 14496-15 annex E, `hvc1.1.6.L153.B0`, D44): read into the profile space, profile, tier and level the reader decodes, or refused; the numbers read are within their fields, and a string written back from them is read the same; its proptest twins are `oxrtc-core`'s `any_codec_string_is_read_or_refused` and `a_written_string_is_read_as_written`, and `ws_message` checks each entry of an `mse` list is read so | `oxrtc_core::h265_receiver::HevcReceiver::from_codec_string` |
| `jpeg_split` | a byte stream of JPEG pictures as FFmpeg writes it to a pipe (`-f mjpeg`, the Motion JPEG transcode of `/api/stream.mjpeg`, D46), cut into reads of a chosen size under a chosen limit: each picture from a start to an end of image, within the limit, in the input in order; the bytes held bounded; the same pictures whatever the reads; and the same bytes read as one picture (a webcam's, from the network): its header, the standard Huffman tables written in only just before a scan that has none, the rest unchanged; its proptest twins are `oxrtc-core`'s `any_bytes_keep_the_invariants`, `streams_of_pictures_keep_the_invariants` and `any_picture_keeps_the_tables_invariants` | `oxrtc_core::jpeg::split_invariants`, `tables_invariants` |
| `config_text` | a configuration file's text, the body of `POST /api/config` and the file `PUT` and `DELETE /api/streams` edit (D48): the parser and go2rtc's merge never panic; a stream set or removed in the text changes nothing outside `streams:` when both texts parse, reads back with its sources once set and is gone once removed; its proptest twins are `any_text_keeps_the_config_invariants` and `an_operators_file_is_edited_in_place` | `oxrtc_api::fuzzing::config_text` |
| `web_headers` | the `Host` and `If-None-Match` of a request for a page of the web interface (D50): the Content-Security-Policy keeps its eleven directives in printable ASCII and names a WebSocket origin only as the request's own plain `Host` (no quote, space or semicolon of it); a tag is answered `304` exactly when the header lists it, strong or weak, or `*`; its proptest twins are `web_headers_random_bytes` and `web_headers_as_written` | `oxrtc_api::fuzzing::web_headers` |
| `login_request` | a request's `Cookie` header and a login's JSON body (D58), split at the first line end: a body is a token or a user name and password within 1024 bytes each, or nothing; at most four session cookies are read, none across a `;`, none names a session when none is open; a session opened and written first in the same header is found, and no more once closed; its proptest twins are `login_request_random_bytes` and `login_request_as_written` | `oxrtc_api::fuzzing::login_request` |
| `origins` | the entries of `api.origin` and `api.frame_ancestors` and a page's `Origin` header (D59), split at the first NUL: an origin read is written back no longer and read again the same; the `frame-ancestors` directive names only `'self'`, `*` or origins in printable ASCII; a page let in by a list is echoed with its own bytes, let in by the policy too and names a plain origin; a page that writes an entry of the list is let in; its proptest twins are `origins_random_bytes` and `origins_as_written` | `oxrtc_api::fuzzing::origins` |
| `source_options` | the options of a source spec more than one driver reads (D67): `#media=` (`video`, `audio`, both, anything else refused, once only), at most eight `#header=Name: value` of a header's name and printable ASCII within their bounds, none that frames the request (`Host`, `Content-Length`...), and the spec's redacted form and `Debug` never showing a value; `#fingerprint=` as 64 hexadecimal digits, with `sha256:` or colons or none, written back as it was read; its proptest twins are `options_random_text`, `options_as_written`, `a_header_value_never_shows_in_the_redacted_form` and `any_fingerprint_is_read_back_as_written` | `oxrtc_core::spec_options::options_invariants` |
| `play_input` | any text a request may name as a sound to play (`/api/ffmpeg`, `/api/streams?dst=&src=`, D65), under any policy (URLs on or off, private addresses on or off, any path on or off) and any pacing: refused, or accepted as one argument that is not empty, not an option and has no control character; a file is its absolute path inside the media directory (a regular file, never outside it unless `any_path`); a URL is `http`, `https`, `rtsp` or `rtsps`, has no space, backslash or quote, and where private addresses are refused its host as FFmpeg's `av_url_split` reads it (the authority ends at `/` or `?`) is none of the private ones; the same answer twice; the command line made of it has one `-i` followed by that argument, the whitelist of its kind, and no word of its own that is not the player's; its proptest twins are `any_bytes_are_classified_without_a_panic`, `any_text_that_looks_like_a_request_keeps_the_invariants` and `a_long_text_is_refused_or_kept_within_the_invariants` | `oxrtc_ffmpeg::fuzzing::play_input` |
| `transport_header` | the value of a `Transport` header of a `SETUP` (D78), any bytes up to 512 and 8 offers: read by the server's own parser (not `rtsp-types`', which asserts on a lone quote in `mode=` and `dest_addr=`) into typed offers, or refused (`400`) when too long, too many or not well formed; every pair of channels and ports a real pair (no lone 255, no zero port); for every set of allowed transports and either end of the session the offer taken is the first that fits; the answer written for it holds numbers and the grammar only, reads back to the channels granted and survives a response's parse; its proptest twins are `transport_header_random_bytes` and `transport_header_plausible_offers` | `oxrtc_rtsp_server::fuzzing::transport_header` |
| `ws_frames` | any bytes into the WebSocket frame decoder of the RTSP tunnel (`crates/rtsp-tunnel`), from either side, whole and cut into reads: the same data, control frames and error, never more payload than input, 139 bytes held at most; then the input written as frames and read back as it was; its proptest twins are `frames_of_any_bytes` and `frames_of_frames` | `oxrtc_rtsp_tunnel::fuzzing::frames` |
| `http_tunnel_head` | any bytes as the HTTP head that opens an RTSP tunnel, as a request and as a response: the same verdict however far it has been read, nothing awaited over 8 KiB; the WebSocket upgrade and the QuickTime tunnel readers on it, what they accept answered and written back; its proptest twins are `heads_of_any_bytes` and `heads_of_heads` | `oxrtc_rtsp_tunnel::fuzzing::head` |
| `base64_stream` | any bytes into the base64 body of the HTTP tunnel, chunked and whole: the same output and verdict, three characters held at most, never more than three quarters of the input and those; the input encoded piece by piece, padding between them, comes back as it was; its proptest twins are `base64_of_any_bytes` and `base64_of_base64` | `oxrtc_rtsp_tunnel::fuzzing::base64_body` |
| `source_spec` | a source spec, the options of a camera source read from it (`#transport`, `#media`, `#backchannel`, `rtspx://`), a consumer query (`?video=h264&audio`) and the name a client chooses to publish under (D80: 1 to 128 of `A-Z a-z 0-9 _ . -`, no leading dot, nothing under `_publish`) | `oxrtc_core::SourceSpec::parse`, `Want::from_query`, `oxrtc_rtsp_client::fuzzing::camera_source`, `validate_publish_name` |
| `raw_sniff` | any bytes of a raw stream (TCP, HTTP body, pipe, file), cut into reads of the size the first byte says (1 to 97 bytes): the format sniffer (MPEG-TS on three strides, Annex B H.264 and H.265, ADTS, WAV, Y4M, FLV, Motion JPEG behind junk, multipart) answers more bytes needed, a format or none; a verdict never changes once given at any cut, a skip stays within the bytes, the bytes asked for are more than there are and at most 64 KiB, a stride is a transport stream's, at the end of the input nothing is left undecided; its proptest twins are `any_bytes_keep_the_sniffers_invariants`, `real_streams_damaged_keep_the_sniffers_invariants` and `long_ascii_text_is_not_a_format` | `oxrtc_rawfmt::fuzzing::sniff_bytes` |
| `amf_values` | any bytes into the AMF readers of RTMP and FLV (`crates/flv/src/amf`): as AMF0, behind the switch marker into AMF3 and as an AMF3 command or data message, with the usual bounds and with small ones chosen by the input: what is accepted stays within them (depth, members, values), an error is within the input, and what AMF0 can say is written and read back the same; its proptest twins also write any AMF0 tree and read it back equal; seeds: what FFmpeg, go2rtc and MediaMTX send | `oxrtc_flv::fuzzing::amf_bytes` |
| `playback_query` | the query of the playback routes (`list` and `get`, F19): read as Go reads it, the name held to MediaMTX 1.21.3's rule (only a stream name of oxrtc ever reaches a catalog: no `/`, `.` or `..`), times and durations with Go's words; every error bounded and written as a JSON body; a time that is taken is written and read back as the same instant, and listed; its proptest twins are `playback_query_random_bytes` and `playback_query_as_written` | `oxrtc_playback::fuzzing::playback_query` |
| `interface_text` | the `?interface=` of a listening source's URL (D71): read or refused, what is read written back the same, a name within its bound with no control character, and the group joined only on the host's own addresses and indexes (or the unspecified address written, or index 0); its proptest twins are `interface_text_random_bytes` and `interface_text_as_written` | `oxrtc_net::fuzzing::interface_text` |
| `rtmp_handshake` | any bytes as the peer of an RTMP handshake, at both ends (D86), with `C1` signed or not as the first byte says: 3073 bytes read and written at most, the same outcome whatever the reads, RTMPE and foreign versions refused, the digest this server writes into `S1` verifies; its proptest twins are `handshake_random_bytes` and `handshake_of_whole_handshakes` | `oxrtc_rtmp::fuzzing::handshake_bytes` |
| `rtmp_chunks` | any bytes as an RTMP chunk stream under small bounds, whole and cut: the same messages and error, never more than the budget held nor a message over the cap, under 18 bytes left unread; and messages and chunk size changes made from the bytes, written and read back as they were; its proptest twins are `chunks_of_any_bytes`, `chunks_of_a_damaged_stream` and `chunks_written_are_read_back` | `oxrtc_rtmp::fuzzing::chunk_bytes` |

The harnesses live in the crates (`crates/rtsp-server/src/fuzzing.rs`,
`crates/http-client/src/fuzzing.rs`, `crates/webrtc/src/fuzzing.rs`,
`crates/audio/src/fuzzing.rs`, `crates/mp4/src/fuzzing.rs`, `crates/mpegts/src/fuzzing.rs`, `crates/ffmpeg/src/fuzzing.rs`, `crates/rtsp-tunnel/src/fuzzing.rs`, `crates/rtmp/src/fuzzing.rs`, `crates/flv/src/fuzzing.rs` and `crates/api/src/fuzzing.rs`, behind the `fuzzing` feature) and return an error naming the invariant that broke:
the read loop's buffer bound, no stall with a full buffer, the same messages
whatever the read size, our own response parsing back with its `CSeq`,
tracks read back as they were described, frames out as they went in. A panic
is a defect by itself.

## Running

```sh
rustup toolchain install nightly-2026-10-31 --profile minimal
cargo +nightly-2026-10-31 install --locked cargo-fuzz@0.13.2
cd fuzz
cargo +nightly-2026-10-31 fuzz run rtsp_request corpus/rtsp_request seeds/rtsp_request -- -max_total_time=3600
```

The first directory is the working corpus (ignored by git), the second the
committed seeds.

`Cargo.lock` is committed and holds every crate the workspace's lock holds at
the same version (`fuzz_lock_follows_the_workspace_lock` checks it), so the
fuzz job builds what `cargo deny` has seen. After a dependency change, copy
the root `Cargo.lock` here and run `cargo metadata --format-version 1 > /dev/null`
in this directory: it drops what the fuzz crate does not use and adds
`libfuzzer-sys`. A crash is written to `artifacts/<target>/`; once it is
fixed, copy the input into `seeds/<target>/` so it is replayed for good.

On Windows the build needs Visual Studio's AddressSanitizer component
(`clang_rt.asan_dynamic_runtime_thunk-x86_64.lib`); `--sanitizer none` does
not link there (the coverage counters come from the ASan runtime). The CI job
(`.github/workflows/fuzz.yml`, started by hand) runs every target for an hour
on Linux.

## On stable, in `cargo test`

The same harnesses run under proptest in `cargo test`
(`crates/rtsp-server/src/fuzzing_tests.rs`, `crates/http-client/src/fuzzing_tests.rs`,
`crates/audio/src/fuzzing_tests.rs`, `crates/mp4/src/fuzzing_tests.rs`, `crates/mpegts/src/fuzzing_tests.rs`, `crates/rawfmt/src/fuzzing_tests.rs`, `crates/flv/src/fuzzing_tests.rs`, `crates/rtmp/src/fuzzing_tests.rs`, `crates/webrtc/tests/offer_props.rs`), with generators close enough to valid
input to get past the first check, and `fuzz_seeds_replay` passes every seed of
the six `oxrtc-rtsp-server` targets and of `multipart` through its harness
(`the_committed_seeds_pass` those of `mp4_reader` and `mp4_writer`, of `mpegts_reader`, `mpegts_writer` and `mpegts_demux` in `oxrtc-mpegts` and of `raw_sniff` in `oxrtc-rawfmt`, which
`write_seeds`, an ignored test of each of these crates, writes again; and of
`amf_values` in `oxrtc-flv`, bytes captured from real peers). A longer run:

```sh
OXRTC_PROPTEST_CASES=200000 CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=true   CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true cargo test --release -p oxrtc-rtsp-server --lib fuzzing
```

Keep the overflow checks on: a release build wraps integer overflow
silently, and the first defect these harnesses found that way (retina's
16-bit loss counters, see `crates/depacketize/src/lib.rs`) was invisible to a plain
`--release` soak of 100,000 cases while a debug run of 1,000 hit it. cargo-fuzz
builds with debug assertions, hence overflow checks, by default.
