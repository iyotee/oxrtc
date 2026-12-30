# Codecs

Which codec goes where, in oxrtc, in go2rtc 1.9.15 and in MediaMTX 1.21.3: one row per
codec of `Codec::ALL` (`crates/core/src/media.rs`), one column per way in or out. The first table
is oxrtc's and is **held to the code** by `apps/oxrtc/tests/docs_codecs.rs`; the two others are
the reference servers', read from their sources and measured on their binaries only where a note says so (the step that measured each family is named
in the cell).

Contents: [how to read it](#how-to-read-it), [oxrtc](#oxrtc), [go2rtc 1.9.15](#go2rtc-1915),
[MediaMTX 1.21.3](#mediamtx-1213), [what the names in `/api/streams` are](#names-in-the-api),
[keeping it true](#keeping-it-true).

## How to read it

A cell is one of:

| Cell | Meaning |
|---|---|
| `done` | The path carries the codec. In the oxrtc table the crate behind the column says so (`carries(Codec)` or its sibling), and the test fails the day it stops. |
| `no(reason)` | The path does not carry it, and the reason is a sentence a reader can use. No lane builds it, or the reason says why none should. |
| `lane(ID)` | Not done yet, and the ROADMAP item `ID` (an `F` item, or a step of the codec gap: `WEB3`, `MPG6`, `AUD2`, `CDC5`...) builds it. The test checks that the item exists. |
| `n/a` | The question does not arise: the server has no such output (MediaMTX has no MSE, go2rtc no recorder), or the codec is not a picture or a sound (nothing to derive from a KLV track). |
| `measure(ID)` | A reference cell nobody has measured yet; the item `ID` will. |

The columns, left to right (a cell is `done` only where the whole path works, not one half of it):

| Column | The path | oxrtc's crate answer |
|---|---|---|
| RTSP in | a camera or server read over RTSP: the SDP row and the depacketizer | `oxrtc_rtsp_client::carries` and `oxrtc_depacketize::carries` |
| RTSP out | a reader of oxrtc's RTSP server | `oxrtc_rtsp_server::carries` |
| RTSP publish | `ANNOUNCE` and `RECORD` into the server (F13) | `oxrtc_rtsp_server::accepts_publish` |
| WebRTC out | WHEP, `/api/webrtc`, `/api/ws` to a browser | `oxrtc_webrtc::carries` |
| WebRTC pull in | a `webrtc:`, `whep://` or `wheps://` source (F29) | `oxrtc_webrtc::peer_accepts` |
| WHIP in | a browser or an encoder publishing over WHIP (F11) | the same list; the route is F11's |
| MSE, stream.mp4 | `/api/ws` in `mse` mode and `stream.mp4`, both on the fMP4 writer | `oxrtc_api::serves` (`StreamMp4`, `Mse`) over `oxrtc_mp4::carries` |
| HLS fMP4 | HLS with fMP4 segments | `oxrtc_api::serves(HlsFmp4)` |
| HLS TS | HLS with MPEG-TS segments | `oxrtc_api::serves(HlsTs)` over `oxrtc_mpegts::carries` |
| TS in | an MPEG-TS source: UDP, HTTP, SRT, a file | `oxrtc_mpegts::reads` |
| TS out | `stream.ts` | `oxrtc_api::serves(StreamTs)` |
| RTMP, FLV | RTMP in and out, `stream.flv` (F10) | no crate answers yet: the cell is the lane's |
| Recording | fMP4 and MPEG-TS segments on disk (F19) | no crate answers yet: the cell is the lane's |
| SRT | SRT in and out, MPEG-TS inside (F15) | no crate answers yet: the cell is the lane's |
| MoQ | Media over QUIC (F36) | no crate answers yet: the cell is the lane's |
| Derived | the automatic fallback: the reader lacks the codec, oxrtc makes H.264 or Opus for it with no operator configuration (D57 for H.265 and D253 for every picture codec; CDC6 for the sound) | none |

A column no crate answers for yet may not say `done` in the oxrtc table: the test refuses it. The
lane that builds the path adds its crate's answer to `expected()` in the test in the same commit,
and the cell flips with it.

## oxrtc

Held to the code. A `lane(ID)` where a crate says no is the item that will make it say yes.

| Codec | RTSP in | RTSP out | RTSP publish | WebRTC out | WebRTC pull in | WHIP in | MSE, stream.mp4 | HLS fMP4 | HLS TS | TS in | TS out | RTMP, FLV | Recording | SRT | MoQ | Derived |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `h264` | done | done | done | done | done | lane(F11) | done | done | done | done | done | lane(F10) | lane(F19) | lane(F15) | lane(F36) | no(the derived picture is H.264 itself) |
| `h265` | done | done | done | done | done | lane(F11) | done | done | done | done | done | lane(F10) | lane(F19) | lane(F15) | lane(F36) | done |
| `jpeg` | done | done | done | no(browsers have no Motion JPEG payload on WebRTC) | no(browsers have no Motion JPEG payload on WebRTC) | no(browsers have no Motion JPEG payload on WebRTC) | no(Motion JPEG is not an fMP4 codec: go2rtc's mjpeg is `frame.jpeg` and `stream.mjpeg`) | no(Motion JPEG is not an fMP4 codec: go2rtc's mjpeg is `frame.jpeg` and `stream.mjpeg`) | no(Motion JPEG in MPEG-TS) | no(Motion JPEG in MPEG-TS: no stream type) | no(Motion JPEG in MPEG-TS) | lane(F10) | no(Motion JPEG in MPEG-TS) | no(Motion JPEG in MPEG-TS) | lane(F36) | done |
| `opus` | done | done | done | done | done | lane(F11) | done | done | no(the writer takes it; this output does not ask for it yet) | done | done | lane(F10) | lane(F19) | lane(F15) | lane(F36) | lane(CDC6) |
| `pcma` | done | done | done | done | done | lane(F11) | done | done | no(no MPEG-TS stream type for G.711 or L16: go2rtc and MediaMTX have none) | done | no(no MPEG-TS stream type for G.711 or L16: go2rtc and MediaMTX have none) | lane(F10) | lane(F19) | no(no MPEG-TS stream type for G.711 or L16: go2rtc and MediaMTX have none) | lane(F36) | lane(CDC6) |
| `pcmu` | done | done | done | done | done | lane(F11) | done | done | no(no MPEG-TS stream type for G.711 or L16: go2rtc and MediaMTX have none) | done | no(no MPEG-TS stream type for G.711 or L16: go2rtc and MediaMTX have none) | lane(F10) | lane(F19) | no(no MPEG-TS stream type for G.711 or L16: go2rtc and MediaMTX have none) | lane(F36) | lane(CDC6) |
| `aac` | done | done | done | lane(CDC6) | lane(CDC6) | lane(CDC6) | done | done | done | done | done | lane(F10) | lane(F19) | lane(F15) | lane(F36) | lane(CDC6) |
| `l16` | done | done | done | lane(CDC6) | lane(CDC6) | lane(CDC6) | done | done | no(no MPEG-TS stream type for G.711 or L16: go2rtc and MediaMTX have none) | no(16-bit PCM in MPEG-TS: no stream type) | no(no MPEG-TS stream type for G.711 or L16: go2rtc and MediaMTX have none) | lane(F10) | lane(F19) | no(no MPEG-TS stream type for G.711 or L16: go2rtc and MediaMTX have none) | lane(F36) | lane(CDC6) |
| `vp8` | done | lane(WEB4) | lane(WEB4) | lane(WEB5) | lane(WEB5) | lane(WEB5) | lane(WEB6) | lane(WEB6) | no(no registered MPEG-TS stream type) | no(no registered MPEG-TS stream type) | no(no registered MPEG-TS stream type) | lane(F10) | no(no registered MPEG-TS stream type) | no(no registered MPEG-TS stream type) | lane(F36) | lane(WEB4) |
| `vp9` | done | lane(WEB4) | lane(WEB4) | lane(WEB5) | lane(WEB5) | lane(WEB5) | lane(WEB6) | lane(WEB6) | no(no registered MPEG-TS stream type) | no(no registered MPEG-TS stream type) | no(no registered MPEG-TS stream type) | lane(F10) | no(no registered MPEG-TS stream type) | no(no registered MPEG-TS stream type) | lane(F36) | lane(WEB4) |
| `av1` | done | lane(WEB4) | lane(WEB4) | lane(WEB5) | lane(WEB5) | lane(WEB5) | lane(WEB6) | lane(WEB6) | lane(WEB6) | lane(WEB6) | lane(WEB6) | lane(F10) | lane(WEB6) | lane(WEB6) | lane(F36) | lane(WEB4) |
| `mpeg4v` | done | done | done | no(no browser decodes MPEG-4 Part 2; the derived H.264 carries it, D253) | no(no browser decodes MPEG-4 Part 2; the derived H.264 carries it, D253) | no(no browser decodes MPEG-4 Part 2; the derived H.264 carries it, D253) | lane(MPG5) | lane(MPG5) | lane(MPG6) | lane(MPG6) | lane(MPG6) | lane(F10) | lane(MPG6) | lane(MPG6) | lane(F36) | done |
| `mpeg12v` | done | done | done | no(no browser decodes MPEG-1/2 video; the derived H.264 carries it, D253) | no(no browser decodes MPEG-1/2 video; the derived H.264 carries it, D253) | no(no browser decodes MPEG-1/2 video; the derived H.264 carries it, D253) | lane(MPG5) | lane(MPG5) | lane(MPG6) | lane(MPG6) | lane(MPG6) | lane(F10) | lane(MPG6) | lane(MPG6) | lane(F36) | done |
| `g722` | lane(AUD2) | lane(AUD2) | lane(AUD2) | lane(AUD2) | lane(AUD2) | lane(AUD2) | lane(AUD2) | lane(AUD2) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | no(G.722 in MPEG-TS: no stream type) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | lane(F10) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | lane(F36) | lane(CDC6) |
| `g726` | lane(AUD3) | lane(AUD3) | lane(AUD3) | lane(CDC6) | lane(CDC6) | lane(CDC6) | lane(AUD3) | lane(AUD3) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | no(G.726 in MPEG-TS: no stream type) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | lane(F10) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | lane(F36) | lane(CDC6) |
| `mpa` | done | done | done | lane(CDC6) | lane(CDC6) | lane(CDC6) | lane(MPG5) | lane(MPG5) | lane(MPG6) | lane(MPG6) | lane(MPG6) | lane(F10) | lane(MPG6) | lane(MPG6) | lane(F36) | lane(CDC6) |
| `ac3` | done | done | done | lane(CDC6) | lane(CDC6) | lane(CDC6) | lane(MPG5) | lane(MPG5) | lane(MPG6) | lane(MPG6) | lane(MPG6) | lane(F10) | lane(MPG6) | lane(MPG6) | lane(F36) | lane(CDC6) |
| `eac3` | done | done | done | lane(CDC6) | lane(CDC6) | lane(CDC6) | lane(MPG5) | lane(MPG5) | lane(MPG6) | lane(MPG6) | lane(MPG6) | lane(F10) | lane(MPG6) | lane(MPG6) | lane(F36) | lane(CDC6) |
| `flac` | no(FLAC has no RTP payload format; it arrives from files and containers) | no(FLAC has no RTP payload format; it is served in containers only) | no(FLAC has no RTP payload format; it is served in containers only) | lane(CDC6) | lane(CDC6) | lane(CDC6) | lane(AUD5) | lane(AUD5) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | no(FLAC in MPEG-TS: no stream type) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | lane(F10) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | lane(F36) | lane(CDC6) |
| `l8` | lane(AUD4) | lane(AUD4) | lane(AUD4) | lane(CDC6) | lane(CDC6) | lane(CDC6) | lane(AUD4) | lane(AUD4) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | no(8-bit PCM in MPEG-TS: no stream type) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | lane(F10) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | lane(F36) | lane(CDC6) |
| `l24` | lane(AUD4) | lane(AUD4) | lane(AUD4) | lane(CDC6) | lane(CDC6) | lane(CDC6) | lane(AUD4) | lane(AUD4) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | no(24-bit PCM in MPEG-TS: no stream type) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | lane(F10) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | no(G.722, G.726, FLAC and PCM in MPEG-TS: no stream type) | lane(F36) | lane(CDC6) |
| `klv` | lane(MPG7) | lane(MPG7) | lane(MPG7) | lane(MPG7) | lane(MPG7) | lane(MPG7) | no(MP4 has no sample entry for SMPTE 336 data: TS carries it) | no(MP4 has no sample entry for SMPTE 336 data: TS carries it) | lane(MPG7) | lane(MPG7) | lane(MPG7) | no(FLV has no data track) | lane(MPG7) | lane(MPG7) | lane(F36) | n/a |
| `pass-video` | no(pass-through of unknown video is F30 CDC7) | no(pass-through of unknown video is F30 CDC7) | no(pass-through of unknown video is F30 CDC7) | lane(CDC7) | lane(CDC7) | lane(CDC7) | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| `pass-audio` | no(pass-through of unknown sound is F30 CDC7) | no(pass-through of unknown sound is F30 CDC7) | no(pass-through of unknown sound is F30 CDC7) | lane(CDC7) | lane(CDC7) | lane(CDC7) | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| `pass-data` | no(pass-through of unknown metadata is F30 CDC7) | no(pass-through of unknown metadata is F30 CDC7) | no(pass-through of unknown metadata is F30 CDC7) | lane(CDC7) | lane(CDC7) | lane(CDC7) | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |

Reading it:

- **H.264 and H.265** go everywhere the code reaches today. A picture a viewer cannot decode
  gets an automatic derivation (D57, D253: one H.264 transcode shared by all such viewers) for
  every codec the RTSP relay serves, which FFmpeg reads: H.265, Motion JPEG, MPEG-4 and MPEG-1/2
  video today, VP8, VP9 and AV1 with WEB4.
- **Sound for a browser**: Opus, PCMA and PCMU go out over WebRTC as they are. AAC does not (no
  browser takes it over WebRTC): CDC6 derives Opus for such a viewer.
- **The new codecs** (VP8, VP9, AV1, MPEG-4 Visual, MPEG-1/2 video, G.722, G.726, MPEG audio, AC-3,
  E-AC-3, FLAC, 8 and 24-bit PCM, KLV) are named, carry their parameters and are parsed
  (`crates/codec`, F30 CDC1 and WEB2, MPG2), but travel nowhere until the lane in the cell builds
  that path.
- **MPEG-4 Visual, MPEG-1/2 video, MPEG audio, AC-3 and E-AC-3 over RTSP** go out to readers and come in
  from publishers (MPG3, MPG4); the other paths are the lanes' in their cells.
- **KLV** is a data track: a consumer asks for it by name (`?data`, D234); no source takes it and no
  egress sends it yet (MPG7).
- **The pass-through codecs** are the names oxrtc gives an encoding it does not understand, so that
  an RTSP source's unknown media can be relayed (CDC7).

## go2rtc 1.9.15

Read from go2rtc 1.9.15's sources, and measured on `go2rtc.exe` with FFmpeg 8.0.1 as the camera where the sections below say so. The sources of each cell are in
`docs/COMPATIBILITY.md`: "Web video codecs" (WEB1, D116), "MPEG codecs and data tracks on the
references" (MPG1, D119), "Telephony and PCM codecs" (AUD1, D118); the code that explains a cell is
named in it (`pkg/webrtc/api.go:244-310`, `pkg/mp4/muxer.go`, `pkg/iso/codecs.go`,
`pkg/mpegts/demuxer.go`, `pkg/core/codec.go`). go2rtc relays any `rtpmap` it can name between RTSP
ends and converts nothing else: a codec it does not list in a muxer is `codecs not matched`.

| Codec | RTSP in | RTSP out | RTSP publish | WebRTC out | WebRTC pull in | WHIP in | MSE, stream.mp4 | HLS fMP4 | HLS TS | TS in | TS out | RTMP, FLV | Recording | SRT | MoQ | Derived |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `h264` | done | done | done | done | done | done | done | done | done | done | done | done | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `h265` | done | done | done | done | done | done | done | done | done | done | done | measure(CDC9) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `jpeg` | done | done | done | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(its WebRTC server registers Opus, PCMU, PCMA, H.264 and H.265: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `opus` | done | done | done | done | done | done | done | done | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | done | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | measure(CDC9) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `pcma` | done | done | done | done | done | done | done | done | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(Tapo's private stream types only: pkg/mpegts/demuxer.go) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | measure(CDC9) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `pcmu` | done | done | done | done | done | done | done | done | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(Tapo's private stream types only: pkg/mpegts/demuxer.go) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | measure(CDC9) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `aac` | done | done | done | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(its WebRTC server registers Opus, PCMU, PCMA, H.264 and H.265: pkg/webrtc/api.go:244-310) | done | done | done | done | done | done | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `l16` | done | done | done | done | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(its WebRTC server registers Opus, PCMU, PCMA, H.264 and H.265: pkg/webrtc/api.go:244-310) | done | done | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | measure(CDC9) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `vp8` | done | done | done | no(the answer lists H.264 only and an offer cut to one codec gets 500: pkg/webrtc/api.go:244-310, WEB1) | done | no(its WebRTC server registers Opus, PCMU, PCMA, H.264 and H.265: pkg/webrtc/api.go:244-310) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `vp9` | done | done | done | no(the answer lists H.264 only and an offer cut to one codec gets 500: pkg/webrtc/api.go:244-310, WEB1) | done | no(its WebRTC server registers Opus, PCMU, PCMA, H.264 and H.265: pkg/webrtc/api.go:244-310) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `av1` | done | done | done | no(the answer lists H.264 only and an offer cut to one codec gets 500: pkg/webrtc/api.go:244-310, WEB1) | done | no(its WebRTC server registers Opus, PCMU, PCMA, H.264 and H.265: pkg/webrtc/api.go:244-310) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`, HLS answers 200 with an empty body: WEB1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `mpeg4v` | no(relayed, but the SDP is unreadable: `m= 0`: MPG1) | no(relayed, but the SDP is unreadable: `m= 0`: MPG1) | no(relayed, but the SDP is unreadable: `m= 0`: MPG1) | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`: MPG1) | no(`codecs not matched`: MPG1) | no(`codecs not matched`: MPG1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`: MPG1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `mpeg12v` | no(relayed as `96 32/0`, unreadable: MPG1) | no(relayed as `96 32/0`, unreadable: MPG1) | no(relayed as `96 32/0`, unreadable: MPG1) | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`: MPG1) | no(`codecs not matched`: MPG1) | no(`codecs not matched`: MPG1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`: MPG1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `g722` | no(static type 9 has no media: pkg/core/codec.go, AUD1) | no(static type 9 has no media: pkg/core/codec.go, AUD1) | no(static type 9 has no media: pkg/core/codec.go, AUD1) | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(its WebRTC server registers Opus, PCMU, PCMA, H.264 and H.265: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `g726` | no(no readable media: AUD1) | no(no readable media: AUD1) | no(no readable media: AUD1) | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `mpa` | done | done | done | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | done | done | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `ac3` | no(relayed, but the SDP is unreadable: `m= 0`: MPG1) | no(relayed, but the SDP is unreadable: `m= 0`: MPG1) | no(relayed, but the SDP is unreadable: `m= 0`: MPG1) | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`: MPG1) | no(`codecs not matched`: MPG1) | no(`codecs not matched`: MPG1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`: MPG1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `eac3` | no(not carried: MPG1) | no(not carried: MPG1) | no(not carried: MPG1) | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`: MPG1) | no(`codecs not matched`: MPG1) | no(`codecs not matched`: MPG1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(`codecs not matched`: MPG1) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `flac` | no(no RTP payload format exists) | no(no RTP payload format exists) | no(no RTP payload format exists) | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `l8` | no(guessed 16-bit from b=AS, plays as noise: AUD1) | no(guessed 16-bit from b=AS, plays as noise: AUD1) | no(guessed 16-bit from b=AS, plays as noise: AUD1) | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `l24` | no(no readable media: AUD1) | no(no readable media: AUD1) | no(no readable media: AUD1) | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | no(only an operator-written `ffmpeg:` source: internal/ffmpeg/ffmpeg.go; no automatic fallback) |
| `klv` | no(the track is dropped: MPG1) | no(the track is dropped: MPG1) | no(the track is dropped: MPG1) | no(a browser is offered Opus, PCMU, PCMA, H.264 and H.265 only: pkg/webrtc/api.go:244-310) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| `pass-video` | done | done | done | n/a | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| `pass-audio` | done | done | done | n/a | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| `pass-data` | no(a data track is dropped: MPG1) | no(a data track is dropped: MPG1) | no(a data track is dropped: MPG1) | n/a | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | no(not carried by its own muxers: pkg/mp4, pkg/mpegts, pkg/flv) | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |

A `measure(CDC9)` cell is one the CDC9 audit measures on the merged tree: nobody has run go2rtc's
FLV muxer against that codec yet.

The HLS fMP4 column is go2rtc's `stream.mp4` consumer under another URL: `internal/hls/hls.go`
builds a `mp4.Consumer` from the same `mp4.ParseQuery` when the request names `mp4`, `video` or
`audio`, so its cells equal the "MSE, stream.mp4" column's. Measured on 1.9.15 (CDC3 review,
2026-12-26) with an Opus source: `/api/stream.m3u8?src=t&video=h264&audio=opus` answers
`CODECS="avc1.640029,opus"`; with a PCMA source `stream.mp4?audio=pcma` is FLAC in fMP4. An earlier
version of this table said `no` for Opus, PCMA, PCMU, L16 and MPA in that column, which the binary
contradicts.

## MediaMTX 1.21.3

Read from MediaMTX 1.21.3's sources, and measured on `mediamtx.exe` with FFmpeg 8.0.1 as the camera only where `docs/COMPATIBILITY.md` says so. MediaMTX has no MSE, no
`stream.mp4` and no transcoding; its list per protocol is `PLAN-F30-CODECS.md` section 3, read from
`internal/protocols/*/from_stream.go` and `to_stream.go`, `internal/recorder/format_fmp4.go` and
`format_mpegts.go`; the measured exceptions are in `docs/COMPATIBILITY.md` (WEB1, MPG1, AUD1).

| Codec | RTSP in | RTSP out | RTSP publish | WebRTC out | WebRTC pull in | WHIP in | MSE, stream.mp4 | HLS fMP4 | HLS TS | TS in | TS out | RTMP, FLV | Recording | SRT | MoQ | Derived |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `h264` | done | done | done | done | done | done | n/a | done | done | done | done | done | done | done | done | no(MediaMTX has no transcoding) |
| `h265` | done | done | done | done | done | done | n/a | done | done | done | done | done | done | done | done | no(MediaMTX has no transcoding) |
| `jpeg` | done | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `opus` | done | done | done | done | done | done | n/a | done | done | done | done | done | done | done | done | no(MediaMTX has no transcoding) |
| `pcma` | done | done | done | done | done | done | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | done | no(not listed by its protocol: PLAN-F30 section 3) | done | no(MediaMTX has no transcoding) |
| `pcmu` | done | done | done | done | done | done | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | done | no(not listed by its protocol: PLAN-F30 section 3) | done | no(MediaMTX has no transcoding) |
| `aac` | done | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | done | done | done | done | done | done | done | done | no(MediaMTX has no transcoding) |
| `l16` | done | done | done | no(audio/L16 only when the offer carries it: Edge's does not, AUD1) | done | done | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | done | no(not listed by its protocol: PLAN-F30 section 3) | done | no(MediaMTX has no transcoding) |
| `vp8` | done | done | done | done | done | done | n/a | no(`500 muxer instance not available`: WEB1) | no(`500 muxer instance not available`: WEB1) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | no(not listed by its protocol: PLAN-F30 section 3) | done | no(MediaMTX has no transcoding) |
| `vp9` | done | done | done | done | done | done | n/a | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | done | no(not listed by its protocol: PLAN-F30 section 3) | done | no(MediaMTX has no transcoding) |
| `av1` | done | done | done | done | done | done | n/a | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | done | no(not listed by its protocol: PLAN-F30 section 3) | done | no(MediaMTX has no transcoding) |
| `mpeg4v` | done | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | done | no(not listed by its protocol: PLAN-F30 section 3) | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `mpeg12v` | done | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | done | no(not listed by its protocol: PLAN-F30 section 3) | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `g722` | done | done | done | done | done | done | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `g726` | done | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `mpa` | done | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | done | done | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `ac3` | done | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | done | done | done | done | done | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `eac3` | no(not carried as such: MPG1) | no(not carried as such: MPG1) | no(not carried as such: MPG1) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(`unsupported fourCC`: MPG1) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `flac` | no(no RTP payload format exists) | no(no RTP payload format exists) | no(no RTP payload format exists) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `l8` | measure(AUD4) | measure(AUD4) | measure(AUD4) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `l24` | done | done | done | no(`unsupported LPCM bit depth`: AUD1) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(not listed by its protocol: PLAN-F30 section 3) | no(MediaMTX has no transcoding) |
| `klv` | done | done | done | done | no(internal/protocols/webrtc/to_stream.go has no data track) | no(internal/protocols/webrtc/to_stream.go has no data track) | n/a | no(not listed by its protocol: PLAN-F30 section 3) | done | done | done | no(not listed by its protocol: PLAN-F30 section 3) | done | done | no(not listed by its protocol: PLAN-F30 section 3) | n/a |
| `pass-video` | done | done | done | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| `pass-audio` | done | done | done | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| `pass-data` | done | done | done | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |

## Names in the API

`GET /api/streams` names a track's codec the way go2rtc's JSON does: `codec_name` follows FFmpeg
(`crates/api/src/ffname.rs`), the `medias` lines keep the `rtpmap` form
(`crates/api/src/codecs.rs`).

| Codec | `codec_name` | `medias` |
|---|---|---|
| H.264, H.265 | `h264`, `hevc` | `H264`, `H265` |
| Motion JPEG | `mjpeg` | `JPEG` |
| Opus, AAC | `opus`, `aac` | `OPUS`, `MPEG4-GENERIC` |
| PCMA, PCMU, L16, L8, L24 | `pcm_alaw`, `pcm_mulaw`, `pcm_s16be`, `pcm_u8`, `pcm_s24be` | `PCMA`, `PCMU`, `L16`, `L8`, `L24` |
| VP8, VP9, AV1 | `vp8`, `vp9`, `av1` | `VP8`, `VP9`, `AV1` |
| MPEG-4 Visual, MPEG-1/2 video | `mpeg4`, `mpeg1video` or `mpeg2video` | `MP4V-ES`, `MPV` |
| MPEG audio | `mp1`, `mp2` or `mp3` by layer | `MPA` |
| AC-3, E-AC-3 | `ac3`, `eac3` | `AC3`, `EAC3` |
| G.722, G.726 | `g722`, `adpcm_g726` (`adpcm_g726le` for RFC 3551's packing) | `G722`, `G726-32` |
| FLAC | `flac` | `FLAC` |
| KLV | `klv` | `KLV` |
| pass-through | the encoding name, lower case | `PASS-THROUGH` |

## Keeping it true

- A lane that carries a codec on a path flips that cell to `done` **in the same commit as its
  code**. The test fails with the codec and the column named when it forgets, and when a crate
  stops carrying what a cell says is done.
- A lane that adds a codec to `Codec::ALL` adds its row to the three tables: the test fails on a
  row it does not find, in the order of `Codec::ALL`.
- A reference cell is edited only from a measurement: say which in `COMPATIBILITY.md` and name its
  `measure(ID)` item when it is not done yet.
- `OXRTC_CODECS_PRINT=1 cargo test -p oxrtc --test docs_codecs print -- --nocapture` prints the
  oxrtc table as the crates answer it, to paste and then refine by hand (a `lane(ID)` or a better
  `no(reason)` where the generator wrote the crate's own sentence).
