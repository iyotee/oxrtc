# third_party - patched dependencies

Each directory is a crates.io release copied verbatim, then patched, and wired
in through `[patch.crates-io]` in the workspace `Cargo.toml`. It is not a
workspace member (`exclude`), so `cargo fmt`, `cargo clippy` and the
workspace's lints do not apply to it: the diff below is the whole change.
Decision D10 in [docs/DECISIONS.md](../docs/DECISIONS.md) says why a copy and
when it goes (D20 for retina).

## h264-reader 0.9.0

retina 0.4.22 parses every H.264 SPS with it: from the SDP's
`sprop-parameter-sets` and from every SPS in band, on the camera side
(`crates/rtsp-client`) and on the publishing side (`crates/rtsp-server`), both
through retina's depacketizer in `crates/depacketize` since D26.

0.9.0 refuses an SPS whose picture exceeds the MaxFS of the level it declares
(H.264 Table A-1), and checks `max_dec_frame_buffering` against that level's
MaxDpbMbs. Encoders and cameras declare levels too low: go2rtc's H.264 template
(`-level:v 4.1`) encoding 2304x1296 gives 11664 macroblocks against level 4.1's
8192, and x264 encodes it without complaint. retina then refused every
keyframe, and no frame came out of the stream at all (the bench's B03, no
picture in the browser; go2rtc plays the same stream). Decoders, FFmpeg's
included, ignore the declared level.

The patch, in `src/nal/sps.rs`:

1. the frame-size bound is level 6.2's MaxFS (139264 macroblocks, the bound
   0.9.0 already used for an unknown level) whatever the declared level - the
   size of a picture stays bounded;
2. `max_dec_frame_buffering` is checked against level 6.2's MaxDpbMbs when the
   picture exceeds its declared level's MaxFS, against the declared level's
   otherwise.

Both changes are marked `oxrtc patch` in the source. Reproduced by
`an_sps_over_its_declared_level_is_read` in
`crates/depacketize/src/tests.rs`, which fails against the unpatched
crate.

To check the copy against the release (the registry cache holds it once the
release has been built once):

```sh
diff -r ~/.cargo/registry/src/*/h264-reader-0.9.0 third_party/h264-reader
```

Only `src/nal/sps.rs` differs (and the release's `.cargo_vcs_info.json` and
`.cargo-ok`, which are not copied).

## retina 0.4.22

retina's RTSP connection is a `TcpStream` it opens itself, so a camera that
speaks RTSP over TLS (`rtsps://`, which openIVR's TLS policy promotes cameras
to) could not be read (D20, R8). The patch makes the stream the caller's, in
`src/tokio.rs` and `src/client/mod.rs`, every change marked `oxrtc patch`:

1. `tokio.rs`: `Transport` gains a `Boxed(Box<dyn RtspStream>)` variant (read
   into the first nonempty slice, like the in-memory test stream; write, flush
   and shutdown forwarded) and `Connection::from_boxed`;
2. `client/mod.rs`: the public trait `RtspStream` (`AsyncRead + AsyncWrite +
   Send + Unpin`), the struct `ConnectedStream` (the stream and its two
   addresses), the trait `Connector` (opens the connection to a URL) and
   `SessionOptions::connector`;
3. `RtspConnection::connect` asks the connector, when there is one, instead of
   opening a TCP socket - for the session and for the fresh connections of a
   background TEARDOWN, which carry the same options - and `validate_url`
   accepts the scheme `rtsps` when a connector is set;
4. `client/mod.rs` and `client/parse.rs`: `Stream::format_specific_params()`,
   the SDP's `a=fmtp` value for the stream's payload type, which the parser
   already read to build retina's own depacketizer and then dropped. The
   camera ingest depacketizes the raw packets itself (D26, R11) and builds the
   same depacketizer from it (AAC's `config`, H.264's
   `sprop-parameter-sets`); a field and an accessor, the parser's logic is
   not touched;
5. `client/mod.rs`: `Session::peer_addr()`, the address the session's
   connection reached, which the connection context already holds for its error
   messages and which `GET /api/streams` shows as the producer's
   `remote_addr` (F13C1); an accessor, no logic touched;
6. UDP unicast done right (F13C2, D140), upstream's `Transport::Udp` being
   "experimental" (no reorder buffer, OS-chosen ports, no hint of the loss):
   `src/client/udp_reorder.rs` (new: a bounded reorder buffer, sans-io, with
   its tests and `ReorderProbe` for the fuzz target), and in `src/client/mod.rs`
   and `src/lib.rs`: `UdpTransportOptions` (`port_range`, `recv_buffer`,
   `any_port`, `reorder`), the port pair taken from a range with the receive
   buffer asked of the OS, the datagrams of a stream checked on arrival (the
   server's address, the SSRC, the payload type) and put in order before the
   RTP handler sees them, receiver-report statistics counted on arrival,
   `Session::udp_stats()`, the `source=` the server names ignored unless it is
   the server's own address, and `ConnectionReset` (Windows' answer to a
   datagram sent to a closed port) ignored on receive as `ConnectionRefused` is.
   `src/testutil.rs` no longer installs upstream's `mylog` logger (not a
   dependency of this copy), so `cargo test --manifest-path
   third_party/retina/Cargo.toml --lib` builds again; its fixtures need LF line
   endings (a Windows checkout with `core.autocrlf=true` fails 50 of them, before
   and after the patch).
7. `client/mod.rs`, `Session::setup` (F13C3, D144): the session's carrier flag
   (`TcpStreams` / `UdpStreams`) is recorded after the camera has accepted the
   SETUP, not before it is sent. A SETUP the camera refuses (461 to a UDP
   transport) used to leave the flag set, so the same stream could not be asked
   again over TCP on the same session; now it can, which is what the automatic
   transport does (MediaMTX does the same on the connection it has);

Nothing else differs: no code of the TCP path, the parser's logic, the
depacketizers or the session logic is touched. `tests/rtsps.rs` in `crates/rtsp-client` runs
the whole session over the hook.

To check the copy against the release:

```sh
diff -r ~/.cargo/registry/src/*/retina-0.4.22 third_party/retina
```

Only `src/tokio.rs`, `src/lib.rs`, `src/testutil.rs`, `src/client/mod.rs`, `src/client/rtp.rs`, `src/client/parse.rs` and `src/client/udp_reorder.rs` (new) differ (and the release's
`.cargo-ok` and `.cargo_vcs_info.json`, which are not copied), and `diff` names
`LICENSE-MIT.txt` and `LICENSE-APACHE.txt` as present in the copy alone: the
crates.io release ships no licence text, so the two are copied from the tag
`v0.4.22` of [scottlamb/retina](https://github.com/scottlamb/retina) (MIT or
Apache-2.0), which also puts them in a release archive's notices. The copy goes
when retina has the hook, or TLS, and the accessor itself.
