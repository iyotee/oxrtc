# `paths:` and `pathDefaults:` - the keys of a path

oxrtc reads the path sections of a MediaMTX 1.21.3 file with MediaMTX's keys,
units and refusals: a `paths:` section copied from a `mediamtx.yml` is read as
it is. This page lists every key. The section itself is in
[CONFIGURATION.md](CONFIGURATION.md); the choices where oxrtc differs from
MediaMTX are [decision D141](DECISIONS.md).

```yaml
pathDefaults:
  sourceOnDemand: yes
paths:
  cam1:
    source: rtsp://camera.local/stream
  '~^cam(\d+)$':
    source: rtsp://camera.local/$G1
```

`pathDefaults:` holds the settings every entry starts from; an entry holds
only what it changes; an empty entry (`cam1:` with nothing after it) is all
defaults (with `sourceOnDemand: yes` above, an entry with no source is refused, as MediaMTX refuses it: an on-demand pull of `publisher` is useless).

## With `streams:`

go2rtc's `streams:` and the `paths:` of this page may be in one file (decision
[D196](DECISIONS.md)); `apps/oxrtc/src/paths.rs` is where they meet.

- A literal `paths:` entry that gives a source (`source:` a URL, or `sources:` a
  list) is a stream, as if `streams:` listed it. An entry with the default
  `source: publisher` is a stream that waits for a publisher, and `redirect` and
  `rpiCamera` are read and said not to be served yet.
- A `streams:` entry and a `paths:` entry of one name are one stream: the sources
  come from `streams:`, the settings from `paths:`. Both giving a source is
  refused at load (`streams.cam and paths.cam both give a source`).
- A `paths:` source is **held from the start** (MediaMTX's `sourceOnDemand: no`);
  a `streams:` source waits for a reader (go2rtc's). A `sourceOnDemand` written in
  the entry or in `pathDefaults:` decides for both.
- A source is a template: `$G1` is the first group of the pattern, `$MTX_PATH` the
  name, `$MTX_QUERY` the query of the first reader (in a query component only).
  The file is refused when a template cannot build or names a group its key does
  not have (MediaMTX accepts that). `$MTX_QUERY` is refused in an `ffmpeg:`
  source. A pattern or `all_others` entry with a source needs
  `sourceOnDemand: yes` (MediaMTX's rule, in its words).
- A name that a pattern or `all_others` entry matches gets its stream when a
  client asks for it (RTSP `DESCRIBE`, the HTTP and WebSocket players,
  `/api/frame.jpeg`), after the client authenticated. The stream is removed once
  nothing reads it for `sourceOnDemandCloseAfter` (at least 5 s). At most
  `api.max_dynamic_streams` of them (an entry may set a lower `maxDynamic`), and
  20 new ones a second (40 at once) per client address: past either the answer is
  `503`. `$MTX_QUERY` is the query of an RTSP reader, and empty on the HTTP
  routes.
- `api.max_dynamic_streams` (256) bounds the streams patterns may create and
  `api.allow_path_changes` (off) lets the path API change entries; see
  [CONFIGURATION.md](CONFIGURATION.md).

## What a value looks like

| Kind | Written as | Refused |
|---|---|---|
| yes/no | `yes`, `no`, `on`, `off`, `true`, `false`, in any case | `y`, `1`, `maybe`, a quoted word |
| duration | a string in Go's units and a day unit: `10s`, `1d`, `90m`, `1h30m`, `1500ms` | a bare number, `1D` |
| size | a number and a unit: `50M`, `3GB`, `1.5G` | a unit that does not exist, a size of 2^63 bytes or more |
| integer | a YAML number | a quoted number |
| string | a YAML string | a number or a boolean that is not quoted |

A key given twice is refused. A key that is not in this page is refused, with
the closest known key named (`unknown key 'maxReader' in paths.a - did you mean
'maxReaders'?`). An error names the key and never its value: a `source` holds a
password. A secret (a passphrase, a bearer token, the user name and password
of a `source`) is printed as `<redacted>` by `Debug`, and the word `<redacted>`
is refused as a value, so that a configuration read back from an API that
hides its secrets cannot overwrite one with the word.

## Names

A name is made of letters, digits, `_`, `-`, `.` and `/` (MediaMTX's rule, in
its words): no leading or trailing `/`, no `.` or `..` piece. A name that
starts with `~` is a regular expression. `all` and `all_others` are the same
entry, and so is `~^.*$`: giving two of them is refused. Limits, each hit by a
test: 1024 entries, 32 forwards in a `forward:` list, 64 tracks in
`alwaysAvailableTracks:`, 8 entries in `sources:`, a file of at most 1 MiB.

## Checks across keys

The parser makes the cross-key checks of MediaMTX's `validate`, with its words:
`source: redirect` needs `sourceRedirect`, `sourceRedirect` is useless with any
other source, `sourceOnDemand` is useless when the source is `publisher` and
not compatible with `alwaysAvailable`, `recordPath` must contain `%path` and a
time placeholder, `recordDeleteAfter` may not be lower than
`recordSegmentDuration`, `source` and `sources` cannot be used together. They
are read on the merge of `pathDefaults:` and the entry, so an entry that is
valid alone is refused if the defaults make it invalid.

## General

The source of the stream and when it is pulled. Served for literal entries (see "With `streams:`"); patterns wait for the hub (PC3).

| Key | Type | Default | Notes |
|---|---|---|---|
| `source` | URL | `publisher` |  |
| `sourceFingerprint` | string | (empty) |  |
| `sourceOnDemand` | yes/no | `no` |  |
| `sourceOnDemandStartTimeout` | duration | `10s` |  |
| `sourceOnDemandCloseAfter` | duration | `10s` |  |
| `maxReaders` | integer | `0` |  |
| `srtReadPassphrase` | string (secret) | (empty) |  |
| `fallback` | string | (empty) | deprecated, use `alwaysAvailable` |
| `useAbsoluteTimestamp` | yes/no | `no` |  |

## Always available

A stream that answers readers with a track of its own while the source is down. Read and checked now; the behaviour belongs to F24.

| Key | Type | Default | Notes |
|---|---|---|---|
| `alwaysAvailable` | yes/no | `no` |  |
| `alwaysAvailableTracks` | list of maps | `[]` |  |
| `alwaysAvailableFile` | string | (empty) |  |
| `alwaysAvailableRecorded` | yes/no | `yes` |  |

## Forward

Pushes of the stream to another server. Read and checked now; the behaviour belongs to F25.

| Key | Type | Default | Notes |
|---|---|---|---|
| `forward` | list of maps | `[]` |  |

## Record

Recording to disk and its retention. Read and checked now; the behaviour belongs to F19.

| Key | Type | Default | Notes |
|---|---|---|---|
| `record` | yes/no | `no` |  |
| `playback` | yes/no | `no` | deprecated, no effect |
| `recordPath` | string | `./recordings/%path/%Y-%m-%d_%H-%M-%S-%f_%z` |  |
| `recordFormat` | one of fmp4, mpegts | `fmp4` |  |
| `recordPartDuration` | duration | `1s` |  |
| `recordMaxPartSize` | size | `50M` |  |
| `recordSegmentDuration` | duration | `1h` |  |
| `recordDeleteAfter` | duration | `1d` |  |

## Authentication

The per-path credentials MediaMTX deprecated in favour of its authentication methods; read and kept (behaviour: F20).

| Key | Type | Default | Notes |
|---|---|---|---|
| `publishUser` | string (secret) | (empty) |  |
| `publishPass` | string (secret) | (empty) |  |
| `publishIPs` | list of IPs or networks | `[]` |  |
| `readUser` | string (secret) | (empty) |  |
| `readPass` | string (secret) | (empty) |  |
| `readIPs` | list of IPs or networks | `[]` |  |

## Publisher

What a publisher may do on the path. Read and checked now; the behaviour belongs to F10, F11, F13.

| Key | Type | Default | Notes |
|---|---|---|---|
| `overridePublisher` | yes/no | `yes` |  |
| `disablePublisherOverride` | yes/no | `no` | deprecated, the opposite of `overridePublisher` |
| `srtPublishPassphrase` | string (secret) | (empty) |  |
| `rtspDemuxMpegts` | yes/no | `no` |  |

## RTSP source

Options of a `rtsp://` source. Read and checked now; the behaviour belongs to F13.

| Key | Type | Default | Notes |
|---|---|---|---|
| `rtspTransport` | one of udp, multicast, tcp, automatic | `automatic` |  |
| `rtspAnyPort` | yes/no | `no` |  |
| `sourceProtocol` | one of udp, multicast, tcp, automatic | `automatic` | deprecated, use `rtspTransport` |
| `sourceAnyPortEnable` | yes/no | `no` | deprecated, use `rtspAnyPort` |
| `rtspRangeType` | one of clock, npt, smpte | (empty) |  |
| `rtspRangeStart` | string | (empty) |  |
| `rtspScale` | string | (empty) |  |
| `rtspUDPReadBufferSize` | integer, 0 or more | `0` | deprecated, no effect |
| `rtspUDPSourcePortRange` | list of integers | `[32768, 60999]` |  |

## MPEG-TS source

Options of a `udp://` or `udp+mpegts://` source (F14 RAWNET3, [SOURCES.md](SOURCES.md#udp-and-udpmpegts---an-encoder-pushes-mpeg-ts)): the key is read and checked, and has no effect, as in MediaMTX.

| Key | Type | Default | Notes |
|---|---|---|---|
| `mpegtsUDPReadBufferSize` | integer, 0 or more | `0` | deprecated, no effect |

## RTP source

Options of a `udp+rtp://` source. Read and checked now; the behaviour belongs to F14.

| Key | Type | Default | Notes |
|---|---|---|---|
| `rtpSDP` | string | (empty) |  |
| `rtpUDPReadBufferSize` | integer, 0 or more | `0` | deprecated, no effect |

## MoQ source

Options of a `moqt://` source. Read and checked now; the behaviour belongs to F36.

| Key | Type | Default | Notes |
|---|---|---|---|
| `moqTransport` | one of quic, webtransport | `quic` |  |

## WHEP source

Options of a `whep://` source. Read and checked now; the behaviour belongs to F29.

| Key | Type | Default | Notes |
|---|---|---|---|
| `whepBearerToken` | string (secret) | (empty) |  |
| `whepSTUNGatherTimeout` | duration | `5s` |  |
| `whepHandshakeTimeout` | duration | `10s` |  |
| `whepTrackGatherTimeout` | duration | `2s` |  |

## Redirect

The target of `source: redirect`. Read and checked now; the behaviour belongs to F10.

| Key | Type | Default | Notes |
|---|---|---|---|
| `sourceRedirect` | string | (empty) |  |

## Raspberry Pi camera

Options of `source: rpiCamera`. Read and checked now; the behaviour belongs to F31.

| Key | Type | Default | Notes |
|---|---|---|---|
| `rpiCameraCamID` | integer, 0 or more | `0` |  |
| `rpiCameraSecondary` | yes/no | `no` |  |
| `rpiCameraWidth` | integer, 0 or more | `1920` |  |
| `rpiCameraHeight` | integer, 0 or more | `1080` |  |
| `rpiCameraHFlip` | yes/no | `no` |  |
| `rpiCameraVFlip` | yes/no | `no` |  |
| `rpiCameraBrightness` | number | `0` |  |
| `rpiCameraContrast` | number | `1` |  |
| `rpiCameraSaturation` | number | `1` |  |
| `rpiCameraSharpness` | number | `1` |  |
| `rpiCameraExposure` | string | `normal` |  |
| `rpiCameraAWB` | string | `auto` |  |
| `rpiCameraAWBGains` | list of numbers | `[0, 0]` |  |
| `rpiCameraDenoise` | string | `off` |  |
| `rpiCameraShutter` | integer, 0 or more | `0` |  |
| `rpiCameraMetering` | string | `centre` |  |
| `rpiCameraGain` | number | `0` |  |
| `rpiCameraEV` | number | `0` |  |
| `rpiCameraROI` | string | (empty) |  |
| `rpiCameraHDR` | yes/no | `no` |  |
| `rpiCameraTuningFile` | string | (empty) |  |
| `rpiCameraMode` | string | (empty) |  |
| `rpiCameraFPS` | number | `30` |  |
| `rpiCameraAfMode` | string | `continuous` |  |
| `rpiCameraAfRange` | string | `normal` |  |
| `rpiCameraAfSpeed` | string | `normal` |  |
| `rpiCameraLensPosition` | number | `0` |  |
| `rpiCameraAfWindow` | string | (empty) |  |
| `rpiCameraFlickerPeriod` | integer, 0 or more | `0` |  |
| `rpiCameraTextOverlayEnable` | yes/no | `no` |  |
| `rpiCameraTextOverlay` | string | `%Y-%m-%d %H:%M:%S - MediaMTX` |  |
| `rpiCameraCodec` | string | `auto` |  |
| `rpiCameraIDRPeriod` | integer, 0 or more | `60` |  |
| `rpiCameraBitrate` | integer, 0 or more | `5000000` |  |
| `rpiCameraProfile` | string | (empty) | deprecated, use `rpiCameraHardwareH264Profile` |
| `rpiCameraLevel` | string | (empty) | deprecated, use `rpiCameraHardwareH264Level` |
| `rpiCameraHardwareH264Profile` | string | (empty) | deprecated, use `rpiCameraH264Profile` |
| `rpiCameraHardwareH264Level` | string | (empty) | deprecated, use `rpiCameraH264Level` |
| `rpiCameraSoftwareH264Profile` | string | (empty) | deprecated, use `rpiCameraH264Profile` |
| `rpiCameraSoftwareH264Level` | string | (empty) | deprecated, use `rpiCameraH264Level` |
| `rpiCameraH264Profile` | string | `auto` |  |
| `rpiCameraH264Level` | string | `4.1` |  |
| `rpiCameraJPEGQuality` | integer, 0 or more | `0` | deprecated, use `rpiCameraMJPEGQuality` |
| `rpiCameraMJPEGQuality` | integer, 0 or more | `60` |  |

## Hooks

Commands run on events of the path. Read and checked now; the behaviour belongs to F23, F17.

| Key | Type | Default | Notes |
|---|---|---|---|
| `runOnInit` | string | (empty) |  |
| `runOnInitRestart` | yes/no | `no` |  |
| `runOnDemand` | string | (empty) |  |
| `runOnDemandRestart` | yes/no | `no` |  |
| `runOnDemandStartTimeout` | duration | `10s` |  |
| `runOnDemandCloseAfter` | duration | `10s` |  |
| `runOnUnDemand` | string | (empty) |  |
| `runOnAvailable` | string | (empty) |  |
| `runOnAvailableRestart` | yes/no | `no` |  |
| `runOnUnavailable` | string | (empty) |  |
| `runOnReady` | string | (empty) | deprecated, use `runOnAvailable` |
| `runOnReadyRestart` | yes/no | `no` | deprecated, use `runOnAvailableRestart` |
| `runOnNotReady` | string | (empty) | deprecated, use `runOnUnavailable` |
| `runOnOnline` | string | (empty) |  |
| `runOnOnlineRestart` | yes/no | `no` |  |
| `runOnOffline` | string | (empty) |  |
| `runOnRead` | string | (empty) |  |
| `runOnReadRestart` | yes/no | `no` |  |
| `runOnUnread` | string | (empty) |  |
| `runOnRecordSegmentCreate` | string | (empty) |  |
| `runOnRecordSegmentComplete` | string | (empty) |  |

## Oxrtc

Keys MediaMTX does not have. `sources` is served (above); the other three are read and checked and wait for the table (PC2) and the hub (PC3).

| Key | Type | Default | Notes |
|---|---|---|---|
| `sources` | string or list of strings | `[]` |  |
| `allowCaptureInHost` | yes/no | `no` |  |
| `captureHosts` | string or list of strings | `[]` |  |
| `maxDynamic` | integer, 0 or more | `0` |  |

## The dry run and the paths page

Two things answer "why does my camera not appear" before a client asks (N-PATHS-REGEX PA3, [D219](DECISIONS.md)); MediaMTX says it
only in its log, once, when a client asks (`path 'x' is not configured`).

- `GET /api/paths/resolve?name=live/cam7&query=a=b` is a dry run: the entry the table selects (`kind` `plain`, `pattern`,
  `all_others`, `stream` or `none`), its captures, the sources as they would be expanded for that name and query (a credential
  shown as `***`), the settings in force, the keys the entry sets that this build reads and does not apply, and the first reason
  the name would be refused (`bad_name`, `no_entry`, `bad_source`, `cap_reached`, `redirect_not_served`, `table_invalid`). It creates nothing and
  connects to nothing. [API.md](API.md) has the shape; at most 64 questions a minute per address.
- `/paths.html` in the web interface shows the table in the order a lookup tries it (exact names, then each pattern in the byte order
  of its text, then `all_others`) with each entry's kind, source templates, settings and the families it sets keys of that are not
  applied yet; the live streams with the entry that covers them and their captures; a "Test a name" box that calls the dry run and
  prints the reason a name is refused; and, when `api.allow_path_changes` is on, add, edit and delete of an entry through
  `/api/paths/config` (a source shown redacted keeps its secret when left as it is; any other key is typed as JSON). A change made
  there is applied to the server at once (a new name or pattern plays, a deleted one stops; [D250](DECISIONS.md)) and is not
  written to the file. The page runs no inline script, builds every element with `textContent`, follows the light and dark themes, reflows to a phone's
  width, and answers `404` when `api.web_ui` is `false`. `links.html` says which entry serves the stream it lists.
