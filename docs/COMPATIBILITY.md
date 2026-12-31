# Compatibility with go2rtc

The surface openIVR uses, read from its source (`app/services/streaming/
go2rtc_manager.py`, `audio_dedup.py`, `app/services/recording/`,
`app/services/ai/frame_capture.py`) on 2026-11-14, against go2rtc 1.9.15. This
is the contract of the compatibility layer: everything here must behave as
described, and anything not here is out of scope until a consumer needs it.

## Process

- Launched as `oxrtc -config <path>` (go2rtc's flag; `--config`, `-c` too; D63). `-c` may be given
  several times (files, `{...}` texts, `key.sub=value`, a quoted segment for a dot in a name: D101)
  and is merged in order, as go2rtc merges them; a file that does not exist is skipped with a
  warning, as go2rtc skips it (D110). With no flag: `OXRTC_CONFIG` (files separated as `PATH` is),
  else `oxrtc.yaml` of the working directory, beside the executable, then `/usr/local/etc`,
  `/usr/etc`, `/etc/oxrtc` (MediaMTX's three places), else `go2rtc.yaml` of the working directory,
  so that a go2rtc directory runs unchanged. `-v` is `--version`; `--validate-conf [SOURCE...]` (also
  `--check`) reads the sources as a start does and says whether it would start, as MediaMTX's flag
  does, with its two lines (`configuration is valid`, `ERR: ...`); `--print-config` prints the
  configuration that runs, secrets hidden, with each value's source (neither has one in go2rtc);
  `--strict` makes an unknown key an error (MediaMTX does always; go2rtc ignores it); `-d` runs in the background (go2rtc's, Linux; also on Windows,
  where go2rtc refuses it: D112).
- Exit codes: 0 after a signal, 1 when it cannot start, 2 for a usage error,
  and `N` after `POST /api/exit?code=N` (M5 F7).
- `-version` (or `--version`) prints go2rtc's line with this program's name,
  `oxrtc version 0.1.0 windows/amd64`: openIVR's installer reads the word after
  `version` (`install.py`, `version (\S+)`).
- Logs to **stdout**, one line per event, with go2rtc's three-letter levels
  (`TRC DBG INF WRN ERR`) as the second word: openIVR relays each line to its
  own log at that level.
- Healthy when `GET /api` answers 200, within 10 s of launch.
- Stops on SIGTERM (Unix) or `terminate()` (Windows) within 5 s.
- Its FFmpeg processes die with it, killed or crashed included; go2rtc's
  outlive a killed go2rtc. On Linux this needs **`oxrtc-exec` beside the
  `oxrtc` binary** (the release archives carry both; an installer that copies
  `oxrtc` alone must copy it too): without it, oxrtc warns at startup and
  runs FFmpeg unconfined, as go2rtc does. Through it FFmpeg cannot read
  outside its own files and the system's (ARCHITECTURE "Processes"), so an
  operator's template that reads or writes a file, or an FFmpeg installed as
  a snap (a set-user-ID launcher), does not run there.

## Configuration file (go2rtc YAML subset)

```yaml
api:
  listen: "127.0.0.1:1984"
  username: "..."        # optional in go2rtc; enforced by oxrtc on every call
  password: "..."
  origin: ""             # pages that may open /api/ws or change the server: own host (default), "*" any, or a list of origins (D59)
rtsp:
  listen: "127.0.0.1:8554"
webrtc:
  listen: ":8555"
  candidates: ["192.168.1.42"]        # extra host candidates, with or without :port
  ice_servers:                        # STUN/TURN for viewers outside the LAN
    - urls: ["stun:relay.example:3478", "turn:relay.example:3478?transport=udp", "turn:relay.example:3478?transport=tcp"]
      username: "..."                 # or the word AUTH_SECRET with the TURN server's shared secret as the
      credential: "..."               # credential: time-limited pairs, as MediaMTX's webrtcICEServers2 (D162)
streams:
  camera_1_src: ["rtsp://user:pass@192.168.1.100:554/live/ch00_0#timeout=15"]
  camera_1: [
    "rtsp://127.0.0.1:8554/camera_1_src?video#timeout=20",
    "ffmpeg:camera_1_src#video=h264#width=1920#height=1080",
    "rtsp://127.0.0.1:8554/camera_1_rec?audio=opus",
  ]
ffmpeg:
  bin: /path/to/ffmpeg
  h264: "-codec:v libx264 -g:v 30 -preset:v superfast -tune:v zerolatency -profile:v baseline -level:v 5.1 -pix_fmt:v yuv420p -fps_mode:v passthrough"
  dedup_input: "-fflags nobuffer -flags low_delay -probesize 32 -i {input}"
log:
  level: info
```

Lists are written in YAML flow style by openIVR; both styles must parse. Unknown
keys are warned about and ignored. The file holds camera credentials: it is
read, and written back only by `POST` or `PATCH /api/config` when the file
itself says `api.allow_config_write: true` (M5 F7, D48; see "HTTP API").

One go2rtc key about protection is not followed: `api.local_auth: false` is
warned about, because oxrtc authenticates loopback callers of the API too (D7);
`true`, which openIVR writes, is what oxrtc does anyway.

`rtsp.username` and `rtsp.password` **protect the RTSP server** (R28, D24),
both or neither (one without the other refuses the file, and so does a user
name holding `:` or a value over 256 bytes; empty is no protection, as in
go2rtc). Every reader then gives the pair, as Digest or as Basic (see "RTSP
server" below), **loopback readers included**: go2rtc 1.9.15 takes a peer on
loopback unchecked, even with a wrong password (measured), and oxrtc does not,
because on a machine that also runs a backend open to SSRF a loopback
unprotected RTSP server is the credential's whole point. `rtsp.local_auth:
false` (oxrtc only) gives go2rtc's rule back. openIVR writes none of these:
its RTSP server listens on loopback and its readers send no credential.

**oxrtc-only keys.** A key go2rtc does not have goes in the section of what it
configures (never in a section of its own), and leaving it out means oxrtc's
default: a file written for go2rtc runs unchanged, and go2rtc, which ignores
keys it does not know, still reads a file that carries them. Today:

| Key | Default | Meaning |
|---|---|---|
| `api.token` | none | bearer token, besides HTTP Basic (D7); in a browser, typed once on the login page for a session cookie (D58) |
| `api.allow_unauthenticated` | `false` | explicit, logged opt-in to an open API (D7) |
| `api.allow_stream_changes` | `true` | `PUT`, `PATCH`, `POST` and `DELETE /api/streams` answer; `false` refuses them `403` (M5 F7, D48). go2rtc has no such switch |
| `api.allow_config_read` | `false` | `GET /api/config` answers the file as written, credentials included (D48) |
| `api.allow_config_write` | `false` | `POST` and `PATCH /api/config` write the file (and its read answers) (D48) |
| `api.allow_restart` | `false` | `POST /api/restart` answers (D48) |
| `api.allow_exit` | `false` | `POST /api/exit` answers (D48) |
| `api.allow_reload` | `false` | oxrtc only: `POST /api/reload` and `GET /api/reload` answer (F22RL1, D109); go2rtc has no such route |
| `app.watch`, `app.watch_poll_ms`, `app.watch_settle_ms` | `true`, `500`, `300` | oxrtc only (F22RL2, D150): the configuration file is read again when it changes, as MediaMTX 1.21.3 does by default (same default, same trigger, one reload per save); different on failure: a file that does not parse or is half written changes nothing and is reported (MediaMTX exits, measured), a `touch` is no reload (MediaMTX reloads), a vanished file stops nothing. go2rtc 1.9.15 reads its file once |
| `api.reported_version` | `go2rtc` | what `GET /api`'s `version` says: `go2rtc`, the go2rtc API version with the release as build metadata (`1.9.15+oxrtc.0.2.0`), which go2rtc's clients check; `oxrtc`, the release alone (`0.2.0`), as before; `oxrtc_version` has the release either way (D48) |
| `api.web_ui` | `true` | (**oxrtc only**, M5 F8, D50) serves the web interface (`/`, go2rtc's page names and `/ui/`); `false` leaves every page out (`404`), the API unchanged. go2rtc serves its own pages always (`static_dir` replaces them) |
| `api.max_connections` | 256 | API connections held at once, every address together (D83) |
| `api.max_connections_per_ip` | 128 | API connections one address keeps open (D9) |
| `rtsp.max_connections` | 256 | RTSP connections held at once, every address together (D83) |
| `rtsp.max_connections_per_ip` | 128 | RTSP connections one address holds (D9) |
| `rtsp.local_auth` | `true` | whether a reader on loopback must give `rtsp.username`/`rtsp.password` too; `false` lets loopback in unchecked, as go2rtc does (D24) |
| `webrtc.max_sessions` | 64 | WHEP sessions at once, every caller together (D9) |
| `webrtc.max_sessions_per_ip` | 32 | WHEP sessions one caller address holds (D9) |
| `webrtc.lip_sync` | `true` | the browser holds the picture for the sound, as go2rtc and MediaMTX do; `false` sends the picture with the `playout-delay` header extension at 0, which Chromium-based browsers read as "show it as soon as it is decoded": the picture no longer waits for the sound, and the sound trails it by its own buffer (D30, W1b) |
| `webrtc.max_sound_late_ms` | 400 | sound further behind its stream's own clock than this is not sent to a viewer: what a stalled camera delivers at once when it comes back, which a browser would otherwise buffer, and hold the picture as long; `0` sends all of it. A source whose every second comes that late is not cut (D30, W1b) |
| `webrtc.sound_lag_ms` | 20 | with lip sync on, how many milliseconds after the picture that arrived with it the sound is dated (in the RTCP sender reports a browser synchronises from): the browser plays the sound that far behind the picture, and shows the picture it holds for the sound that much sooner. 0 to 40; `0` dates both when they arrived. A browser leaves the sound about 10 ms behind the picture by itself, and the lag adds to that (Edge, on the bench's camera, by the beep heard against the flash seen, on a session's mean): at 20 the sound is about 23 to 31 ms behind its picture, 7 to 14 more than MediaMTX's; at 25 about 44; at 30 about 62, past the 45 ms ATSC IS-191 gives a sound behind its picture. A single run reads up to 30 ms from its session's mean. Nothing with `lip_sync: false` (D30, W1c) |
| `webrtc.stall_hold_ms` | 500 | the most a viewer's picture is held, by the `playout-delay` header extension, while its source's keyframes come more than 300 ms late (D70, W8): go2rtc and MediaMTX hide such a stall in a 300 to 575 ms jitter buffer their sound's long packets give the browser; oxrtc sends evenly and asks for the hold only where the camera's own stall is measured. 0 to 500; `0` never holds one; a source whose keyframes come on time is not held and keeps its delay exactly |
| `ffmpeg.max_processes` | 64 | FFmpeg processes at once, stills included; go2rtc reads it as a template nothing names |
| `ffmpeg.max_memory_mib` | 4096 | address space of each FFmpeg (`RLIMIT_AS`), Linux only, where FFmpeg runs confined through `oxrtc-exec` (ARCHITECTURE "Processes"); go2rtc reads it as a template nothing names |
| `ffmpeg.native_audio` | `true` | an `ffmpeg:` sound transcode (`#audio=opus`, `pcma`, `pcmu`, `pcm` and their rates) of a stream of this server, its loopback RTSP URL or an `http(s)` WAV is made in process when the input is G.711 or L16, with no FFmpeg (W5, D37); `false` runs FFmpeg for every source, as before; go2rtc reads it as a template nothing names |
| `ffmpeg.allow_files` | none | the absolute directories and files an `ffmpeg:` source may read and `GET /api/ffmpeg/files` lists; go2rtc reads any path an API caller names, oxrtc reads none until the file names a root (F16 FFAPI2, FFIN3: a path outside every root is refused, a local playlist is not read, D203) |
| `ffmpeg.allow_screen` | `false` | whether an `ffmpeg:` source may capture the screen; go2rtc passes any `-f gdigrab`/`x11grab` through a `#input=`; file only (F16 FFIN3) |
| `ffmpeg.allow_listen` | `false` | whether an `ffmpeg:` input may open a listening socket (`udp://@:port`, `tcp://...?listen=1`); go2rtc passes any URL to FFmpeg; file only (F16 FFIN3) |
| `ffmpeg.allow_devices` | `false` | whether `GET /api/ffmpeg/devices` answers (go2rtc lists the machine's cameras and microphones to any credential holder); file only (F16 FFAPI1) |
| `api.max_streams` | 512 | streams at once, from the file and `PUT /api/streams` together (D16) |
| `api.max_consumers_per_stream` | 64 | viewers, readers and preloads of one stream; one more is refused (`503` to an offer or a `DESCRIBE`) (D16) |
| `api.max_frame_mib` | 8 | largest frame a source may publish, in MiB; a larger one is refused and counted in the source's `rejected` (D16), and a camera's access unit cut at it while it is built is counted there too (D26) |
| `api.output_memory` | `"12.5%"` | (**oxrtc only**, D45) the memory budget of every reader that writes over HTTP or a WebSocket (`stream.mp4`, `frame.mp4`, MSE): a share of what the process may still take (its control group's limit less its use, `MemAvailable`, or on Windows and macOS the available physical memory), read again every 5 s, at least 32 MiB; or a size, `256` (MiB) or `"256MiB"`, `"2GiB"`. Each reader is bounded by the smaller of its class's queue and its share, never below one group of pictures; when the budget is full the reader furthest behind skips to its next keyframe. Anything else is refused at startup with what is expected |
| `api.gop_cache_mib` | 8 | the current group of pictures kept per source, in MiB: what a new consumer starts from and what a viewer's keyframe request is answered with. A group larger than it is not cached, and said once per source (`group of pictures larger than the keyframe cache`, with its size): 8 MiB is a 6 s group at about 10.6 Mbit/s (D16) |
| `api.idle_grace_ms` | 5000 | how long a source with no consumer left keeps running, in milliseconds (0 to 3600000): a camera's session, which a viewer who comes back within it finds open; go2rtc stops a source with its last consumer |
| `api.transcode_idle_grace_ms` | 0 | the same for an `ffmpeg:` source that encodes (a `#video=` or `#audio=` other than `copy`, a `#raw=`, a filter; one that only copies is a camera read through FFmpeg and keeps `api.idle_grace_ms`), which costs a core and 70 to 110 MiB while it waits: stopped with its last consumer, as go2rtc's; its next start is 0.1 to 0.3 s for a camera the recorder holds (D36) |
| `rtsp.queue_max_mib` | 32 | what one RTSP reader's queue holds, in MiB (a recorder, D15) |
| `rtsp.queue_max_seconds` | 10 | how long its oldest frame may wait; beyond either, it resumes at a keyframe |
| `rtsp.pkt_size` | 1200 | go2rtc's key: the largest RTP payload of a reader's packets, 188 to 1460 (go2rtc applies it to H.264 and H.265 and only when given; here to every codec) (D69) |
| `rtsp.request_timeout_seconds`, `rtsp.session_timeout_seconds`, `rtsp.setup_play_timeout_seconds` | 10, 60, 5 | the RTSP server's three deadlines, which were constants until 0.3.0 (1 to 3600; MediaMTX's `readTimeout`, `rtspSessionTimeout`; go2rtc has none) (D69) |
| `api.head_timeout_seconds`, `api.idle_timeout_seconds`, `api.request_timeout_seconds`, `api.slow_request_timeout_seconds` | 10, 75, 10, 60 | the API's four deadlines, which were constants until 0.3.0: a request's head, an idle connection, most requests, the routes that wait for a source; held against one another (an idle connection outlasts the slow deadline, which outlasts `hls.max_wait_seconds`) (D69) |
| `webrtc.queue_max_mib` | 8 | the same for a live consumer: a WebRTC viewer, the API's stills and preloads, and every RTSP reader that says `queue=live` (openIVR's analysis decoder, the `ffmpeg:` driver's own read for a video transcode, D18): one budget for all of them, so tightening it for viewers tightens the transcodes and the detector too |
| `webrtc.queue_max_seconds` | 2 | its age bound |
| `hls.max_sessions` | 64 | (**oxrtc only**, a section go2rtc 1.9.15 does not have and reads unchanged, D47) HLS and DASH sessions at once, every client together: one more `stream.m3u8`, `stream.mpd` or `{"type":"hls"}` is refused `503` `too many hls sessions` (logged at most once a second). go2rtc does not bound its sessions; MediaMTX keeps one muxer per path, whatever the clients |
| `hls.max_sessions_per_ip` | 16 | sessions one address holds at once, effective up to `hls.max_sessions` |
| `hls.max_waiting` | 128 | requests waiting at once on every session together - a blocking reload, a part or segment not complete yet, a first playlist or manifest, `init.mp4`; one more is `503` `too many hls requests waiting` |
| `hls.max_waiting_per_ip` | 32 | the same from one address |
| `hls.max_wait_seconds` | 30 | the longest a request waits, whatever the segments' length (a blocking reload waits three of the longest segments within it, a first playlist 10 s within it); 1 to 55, under the slow routes' 60 s deadline |
| `hls.segment_ms` | 1000 | how long a segment runs before the next keyframe closes it - MediaMTX's `hlsSegmentDuration` (1 s) - 200 to 10000; a segment that meets no keyframe is cut at 30 s whatever it says (D69) |
| `hls.part_ms` | 100 | a part's target, MediaMTX's `hlsPartDuration` (200 ms; 100 ms plays hls.js 0.29 s behind the camera against its 0.5 s, D47), 20 to 1000 and at most `hls.segment_ms` |
| `hls.segment_count` | 7 | segments a playlist lists at most, MediaMTX's `hlsSegmentCount` (7; it takes 3 at least, 7 in its Low-Latency variant), 3 to 30 |
| `sources.udp_read_buffer_kib` | 4096 | (**oxrtc only**, a section go2rtc 1.9.15 does not have and reads unchanged) the receive buffer asked for each UDP listener, in KiB (0 to 262144; 0 leaves the system's, which is MediaMTX 1.21.3's `udpReadBufferSize` default); the size granted is read back and a smaller one is warned about |
| `sources.hls_allow_private_targets` | false | (**oxrtc only**, D238) an HLS playlist may name a target in a more private network than itself; neither reference guards the URLs a playlist names |
| `sources.max_listeners` | 64 | (**oxrtc only**) listening sockets held at once, every listening source together (1 to 1024); MediaMTX does not bound them |
| `hls.idle_seconds` | 5 | a session no request has touched for this long ends with its subscription (go2rtc's `keepalive`, 5 s, a constant there; MediaMTX's `hlsMuxerCloseAfter` is 60 s), or for three of its longest segments when that is longer; a request waiting on it keeps it; 1 to 3600 |

The limits are whole numbers of at least 1 (the streams' and queues' sizes in
MiB up to 4096, their times in seconds up to 3600, HLS's longest wait up to 55; `ffmpeg.max_memory_mib` has
no ceiling, a larger value only lifting FFmpeg's address-space limit); a per-address one is effective up
to its listener's total (the API and RTSP totals, 256 each, are fixed). Loopback is counted like any address, a global or
unique-local IPv6 peer by its `/64` (so IPv6 viewers on one LAN subnet share
one bound), a link-local IPv6 peer by its own address.

### `log:` (F22LG1, D100)

go2rtc 1.9.15 reads `log:` as one map (`internal/app/log.go`): `level`, `format`, `output`, `time`, and any other key is a module's name whose value is that module's level. Measured on the binary (a stream, `/api/streams` and `/stream.html` asked, three seconds): see D100.

| go2rtc key | oxrtc |
|---|---|
| `log.level` (`trace` `debug` `info` `warn` `error` `disabled`) | read; `warning`, `off` and `none` too; MediaMTX's `logLevel` names (`error` `warn` `info` `debug`) are the same words |
| `log.<module>: <level>` | read: `api`, `app`, `streams`, `rtsp`, `webrtc`, `ffmpeg`, `hls`, `mp4`, `mjpeg` and the others of the table in [CONFIGURATION.md](CONFIGURATION.md); `hls`, `mp4` and `mjpeg` are their own modules as go2rtc's (the API's lines of those outputs carry them). A name that is not a module is a warning listing the table (go2rtc accepts any name and never reads the ones no code asks for); a level that is not one is a warning and the module takes `log.level` (go2rtc: a warning and the global logger) |
| `log.format` (`text` `color` `json`; empty: colour on a terminal) | read, the same names and the same lines: the text line, the colours of go2rtc's console writer (time dark grey, `INF` green, `WRN` yellow, `ERR` red, `TRC` blue, `DBG` unpainted, message bold, field names cyan) and its zerolog JSON line key for key (`level`, the fields flat in order, `time`, `message` with the `[module]` prefix), plus `module`; `jsonl` is MediaMTX's `{"timestamp","level","message"}` line (D131) |
| `log.time` (`UNIXMS` `UNIXMICRO` `UNIXNANO`, a Go layout) | the three numbers and `RFC3339` (a real RFC 3339 string with the offset: go2rtc 1.9.15 writes the literal `RFC5559` for `RFC3339`, its value being a Go layout), empty for no time; the text line keeps `HH:MM:SS.mmm` unless the key is set (go2rtc's text line shows that clock whatever the number format). A Go layout such as `15:04:05` is not read: a warning and the default |
| `log.output` (`stdout`, `stderr`, `file[:path]`, empty) | read, the same values: `file` is `log.file` (default `oxrtc.log`, go2rtc's `go2rtc.log`), `file:<path>` the path in place, empty the ring only. A file that cannot be opened refuses the start (go2rtc keeps running and prints a zerolog error per event; MediaMTX refuses too). Written through a queue of its own, never in the caller |
| `logDestinations` (MediaMTX), `logFile` | `log.destinations` (`stdout`, `stderr`, `file`; `syslog` and `journald` follow) and `log.file`, the same list and the same refusal; rotation is built in (`log.file_max_mib`, `log.file_keep`, logrotate's `.1` `.2` names, on Windows too) where MediaMTX documents `logrotate` with `copytruncate`; `SIGUSR1` reopens the file after an external rename |

### Environment overrides (F22KY3, D186)

MediaMTX 1.21.3 (`internal/conf/env/env.go`, measured on the binary): any key can be set by `MTX_<KEY>` in capitals,
`MTX_PATHS_<NAME>_<KEY>` for a path. go2rtc 1.9.15 has no such override (`${NAME}` in a file is its nearest thing).

| MediaMTX | oxrtc |
|---|---|
| `MTX_` prefix, the key's name in capitals (`MTX_RTSPADDRESS`) | `OXRTC_` prefix, the key's path in capitals with `.` as `_` (`OXRTC_RTSP_LISTEN`): the keys are snake_case sections, not MediaMTX's flat camelCase |
| `MTX_PATHS_CAM2_SOURCE` makes the path `cam2`; a path name is lower case (`MTX_PATHS_Cam2_SOURCE` makes nothing) | `OXRTC_PATHS_CAM2_SOURCE` and `OXRTC_STREAMS_CAM2`: the name is lower case too; a name with a capital, a `-` or a `.` is given with `-c` |
| `MTX_PATHS_CAM2_SOURCEONDEMAND=yes` | the same, and `OXRTC_PATHS_CAM2_SOURCE_ON_DEMAND` (MediaMTX ignores that spelling) |
| a list is comma separated; an empty value is an empty list | the same |
| `yes` and `no` are booleans | the same, besides `true`, `false`, `on`, `off`, `1` and `0` |
| a variable that names no key is ignored in silence (`MTX_PATHS_CAM2_NOSUCH` even makes a path with source `publisher`) | a warning that names the variable; an error under `--strict` or `app.strict` |
| a bad value stops the start, and the message repeats it (`MTX_WRITEQUEUESIZE: strconv.ParseInt: parsing "lots"`) | the same stop (exit 1); the message names the variable and never the value (`OXRTC_WEBRTC_MAX_SESSIONS: expected a whole number of at least 1`) |
| the environment beats the file | the same, and beats `-c key=value` and `--strict` too; it is shown as `env OXRTC_...` in `--print-config` |
| the lists of maps of a path (`forward`) cannot be written in a name | the same, and `webrtc.ice_servers` can: `OXRTC_WEBRTC_ICE_SERVERS_0_URLS` |

### `${NAME}` and `env:` (F22LD2, D132)

go2rtc 1.9.15 (`pkg/creds/creds.go`, `internal/app/storage.go`, `internal/app/config.go`): `ReplaceVars` runs a regular expression over the **bytes of every file given with `-config`** (not an inline document and not a `-c key=value`) and pastes what it finds. Measured on the binary with the same file and environment as oxrtc (`apps/oxrtc/tests/config_expand_go2rtc.rs`, 26 cases, `OXRTC_GO2RTC`; both servers list a stream address that holds a substituted value with the value as `***`); MediaMTX 1.21.3 has no substitution (its answer is `MTX_*` environment overrides of single keys, F22KY3).

| go2rtc | oxrtc |
|---|---|
| `${NAME}`: the pattern is `${` then anything but `{` and `}` then `}` | the same, and a name that is not 1 to 128 of `A-Za-z0-9_.-` (never `.` or `..`) is not looked up: it stays as written, with a warning (go2rtc joins `${../../x}` into the credentials path and reads the file) |
| `${NAME:default}`: the first `:` at the second character or later splits; the default runs to `}` and may hold `:` and `-`, so `${A:-b}` gives `-b` | the same, measured: `${P:a:b}` gives `a:b`, `${P:-b}` gives `-b`, `${P:}` gives nothing |
| a set variable that is empty answers, the default is not used | the same |
| an unset name with no default stays as written, silently | the same text, with a warning that names the name and the line (never a value); an error under `--strict` (F22LD3) |
| lookup order, from the code (the README lists another): the `env:` section, then `$CREDENTIALS_DIRECTORY/<name>` trimmed, then the process environment | the same order |
| `env:` is read from the raw text of each file as it is loaded, so a later file sees an earlier one's | the same; a value is a text, a number or a boolean, at most 256 names a file |
| the value is pasted into the text: ` #` in a password ends the line, `: ` adds a key, a line break adds a stream (measured: `P=live\n  other: rtsp://...` lists a second stream `other`) | the value is the scalar's text and nothing else: re-quoted where it would change the structure, a line break or a control character refused with its line |
| expressions in a comment are replaced too | a comment is never substituted |
| a credential file is read whatever it is (a directory is simply not found, a link is followed anywhere) and of any size | a regular file of at most 64 KiB, UTF-8, inside the directory (a link that leaves it is not followed and the process environment answers) |
| a value found is added to the list of secrets only when it was found, and the list is scanned in full at every message | every substituted and `env:` value is registered once (at most 512, the 513th said), hidden by one pass of a precomputed matcher, longest first |
| a value found is masked wherever it is, even one character long, and a stream named by a value is masked in the listing too (`${N}: rtsp://...` is listed as `***`) | a value of 4 bytes or more is hidden (`ab` hidden from every message would spoil them), and a stream name is the operator's label and is not scrubbed |
| no limit | at most 4096 expressions and 16 MiB of expanded text |

## HTTP API

All on `api.listen`. JSON bodies are UTF-8; request bodies are capped (64 KiB,
SDP included). At most 256 connections are open at once (more wait in the
accept queue, and reaching the bound is logged at most once a second) and 128
from one address (more are closed on accept). A
request's head (request line and headers) must arrive within 10 s of its first
byte, or the connection closes without an answer; a connection silent for 75 s
closes. A connection the server closes is closed in two steps (D31): the
answer and the end of the server's side first, then what the client still
sends is read and dropped (2 s and 256 KiB at most) - so a refusal sent before
the request's body arrived (`401`, `404`, `415`...) is read by a client that
was still writing, where a plain close reset the connection and, on Windows,
took the answer with it.

| Call | Answer | Notes |
|---|---|---|
| `GET /api` | `200 {"version": "1.9.15+oxrtc.0.2.0", "oxrtc_version": "0.2.0", "host": "...", "config_path": "...", "rtsp": {"listen": "..."}, "output_memory": {...}}` | health and version (M5 F7, D48). `version` is the go2rtc API this server answers, 1.9.15, with oxrtc's own release as semantic versioning's build metadata (go2rtc writes its development builds `1.9.15+dev.<revision>`): Home Assistant's `go2rtc-client` takes 1.9.13 up to, not including, 2.0.0, and refuses the integration's setup otherwise, so oxrtc's own `0.2.0` there kept Home Assistant out. **`oxrtc_version` is the release** (what openIVR must compare with its pin: it reads `version` today, `media_server.version_warning`, and its `test_media_server_process.py` fails on `1.9.15+oxrtc.0.2.0`, measured on this build). `api.reported_version: oxrtc` (oxrtc only) makes `version` the release alone again, for a tool that cannot read `oxrtc_version`. `host` is the request's `Host` (control characters out, 256 characters at most), `config_path` the absolute path of the file the server runs from, `rtsp.listen` the RTSP server's address as configured - go2rtc's keys; go2rtc's `revision` and `rtsp.default_query` are not given (no build revision is recorded; oxrtc's RTSP readers take every track by default, go2rtc's `video&audio`). `output_memory` (oxrtc only, D45): `budget`, `held` (bytes), `readers`, `skips`, the host's `limit` and `available` at the last reading and their `source`. **oxrtc only** (M5 F8, D50), for the web interface: `uptime_seconds` (since the process first served its API; a restart from the API keeps it), `allow` (`stream_changes`, `config_read`, `config_write`, `restart`, `exit`: whether each of those routes answers here - `restart` and `exit` false where the binary takes no command), `log` (whether `/api/log` answers) and `web_ui` |
| `GET /api/config` | `200 application/yaml`, `403`, `410` | the file as written, comments and credentials included, as go2rtc's (M5 F7, D48): **`403` unless `api.allow_config_read` or `allow_config_write`** (go2rtc answers every authenticated caller), `410` when the server runs without a file (go2rtc's), `404` when it cannot be read |
| `POST /api/config` | `200`, `400`, `403`, `413` | the body becomes the file, as go2rtc's (its comments with it): **`403` unless `api.allow_config_write`**; checked first by oxrtc's own parser (`400` with the key at fault where go2rtc checks only that it is YAML, answering `500`) and refused `400` when the API would have no credential (the server would not start), `403` when it changes `api.allow_*`, `api.allow_unauthenticated`, `rtsp.local_auth` or anything under `ffmpeg:` (what the API may do and what runs: edited by hand only), `409` when the file on disk does not parse; 1 MiB at most (`413`). Written to a temporary file beside it with its permissions, then renamed over it (go2rtc writes it in place, mode 0644). The running server is unchanged until `POST /api/restart`. **`POST /api/config?check`** (oxrtc only, M5 F8, D50): the same checks, the same answers, nothing written (`200 configuration is valid`): the web interface's editor asks it before it saves |
| `PATCH /api/config` | `200`, `400`, `403` | go2rtc's merge of the body into the file (maps merged key by key, anything else replaced), then the checks and the write of `POST`. The file is written again from the merged tree: **its comments are lost**, as go2rtc loses them (go2rtc also sorts the keys and indents by 4) |
| `GET /api/log` | `200 application/jsonlines` | the newest log lines (1 MiB, go2rtc's), one JSON object a line: `level` (go2rtc's names), `time` (Unix milliseconds), `module`, the event's fields, `message`, every text redacted (M5 F7). go2rtc's `log.html` reads them. `405` for another method (go2rtc: `400 Method not allowed`) |
| `DELETE /api/log` | `200 text/plain OK` | forgets them (the process's own output is untouched), as go2rtc |
| `POST /api/restart` | `200 OK`, `400`, `403` | **`403` unless `api.allow_restart`**. The file is read and checked first: one the server would not start from is refused `400` and the server goes on. Then answered, and once the answer is written every listener stops and starts again from the file **in the same process** (M5 F7, D48). go2rtc replaces its process (`syscall.Exec`), which Windows does not have: there go2rtc 1.9.15 answers `200` and does nothing (measured) |
| `POST /api/exit?code=N` | `200 OK`, `400`, `403` | **`403` unless `api.allow_exit`**; `N` from 0 to 125, else go2rtc's `400 Code must be in the range [0, 125]`. Answered, then the server stops as on a signal and the process ends with `N`; go2rtc 1.9.15 ends at once and the client's connection is reset with no answer (measured) |
| `POST /api/reload[?check]`, `GET /api/reload[?history]` | oxrtc only | **`403` unless `api.allow_reload`**; the configuration read again and applied per component, answered with a report of key paths (F22RL1, D109). go2rtc has no equivalent: its `POST /api/restart` replaces the process (`syscall.Exec`, unsupported on Windows) and drops every reader |
| `GET /schema.json` | `200 application/json` | the JSON Schema of the configuration file (F22KY2, D151), at go2rtc's path: its `www/schema.json` is 19,432 bytes, no oxrtc key, `log` levels with `fatal` and `panic`; oxrtc's is a superset (every key path of go2rtc's schema is a row, a `deprecated` not-read key, or a go2rtc-only section), generated from the key registry, so an editor's `# yaml-language-server: $schema=` comment works as it does for go2rtc. Also at `/api/schema.json` (go2rtc answers `404` there, measured); MediaMTX has no schema. Behind the API's credential like every route |
| `GET /api/openapi.yaml` | `200 application/yaml` | this server's own OpenAPI 3.1 description, its version filled in (M5 F7, D48): every route of the router, held to it both ways by `crates/api/tests/openapi.rs`. go2rtc publishes its own description at that path of its web site and its server answers `404` there (measured) |
| `GET /api/schemes` | `200 ["ffmpeg", "http", ...]` | the schemes a source may have here, sorted (M5 F7): `ffmpeg`, `http`, `https`, `rtsp`, `rtsp+http`, `rtsp+ws`, `rtsps`, `rtsps+http`, `rtsps+ws`, `rtspx`, `stream` (the four tunnel schemes are MediaMTX's, F13T2). go2rtc 1.9.15 lists its 39 in map order, `exec`, `echo` and `expr` among them; Home Assistant hands a camera over only when its source's scheme is listed |
| `GET /api/ws?src=N` | `101` | go2rtc's WebSocket API: see "WebSocket API" below |
| `GET /api/ws`, `/api/frame.jpeg`, `/api/stream.mp4` with `src=<source>[&name=N]` | as the route | go2rtc's `GetOrPatch` (F7 review; go2rtc 1.9.15 does it on these three routes and answers `404` on `frame.mp4`, `stream.m3u8`, `stream.mjpeg`, `/api/streams` - measured): a `src` that names no stream is, while `api.allow_stream_changes` holds, a source - the stream `N` is set to read it, or, without `name`, a stream named after it (`src_<16 hex digits>`, the same for the same source; go2rtc names it by the URL itself, which is no stream name here). Held to a `PUT`'s rules (the hub's parser and drivers, `api.max_streams`); a source refused, or `allow_stream_changes: false`, is go2rtc's `404 stream not found`. Two differences, both on purpose: `rtsp://<host>:<port>/<stream>` reads this server's stream `<stream>` only when `<port>` is this server's RTSP port (go2rtc links any host's path to its own stream of that name), and a stream `N` that already reads the source is left as it is (go2rtc points every source of `N` at it). The WebRTC Camera card's integration sends `/api/ws?src=<camera URL>&name=<entity>` and `/api/frame.jpeg?src=<poster URL>` |
| `GET /api/streams` | `200 {name: StreamInfo}` | `?src=name` for one stream (`404` if absent). With `video`, `audio` or `microphone` in the query (go2rtc's "probe" link: `&video=all&audio=all&microphone`) the stream is first opened for those media and listed once its tracks are known (5 s at most, `PROBE_WAIT`), the probe listed as a `probe` consumer while it holds, then let go; `500 streams: <reason>` when no source gives the media, as go2rtc (M5 F7). go2rtc lists `consumers: null` for a stream nobody has read yet, oxrtc `[]` |
| `GET /api/streams.dot[?src=N&src=M]` | `200 text/vnd.graphviz` | go2rtc's graph (M5 F7): `digraph { ... }`, a `host` node per address, a `producer` per connected source linked from its host and to a `node` per track, a `consumer` per reader linked from the producers and to its host, edges labelled with go2rtc's sizes (`56.94 KB`) or frame counts; a name that is no stream is left out; URLs redacted, quotes written `'` as go2rtc's, every label 512 characters at most. go2rtc's `net.html` draws it |
| `PUT /api/streams?name=N&src=A&src=B` | `200` | create or replace; same sources = no-op; `400` with a reason for a source no driver accepts (go2rtc: `streams: source not supported`, and `streams: source from insecure producer` for `exec:`/`echo:`). Without `name` (go2rtc's `add.html` sends an empty one) the stream is named after its first source, `src_<16 hex digits>` - the name a viewer's `src` of that source finds (go2rtc names it by the source itself; a URL is no stream name here). **Written into the file, as go2rtc writes it, only when `api.allow_config_write`** (D48): the stream's entry set in place under a block-style `streams:` as a list, every other line and comment kept (`streams: {...}` in flow style is written again from the parsed tree, its comments lost), the text checked as any configuration write; otherwise the change is the running server's alone (openIVR writes its own file at every start). `DELETE` removes the entry the same way. `PATCH` is not written, as go2rtc's is not. `403` unless `api.allow_stream_changes` (default `true`), as `PATCH`, `POST` and `DELETE` (D48). **A `src` that is exactly the redacted form of one of the stream's sources (`rtsp://***@camera/...`, as `GET /api/streams` shows it) stands for that source, password included** (oxrtc only, M5 F8, D50): the web interface's editor sends back what it was shown for a source left unchanged; `from=<stream>` names the stream a rename starts from, whose sources count too; each source stands for one `src` at most, in order; anything else is taken as written |
| `PATCH /api/streams?name=N&src=A` | `200` | go2rtc's update to one source (M5 F7): created when absent, its sources replaced by `A` otherwise; an `A` that names a stream of this server, or links to one over this server's RTSP port (`rtsp://<host>:<port>/<stream>`, go2rtc's link check, which takes any host), makes `N` read it (`stream:A`, an alias; go2rtc points both names at one stream); `400` without `name` or `src`, or for a source no driver takes. A stream whose sources change is the same stream (D67): its readers (WebRTC, RTSP, HLS, MSE, MP4, an alias or a derived stream reading it) stay, a source in both lists keeps running, and a reader of a source that is gone resolves its media among the new ones and goes on from the new source's next keyframe on the same clock (one that cannot take the new codecs, an RTSP reader's fixed description or a WebRTC session's negotiated codec, ends as it does when a camera reconnects with another; go2rtc keeps its consumers on the stream it changes, measured; MediaMTX reloads a path without disconnecting what it can keep). Only `DELETE` ends them |
| `POST /api/streams?src=A&dst=B` | `200`, `400`, `404`, `501` | `B` a stream: go2rtc plays the source `A` into it (a sound to a camera, F12), `501` here yet. Otherwise the stream `A` is pushed to the URL `B` (D87): `200`, also when that push is already there; `400` without `src` or `dst`, `404` when neither names a stream (go2rtc's answers); `400` with the reason for a URL nothing here pushes to, a refused one or a limit (go2rtc answers `500`, its message quoting the whole URL, key included). No protocol takes a push yet (F10's RTMP pusher) |
| `GET /api/publish`, `DELETE /api/publish?src=&dst=` or `?id=` (**oxrtc only**) | `200` | every push with its state, last error, bytes, uptime and restarts, keys hidden; stop one (`404`, `409` when several are listed alike). go2rtc 1.9.15 can neither list nor stop a push |
| `DELETE /api/streams?src=N` | `200`, `404` | openIVR treats a failed delete of `_sub`, `_rec` and `_src` as normal. go2rtc answers `400 yaml: path not exist` for a name never defined and `200` for one deleted before; openIVR reads only "200 or 204" of the main stream's |
| `PUT /api/preload?src=N[&video=…][&audio=…]` | `200` held, `500` with a reason | see below. **An unknown stream is `500 streams: stream not found: N`, never `404`**: openIVR reads a `404` of a preload as "this go2rtc has no preload" and holds nothing until it restarts |
| `DELETE /api/preload?src=N` | `200` | releases; a stream held by nothing is `200` too (go2rtc: `500 streams: preload not found`; openIVR ignores the answer) |
| `GET /api/preload` | `200 {name: {...}}` | listing |
| `POST /api/webrtc?src=N` | `201` (or `200`) `application/sdp` answer | body: the SDP offer. In go2rtc's two other forms too (M5 F7, D48): `Content-Type: application/json` with `{"type": "offer", "sdp": ...}` is answered `200 application/json` `{"type": "answer", "sdp": ...}` (Home Assistant's `go2rtc-client`, `forward_whep_sdp_offer`; it was `400` before), and `application/x-www-form-urlencoded` with the offer base64 in `data` is answered `200` with the answer base64; both carry the session's `Location` as WHEP's does (go2rtc's carry none); `404 stream not found`; `500 streams: …` when no source opens. **oxrtc adds** `Location: /api/webrtc/<id>` and `Accept-Patch: application/trickle-ice-sdpfrag` (go2rtc sends neither): the session's resource, below; behind a reverse proxy that sends `X-Forwarded-Prefix: /p`, `Location: /p/api/webrtc/<id>` (F9 review, D52: MediaMTX 1.21.3's `Location` ignores the header, measured) |
| `PATCH /api/webrtc/<id>` (**oxrtc only**) | `204` | body `application/trickle-ice-sdpfrag` (`415` otherwise): the candidates a client trickles; `404` for an unknown, ended or malformed id, `400` for more than 16 candidates in one request or 64 for a session. Another `a=ice-ufrag` with its `a=ice-pwd` is an ICE restart (D256): `200` with the server's new fragment and `ETag: "<ufrag>"`, as MediaMTX 1.21.3 (measured: same status, media type, `ETag` and fragment lines). go2rtc answers `405` |
| `DELETE /api/webrtc/<id>` (**oxrtc only**) | `200` | ends the session; returns once (2 s at most, if its task is stuck on a socket) its consumer has left `GET /api/streams` and its places count again; `404` for an unknown or ended id. go2rtc's `DELETE /api/webrtc?id=` is for its WHIP sessions and answers `404` for a WHEP consumer |
| `GET /api/frame.jpeg?src=N&width=W` | `200 image/jpeg` | anything else is a failure to openIVR |
| `GET /api/stream.mp4?src=N[&mp4[=flac\|all]][&video=…][&audio=…][&duration=S][&filename=F]` | `200 video/mp4; codecs="..."`, chunked | a progressive fragmented MP4: see "MP4 over HTTP" below |
| `GET /api/frame.mp4?src=N[&filename=F]` | `200 video/mp4; codecs="..."` with `Content-Length` | one keyframe as an init segment and one fragment: see "MP4 over HTTP" below |
| `PUT /api/webrtc/ice` (**oxrtc only**) | `200 {"turn": N, "stun": M}` | body: a JSON list of `{urls, username, credential}`, the shape of `webrtc.ice_servers` (at most 16 entries of 16 URLs, 1024 bytes a field); replaces the ICE servers of the running WebRTC egress for the sessions made from now on, and cuts none (see WebRTC). `N` and `M` count the TURN and STUN servers that were usable. `400` for a body that is not that list (the answer never quotes the body: it holds a credential), `404` from go2rtc (openIVR falls back to a restart), `501` when WebRTC is off |

`StreamInfo`, the fields openIVR reads (others may be added):

```json
{
  "producers": [{
    "url": "rtsp://***@192.168.1.100:554/live/ch00_0",
    "medias": ["video, recvonly, H265", "audio, recvonly, PCMA/16000"],
    "receivers": [{"codec": {"codec_name": "pcm_alaw", "codec_type": "audio", "clock_rate": 16000}, "packets": 1234}]
  }],
  "consumers": [{
    "format_name": "preload",
    "medias": ["audio, sendonly, OPUS"],
    "remote_addr": "127.0.0.1:53211"
  }]
}
```

- **Every source is a producer** (M5 F7, as go2rtc 1.9.15 measured): one that
  has not connected is its `url` alone (redacted, `rtsp://***@host/...`, as go2rtc
  masks it; Home Assistant compares it with its camera's source before it sets
  the stream again); once connected it adds `format_name` (the source's scheme;
  go2rtc names the protocol it read), `protocol` and `remote_addr` (go2rtc's: `rtsp+tcp` and the camera's `host:port`, from what the source says of its connection, D74; a source that says nothing has neither), `medias`, `receivers` and `bytes_recv`.
  `receivers[].codec` adds go2rtc's `sample_rate` and `channels` for a sound
  beside oxrtc's `clock_rate`. Until 0.2.0 an idle source was no producer. Direction is seen from the server: `recvonly` is
  what it receives from a camera, `sendonly` what it sends to a consumer.
- `receivers[].packets` counts received packets (frames are acceptable) and is
  **omitted while 0**.
- `consumers[].format_name` is `preload` for a preload, `webrtc/whep` for a
  viewer whose offer came through `POST /api/webrtc` (go2rtc's name), `rtsp`,
  `mse` otherwise. openIVR decides whether a camera is held by looking for
  `preload`. A consumer whose request carried a `User-Agent` lists it as
  `user_agent` (cleaned, at most 256 characters; a header that is not text is
  left out): openIVR names each WHEP session `openIVR-whep/<session id>`. A viewer's `medias` is empty here where go2rtc lists the tracks it sends (`video, sendonly, H264`, measured 2026-11-16); openIVR reads `medias` of preloads only.
- oxrtc only, ignored by go2rtc clients: `consumers[]` also carry `queue`
  (`live` or `recorder`: the budget the consumer reads with, so a reader's
  `queue=` can be checked from outside), `frames`,
  `bytes` and `dropped` (lost because the consumer fell behind its queue's
  budget: 10 s or 32 MiB for an RTSP reader, 2 s or 8 MiB otherwise, by
  default: `rtsp.queue_*` and `webrtc.queue_*`), and each stream a
  `sources` list with **every** source in order, running or not: `url`
  (redacted), `state` (`idle`, `connecting`, `running`, `retrying`, `failed`, `publishing`),
  `error` (why the last attempt failed, redacted, until a run delivers media
  again), `failures`, `last_frame_age_ms`, `frames`, `bytes`, `rejected`,
  `demand`, and for a connected camera `transport`, `rtp_packets`, `rtp_lost`, `rtcp_packets` and `jitter_ms` (D74; jitter is the RFC 3550 interarrival jitter in milliseconds, measured over TCP as MediaMTX does). go2rtc shows a source that keeps failing as nothing at all. An
  alias also carries `reads`, the stream it names: its other fields are then
  the source it reads there, and as a producer it lists the tracks it passes.
  A source the server runs for the stream, not one of its own - the Motion
  JPEG transcode of a stream with no JPEG (`ffmpeg:<stream>#video=mjpeg`,
  D46), listed after the stream's own while it exists - carries
  `derived: true` (M5 F8 review): a client that sets the stream again from
  its listing leaves it out, as the web interface's editor does. The
  `publisher:` source of a stream a client publishes into (D80) is
  `publishing` and carries `publisher` (`protocol`, `remote_addr`, `user`,
  `age_ms`); the one added for a client carries `derived: true` too. go2rtc
  lists a publisher as one more producer; so does oxrtc, `format_name` the
  protocol.
- A relay is not a consumer of the stream it reads: go2rtc lists its loopback
  RTSP session as an `rtsp` consumer of the upstream, oxrtc lists nothing
  there (openIVR reads the upstream's `producers` and its own stream's
  `preload`, not that consumer), and the upstream's consumer limit does not
  count relays.

### Preload

`PUT /api/preload?src=camera_N_rec&audio=opus` must answer **200 only once the
selected sources have connected** (their tracks known) and **500** when a wanted
media cannot be produced (the sound transcode fails, the camera has no
microphone): openIVR then retries with `video=` alone. A second `PUT` of the same
stream replaces the first preload **once it holds**: the old one is released
only then, so the camera is never left unheld between the two, and a second
`PUT` that fails (`500`) leaves the first one holding. go2rtc removes the old
preload before it walks the new one's sources (openIVR's `_regain_sound`
copes with both: after a `500` it asks for `video=` again). Meanwhile
`GET /api/preload` lists the hold, and `GET /api/streams` shows two `preload`
consumers, both with the hold's `medias`. Of two `PUT`s still starting, the
later one wins and the earlier answers `500` (`replaced`). go2rtc serialises
every preload behind one global mutex; oxrtc must not (a failing camera must
not delay the others).

## HTTPS, RTSPS, a Unix socket, a prefix and the proxies in front (D62)

Off until the file names them; the same router, routes, credentials and bounds
as the plain listener.

- **HTTPS** (`api.tls_listen`, `api.tls_cert`, `api.tls_key`, go2rtc's keys): TLS
  1.2 and 1.3, HTTP/1.1 only (ALPN `http/1.1`: a client that offers `h2` and
  `http/1.1` is served `http/1.1`). The API, the web interface, WHEP,
  `/api/ws` (`wss://`), MP4, MJPEG, HLS and DASH are all on it, and the login
  cookie is `Secure` with no proxy header. A client that does not trust the
  certificate is refused by the client; plain HTTP on the TLS port is answered `400`
  `Client sent an HTTP request to an HTTPS server.` (Go servers' words) and
  closed; a handshake not finished 5 s after the
  connection's first byte is closed. `api.listen: ""` with `api.tls_listen` or
  `api.unix_listen` serves no plain port, as in go2rtc.
- **RTSPS** (`rtsp.tls_listen`, `rtsp.tls_cert`, `rtsp.tls_key`, MediaMTX's
  `rtspsAddress` with `serverCert` and `serverKey`; go2rtc 1.9.15 has no RTSPS
  server): a second RTSP listener, every connection TLS from its first byte,
  the same readers, authentication, queue budgets and connection bounds (the
  two listeners count together). `rtsps://user:pass@host:port/stream` from
  FFmpeg, VLC and the cameras' own clients.
- **Unix socket** (`api.unix_listen`, go2rtc's key, not on Windows): the API
  over `AF_UNIX`, authenticated as on TCP (go2rtc lets a Unix-socket caller in with no
  credential, as it does loopback, and unlinks any path; oxrtc asks the
  credential and replaces a socket only).
- **Prefix** (`api.base_path`, go2rtc's key): `/rtc` serves `/rtc/api/...`,
  `/rtc/`, `/rtc/api/webrtc`; any other path is `404`; `/rtc` alone is `308` to
  `/rtc/`. A WHEP answer's `Location` is `<X-Forwarded-Prefix><base_path>/api/webrtc/<id>`.
- **Trusted proxies**: `api.trusted_proxies` (MediaMTX's `apiTrustedProxies`)
  and `rtsp.trusted_proxies` (`rtspTrustedProxies`), an address or a network
  or a list of them. HTTP: from a listed peer the client is the right-most
  `X-Forwarded-For` hop that is not itself listed (then `Forwarded: for=`, then
  `X-Real-IP`), its address counted with port 0 by every per-address bound, the
  failed-login limit, the consumer listing's `remote_addr` and the log; a hop
  that is no address ends the walk at the last proxy; from an unlisted peer
  the headers are not read. RTSP: a listed peer writes a PROXY protocol header
  (version 1 or 2) before anything else, within 5 s, or none (it is then
  served as itself, as MediaMTX does; a bad header is closed); an unlisted peer's `PROXY ...` bytes are not an RTSP request.

## Web interface (`/`, M5 F8, D50)

oxrtc's own pages, embedded in the binary (no file read from disk, nothing
fetched from another site), at go2rtc's page names so that a bookmark of
go2rtc's keeps working: `/` and `/index.html` (the streams, their sources,
producers and viewers, live), `/stream.html?src=<stream>[&src=...][&mode=...]`
(the player: WebRTC, then MSE, then HLS, then MJPEG by what the browser can do,
or the `mode` asked - go2rtc's query: the n-th `mode` is the n-th `src`'s, more
modes than sources play the first source once more for each, more sources than
modes play the rest in the first; a mode is one of `webrtc`, `mse`, `hls`, `mjpeg`
or a comma list of them in order, go2rtc's `webrtc/tcp` WebRTC with the server's
UDP candidates left out and its `mp4` played as MJPEG; go2rtc's `width` and
`background=false` too; `hls=mse` reads HLS over MSE where the browser has HLS
of its own; a `src` that names no stream of this server - a source, which
go2rtc's player has the server read at once - is played only after the operator
clicks for it on the page, since a link of any site can open it), `/links.html?src=`
(every address of the stream, each with a copy button), `/add.html[?name=]` (add
or edit a stream: `PUT /api/streams`, absent when `api.allow_stream_changes` is
off), `/config.html` (the file, read when `api.allow_config_read` or
`allow_config_write` lets the API, edited and checked by `POST
/api/config?check` when `allow_config_write` does), `/log.html` (`GET` and
`DELETE /api/log`), `/net.html[?src=]` (each stream's sources and viewers,
drawn); their style sheet, scripts and icon under `/ui/`. Every file is behind
the API's authentication (a browser's kept Basic credential, or the login
page `/login.html`, where the token, or the user name and password, is typed
once for a session cookie the pages carry, D58: go2rtc 1.9.15 and MediaMTX
1.21.3 have only the browser's Basic prompt, so a token-only server's pages
were out of reach) and the cross-site rule of `/api/ws`; every answer has a Content-Security-Policy
(`default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:;
media-src 'self' blob:; connect-src 'self' ws://<host> wss://<host>;
object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors
'self'`, with the sites `api.frame_ancestors` lists after `'self'`, D59: go2rtc
1.9.15 and MediaMTX 1.21.3 send neither this policy nor `X-Frame-Options`, so
any site frames their pages, measured), `X-Content-Type-Options: nosniff`, `X-Frame-Options: SAMEORIGIN`,
`Referrer-Policy: same-origin`, `Cache-Control: no-cache` and an `ETag`
(`304` on `If-None-Match`). `GET` and `HEAD` only (`405` otherwise).
`api.web_ui: false` turns them off. go2rtc's `video-rtc.js`,
`video-stream.js` and `main.js` are not served (go2rtc's own code), nor its
`hls.html` and `webrtc-sync.html` test pages. Its `webrtc.html` is served under the same name
and query (F11 WHIPW2, D201), as this project's own page: see below.

`/webrtc.html` (M6 F11 WHIPW2, D201) is go2rtc's "WebRTC Magic" page under its name and query: `?src=<stream>&media=video+audio` watches,
`?dst=<stream>&media=camera+microphone` (or `display+speaker`, `camera`, `microphone`, `display`) sends the browser's camera, microphone or screen,
over `/api/ws` and its three messages; `links.html` has go2rtc's four radio buttons and makes the same `webrtc.html` link for each (compared by
script, equal for all four); no STUN server is named; `video+audio+microphone` (two way audio) leaves the microphone out until F12 and says so;
the page closes its connection when it is closed, where go2rtc's own leaves its producer listed for about 5.5 s. Measured in Edge 158 with both
pages against both servers (`crates/api/tests/browser/webrtc_page.mjs`; the share link of WebTorrent stays absent).

`/publish.html?dst=<stream>[&compact=1]` (M6 F11, D106) is the browser as a camera:
oxrtc's own page, from the WHIP specification and not from the references'
pages (MediaMTX's `/<path>/publish` and go2rtc's `webrtc.html?dst=`). It takes a
camera, a microphone, a screen (with its sound) or the screen's sound mixed with
the microphone, with the width, height, frame rate, facing mode, three audio
switches, a codec (H.264 first, then H.265 where the browser sends it, VP9, AV1,
VP8; Opus first) and a bit rate cap through `setParameters`, and sends them by
WHIP to this server's `api/webrtc?dst=` only (no field names another address: a
page that published anywhere would be a relay). Measured in Edge 158 with its
fake devices against go2rtc 1.9.15 and MediaMTX 1.21.3 with the same script
(`crates/api/tests/browser/whip_publisher.mjs`): connected, bytes growing, the
codec named by `getStats()`, a cap that holds, the session deleted by Stop and by
closing the page, and a session the server ended dialled again with the same
stream. The pages whose `Permissions-Policy` grants `camera`, `microphone`
and `display-capture` (to themselves) are this one and `webrtc.html`; the player
(`stream.html`) is granted `microphone` alone, for its Talk button; on every
other page they stay `()`. A page of
another site that frames it needs `api.frame_ancestors` and an
`allow="camera; microphone; display-capture"`. On a page the browser calls
insecure (http on a name other than localhost) it says so and offers no Start.
Run in Edge 159, Chromium 153, Firefox 159 and two device descriptors (BROWSERS.md,
D227): a source switched with no new offer (`replaceTrack`), Mute picture and Mute
sound, a browser with no `setCodecPreferences` served by a reorder of its own offer,
a wake lock and a dial-again when a phone shows the page again, and a self-test of
the browser to copy that names no device. Neither go2rtc's `webrtc.html` nor
MediaMTX's publish page does any of these.
The page speaks WHIP to `POST /api/webrtc?dst=` of the server that serves it
(below).

## RTSP server (`rtsp.listen`)

- At most 256 connections at once and 128 from one address; one beyond either
  is closed on accept. A request is at most 64 KiB, headers and body together
  (`413` and the connection closes beyond), however slowly it arrives, and
  must arrive within 10 s of its first byte (`408` and the connection closes
  beyond; go2rtc has no such deadline). A connection silent for 60 s closes.
- A stream is asked for by the path of the URI, percent-decoded once, with the slashes at its edges dropped (D205): `rtsp://host/live/cam1`, `a/b` (go2rtc's names), `a%20b` and `x%3Ay` for `a b` and `x:y`, `caf%C3%A9`, a 256-byte name. A path that does not decode (`%zz`, a lone `%`, bytes that are not UTF-8) is answered `400` where go2rtc 1.9.15 closes the connection without a word (measured). A name no stream has is `404`. The control a `SETUP` URL appends to a name (`/trackID=N`, `/streamid=N`) is dropped only when the whole path is no stream: a stream called `cam/trackID=0` is read as that, and `rtsp://host/live/cam1/trackID=0` is `live/cam1`. Proven by FFmpeg's ffprobe in `apps/oxrtc/tests/paths_rtsp.rs`.
- `OPTIONS`, `DESCRIBE`, `SETUP`, `PLAY`, `TEARDOWN`, `GET_PARAMETER`
  (keep-alive). **TCP interleaved is required** (every openIVR reader uses it);
  UDP is served when `rtsp.udp_listen` is set (D161, below).
- **Back channel (ONVIF Profile T, F12D2, D211).** `DESCRIBE` with `Require: www.onvif.org/ver20/backchannel`
  or go2rtc's `?backchannel=1` adds an `a=sendonly` audio line for each format the stream's speakers take (a
  camera's, through the RTSP source; at most four); `SETUP` it over TCP interleaved (UDP: `461`), `PLAY`, and
  the client's RTP is the speaker's sound (`rtsp.allow_talk`, `talk:`). Same credential as reading. A `Require` tag
  this server does not serve is `551` with `Unsupported:`; go2rtc 1.9.15 and MediaMTX 1.21.3 ignore every
  `Require` (measured on MediaMTX, read in go2rtc's server). go2rtc's server answers the query only and MediaMTX
  has no back channel. Clients proven against it: retina's ONVIF client (`Require` on `DESCRIBE`, `SETUP` and
  `PLAY`, A-law over interleaved RTP) and go2rtc 1.9.15's own client (its default back channel, `POST
  /api/streams?dst=&src=ffmpeg:<file>#audio=pcma#input=file`: 3 s of a tone reach the speaker as 23 packets of 128 ms).
- The `Transport` header of a `SETUP` is read whole (D78): every offer of the
  list (`RTP/AVP/TCP`, `RTP/AVP;unicast`, `RTP/AVP;multicast`; `interleaved`,
  `client_port`, `server_port`, `destination`, `source`, `ttl`, `ssrc`, `mode`;
  `AVP` and `SAVP`), and the first offer in the client's order that
  `rtsp.transports` lists and the server runs is the one answered, as MediaMTX's
  gortsplib does; `461` when none is, so FFmpeg's `-rtsp_transport udp` and the
  default order (UDP first, then TCP) both end on TCP. Only the numbers the
  server chose are written back (`interleaved`, `ssrc`, `mode`): a
  `destination=` is never followed (it would let a client aim the stream at a
  third host) and no text of the offer is echoed. A header over 512 bytes or 8
  offers, an `interleaved` that is no pair of channels (the same twice, backwards,
  over 255, a lone 255), a zero or lone-65535 port, a `SETUP` of a track twice
  and channels that overlap another track's are `400`. SRTP (`SAVP`) and
  `AVPF` offers are not answered yet (`461`). A lone quote in `mode=` or
  `dest_addr=` is a `400`: the `rtsp-types` reader the server used before indexes
  and asserts on it, which ended the connection's task.
- **RTP over UDP to readers** (`rtsp.udp_listen`, D161): `RTP/AVP;unicast;client_port=a-b` is
  answered `client_port=a-b;server_port=P-P+1;ssrc=..;mode=play` where `P` and `P+1`
  are the one shared pair of sockets (MediaMTX's `rtpAddress` and `rtcpAddress`; go2rtc
  answers `461`). The same client ports of one address twice is `400`, as MediaMTX. Media
  goes only to the address of the reader's TCP connection (a `destination=` is ignored); a
  client's receiver report keeps its session alive only when it is about the SSRC this
  server sent, and its goodbye
  ends the session; a report with no block (gortsplib's first) is read and keeps nothing.
  A keyframe's packets are paced (24 KiB, then 12.5 MB/s) where MediaMTX sends them at
  once. FFmpeg `-rtsp_transport udp`, MediaMTX `rtspTransport: udp` and go2rtc
  `#transport=udp` read it. Tracks of one session all use the same transport (`400` for a
  mix, as gortsplib).
- Path: `/<stream name>`; query: the consumer's want - `?video`, `?audio`,
  `?video=copy`, `?audio=opus`, `?video=h264&audio=opus`. A query naming one
  media excludes the other. Tracks are described video first.
- Motion JPEG (a webcam, "Webcams" below) is described `m=video 0 RTP/AVP 26`,
  `a=rtpmap:26 JPEG/90000`, and sent as RTP/JPEG (RFC 2435), with the
  quantization tables in the first packet of every picture. FFmpeg decodes it
  to the very picture of the source; a picture with Huffman tables of its own
  is coded again with the standard ones, losslessly; a picture RFC 2435 cannot
  describe is not sent (R42). go2rtc describes it with payload type 96.
- `data` or `data=klv` in the query asks for the stream's data tracks (KLV
  and other metadata) besides what the rest of the query wants (oxrtc only,
  D234; go2rtc has no data tracks and ignores the key): `?data` is everything
  and the data, `?video&data=klv` the picture and the KLV. A reader that does
  not name `data` gets none. No source produces a data track yet and no egress
  sends its units (KLV in and out is a later step), so today the key changes
  nothing a reader receives.
- `queue=live` or `queue=recorder` in that query names the reader's class
  (oxrtc only, D18; go2rtc ignores keys it does not know). Without it an RTSP
  reader is a recorder (10 s or 32 MiB, `rtsp.queue_*`); a reader that shows
  what it reads, such as openIVR's analysis decoder (and the `ffmpeg:` driver,
  for a `#video=` transcode with no `#audio=`, R23b), says `?video&queue=live`
  and is cut to a keyframe after 2 s or 8 MiB (`webrtc.queue_*`) instead of
  being left seconds behind. The price is paid by a reader that really
  stalls: past 2 s, with the camera's latest keyframe older than that (the
  owner's cameras send one every 6 s), there is nothing to resume at, and the
  reader is shown no picture until the camera's next keyframe, up to 6 s
  (`crates/core/tests/queues.rs`
  `a_live_reader_stalled_on_a_six_second_gop_waits_for_the_next_keyframe`). A
  decoder that cannot keep up with the picture it reads (the main stream
  where no substream is declared, on a small machine) therefore sees
  recurring blackouts where it used to see a lag growing to 10 s, and so can a decoder that needs over 2 s to consume the cached group of pictures a new reader is given first (not measured, D18's review). Any other value, or two different ones, is
  refused with `400`. The reader's `User-Agent` is listed as the consumer's
  `user_agent`.
- `ANNOUNCE`/`RECORD` (publication): on one-time path tokens for the transcoders (loopback only), and,
  where `rtsp.publish` is `streams` or `any` (D182), by any client that gives the publish credential, on
  `rtsp://host/<stream>`, over TCP. `Content-Type: application/sdp` is required (`415` otherwise, as go2rtc);
  a media the server cannot carry (VP9, MP3, a data track) is set up and its data dropped, the others are
  published, and an announce with nothing carried is a `415` whose body names what was refused; the stream is
  taken at `RECORD` (MediaMTX takes its path at `ANNOUNCE`), so an announce that never records costs the
  previous publisher nothing; `?timeout=N` (1 to 600 s) is go2rtc's read timeout. Statuses: `401` (Digest and
  Basic, then `250 ms` and a closed connection for a wrong credential), `403` (closed policy or no credential
  may ever do), `404` (no such stream under `streams`), `400` (bad name, or a publisher kept with
  `rtsp.override_publisher: false`), `503` (a bound). UDP publication (D240): `RTP/AVP;unicast;client_port=a-b;mode=record` is
  answered `RTP/AVP;unicast;client_port=a-b;server_port=c-d;mode=record` (go2rtc `461`; MediaMTX `200` without `mode=`),
  needs `udp` in `rtsp.transports` and `rtsp.udp_listen` bound, takes datagrams only from the connection's address and
  the announced port, reports to the publisher every 5 s (MediaMTX 10 s) and ends it after 10 s without a datagram.
  A publisher's RTCP goodbye ends the publication once every track set up over UDP has said it (MediaMTX ignores it).
  A `SETUP` over UDP after `PLAY` is `455` (MediaMTX `400`). A peer on loopback may use TCP even when `rtsp.transports`
  does not list it (MediaMTX `461`): the server's own FFmpeg does (D267).
- **What publishers write in an `ANNOUNCE`** (F13P3, D233). The SDP is put right before it is read
  (`oxrtc_depacketize::sdp_repair`): a repeated `s=`, a `c=` that cannot be read, a missing `o=` or `t=`, a line
  that is no `x=value`, a `b=` that is text, bare line feeds, a media port that is no number. The first of each
  single line is kept and `i= u= e= p= b= z= k= r=` are dropped; a media line too short to be one goes with its
  attributes; at most 8192 bytes a line, 256 attributes a scope and 32 medias are read. A static payload type with no
  `a=rtpmap` is named by RFC 3551 (0 PCMU, 8 PCMA, 9 G.722, 10 and 11 L16, 14 MPA, 26 JPEG, 32 MPV), several formats
  on one `m=` line (`101 8 0`) give the first this server carries, `mpeg4-generic` and `MP4A-LATM` are AAC, an
  `a=control` that is absent, empty or `*` names no track (the media are set up in order), an absolute control
  matches on its path (an encoder that wrote its own address behind another host) and then on its last segment.
  `m=application` (ONVIF metadata, KLV), secure profiles (`RTP/SAVP`) and a codec nobody carries are set up and
  their data dropped, one log line naming them. Motion JPEG (type 26) is published as it is sent. Measured on the
  corpus `crates/rtsp-server/tests/data/sdp_announce/` against go2rtc 1.9.15 and MediaMTX 1.21.3 (D233): both
  accept the clean files (FFmpeg's, GStreamer's, ONVIF metadata, a secure profile); MediaMTX answers `400` to an
  announce with a direction attribute (`a=sendrecv`, `a=recvonly`: a camera's), and to every one of the quirks
  above (each removed alone: still `400`); go2rtc closes the connection on a `b=AS:` that is text and on nothing else
  (the same file without that line is accepted: it reads the lines it needs by hand), and accepts the direction
  attributes; oxrtc reads all eleven.
- **Authentication** (`rtsp.username`/`rtsp.password`, R28, D24), measured on
  go2rtc 1.9.15 and compared:

  | | go2rtc 1.9.15 | oxrtc |
  |---|---|---|
  | Challenge | one `WWW-Authenticate: Basic realm="go2rtc"` | two lines: `Digest realm="oxrtc", nonce=..., algorithm=MD5, qop="auth"`, then `Basic realm="oxrtc"`; FFmpeg takes the stronger, a Basic-only player the second |
  | Accepted | `Basic` only (the scheme word is case sensitive; a Digest answer is refused) | Basic (scheme not case sensitive), Digest MD5 with `qop=auth` or RFC 2069's none |
  | Asked of | every request of a peer **not on loopback**, `OPTIONS` and `TEARDOWN` included; loopback peers (`127.0.0.1`, `::1`) are let in with no check at all | every request of every peer, loopback included, unless `rtsp.local_auth: false` |
  | Wrong credential | `401`, then the connection closes | `401` after 250 ms, then the connection closes; one warning per 10 s with a count, never the credential |
  | None given | `401`, the connection stays open for the retry | the same |
  | Publication (`ANNOUNCE` on `_publish/<token>`) | asked like the rest | not asked: the 128-bit token is its credential, and it is taken from loopback only |
  | Publication by name (`ANNOUNCE` on `/<stream>`, D182) | asked of non-loopback peers only, so any publisher on loopback publishes with no credential or a wrong one (measured) | the publisher's own credential (`rtsp.publish_username`, else `rtsp.username`), asked of loopback too unless `rtsp.local_auth: false` or no credential is configured; never a reader's |

  A Digest nonce belongs to the connection that was given it: an answer made
  for another one (a player reusing its last connection's) is a `401` with
  `stale=true` and a new nonce, and the connection stays. An `Authorization`
  header over 1,024 bytes is refused.
- **A run's own credential** (D24). When the server asks for a credential, each
  publication token also carries a user name (`run-` and 64 random bits) and a
  password (128 random bits) of its own, valid for reading until the token's
  handle is dropped. The `ffmpeg:` driver puts it in the input URL of a source
  that reads this server (`ffmpeg:camera_1_src#...`, or the relay's own URL
  `ffmpeg:rtsp://127.0.0.1:8554/camera_1_src#...`, which is how openIVR writes
  its sound transcode; `localhost` on the relay's port is the same relay when
  it listens on loopback, as the RTSP client reads it), so FFmpeg's command
  line, its error lines and a process listing never show the operator's
  password, and a credential seen there ends with that run. A URL that names its own user is left as written; a camera's
  URL is never touched. Sources between streams (`rtsp://127.0.0.1:8554/x` as a
  stream's source, openIVR's `_camera_video`) are in-process aliases (D14) and
  read nothing over the wire, so they need none.
- A session idle between `SETUP` and `PLAY` for more than 5 s may be dropped
  (go2rtc's behaviour; openIVR waits for it).
- A reader that stops reading loses nothing for 10 s or 32 MiB of media,
  whichever comes first (a recorder's queue, ARCHITECTURE "Channel"); beyond,
  it resumes at a keyframe, with a warning in the log (`consumer fell behind
  its queue budget`, at most once per 10 s per reader, with the count). A
  single write blocked for `session_timeout` (60 s) still closes the
  connection. go2rtc keeps no such budget for its RTSP readers.
- RTP time does not jump when a source restarts (a camera reopened, a sound
  transcode restarted): it is the hub's timeline (ARCHITECTURE, D12), where
  go2rtc passes each source's timestamps through and a long-lived reader
  takes the restart for elapsed time (openIVR's segmenter measured a sound
  9.4 hours ahead of its picture). Each track's first RTP packet comes right
  after an RTCP sender report on the track's RTCP channel, dated by when its
  frame was received, then one every 5 s, so a reader that dates packets by
  the reports (FFmpeg, for two tracks or more) places picture and sound on one
  clock from the first packet.

## Sources

| Spec | Meaning |
|---|---|
| `rtsp://…`, `rtsps://…`, `rtspx://…` | a camera, over TCP (`#transport=tcp`, the default, `#transport=udp`, D140, or `#transport=auto`, D144: UDP first, TCP when the camera answers 461 to it or sends nothing over it, MediaMTX's `automatic` and `transport_fallback` in `/api/streams` says why; `multicast` is read and refused naming the step that brings it, D74; `#transport=ws://...` is go2rtc's RTSP over WebSocket, F13T2); `#timeout=N` = stall timeout in seconds (a ceiling: a camera that has shown its cadence is restarted after four times its longest gap between two frames, at least 10 s, D34; go2rtc waits the whole timeout, then retries every 1 s five times, then every 5 s, 10 s and 1 min). A status other than 401 and 404 is `sources[].error` `busy: 461 response to SETUP ...`, retried on the backoff, never twice a second (D34). `rtsps` is RTSP inside TLS (port 322 when the URL names none: go2rtc 1.9.15 dials 554 there, so a hand-written `rtsps://host/path` for a camera that speaks TLS on 554 needs `:554`; openIVR's promoted URLs always carry the port); `rtspx` is go2rtc's name for TLS that is never checked (port 554 when none, as go2rtc's; the request line says `rtsps` once connected, as go2rtc's; `#verify` on it is refused). Where the two differ on a named host and on the port, oxrtc keeps D20: go2rtc 1.9.15 dials `rtsps` with no port on 554 and verifies the certificate of a host that is a name, never of an address (`pkg/tcp/dial.go`, read in the 1.9.15 sources, and measured against a TLS listener with a self-signed certificate, D74); oxrtc dials 322 and checks nothing unless the source says `#verify`; the owner's cameras carry an address and their own certificate, and openIVR's promoted URLs carry the port. `#media=video`, `audio` or `video,audio` sets up only those kinds (go2rtc's `media` filter, D67; the others are never asked for); `#backchannel=0` (go2rtc files carry it for doorbells that choke on the request) means the camera is never asked for its speaker; by default it may be, in a session of its own (F12A3); the file's `rtsp.client.transport` (default `tcp`) is the default of `#transport=`; its certificate is **not checked** unless the source says `#verify` (D20: go2rtc 1.9.15 checks nothing, and openIVR's TLS probe writes a bare `rtsps://` URL for cameras whose certificate is their own). `#verify` uses the operating system's roots and the host the URL names; `#insecure` is accepted and changes nothing (it is what `rtsps` already does); `#verify` with `#insecure` is refused with `400`. Without `#verify` nothing about the certificate is checked, its key size and signatures included (a self-signed 1024-bit RSA one plays, as on go2rtc); TLS 1.2 or 1.3 with an ECDHE or TLS 1.3 suite is needed (go2rtc's limit too). A TLS failure is in `sources[].error` (`unreachable: Unable to connect to RTSP server: TLS: invalid peer certificate: UnknownIssuer`; a camera that drops the connection: `the camera closed the TLS connection without ending it (no close_notify)`), the URL's password never is.  `#fingerprint=sha256:<hex>` pins the one certificate an `rtsps` camera may present, by its SHA-256 digest (MediaMTX's `sourceFingerprint`; refused beside `#verify` or `#insecure`, and on `rtspx`; a different certificate ends the connection before any request, and `sources[].error` names the digest it sent, D67) |
| `rtsp+ws://…`, `rtsps+ws://…`, `rtsp+http://…`, `rtsps+http://…` | the same camera through a WebSocket (subprotocol `rtsp.onvif.org`, `GET /`) or a QuickTime HTTP tunnel, as MediaMTX's `source: rtsp+ws://` and `rtsp+http://` (gortsplib's tunnels, measured against 1.21.3, D134); go2rtc 1.9.15 has neither scheme (its only tunnel is `#transport=ws://`, which oxrtc reads as well) |
| `rtsp://127.0.0.1:<own port>/<name>?<query>` | another stream of this server: becomes `stream:<name>?<query>`, no network hop; its `#timeout=N` is accepted and has no effect |
| `stream:<name>?<query>` | an alias of stream `<name>`, passing what `<query>` asks (`video`, `audio=opus`...): its consumers read that stream's own source, resolved when they subscribe (D14). A stream that would read itself, directly or through other streams, is refused (`400`, `a stream cannot read itself through b -> a`) |
| `ffmpeg:<stream name>#video=h264#width=W#height=H` | transcode of a stream of this server; declares `video/h264`. `#threads=N` (oxrtc only, 1 to 64): x264's thread count when the templates say none, in place of the two oxrtc gives it (D49); the H.264 transcode of an H.265 camera made on demand says one per 1920x1080 of the camera's picture (D57). **The stream's own name** is a transcode of its other sources (M5 F7, D48), as go2rtc reads it: Home Assistant writes every camera as `[<camera's source>, ffmpeg:<camera>#audio=opus#query=log_level=debug]` (refused `400 a stream cannot read itself` before, so Home Assistant could set no camera). The transcode reads the stream through the relay like any stream, and a reader that feeds a transcode (its query says `source=ffmpeg:`) is never given a stream's transcode of itself, so it reads the camera, never itself or another such transcode |
| `ffmpeg:<url>#audio=opus#input=<template>#timeout=N` | transcode of a URL (rtsp, http) with a named input template; declares `audio/opus` |
| `udp://ip:port`, `udp+mpegts://ip:port` | a **listening** MPEG-TS source: an encoder pushes at the port (MediaMTX's `udp+mpegts://`; go2rtc has none: `ffmpeg:udp://`). `?source=`, `?interface=` and the fragments `#source #interface #buffer #timeout #program #probe #format #fps #max_pps`; the first sender of whole transport-stream packets is locked (neither reference does this, D210); `GET /api/streams` reports `transport=udp`, `rtp_packets`, `rtp_lost` (continuity breaks), `rtp_duplicate`, `rtp_dropped`. Pictures after a loss wait for the next keyframe (D168), where MediaMTX passes damaged ones on |
| `http://…`, `https://…` | a webcam serving Motion JPEG (below); `#timeout=N` = stall timeout in seconds (a ceiling, as for `rtsp`: D34), `#interval=MS` = pause between two requests of a camera that serves one picture per request (10 to 60000, default 100), `#insecure` = do not check an `https` camera's certificate, `#fingerprint=sha256:<hex>` = pin it by its SHA-256 digest in place of `#insecure` (D67), `#header=Name: value` = a header sent with every request to the source's own origin, several allowed (at most 8, go2rtc's option, D67: CR, LF and every control character refused, the names the client writes itself refused, the value shown as `***` everywhere, dropped on a redirect to another origin); declares `video/jpeg` |

`exec:`, `echo:`, `expr:` and every scheme not listed are refused with `400`.

### Webcams (`http(s)://`, D19)

`GET` on the URL, then what the response's `Content-Type` says it is:

- `multipart/x-mixed-replace`: the camera's stream, one JPEG per part, for as
  long as the response stays open. The boundary is the declared one (its
  leading dashes optional, as cameras disagree on them), or the first
  `--` line when none is declared. A part with a `Content-Length` is
  delivered when its last byte arrives, one without it when the next
  delimiter does. Junk between parts, parts that are not images and parts
  of 0 bytes are dropped; a part over 8 MiB, headers over 8 KiB or a
  closing delimiter end the run (it is started again with the usual backoff).
  HTTP/1.0 with no length, chunked HTTP/1.1, bare line feeds and the
  sloppy header lines of small cameras are read.
- `image/jpeg`, `application/octet-stream` or no type: one picture per
  request. go2rtc asks again the moment it has the picture (measured on
  1.9.15: dozens of requests in the same millisecond); oxrtc starts a
  request every `#interval` (100 ms by default, so at most ten pictures a
  second), on the connection the camera keeps open or a new one.
- anything else (`text/html`...) is an error naming the type, nothing of
  the body. A body that does not start with `FF D8` is skipped; a source
  that never gives a picture for the stall timeout is restarted.

Credentials come from the URL (`http://user:pass@host/…`, percent-decoded)
and answer a `401` as Basic or Digest (the algorithms of the `http-auth` crate
that retina uses too), at most once per request; they go to the origin the URL
names and to no other (a redirect to another scheme, host or port drops them).
Up to 5 redirects are followed. A TLS connection that ends with no `close_notify` is the end of the data (`eof.rs`), as in Go: the owner's `https` camera answers `HTTP/1.0` and ends a body by closing its socket, and go2rtc 1.9.15 gave a picture with no length from such a server (measured: 9057 bytes) where oxrtc, strict as rustls is, answered `unreachable: error reading a body from connection` forever. A body with a `Content-Length` is still counted. `https` verifies the certificate against the
operating system's trusted roots and the host the URL names. **go2rtc 1.9.15
verifies nothing** (measured: it served a picture from a self-signed local
server), so a camera with a certificate of its own that works there is refused
here (`TLS: invalid peer certificate: UnknownIssuer`) until its source says
`#insecure`, which takes any certificate and logs a warning at each connection.
The track is `video, recvonly, JPEG` in `/api/streams`: no sound, which is
what openIVR's `_has_sound` reads.

**Checked on the owner's three webcams (2026-11-16, one session each, a few
seconds, the binary in openIVR's layout).** `https://wc-heli.chuv.ch/view/`
(`camera_4_src`) answers one `GET` with `HTTP/1.0 200`, `Connection: close`,
`Content-Type: multipart/x-mixed-replace; boundary=myboundary`, then parts with a
`Content-Length` and the Huffman tables of the standard (four `DHT` segments, 418
bytes): an Axis camera, baseline 4:2:0 JPEG of 1024x640, one picture a second
(about 86 KB each). Its certificate is accepted by oxrtc against the operating
system's roots (Windows; the chain is complete, no `#insecure`), so the one `https`
camera needs no change at the switch. The two `http` ones (`camera_5_src`,
`camera_11_src`, `/mjpg/video.mjpg`) are read as `mjpeg` 704x480 and 704x576, `video,
recvonly, JPEG` in the listing. ffprobe of `camera_N_src?video` over RTSP sees all
three as `mjpeg`/`yuvj420p`; it needs 20 s on the one-picture-a-second camera, and
go2rtc 1.9.15 needs the same 20 s on a replay of the bytes captured from it (ffprobe's
own analysis of a 1 fps stream, not the server). On the same replay, the public
stream's H.264 transcode (`ffmpeg:camera_4_src#video=h264#width=1920#height=1080`)
came in 4.2 s through oxrtc and 10.1 s through go2rtc. A source whose last reader has
left keeps its connection for `idle_grace` (5 s, `api.idle_grace_ms`; a transcode of it stops with its last viewer, D36); a camera that counts its
connections (this one answered `503` to a `GET` made about a second after the previous
one was closed; the run ended before the retry, 0.5 s later, could be watched) is asked
again after the backoff, as any failed run is. The pinned shape of
that answer is `the_head_of_a_public_axis_webcam_is_read_as_it_is_sent`.

Read back over RTSP (`rtsp://127.0.0.1:P/camera_N_src?video`: the H.264
transcode, the recorder's re-encode and the analysis all read it so) a
JPEG is sent as RTP/JPEG (RFC 2435, payload type 26, `m=video 0 RTP/AVP 26`, with
`a=framerate:<pictures a second>` once its rate is known, however fast: the mean
of its newest gaps that are no pause, a whole number of pictures a second when
within 2.5 % of one, and none above 120 a second (pictures that arrived together
are the network's, not the camera's rate) (until 2026-11-20 only when it sent ten a second or fewer,
or when its dates sat on a grid: the owner chose to give the encoder a webcam's
rate on every start, D36); go2rtc announces none; an H.264 or H.265 track says
its pace too, whatever it is, once three gaps between its pictures were seen;
and a track whose dates sit on a grid - a camera with a clock of its own that
stamps 25 slots a second, whether it fills each or one in three, or a webcam
of 25 or 30 a second whose pictures come evenly that minute - says the
grid's rate, whatever its codec, as a whole number of pictures a second when
the dates fit one: what FFmpeg's own guess reads of it),
the pictures as they are, but for the Huffman coding. RFC 2435 describes a
picture by a few numbers and leaves the rest to the receiver, which decodes
with the standard Huffman tables of ITU-T T.81 Annex K (Y on the luminance
ones, the chroma on the chrominance ones). A picture coded with tables of its
own (FFmpeg's `-huffman optimal`, libjpeg's `optimize_coding`, a file that
numbers or assigns its tables otherwise) has its scan coded again with the
standard ones, symbol by symbol, the coefficients' raw bits and the restart
markers copied, so the receiver decodes the very picture of the file (FFmpeg's
MD5 of the file and of the RTP read are equal in `tests/jpeg.rs`); the scan
grows by 7 to 16 % on the test pictures, and a picture whose scan does not decode with its own
tables is dropped. What RFC 2435 cannot describe at all is not sent (a gap,
never a corrupt picture; one warning per reader): baseline (not progressive)
with 8-bit samples, three components in the frame's order with Y at 2x1 or 2x2
and the chroma at 1x1 (4:2:2 as libjpeg writes it, 4:2:0), 8-bit quantization
tables, a side of at most 2040 pixels (R42). Bytes after the end of image
(a camera's padding) are not sent. `frame.jpeg` of such a stream returns the
latest picture as it is, whatever it is.

A camera's name is resolved to every address it has and they are tried in
turn, the families alternating, each but the last for a third of the connect
timeout (two seconds at least): an unreachable IPv6 address does not use up
the time of the IPv4 one that works (`TcpStream::connect` on a name waits for
each address as long as the system does; Go's dialer, go2rtc's, falls back
within a fraction of a second).

The `ffmpeg:` templates are go2rtc's, with one difference (D11): the `rtsp`
input template has no `-fflags nobuffer`, which made every transcode wait for
the camera's next keyframe. A file that names its own `rtsp` template keeps it.

The second one (D18, R23b): a source with `#video=` and no `#audio=` that
reads a stream of this server (`ffmpeg:camera_N_src#video=h264...`) reads it
through `rtsp://<relay>/camera_N_src?video&source=ffmpeg:...&queue=live`, so
its reader is cut to a keyframe after the live budget (2 s) where go2rtc's
(and an `#audio=` transcode's here) falls up to 10 s behind. go2rtc ignores
the key. A URL input is read as written, and a `#query=queue=recorder` brings
the old class back.

The third one (W5, D37): an `#audio=` transcode of a G.711 or L16 sound that
oxrtc can read itself - a stream of this server, its loopback RTSP URL, an
`http(s)` URL answering `audio/wav` - starts no FFmpeg. What it produces is
what FFmpeg produced with go2rtc's template: Opus described `opus/48000/2`
(one channel, 64 kbit/s, 20 ms packets, the low-delay application), or G.711
and L16 at the template's rate. The source's other fragments, `#raw=`, an
operator's own audio template, `opus/16000`, an `#input=` that does more than
probe, and an input that turns out to be AAC, Opus or another WAV coding are
FFmpeg's as before. Two visible differences: the transcode reads the stream
as a consumer named `native_audio` (where FFmpeg was an `rtsp` reader with
go2rtc's user agent), and a stream with no sound declines the source (a
`SourceError::Declined`, slow backoff) where FFmpeg's run ended unreachable.
`ffmpeg.native_audio: false` brings FFmpeg back for every source.

## WebRTC

- At most 64 sessions at once (`webrtc.max_sessions`) and 32 for one caller
  address (`webrtc.max_sessions_per_ip`, the HTTP peer of `POST /api/webrtc`);
  beyond either the offer is answered `503`.
- WHEP over `POST /api/webrtc`. The answer is complete (no trickle needed): host
  candidates for every local address plus `webrtc.candidates`, on the single
  UDP port of `webrtc.listen`; ICE-TCP passive candidates (`tcptype passive`)
  at the same addresses on a TCP listener at that port, as go2rtc listens on
  both (a TCP port that cannot be bound is warned about, and only TCP is
  lost); and, from `webrtc.ice_servers`, a server-reflexive candidate per
  `stun:` server and a relayed one per `turn:` server.
- A peer's candidates are read with their extensions in any order (RFC 8839), in an SDP as in a trickle: go2rtc
  writes `ufrag` before `generation`, which oxrtc dropped from an SDP until 2026-12-30 (D243).
- One `MediaStream` per session (W1, D30), as go2rtc and MediaMTX answer:
  every media line of the answer names the same stream in `a=msid:<stream>
  <track>` and in the `msid:` attribute of each `a=ssrc` (the picture's SSRC
  and its RTX SSRC), and `a=msid-semantic: WMS <stream>` lists it alone, so a
  player that takes `event.streams[0]` at every `track` event shows the
  picture. go2rtc's stream id is the constant `go2rtc` (tracks `go2rtc-video`,
  `go2rtc-audio`), MediaMTX's `mediamtx` (`video`, `audio`); oxrtc's is 32 hex
  characters drawn per session, its tracks `<stream>-0`, `<stream>-1`... by
  media line: a client must not expect a fixed name. One stream is also what
  makes a browser hold the picture for the sound, as with the two others:
  about 60 ms on a camera whose sound is regular (L01), about 0.6 s on one
  whose sound stalls (the owner's camera_1: 679 ms held against 57 ms with
  0.1.x's stream per track; go2rtc 822 ms, MediaMTX 972 ms; D30). Since W1b
  a stall's sound beyond `webrtc.max_sound_late_ms` is not sent (the sound is
  otherwise sent as it comes; W1b's pacing is off by default since its
  review): 462 ms on that camera against 896 (go2rtc) and 1540 (MediaMTX)
  in the same minutes (measured with the pacing on); `webrtc.lip_sync: false` adds the `playout-delay`
  header extension (0 to 0) to the picture, which the answer accepts only when
  the offer names it, and the browser no longer holds the picture.
  Since W1c the two tracks' RTCP sender reports date the sound
  `webrtc.sound_lag_ms` (20 ms) after the picture that arrived with it, with
  lip sync on: a client that reads capture times from the sender reports sees
  the picture's 20 ms before its arrival at oxrtc and the sound's at its
  arrival; `0` dates both at their arrival, as before.
  The sound a viewer hears starts at its connection: what the camera sent
  between the answer and the end of ICE and DTLS is not sent late.
- `webrtc.ice_servers` as openIVR writes it (`set_ice_servers`: one entry,
  its relay's `stun:` and `turn:` URLs, a `username` and `credential` that
  rotate; go2rtc is restarted with each new pair, oxrtc is given it with
  `PUT /api/webrtc/ice`, below): `stun:host[:port]`
  and `turn:host[:port][?transport=udp|tcp]` are used (port 3478 by default, the
  name resolved at each allocation); `turns:` (TURN over TLS, one TCP connection, the
  server's certificate checked against the system's roots, P7 R43) is used the
  same way; `stuns:` is logged at startup and not used (a reflexive address
  learned over TCP is not the UDP one a peer reaches); a malformed URL is warned
  about by its position, never printed. A `turn:` URL without a username and
  credential is not used. At most four TURN and four STUN servers (openIVR's
  entry takes two of the four: its UDP URL and its TCP one are two allocations
  and two relayed candidates). `?transport=tcp` is one TCP connection to the
  server per allocation, the relayed side still UDP (D21): the messages follow
  one another with no length in front (RFC 8656 section 3.1, not RFC 4571's
  prefix), a request is sent once, ChannelData is padded to four bytes, and a
  connection that fails, closes or speaks something else ends the allocation,
  made again on a new connection after the same backoff as over UDP; a relayed
  message beyond 16 KiB is dropped, as a UDP datagram that long would be, and
  does not end the allocation. The TURN
  allocation is made at startup and kept; an offer answered in the first 2 s
  after startup waits for it, until then at most. A relayed or reflexive candidate makes the session full ICE
  instead of ICE-lite. Neither the user name nor the credential is ever
  printed.
- **`PUT /api/webrtc/ice`** (oxrtc only, D22) replaces `webrtc.ice_servers`
  while the server runs. A STUN or TURN server that is already in use with
  the same credential is left alone (the same call twice changes nothing). A
  TURN server with another credential gets a new allocation, on a socket or
  connection of its own, beside the old one: the old one keeps being offered
  until the new holds, then is **retired**: no session made from then on is
  offered its relayed address, and the sessions that were keep it, their media
  flowing through it, until none of them is left (the allocation is then
  released at the server, at least 60 s after it was retired:
  `WebRtcConfig::ice_retire_grace`, not a configuration key). A credential the server refuses never holds: the old
  allocation stays the one offered (also when the same refused credential is
  sent again), and the refused one is tried again as any allocation is. A server that is no longer listed is retired at once; one
  added is allocated at once. At most eight retired allocations are kept; past
  them the oldest ends with its sessions (a rotation every few minutes never
  reaches that). An old allocation that fails (its credential expired and its
  refresh was refused) is not made again with that credential: the sessions
  that had it lose the relayed path, as they would have lost everything at a
  restart. The configuration file is not written: the next start reads what
  the file says, which openIVR rewrites at each rotation, as before.
- The offer's codecs choose the source: a browser offering H.265 gets the
  camera's own stream; one offering only H.264 gets the transcode. Audio: Opus
  (PCMA/PCMU when offered and the source has them).
- A Motion JPEG, MPEG-4 Part 2 or MPEG-2 camera to a browser (WebRTC, MSE,
  `stream.mp4`, `stream.ts`, HLS) gets the same transcode (D253). go2rtc
  1.9.15 answers such a WebRTC offer with the video line `a=inactive` and
  refuses `stream.mp4` with a 5XX; MediaMTX 1.21.3 logs `skipping track 1
  (M-JPEG)` and sends no picture. `ffmpeg.video_fallback: false` restores
  their answer, and `stream.mjpeg` still serves a Motion JPEG camera as it is.
- An H.265 camera to a browser that offers no H.265 (Edge 158 on this PC,
  Firefox, Chrome without a GPU decoder; Home Assistant's own player in them)
  gets the camera's H.264 transcode made on demand when the stream has no
  H.264 source of its own (D57, `ffmpeg.video_fallback`, on by default): one
  FFmpeg (go2rtc's `h264` template) per camera, shared by every such viewer,
  stopped after `api.transcode_idle_grace_ms` once the last has gone, its
  sound the camera's own as without it. Measured in headless Edge 158 on a
  720p25 H.265 Main camera with AAC (H265T report): 1280x720 H.264 decoded at
  25 pictures a second with no loss and no freeze; first picture from the
  page's load 2.7 s cold (median of 7 runs, 1.5 to 4.2 s; the same page on an
  H.264 camera of the same clip set 2.2 s), 2.4 s for a viewer joining a
  running transcode; the encoder 15 % of a core and 56 MiB for one viewer, 18 %
  and 57 MiB for two (one process). go2rtc 1.9.15 answers such an offer with
  the picture `inactive` (the sound alone, or nothing when the camera's sound
  is AAC: its page closes the connection); MediaMTX 1.21.3 refuses it `400`
  (`codecs not supported by client`, the AAC track skipped). With the key
  `false`, oxrtc answers as before: the sound alone, or `400 streams: codecs
  not matched: video:H265 => video:H264` when there is none.
- An offer that shares no codec with the stream is refused `400` (on
  `/api/ws`, `{"type":"error","value":"webrtc/offer: ..."}`) with go2rtc's
  words, which name the stream's codecs, then the offer's: `streams: codecs
  not matched: video:H264, audio:OPUS => video:VP8, audio:OPUS` (D43). An
  offer whose video lists no codec oxrtc sends (VP8, VP9 or AV1 alone) is
  refused so when the stream has a picture, even if its sound could be sent:
  go2rtc 1.9.15 refuses it `500 unable to populate media section, RTPSender
  created with no codecs` and MediaMTX 1.21.3 `400 codecs not supported by
  client`; oxrtc before answered the sound alone, which aiortc refused. To a
  stream with no picture the same offer gets the sound, its video line
  answered on the offer's own codec with nothing sent on it, as MediaMTX
  answers (go2rtc refuses it).
- H.265 (W7): the camera's own picture goes to a browser one of whose H.265
  payload types takes the camera's profile, tier and level (RFC 7798
  `profile-id` equal to the SPS's or one its compatibility flags name - a
  Main camera plays on a Main 10 type, whatever its flags say, as H.265
  A.3.3 has every Main 10 decoder decode Main -, `tier-flag` no higher, `level-id` at
  least its `general_level_idc`; no `fmtp` means Main, Main tier and no
  level ceiling, an absent `level-id` no ceiling, D41 as amended 2026-11-23),
  and no
  transcoder starts for it. Otherwise (a level above the offer's, a Main 10
  camera to a Main-only offer, the High tier) it gets the stream's next
  source without H.265, openIVR's H.264 transcode; a stream with no such
  source gets its H.264 transcode made on demand (D57); with
  `ffmpeg.video_fallback: false` it still sends the camera's H.265, answered
  on the offer's first H.265 payload type (whatever the camera's profile: a
  Main 10 camera to a Main-only offer got an answer with no video at all
  until the W7 review).
  The answer names the camera's own
  profile, tier and level on the offer's payload type of that profile
  (`a=fmtp:49 profile-id=1;tier-flag=0;level-id=150` for the owner's XM
  cameras, `profile-id=2` on the Main 10 type for a Main 10 camera), where it
  said Main, level 6.0 whatever the camera. What the browsers of the owner's
  PC (RTX 4080) offer, measured 2026-11-22: Chrome 157, headed and headless
  and with no flag, offers `level-id=180;profile-id=1;tier-flag=0;tx-mode=SRST`
  and the same with `profile-id=2`, and plays the camera's H.265 (720p from
  libx265, and the owner's XM camera at 2304x1296) with no FFmpeg started;
  Edge 157, headed or headless, offers no H.265 for WebRTC (its viewers, and
  bench/'s, get the transcode), and forced to with
  `--enable-features=WebRtcAllowH265Receive` its page crashed during the
  session. go2rtc 1.9.15 answers every H.264 and H.265 payload type it has,
  sends the H.265, and starts the transcode beside it; MediaMTX 1.21.3 copies
  the offer's `fmtp` and checks no level: both send a camera labelled level
  6.2 to Chrome's level 6.0, which decodes it (a 720p picture), where oxrtc
  sends the transcode as RFC 7798 reads the receiver's `level-id`. Safari 18
  is not checked (no Mac here). D41.
- A session no packet of its viewer ever reached ends `reason="no packet from
  the viewer reached this server"` (one that was reached and never connected,
  `ice never connected`) where it said `ice disconnected` or `idle timeout`,
  and the server warns at most once a minute that a firewall or the answer's
  candidates are the cause (`webrtc.listen`, `webrtc.candidates`; on Windows,
  a firewall rule for the oxrtc binary's own path, which go2rtc's rule does
  not cover).
- IPv6 candidates: openIVR strips them from both offer and answer; emit IPv4
  first.
- RTP time is the hub's timeline, as for RTSP: a source's restart moves a
  viewer's clock by the time the source was away, picture and sound alike.
- A viewer's keyframe request (PLI, FIR) is answered from the cached group of
  pictures, at most once a second per session, the frames re-stamped after
  the last ones sent (ARCHITECTURE "Keyframe requests"); go2rtc and MediaMTX
  have no answer to it for an RTSP camera, whose next keyframe the viewer
  waits for. Since W3 (D35) oxrtc too leaves the request to the camera when
  its next keyframe is due within 1 s, or when the viewer asks again within
  2 s of a replay, and then sends no picture until that keyframe (what it
  would send cannot be decoded). A
  session that connects more than 2 s after its offer resumes from the same
  cache rather than at the camera's next keyframe.

### WHEP as a client: `whep://`, `wheps://`, `webrtc:http(s)://` (F29 WH2, D174)

Measured on MediaMTX 1.21.3 and go2rtc 1.9.15 on 2026-12-22 (a real hub, the
real engine, an FFmpeg camera, 60 pictures decoded by FFmpeg with `-xerror`;
`crates/webrtc/tests/pull_whep.rs`):

| What | MediaMTX 1.21.3 | go2rtc 1.9.15 | oxrtc |
|---|---|---|---|
| `OPTIONS` before the offer | yes; `204`, `Access-Control-Allow-Methods` with `PATCH`, `Link: rel="ice-server"` for `webrtcICEServers2` | answers `204` and nothing else | asked first, a failure tolerated; both of the others read |
| the answer | `201` and `application/sdp`, both checked | any answer | `201` and `application/sdp`; a `200`, or no type with an SDP body, is taken too (go2rtc's server answers that way) |
| the `Location` | followed, wherever it points | none | followed only on the authority that answered, no credential in it |
| trickle `PATCH` | with the `ETag`; an answer without one fails | none | with the `ETag`; none given, no trickle; 64 at most; `405` and `501` end it |
| `DELETE` of the session | on close, bounded | none; lives with the peer connection | on close and when the run fails after the `POST` |
| credentials | bearer only (`whepBearerToken`) | the address's user and password | bearer (`#token`), Basic from the address, any `#header=` |
| redirects | Go's, ten, anywhere | Go's, ten, anywhere | three, on the host written; `#redirect=any` leaves it without the credentials, which the session resource of that host does not get either |
| the certificate | verified; `sourceFingerprint` pins | verified | verified; `#fingerprint=` pins; `#insecure` skips |

oxrtc is the same or stricter where the others follow a server's word
(`Location`, redirects) and the same or looser where they refuse an answer that
is plainly an SDP.

### Creality and Milestone XProtect as sources: `#format=creality`, `#format=milestone` (F29 WH3, D214)

| What | MediaMTX 1.21.3 | go2rtc 1.9.15 | oxrtc |
|---|---|---|---|
| Creality printer (`#format=creality`) | not read: an `http://` source is an HLS source | base64 JSON offer, `plain/text`, answer repaired by dropping the first codec and every `x-google` line | the same envelope; the answer also read as JSON or bare SDP, padded or not; repaired in the first media section only and counted; never empties an `m=` line, and keeps the first codec when only its `rtx`, `red` or FEC formats follow it; no media section is an error where go2rtc panics |
| Milestone XProtect (`#format=milestone`) | not read: `invalid source` | login, session, answer by `PATCH`; the token is used once | the same; `httpx://` taken as go2rtc's client takes it; the certificate is verified for `https://` (`#insecure` or `#fingerprint=`); no `#redirect=any`; the token is renewed and given to the session (tried again after a quarter of its life, at most 30 s, when the gateway did not take it), a `401` is one new login, candidates are exchanged through `/IceCandidates`, the session is `DELETE`d on close |
| playback | - | `#playbackTime`, `#skipGaps`, `#speed` (any number) | the same fields; `#playbackTime` must be ISO 8601 with a zone, `#speed` above 0 and at most 32 (the sample's bound), both need a `#playbackTime` |
| credentials | - | `#username`, `#password` | the same, percent-decoded; the user and password in the address, `#token` and an `Authorization` `#header` are refused (the dialect logs in itself) |
| the camera and device fields | - | `cameraId` | `cameraId` and `deviceId` (Milestone's current sample) together |

**What was proven, and what was not.** No Creality printer and no XProtect VMS were on the PC that wrote this: both
endpoints are written from go2rtc's clients and from Milestone's own sample (`mipsdk-samples-protocol/WebRTC_JavaScript`,
`rest.js` and `tokenCommunication.js`), with a real WebRTC peer behind each envelope (a translator in front of go2rtc's
WHEP server with the printer's quirk injected into its answer; a str0m camera that offers and sends a real FFmpeg clip),
and go2rtc's own client dialed each fake first, as the oracle that the fake speaks the dialect. What a real printer's
firmware or a real VMS does beyond that (an XProtect that wants the `videoos-commands` data channel, a `PUT` where this
sends the `PATCH` go2rtc and the sample's code send, a `DELETE` it refuses) is not known and is listed in the
ROADMAP's WH3 line.

### go2rtc's WebSocket as a client: `webrtc:ws(s)://host/api/ws?src=` (F29 WS2, D197)

Measured on go2rtc 1.9.15 on 2026-12-23 (a real hub, the real engine, an FFmpeg camera through MediaMTX's RTSP, 60 pictures decoded by
FFmpeg with `-xerror`; `crates/webrtc/tests/pull_ws.rs`) and on oxrtc's own `/api/ws` (`apps/oxrtc/tests/pull_ws.rs`). MediaMTX 1.21.3 has no
WebSocket source.

| What | go2rtc 1.9.15 | oxrtc |
|---|---|---|
| the offer | `webrtc/offer`, the SDP as the value | the same; `webrtc` with `ice_servers` only when `#ice_servers=` is written |
| the answer | `webrtc/answer`, or `webrtc` (`{type, sdp}`) to a V2 offer | both read, awaited 10 s |
| trickle | `webrtc/candidate` both ways, no end marker | the same, 64 each way |
| credentials | Basic from the address | the same, and a bearer from `#token`, `#header=` |
| a stream it does not have | `error`: `webrtc/offer: stream not found` | `declined: webrtc/offer: stream not found` |
| a wrong or missing password | the upgrade is refused (`401`) | `authentication refused` |
| the listing of the consumer | `ws+udp` | the source lists `ws+udp` |
| the socket after the connection | closed by the client | closed by the client; also on stop, on `error`, on a missing answer |

### Amazon Kinesis Video Streams as a viewer: `webrtc:wss://...#format=kinesis#client_id=` (F29 WS3, D222)

**Not tested on AWS**: no AWS account was used. Proven against a stand-in channel written from the service's developer guide and from what
go2rtc's own client sends and reads (`crates/webrtc/tests/common/kinesis_master.rs`: a WebSocket server whose master is MediaMTX 1.21.3 fed
by an FFmpeg camera), against which go2rtc 1.9.15's own Kinesis client plays too (the oracle), and with scripted frames that break the
exchange the ways the service is known to. The owner may run it once on his own channel. MediaMTX 1.21.3 has no Kinesis or WebSocket source.

| What | go2rtc 1.9.15 (`internal/webrtc/kinesis.go`, run 2026-12-27) | oxrtc |
|---|---|---|
| the address | `webrtc:wss://...amazonaws.com/?X-Amz-...#format=kinesis#client_id=...#ice_servers=[...]` | the same; `#client_id` may be left out when the signed URL carries `X-Amz-ClientId`; with neither the source is refused naming `#client_id` (go2rtc sends an empty `recipientClientId`) |
| the offer | `SDP_OFFER`, `recipientClientId`, `messagePayload` the base64 of `{type: offer, sdp}`; video and audio receive-only | the same bytes; the media lines as `#media=` and `#codecs=` allow |
| candidates | `ICE_CANDIDATE`, the payload pion's `ToJSON` (`candidate`, `sdpMid`, `sdpMLineIndex`, `usernameFragment`), held until the offer is sent | the same fields, `sdpMid` and `usernameFragment` taken from the offer's first section; none before the offer; 64 at most |
| the answer and the master's candidates | read as they come; a candidate before the answer is added to a connection with no remote description and fails the session | read as they come; a candidate before the answer is held and handed over after it |
| a message cut short | `ReadJSON` returns `ErrUnexpectedEOF` and the loop goes on; any other undecodable payload ends the session | any frame or payload that is not what its type names is skipped (also a payload that is not base64), the wait for the answer decides |
| a message type nobody knows | ignored | ignored (`GO_AWAY`, `RECONNECT_ICE_SERVER`); a `STATUS_RESPONSE` that is not 200 is kept and quoted if no answer comes |
| the ICE servers | `#ice_servers` (JSON), errors only warned | the same JSON, strict: at most 8, 4 URLs each, `turns:` over TLS accepted, a malformed list refuses the source; none by default |
| the socket | closed when the connection is up | stays 5 s more |
| an expired URL | the upgrade fails, the error is the dialer's, with the URL | `authentication refused`, never the URL; the log says a signed URL expires |
| the signed URL in logs and listings | printed (`prod.URL = rawURL`) | `X-Amz-Signature`, `X-Amz-Credential` and `X-Amz-Security-Token` are redacted everywhere |
| the source's length | any | a `webrtc:` source holds 16 KiB (other schemes 4096 bytes): a signed URL with a session token and the service's TURN servers passes 4096; `#client_id` holds Amazon's 256 characters |
| `format_name` in the listing | `webrtc/kinesis` | `webrtc` (not yet named per dialect) |

### A page's microphone (M6 F12B1, D68)

A page that sends its microphone (go2rtc's `video+audio+microphone` option, the
WebRTC Camera card's `media: video,audio,microphone`) adds an audio line it only
sends on beside the lines it receives. Over `POST /api/webrtc` and `/api/ws`
alike (one function, D43):

| What the offer has | go2rtc 1.9.15 (measured) | oxrtc |
|---|---|---|
| a microphone line, the stream has a speaker that takes G.711 | `a=recvonly`, the speaker's codec alone (`PCMA/8000`) | the same: `a=recvonly`, that codec alone, the sound passed through untouched |
| a microphone line of Opus, a speaker that takes only another format | "codecs not matched" (the browser must send the speaker's own) | `a=recvonly` with Opus, turned into the speaker's format by the hub's adapter (F12A2); with no adapter, refused with the reason |
| a microphone line, the stream has **no** speaker | `a=recvonly` with the viewer's codecs, the sound dropped silently | port 0 (refused) and the reason: `no speaker: ...` (the log, `MicOutcome::Refused`, the `talk` message in F12B2) |
| a microphone line, `webrtc.allow_microphone: false` | not a go2rtc setting | port 0 and `microphones are switched off (webrtc.allow_microphone)` |
| a microphone line, `api.allow_talk: false` (F12B2, D208) | not a go2rtc setting | port 0 and `talking is switched off (api.allow_talk)`; the key is read at every offer |
| a fourth page of an address with `talk.max_per_ip` pages already talking (F12B2) | no bound: one line per camera, the newest replaces | the line is answered and the page told `unavailable: too many microphones from your address (talk.max_per_ip 2)` at its first sound; its sound is dropped |
| what the page is told over `/api/ws` | nothing: its player has no message for it | `{"type":"talk","value":{"state":...}}` (API.md); go2rtc's player and Home Assistant's card ignore an unknown type (go2rtc 1.9.15 `www/video-rtc.js` `onmessage` finds the type in its own table and does nothing otherwise) |
| a second line that only sends, or a camera's picture | not measured | port 0, out of the `BUNDLE` group; the first microphone is taken |
| a microphone alone, no line to receive | not measured | answered with the microphone alone when it can talk, refused whole (`streams: <reason>`) when it cannot |
| an audio line that sends and receives | not measured | the viewer's own line; it carries the microphone when no line only sends |

The microphone's line in the answer names no stream: the session's one
`MediaStream` holds the viewer's picture and sound (W1). Offers read: Edge 158
as go2rtc's page makes it (kept as `crates/webrtc/tests/data/edge-mic-offer.sdp`),
and offers shaped as Firefox (Opus as 109, G.722, telephone-event) and Safari
(ISAC, comfort noise) write them; only Edge's behaviour is proven on a real
browser (F12B3 adds the page's own proof), Firefox and Safari by the offers
alone. The sound reaches the speaker at the first packet (a page that only
opens its microphone holds no speaker) and the speaker is let go within a
second of the session's end.

## WebSocket API (`GET /api/ws?src=<stream>`, D39, D40)

go2rtc's WebSocket API (its `internal/api/ws/README.md`), the signalling Home
Assistant's go2rtc integration, the WebRTC Camera component, Frigate's cards
and go2rtc's own player use. WebRTC (M5 F2), MSE (M5 F3) and MJPEG (M5 F5);
`hls` is served (F6, D47); `mp4` comes with F4's socket part. Measured against go2rtc 1.9.15 and checked
with go2rtc's player in headless Edge (WebRTC and `mode=mse`) and Home
Assistant's client library (`go2rtc-client` 0.4.0).

The upgrade is authenticated as every route (`Authorization: Basic` or
`Bearer` on the handshake, loopback included); a credential in the query is
not one. A handshake with an `Origin` that is not the server's is `403` (`api.origin`,
below). Messages are JSON text frames `{"type": ..., "value": ...}`:

| Client sends | Server answers | Notes |
|---|---|---|
| `{"type":"webrtc/offer","value":"<SDP>"}` | `{"type":"webrtc/answer","value":"<SDP>"}`, then one `{"type":"webrtc/candidate","value":"candidate:..."}` per candidate of the answer | go2rtc's player. The answer is complete, as WHEP's is; go2rtc's carries no candidate and sends them as messages only |
| `{"type":"webrtc","value":{"type":"offer","sdp":"<SDP>","ice_servers":[...]}}` | `{"type":"webrtc","value":{"type":"answer","sdp":"<SDP>"}}`, then the candidates as above | Home Assistant's library. `ice_servers` is not used: the server's own are (`webrtc.ice_servers`) |
| `{"type":"webrtc/candidate","value":"candidate:..."}` | nothing | before or after the answer (held until it, 64 at most); `a=` before the line is taken (a line still starting `a=` after it, `a=a=...`, is ignored: go2rtc's ICE parser refuses it); only the first line is read; an empty value ends the candidates and asks nothing |
| `GET /api/ws?src=<stream>&start=next` (**oxrtc only**) | an `mse` of that socket starts at the next keyframe instead of the cached one (D42 as amended); `start=cache` or none: the cached one; another value `400` before the upgrade | a page or card of its own (go2rtc's player opens `api/ws?src=` alone) |
| `{"type":"mse","value":"<codecs>"}` | `{"type":"mse","value":"video/mp4; codecs=\"avc1.42c01f,flac\""}`, then binary frames: the init segment, then one fragment per frame from a keyframe | go2rtc's player in `mse` mode (and the WebRTC Camera card). See "MSE" below |
| `{"type":"mjpeg"}` | `{"type":"mjpeg"}`, then one JPEG per binary frame | go2rtc's player in `mjpeg` mode, which shows each as the `<video>`'s poster. See "Motion JPEG" below |
| `{"type":"hls","value":"<codecs>"}` | `{"type":"hls","value":"<master playlist>"}`: go2rtc's master playlist of a new fMP4 session in the list's codecs (read as `mse`'s, the H.265 rule with them, D44), its media playlist at `hls/playlist.m3u8?id=`, which go2rtc's player rewrites to the server's `/api/hls/` and plays from a `data:` URL (F6, D47); an error before it (`hls: stream not found`, `hls: codecs not matched`) moves the player on to its next mode | as go2rtc (its handler answers the same master playlist) |
| `{"type":"mp4","value":"<codecs>"}` | `{"type":"mse","value":"video/mp4; codecs=\"avc1.42c01f\""}` (go2rtc answers an `mp4` with an `mse` message too), then one binary frame per keyframe of the picture, each a whole MP4 file: the init segment and that keyframe's one-sample fragment | go2rtc's player in `mp4` mode, which sets each file as a hidden `<video>`'s `data:` URL and shows its first picture as the poster. The picture alone (the list's video codecs; none or not a string: H.264 or H.265, go2rtc's default); `mp4: stream not found`, `mp4: codecs not matched` before the answer; counted with the offers, one stream a socket; `start=next` as for `mse` (D42 as amended, M5 D2). go2rtc 1.9.15's own page cannot ask it in Edge or Chrome: its `onmp4` calls `canPlayType` unbound (`Illegal invocation`, measured on its embedded `video-rtc.js` and the refs clone), on either server |
| any other type | nothing | as go2rtc |
| `GET /api/ws?dst=<stream>`, then `webrtc/offer` or `webrtc` (D173) | the same answers and candidate messages, the offer handed to the publisher backend: a publisher's (go2rtc's `asyncHandler`: the role is the query's, `src` read first, `dst` an existing stream, whatever directions the offer's lines have) | the browser as a camera (go2rtc's `webrtc.html?dst=`). Measured on go2rtc 1.9.15: an unknown `dst` `webrtc/offer: stream not found`, a garbage offer `webrtc/offer: sdp: syntax error at pos 1: "a"` (oxrtc: `bad offer: ...`), an offer with no `ice-ufrag` `webrtc/offer: SetRemoteDescription called with no ice-ufrag`, the socket open after each; `mse` on a `dst` socket `mse: stream not found` (the same). A caller's `ice_servers` are read and **not used** (go2rtc builds its peer connection with them). The session outlives the socket. The offer is answered by the WebRTC ingest and the stream takes what the caller sends (D252) |
| text that is not a message / a binary frame | close `1007` / `1003` | go2rtc closes with no close frame. The frame is read whole as JSON: a lone surrogate escape (`\ud800`) anywhere in it, even in a field no handler reads, makes it not a message (go2rtc reads it as U+FFFD; no client of go2rtc's writes one). Only an object is a message (`["mp4",""]` is not one), as for go2rtc. A key given twice is read at its last value, as go2rtc reads it |

A failed offer is `{"type":"error","value":"<type>: <reason>"}`, `<type>`
being the offer's (`webrtc/offer` or `webrtc`), the reason redacted:
`stream not found` (an unknown or absent `src`, go2rtc's words), `streams:
codecs not matched: <the stream's codecs> => <the offer's>` (D43),
`streams: <reason>` (a source that cannot open), `too many
sessions`, `bad offer: <reason>`, `an offer is already being answered`, `too
many offers on one socket`; and `webrtc/candidate: too many candidates
before the answer` or `webrtc/candidate: the candidate is too long` (over
1 KiB). The socket stays open.

- The session is the one `POST /api/webrtc` makes (its bounds:
  `webrtc.max_sessions`, `webrtc.max_sessions_per_ip`, the socket's peer
  being the caller), and it **outlives its socket**, as go2rtc's does: go2rtc's
  player closes the socket once the picture plays. A socket closed before its
  answer ends the session it asked for at once (go2rtc lists it 30 s).
- 128 sockets at once and 64 per address (`503` beyond); 64 KiB per message;
  50 messages a second, pings and pongs counted (one more: close `1008`); a
  candidate line of 1 KiB at most; one offer answered at a time,
  4 sessions in a socket's life; a ping every 20 s, and a socket silent for
  60 s (no pong) is closed `1000`; a message not written within 5 s ends the
  socket; the server's stop closes every socket `1001`. go2rtc has none of
  these: it pings nothing and a silent socket stays open (measured 130 s).
- `api.origin` (go2rtc's key): absent or empty, a page of the request's own
  `Host`, and when that `Host` names no port (a reverse proxy passing its
  host name on) a page of that host on any port, as go2rtc 1.9.15 (measured:
  `Host: 127.0.0.1:43384` with `Origin: http://127.0.0.1:9999` is `403`,
  `Host: 127.0.0.1` with it `101`); `"*"`, any page; an origin or a list of
  origins (D59, below), those pages besides the server's own; any other
  value, a page of exactly the request's `Host`. A handshake with no `Origin` (a program,
  Home Assistant's library) is always taken. The rule is go2rtc's and stays
  (D39, confirmed by the owner 2026-11-23). A refused page gets `403` with
  the cause and the ways out in its body (the browser's network panel shows
  it; a page's `WebSocket` object sees only a failed connection), and the
  log says the same at `warn`, once per interval:

      origin not allowed: a page of http://nvr.lan:8000 may not open a websocket of host 127.0.0.1:1984 (api.origin); a reverse proxy passes the browser's Host header on (nginx: proxy_set_header Host $http_host; Caddy does by default), or api.origin lists the page's origin ("*": every page)

  go2rtc 1.9.15 answers `403 Forbidden` and logs `websocket: request
  origin not allowed by Upgrader.CheckOrigin` with the host and origin
  at `ERR`, for every refusal. Behind a reverse proxy, the proxy passes the browser's
  `Host` (and the WebSocket upgrade) on:

      # nginx: the default Host is the upstream's ($proxy_host), which a page of the proxy's name is refused against
      location /oxrtc/ {
          proxy_pass http://127.0.0.1:1984/;
          proxy_http_version 1.1;
          proxy_set_header Host $http_host;
          proxy_set_header Upgrade $http_upgrade;
          proxy_set_header Connection "upgrade";
          proxy_read_timeout 120s;   # oxrtc pings every 20 s; nginx's 60 s default holds
      }

      # Caddy 2: reverse_proxy passes Host and the upgrade on by default
      nvr.example {
          handle_path /oxrtc/* {
              reverse_proxy 127.0.0.1:1984
          }
      }

  A proxy that cannot pass `Host` on (aiohttp's client, a CDN) sets
  `api.origin: "*"` instead, the credential then being the only guard (as
  for a program). An `Origin` is never rewritten by either proxy.
- **The same rule holds for every request that may change the server** (any
  method but `GET`, `HEAD`, `OPTIONS`; F7 review, D48): a page of another
  site posting a form to `/api/restart`, `/api/exit` or `/api/config` is a
  request the browser sends without asking, with the Basic credential it
  keeps for the server (measured in headless Edge 158: a page of
  `http://localhost:<port>` restarted oxrtc `74c200b` that way, the browser
  having opened the server's own page once). Such a request is refused `403`
  with `origin not allowed: a page of <origin> may not change the server of
  host <host> (api.origin); ...`, logged at `warn` once per interval with the
  websocket's refusals; and a `GET` whose `Sec-Fetch-Site` is `cross-site` or
  `same-site` (an `<img>` of another page) never sets a stream from its `src`
  (go2rtc's `GetOrPatch`, above). A request with neither `Origin` nor
  `Sec-Fetch-Site` (openIVR, Home Assistant, Frigate, curl) is taken as
  before; `api.origin: "*"` lets every page in, a list of origins the pages
  it names. go2rtc 1.9.15 checks the
  origin of `/api/ws` alone: its `POST` routes take such a page's form. The
  refusal stays (the owner, 2026-11-24, D48 amended).
- **A dashboard on another port** (a page of `http://nvr.lan:8123` talking to
  oxrtc at `http://nvr.lan:1984`, or of another host) is another origin: its
  page may show what it does not read from script (an `<img>` of `frame.jpeg`
  of a stream that exists, a `<video>` of `stream.mp4`; HLS segments carry
  `Access-Control-Allow-Origin: *` always) but reads no answer of the API from
  script (no CORS header), neither opens `/api/ws` nor changes anything
  (`PUT`/`PATCH`/`POST`/`DELETE`, a stream set by a `GET`'s `src`, which a
  page of another port of the same host sends as `Sec-Fetch-Site: same-site`).
  It must set one of:

      api:
        origin: "*"     # every page may open /api/ws, read the API and change the server; the credential is then the only guard

  With `origin: "*"` every answer carries go2rtc's
  `Access-Control-Allow-Origin: *`, `Access-Control-Allow-Methods` and
  `Access-Control-Allow-Headers: Authorization, Content-Type` (D54), a `401`
  too, and a CORS preflight (`OPTIONS` with `Access-Control-Request-Method`)
  is answered `204` with them and a `Max-Age`, without a credential and with
  nothing run - go2rtc 1.9.15 sets the same three headers inside its
  authentication, so its preflight is a `401` once a credential is set
  (measured). The Advanced Camera Card's `go2rtc` provider (v8.2.0) reads
  `GET /api/streams?src=<stream>&video=all&audio=all` from the dashboard's
  page: without the headers Edge blocked it (`blocked by CORS policy`, CLIENTS
  report), with them it reads it, as from go2rtc. A WHEP reader on a page of
  another origin also reads the answer's `Location`, `Accept-Patch` and
  `ETag` (`Access-Control-Expose-Headers`) and may send `If-Match` with its
  trickle `PATCH`, as MediaMTX 1.21.3 allows (D55): without them such a page
  read a null `Location` and could neither trickle nor end its session
  (go2rtc 1.9.15 exposes nothing and names no session). `/api/config` alone
  carries no header and its preflight is left to the route (D56): go2rtc
  1.9.15 under `origin: "*"` hands its whole file, credentials included, to
  any page (measured), so that without a credential any site the operator
  visits read a camera's password; no client of another origin reads it.

  or name the dashboard's origin, as MediaMTX's `apiAllowOrigins` (D59):

      api:
        origin: [http://nvr.lan:8123, "https://*.example.org"]   # these pages too; every other site still refused

  A page of a listed origin gets what `"*"` gives every page, its own origin
  echoed (`Access-Control-Allow-Origin: http://nvr.lan:8123`), every answer
  saying `Vary: Origin`; a page of another origin gets nothing; `*.` before a
  host names it and every name under it, a port left out is the scheme's
  default, as MediaMTX 1.21.3 reads its list; a host of `*` alone (`http://*:8123`)
  is any host, and a `*` within a name (`http://192.168.1.*:8123`,
  `http://cam*.lan`) stands for any characters of that name, where MediaMTX's
  also crosses dots (measured: its `192.168.1.*` echoes
  `http://192.168.1.evil.com:8123`, its `cam*.lan` `http://cam.evil.lan`; oxrtc
  refuses both); a host name with `_` (`http://home_assistant:8123`, a
  container's name, which Edge 158 sends as it is) is taken, as MediaMTX takes
  it (measured: its list echoes the
  listed origin with `Vary: Origin` and gives no header to another; it lets a
  listed page `POST`, but has no go2rtc API or WebSocket to open). go2rtc
  1.9.15 drops a list with a load warning (`cannot unmarshal !!seq into
  string`), and reads a single origin as "exactly the request's `Host`", so
  the page it names is refused `403` on `/api/ws` (measured); oxrtc lists
  that origin. Each origin is checked when the file is read (32 at most).
  Or serve the dashboard and oxrtc under one origin through a reverse proxy
  that passes the browser's `Host` on (the nginx and Caddy lines above). Any
  other value of `api.origin` (text that names no origin) is go2rtc's
  "same host and port" and does not let another port in.
- **A page of another site framing the web interface** (a Home Assistant
  Webpage card, a dashboard's `<iframe>` of `stream.html`): refused unless
  `api.frame_ancestors` lists that site (D59):

      api:
        frame_ancestors: [http://ha.lan:8123]   # "*": any site, as go2rtc and MediaMTX allow always

  A site is named as a Content-Security-Policy names it: `*.` before a host or
  `*` alone, no `_`, no IPv6 address. Headless Edge 158 ignores a
  `frame-ancestors` source of `http://cam*.lan` or `http://home_assistant:<port>`
  and blocks the frame (measured, ORIGINS review), so such an entry is refused
  when the file is read rather than failing in the browser.

  go2rtc 1.9.15 and MediaMTX 1.21.3 send neither `frame-ancestors` nor
  `X-Frame-Options`: any site frames their pages, and an operator cannot
  narrow it. In headless Edge 158 on the release build, `stream.html` framed
  by a listed page (the same host on another port, and another site) plays
  WebRTC at 1280x720 within 1.6 s; framed by a page not listed, or by any page
  against the default, the browser blocks it (`violates the following Content
  Security Policy directive: "frame-ancestors 'self'"`). The login page's
  session cookie is `SameSite=Strict`: in a frame of another site (another
  domain; another port of the same host is the same site, and its frame logs
  in and plays) the browser stores and sends no session, and the login page
  says so; such a frame plays where the browser holds a Basic credential or
  the server needs none. A dashboard whose own
  server talks to oxrtc (Home Assistant's integration, openIVR's backend) sends
  no `Origin` and needs nothing.

### MSE (`{"type":"mse"}`, M5 F3, D40)

The value is the codec list the browser's `MediaSource.isTypeSupported` took
(go2rtc's player: `avc1.640029,avc1.64002A,avc1.640033,hvc1.1.6.L153.B0,mp4a.40.2,mp4a.40.5,flac,opus`
filtered). Each name is read by its family for the sources it picks; an
H.265 entry's profile, tier and level (ISO/IEC 14496-15 annex E,
`hvc1.1.6.L153.B0` is Main at level 5.1) then say whether the camera's own
H.265 goes to the reader, by WebRTC's rule (D44): the camera's H.265 when an
entry takes its profile, tier and level, else the stream's next source
without H.265 (openIVR's H.264 transcode, which does not start for a reader
that takes the camera); with no such source, the stream's H.264 transcode
made on demand (D57), which a list with no H.265 at all (Firefox's) gets too
of a camera whose only picture is H.265; with `ffmpeg.video_fallback: false`,
the camera's H.265 anyway, and the picture-less answer before. An
entry that is no annex E string, or the family alone, names no limit; an
entry without a level, no level ceiling. With go2rtc's player (whose list is
fixed) a Main 10 camera, or one above level 5.1, gets the transcode; go2rtc
1.9.15 sends it its H.265. The owner's cameras (Main, 5.0) get their H.265. By family:

| Listed | Taken from the stream | Written as |
|---|---|---|
| `avc1.*`, `avc3.*` | H.264 | `avc1` |
| `hvc1.*`, `hev1.*` | H.265 (the camera's own, before an H.264 transcode, as for a WebRTC offer) | `hvc1`; `hev1` when only it is listed |
| `mp4a.40.*` | AAC | `mp4a` |
| `opus` | Opus | `Opus` |
| `flac` | G.711 A-law and mu-law, L16 | FLAC (`fLaC`), decoded and packed (D38) |
| none of the sound names | no sound: the picture alone | |
| an empty list, or none | go2rtc's default: H.264 or H.265, and AAC | |

The answer names the stream's own codecs (`avc1.42c01f` from its SPS; go2rtc
writes fixed strings for H.265 and AAC). Then binary frames, each one whole
box run: the init segment (`ftyp`, `moov`), then a fragment (`moof`, `mdat`)
per frame; the first is the video's keyframe (the cached group of pictures of
`api.gop_cache_mib`: a viewer joining a running stream starts at once), and
sound waits for it. Each socket's media starts at zero (go2rtc's player plays
from 0 and does not seek to the first buffered time); every track moves by
the same time, so they stay in step.

- Errors, the socket kept: `mse: stream not found`; `mse: codecs not matched`
  (the list names nothing this server sends - go2rtc gives such a list its
  default - or the stream has no track the list takes); `mse: streams: <reason>`
  (no source delivered a track); `mse: already streaming on this socket` (one
  MSE at a time); `mse: too many sessions on one socket` (MSE and offers
  together, 4 in a socket's life). The player then tries its next mode.
- After the MIME type: the stream ending, or its tracks coming back with other
  codecs (one `SourceBuffer` cannot change type), is an error and the socket is
  closed `1000`; go2rtc's player starts again. Other parameter sets with the
  same codec strings (a reconnection) get a new init segment; another profile
  or level (a camera set to another resolution) changes the string the
  `SourceBuffer` was made with, and ends the socket as other codecs do.
- A reader slower than the stream falls behind its queue (2 s, 8 MiB, the live
  budget), loses frames and resumes at the next keyframe; `/api/streams` counts
  them (`dropped` of the `mse/fmp4` consumer) and the log says `mse reader fell
  behind the stream` (info, once per 10 s). One that reads nothing for 5 s is
  closed. Closing the socket ends the subscription at once.
- Measured in headless Edge 157 with go2rtc's own `stream.html?mode=mse`:
  H.265 from the camera (no FFmpeg started), H.264 with G.711 as FLAC, with
  AAC and with Opus: 4.0 s played in 4.0 s, 25 pictures a second, 1 s behind
  the live edge, as go2rtc 1.9.15 on the same streams.
- go2rtc's player keeps 5 s: at each append it removes what is older than 5 s
  before the buffered end, and a browser removes with it every picture up to
  the next keyframe. A stream whose groups of pictures last longer than 5 s
  therefore does not play in its `mse` mode, from go2rtc as from oxrtc
  (measured in headless Edge 157, F3 review: x264 720p at 4 Mbit/s with a
  keyframe every 6 s - the owner's cameras send one every 6.37 s - decoded 0 to
  19 pictures of 100 in 4 s on either server, `readyState` 1 or 2; the same
  with a keyframe every 4 s at 8 Mbit/s played 4.0 s in 4.0 s on oxrtc, a viewer
  joining it at six points of the group had its picture in 300 to 350 ms). Such
  a camera plays over WebRTC, which go2rtc's player starts beside MSE and keeps
  once it connects (its default mode).

Which browsers get what (go2rtc's player, `mode=webrtc,mse,hls,mjpeg` by default):

| Browser | MSE | What it plays from oxrtc today |
|---|---|---|
| Chrome, Edge (desktop, Android) | `MediaSource`; H.265 where the GPU decodes it (Edge 157 on this PC lists `hvc1` and `hev1`) | WebRTC, or MSE: H.265 or H.264, AAC, Opus, FLAC |
| Firefox | `MediaSource`, no H.265 | WebRTC, or MSE: H.264 (the transcode), AAC, Opus, FLAC |
| Safari 17.1 and later (macOS; iPhone and iPad from iOS 17.1) | `ManagedMediaSource` (the player uses it) | WebRTC, or MSE: H.264 or H.265 (`hvc1`), AAC, FLAC - the player drops `opus` for Safari, so an Opus-only sound is left out |
| Safari on macOS before 17.1 | `MediaSource` (FLAC from 14, AAC from 13) | WebRTC, or MSE as above |
| Safari on iPhone before iOS 17.1 | none | WebRTC, else MJPEG (its `mse` is never sent; the player's `hls` error moves it on to `mjpeg`, measured in headless Edge with `mode=hls,mjpeg`). HLS (F6) not served yet |

Safari and Firefox are read from go2rtc's player and the browsers' documented
support, not run on this PC.

What Home Assistant's library calls besides the socket, and what oxrtc
answers today (the input of F7; measured with `go2rtc-client` 0.4.0):

| Call | oxrtc 0.2.0 | go2rtc 1.9.15 |
|---|---|---|
| `GET /api` (`validate_server_version`: `>= 1.9.13` and `< 2.0.0`) | `200 {"version":"0.2.0"}`: refused, `Go2RtcVersionError` | `200` with `"version":"1.9.15"` and more fields |
| `GET /api/streams` (each stream's `producers[].url`) | `200`; a stream not running lists no producer | `200` |
| `GET /api/schemes` | `404` | `200`, a list of schemes |
| `GET /api/preload`, `PUT /api/preload?src=&video_codec_filter=&audio_codec_filter=`, `DELETE /api/preload?src=` | `200`, the codec filters ignored | `200` |
| `PUT /api/streams?name=&src=` | `200` | `200` |
| `GET /api/frame.jpeg?src=&width=` | `200`, a JPEG | `200` |
| `POST /api/webrtc?src=` with a JSON body `{"type":"offer","sdp":...}` | `400 bad offer` (oxrtc reads an SDP body only) | `200 {"type":"answer","sdp":...}` |


### Home Assistant and its cards, run for real (M5, 2026-11-30)

Home Assistant 2026.11.3 (core, from PyPI, CPython 3.14.10, in the WSL1
distribution `ivr-test` of the development PC: the WSL2 Debian's disk is gone),
its frontend in headless Edge 158, against oxrtc's release build and, the same
way, against go2rtc 1.9.15 (a second Home Assistant configured identically).
Two synthetic cameras from go2rtc 1.9.15 as RTSP servers: `cam1` H.264 High
1280x720 with G.711 A-law, as a **generic** camera (Home Assistant hands it
over as `ffmpeg:rtsp://...`); `cam2` H.265 Main 1280x720 with AAC, as an
**ffmpeg** camera (handed over as `rtsp://...`). Every view read each second
through the shadow roots (`<video>` size, time, frames; the peer connection's
SDP and `getStats`). The table gives what each client did; the scripts that
read it are not published here.

| Client (version) | What | oxrtc | go2rtc 1.9.15 |
|---|---|---|---|
| Home Assistant's `go2rtc` integration (core 2026.11.3, `go2rtc-client` 0.4.0) | `go2rtc: url, username, password`: version check, schemes, preload list; each camera set as `[source, ffmpeg:<camera>#audio=opus#query=log_level=debug]` | loaded, both cameras set | the same |
| Its WebRTC player (the frontend's `ha-web-rtc-player`, a `picture-entity` card with `camera_view: live`) | `cam1` | plays: 1280x720, 24-25 pictures a second decoded, no loss, A-law answered | the same |
| | `cam2` (H.265; Edge offers no H.265 over WebRTC) | since D57 (2026-12-01): **plays over WebRTC**, the camera's H.264 transcode made for the viewer (1280x720, 25 pictures a second, Opus sound; first picture 2.7, 3.2 and 3.4 s from the page's load); before: sound only, the frontend falling back to Home Assistant's own HLS | sound only (the picture `inactive`); the frontend shows Home Assistant's own HLS, first picture 11.3 and 11.4 s |
| Its snapshot (`/api/camera_proxy`, a generic camera reads `frame.jpeg`) | ten in a row | `200`, median 81 ms (the first, cold, 1.1 s): the stream's latest keyframe, from its cached group of pictures, so as old as the camera's keyframe interval at most (2 s here) | `200`, median 2244 ms: it waits for the next keyframe, a picture newer by up to that interval |
| WebRTC Camera card (AlexxIT/WebRTC v3.6.1: its integration's `url` the server, the card's `/api/webrtc/ws` proxied by Home Assistant to `/api/ws?src=<camera's URL>&name=<entity>`) | default modes (`webrtc,mse,hls,mjpeg`) | `cam1` WebRTC with sound (its samples decoded), `cam2` MSE (H.265 in Edge) | the same |
| | `mode: webrtc`, `mode: mse` | plays, plays (`cam2` in `webrtc` mode: the H.264 transcode made for Edge since D57, 1280x720 with sound, first picture 4.5 s) | plays, plays (`cam2` in `webrtc` mode: `webrtc/offer: streams: codecs not matched: video:H265, audio:AAC => ...`, 2026-12-01) |
| | `mode: mjpeg` | plays (the stream's derived Motion JPEG, D46) | `mjpeg: streams: codecs not matched` |
| | `mode: hls` in Edge | no picture: the card hands the playlist to the browser's own HLS, which Edge has not | the same |
| | HLS through Home Assistant's `/api/webrtc/hls/` (Safari's path; read by a script) | every address `200` (D53; its Low-Latency parts were `404` there before) | `200` (no parts) |
| Advanced Camera Card v8.2.0 | `live_provider: ha` | as Home Assistant's player above (`cam1` WebRTC with sound; `cam2` WebRTC with sound through the transcode since D57, first picture 4.3 s, HLS before) | `cam1` the same; `cam2` no picture within 15 s (2026-12-01) |
| | `live_provider: webrtc-card` | plays (WebRTC, sound) | plays |
| | `live_provider: image` (a snapshot each second) | shows the camera | shows nothing: each snapshot outlasts the card's 1 s refresh, every request aborted |
| | `live_provider: go2rtc`, `go2rtc.url` the server (`api.origin: "*"`, no credential, as go2rtc's defaults) | WebRTC and MSE play, its `/api/streams?src=&video=all&audio=all` read (D54: it was blocked by CORS) | the same |
| | the same, `modes: [mjpeg]` | shows the stream's Motion JPEG | no picture (`codecs not matched`; the card shows its snapshot) |
| Home Assistant's camera orientation (core 2026.11.3, a generic camera, 2026-12-06) | each of the seven orientations set in its interface (`ffmpeg:<camera>#video=h264#audio=copy#raw=-vf hflip` and the others, `#rotate=` for the quarter and half turns), then `/api/camera_proxy` | seven of seven `200` with the turned picture (the mirrored one read by eye); the source listed as written, so it is not written again (D67). The snapshot waits for FFmpeg to start: 4.5 to 8.7 s | `#raw=-vf hflip` set through the API is refused `404` (a source with a space) |
| Frigate 0.18.3 (`ghcr.io/blakeblackshear/frigate:stable`) | a camera's input pointed at oxrtc (`rtsp://<oxrtc>:8554/cam`, `preset-rtsp-restream`, detect and record) | plays: 5.0 pictures a second detected, none skipped, `latest.jpg` `200`, 10 s recordings of 150 H.264 1280x720 pictures with the AAC sound | not run |
| | its own go2rtc (1.9.14) reading oxrtc (`go2rtc.streams.through: rtsp://<oxrtc>:8554/cam`), the camera's input its restream | the same figures; oxrtc lists Frigate's FFmpeg and its go2rtc as its two readers | not run |

Frigate was run on 2026-12-06 in Docker 26.1.5 in the WSL2 Debian, against the
**released** oxrtc 0.3.0 (the linux-amd64 archive, checksum checked), on a
docker network of its own with no port published: a synthetic camera (go2rtc
and FFmpeg's test picture, H.264 1280x720 at 15 a second with AAC), oxrtc
reading it, Frigate reading oxrtc, for 150 s with a CPU detector. oxrtc logged
no warning and no error; Frigate's only errors were its web server's before its
own API was up. Not checked there: Frigate's web page (its live view reads its
own go2rtc), a detection event (the test picture holds no object), two-way
audio and ONVIF.

Not measured: Safari and iOS (the card's HLS path is read by a script, not by
a player), Chrome and Firefox, Home Assistant's own HLS against oxrtc (it reads
the camera itself, not oxrtc), the first picture beyond one-second sampling
(`cam1` in Home Assistant's player: 3.4 and 2.3 s from the page's load
against go2rtc's 2.5 and 2.2 s; the WebRTC Camera card's `webrtc` mode 3.2 and
4.3 s against 4.3 and 5.2 s, A B B A).

## RTSPtoWeb's API (`/static`, `/streams`, `/stream/<id>/...`, HASSHM1, D125)

For the programs written against RTSPtoWeb: the client library of Home Assistant's older `rtsp_to_webrtc`
integration (`rtsp-to-webrtc` 0.6.1) first. Home Assistant 2026.11.3 no longer ships that integration (it is not
among the 1564 components of the package, nor in `generated/config_flows.py`), so this serves older releases and
other programs. go2rtc 1.9.15 answers a slice of it, measured against its binary in D125 (`/streams` always empty,
`add` replacing any stream of the name, every other path read as an offer and answered `500`); MediaMTX 1.21.3 has
none of it. go2rtc registers these routes (its `hass` module) several seconds **after** its API starts to answer: `GET
/api` is `200` while `GET /static` and `GET /streams` are still `404`, so a client that probes the server at its start
(the library's `get_adaptive_client`) finds "no server" when it comes first (measured 2026-12-28, bench HA02L: the
runs wait for `GET /streams` before they ask). oxrtc answers them from the first request. The bench rows HA02 to
HA02K (docs/BENCHMARKS.md) measure the exchange through the shim, the library's 50 offers and the registry under load.

| Route | oxrtc |
|---|---|
| `GET /static` | `{"status":1,"payload":{}}` (the RTSPtoWebRTC heartbeat, go2rtc's answer) |
| `GET /streams` | the streams the shim made, `{id: {name, channels: {"0": {name, url (redacted)}}}}` |
| `POST /stream/<id>/add`, `/edit` | JSON `{name, channels: {"0": {name, url}}}`; channel 0 only (one source a stream; another channel is refused with the reason); `"success"` |
| `GET /stream/<id>/delete`, `/reload`, `/info` | on the streams the shim made; `404` / `409` for the others |
| `/stream/<id>/channel/0/add`, `/edit`, `/reload`, `/info`, `/codec` | the channel's forms; `channel/0/delete` is refused (a stream is its one channel: delete the stream); `codec` lists the tracks the stream has now, `[{"Type": "H264", "kind": "video"}]`, a list where the library's `get_codec_info` insists on an object (Home Assistant never calls it) |
| `POST /stream/<id>/channel/0/webrtc` | form `data` (base64 offer), the answer base64 text, through `POST /api/webrtc`'s answerer; any stream of the server by id |
| `POST /streams/multi/control/add`, `/delete` | RTSPtoWeb's batch routes: `{"streams": {id: stream}}` and an array of ids; each as its own route makes it, `200` with `{id: {status, payload}}` and status 0 overall when any failed; at most 256 (HASSHM2) |
| `GET /stream/<id>/channel/0/hls/live/index.m3u8`, `hlsll/live/index.m3u8` | `307` to this server's own HLS session of the stream (`/api/stream.m3u8?src=`); no second HLS (HASSHM2) |
| not served | RTSPtoWeb's `/stream/<id>/channel/0/mse` WebSocket (its protocol is a byte `9` with the codec list, then the init segment and fragments; `/api/ws` `{"type":"mse"}` is this server's, which a client written for RTSPtoWeb does not speak), its `save/mp4` and `poster.jpg` addresses and its `/ui` pages; `?token=` and `?uuid=` are ignored |

The older RTSPtoWebRTC server's routes (`deepch/RTSPtoWebRTC`, HASSHM2, D185), which the same library's
`WebRTCClient` speaks:

| Route | oxrtc | go2rtc 1.9.15 (measured) |
|---|---|---|
| `POST /stream` form `url`, `sdp64` | `{"sdp64": answer}`; the stream that reads the address, or an ephemeral `rtspw_<hash>` stream (registry cap, idle removal); `{"error": ...}` with a status | `307` to `/stream/` |
| `POST /stream/receiver/<id>` form `data` | the answer as base64 text, for a stream that exists | `404 stream not found` (a stream named `receiver` is looked for) |
| `GET /stream/codec/<id>` | a bare array of codecs | `404 stream not found` (a stream named `codec`) |

The keys are `api.rtsp_to_web`, `api.rtsp_to_web_max` and `api.rtsp_to_web_idle_s`
([CONFIGURATION.md](CONFIGURATION.md)); every route sits behind the API's credential (a server URL of the library
that carries `user:password@` is sent by aiohttp as Basic), so `api.username` and `api.password` work with the old
integration.

## MP4 over HTTP (`stream.mp4`, `frame.mp4`, M5 F4, D42)

go2rtc's `GET /api/stream.mp4` and `GET /api/frame.mp4` (its `internal/mp4`), written by the
fMP4 path MSE uses (F3): F1's init segment, then one fragment per frame from a keyframe - the
cached group of pictures' when the source runs - the media from zero, the tracks in step.
`stream.mp4` is one progressive file over a chunked body, for a `<video src>`, VLC, ffplay,
FFmpeg (and so Home Assistant's `stream` component, which reads with it), or a service that
records a few seconds (`duration`); `frame.mp4` is one keyframe with its `Content-Length`
(Safari shows none without it). Authenticated as every route.

| Query | What it changes |
|---|---|
| `src` | the stream (`404 stream not found`; absent: `400 src is required`) |
| none of the below | go2rtc's default: H.264 or H.265, and AAC |
| `mp4` (or `mp4=`) | the same set (go2rtc's "legacy") |
| `mp4=flac` | and G.711 A-law, mu-law and L16, written as FLAC |
| `mp4=all` (any other value) | and Opus (go2rtc also MP3, which oxrtc does not carry: F30) |
| `video`, `audio` (without `mp4`) | go2rtc's filters (`video`, `video=h264`, `audio=pcma`...), among what the writer takes; `video` alone has no sound, `audio` alone no picture (`audio/mp4`) |
| `duration=S` | whole seconds: the response ends before the first frame at or past `S` s of media, or `S` + 1 s after its first fragment for a stream slower than the clock; `0` is none, and so is anything that is not a whole number (`5.5`, `-1`, `abc`: go2rtc's `Atoi` reads 0), named in a warning at most once per 10 s; past `4294967295` held to it |
| `filename=F` | `Content-Disposition: attachment; filename="F"` (quotes, backslashes, slashes, control and non-ASCII characters replaced by `_`, 128 characters at most; RFC 6266's `filename*` beside it for a name that is not ASCII) |
| `start=cache\|next` (**oxrtc only**, D42 as amended) | where the file starts: `cache` (the default) at the cached group of pictures' keyframe, a picture at once and the file about one group behind live; `next` at the first keyframe after the request, as go2rtc starts every file (up to one group of waiting, then the live edge). On `frame.mp4`, `next` is a picture taken after the request. Anything else, or both, `400 invalid start (cache or next)`. go2rtc ignores the key |
| `queue=live\|recorder` (**oxrtc only**) | the reader's queue budget, as an RTSP reader names it: `live` (the default) drops and resumes at a keyframe, `recorder` holds more |

The sources are chosen in the order every egress shares (a camera's own H.265 before an H.264
transcode; Opus, AAC, then the PCM family). `frame.mp4` takes the picture alone, H.264 or H.265.
The `Content-Type` names the stream's own codecs (`video/mp4; codecs="avc1.42c01f,flac"`).
A failure before the head (no source opens, no codec the query takes: `codecs not matched`) is
`500` with the reason; a `frame.mp4` with no keyframe within 30 s is `500 no keyframe within 30s`.

Bounds: 64 responses at once and 16 per address, `frame.mp4` counted with them (`503 too many
mp4 responses`); the head within 60 s; a `stream.mp4` that writes nothing for 75 s ends; a
reader slower than the stream loses frames and resumes at a keyframe (`dropped` in the
listing); a stream whose tracks change ends the file there (one `moov` per file), except before its first picture: the head waits for it, so a camera whose parameter sets in band are not its SDP's (its track list published again at its first keyframe) is headed by the ones its pictures use; a client
gone, or the server's stop, ends the body at once (a complete chunked body), and a head still
waiting for its source with its subscription (the stop answers `500 the server is stopping`). The consumer is
listed as go2rtc's `mp4`.

Measured against go2rtc 1.9.15 on the same sources (2026-11-22, release build, go2rtc as the
camera: x264 720p at 25 a second with a keyframe every 2 s, A-law 16 kHz or AAC 48 kHz, and an
H.265 test source; F4's report):

| | oxrtc | go2rtc 1.9.15 |
|---|---|---|
| `Content-Type` | the stream's own strings (`avc1.42c01f`, `hvc1.1.6.L153.90`) | `avc1.` + the SDP's `profile-level-id` (`42001F`), H.265 fixed `hvc1.1.6.L153.B0` |
| H.265 sample entry | `hvc1`, as its `Content-Type` says | `hev1`, though its `Content-Type` says `hvc1` |
| `stream.mp4?duration=5` | 125 pictures, 0 to 4.96 s, in 4.0 s | 77 to 102 pictures (3 to 4 s: it waits for the next keyframe within the 5 s) |
| answer head of a running stream's `stream.mp4` | 1 to 13 ms (the cached keyframe) | 1.0 to 2.0 s (the next keyframe) |
| `frame.mp4` of a running stream | 11 ms | 1.9 s |
| sound beside the picture | starts at the keyframe's time, in step (first sound at 26 to 77 ms) | each track from 0 on its own |
| a `<video src>` of it in headless Edge 157 | plays: 1280x720, 4.0 s in 4.0 s, 100 pictures decoded in 4 s, AAC and FLAC alike | shows its first picture, then `DEMUXER_ERROR_COULD_NOT_PARSE` (AAC and FLAC alike, one run) |
| behind the live edge in that `<video>` | 2.4 s (it plays from the cached keyframe: up to one group of pictures) | - |
| `duration=5.5`, `-1`, `abc` | ignored, an endless stream, and a warning naming it (`400 invalid duration` before D2); `%2B5` (`+5`) 5 s, as Go's `Atoi` reads it | ignored: an endless stream; `+5` 5 s |
| `src` absent | `400 src is required` | `404 stream not found` |
| Safari `User-Agent`, no `duration` | `301` to `/api/stream.m3u8?<query>&mp4` (`&mp4` only when the query has no `mp4`), the status, headers and body of go2rtc's, measured (P7, D69; not `302`) | `301` to `stream.m3u8?...&mp4` |
| Chrome `User-Agent`, no `Range`, `frame.mp4` | the file | an empty `200 video/mp4` |
| `rotate`, `scale` | the init segment's `tkhd` matrix (90, 180, 270) and `pasp` (`scale=4:3`) patched, the bytes go2rtc writes (read back from its init segments; P7, D69); another angle, a scale that is not two positive whole numbers: the picture as it is and a warning naming each (`rotate="45" ignored`), `rotate=0` none, as go2rtc | the init segment's matrix and `pasp` patched |
| `ffmpeg -xerror` of `duration=5`, `frame.mp4` | no error; one picture | no error; one picture |

## Motion JPEG (`stream.mjpeg`, `frame.jpeg`, the `mjpeg` message, M5 F5, D46)

go2rtc's Motion JPEG (its `internal/mjpeg`), for an `<img src>`, VLC, ffplay, FFmpeg, Home
Assistant's MJPEG camera, and go2rtc's player in `mjpeg` mode (a browser with neither WebRTC
nor MSE). Authenticated as every route, loopback included (go2rtc does not ask a loopback
client). MediaMTX 1.21.3 has no Motion JPEG output and no still.

`GET /api/stream.mjpeg?src=<stream>`: `200`, `Content-Type: multipart/x-mixed-replace;
boundary=frame`, `Cache-Control` and `Pragma: no-cache`, a chunked body of parts, each
`--frame`, `Content-Type: image/jpeg`, `Content-Length: <n>`, an empty line, the picture, a
line end - go2rtc's bytes, each part followed at once by the next delimiter (so a browser shows
it at once; go2rtc's picture waits for the next one). The pictures are the stream's own when a
source offers Motion JPEG (an MJPEG camera over RTSP or HTTP: passed on as they came, never
decoded), else the stream's one shared FFmpeg transcode (`ffmpeg:<stream>#video=mjpeg`, started
by the first reader, stopped after the idle grace by the last; go2rtc answers such a stream an
empty `200` unless the operator adds that line). A picture with no Huffman tables gets the
standard ones written in. `404 stream not found`; `400 src is required`; `500` with the reason
when no picture can be made (the head waits for the first one, within 60 s); `503 too many mjpeg
responses` past the bounds `stream.mp4` has (64 at once, 16 per address, counted together); 75 s
without a picture ends the body; a reader slower than the stream loses pictures (`dropped` in
the listing, a log line once per 10 s) and goes on at the next; `queue=live|recorder` as on
`stream.mp4`. The consumer is listed as go2rtc's `mjpeg`.

`{"type":"mjpeg"}` on `/api/ws`: answered `{"type":"mjpeg"}` once the reader is added, then one
JPEG per binary frame, the same pictures as `stream.mjpeg` (the URL's `start` is read as for
`mse`). One `mse` or `mjpeg` at a time per socket, counted with the offers. An error before the
answer (`mjpeg: stream not found`, `mjpeg: codecs not matched`) leaves the socket open; the
stream's end after it closes the socket, so that the player starts again.

`GET /api/frame.jpeg?src=<stream>`:

| Query | oxrtc | go2rtc 1.9.15 |
|---|---|---|
| `width` or `w`, `height` or `h` | scaled, a side alone keeping the shape; 1 to 7680, a `+` before it read as Go's `Atoi` reads it (`width=%2B160`: 160, D2 review); a larger whole number held to 7680; anything else (`0`, `-2`, `1.5`, `abc`) as if not given, the other side keeping its meaning and the picture its shape | the same sizes; what `Atoi` cannot read is 0: alone, ignored; beside the other side, FFmpeg's `scale` reads 0 as the source's own side (`width=0&height=100` of a 320x240 picture: 320x100; `width=160&height=abc`: 160x240) and `-n` as keeping the shape; no bound (`height=7681`: 10241x7681; `width=99999`: `500`) |
| `rotate` | `90`, `180`, `270`, `-90` clockwise, after the scale; `0` none; anything else no turn | the same; anything else ignored |
| `cache` | a Go duration (`10s`, `1m`, `1.5s`, `500ms`; a negative one serves nothing): a picture kept by a request that asked for a cache, served while younger, **per stream and shape**; anything else (`abc`, `10` without its unit) no cache | the same, one picture per stream served whatever the size asked; a value `time.ParseDuration` refuses no cache |
| any of these, Motion JPEG stream | the camera's picture as it is when asked as it is (encoded again when its first segment is not a quantization table nor a JFIF, Exif or `AVI1` one, as go2rtc), encoded again otherwise | the camera's picture, all three ignored; encoded again when its first segment is not a quantization table nor a JFIF, Exif or `AVI1` one (its `FixJPEG`) |
| `hardware`, `hw` | not read (R12), the picture encoded in software | a hardware encoder |
| `start` (**oxrtc only**, D60) | `cache` or none: the latest keyframe, at once from the cached group of pictures while the source runs (as old as the camera's keyframe interval at most; what makes Home Assistant's snapshots fast); `next`: the first keyframe after the request (up to one group of pictures of waiting), never served from `cache` but kept for a later one, counted with the MP4 responses while it waits; another value the default, named in the warning | no such key: every still is the next keyframe, waited for with no bound of its own |
| a value it cannot read (any row above) | the picture as go2rtc answers it, and a warning naming each parameter and value (`rotate="45" ignored (0, 90, 180, 270 or -90)`, `requests=<n>`), at most once per 10 s per route; `400` before D2 | the picture, nothing said |

The answer carries `Content-Type: image/jpeg`, its `Content-Length`, `Cache-Control` and
`Pragma: no-cache`; go2rtc adds `Connection: close`.

Freshness and time to answer (D60, measured 2026-12-01 on a 720p H.264 camera held running, 16
requests of each kind at random points of the group): with 1 s groups go2rtc 1.9.15 answers in
532 ms (median; 113 to 1037) a picture as new as the camera's, oxrtc in 74 ms (61 to 98) its
cached keyframe, 283 ms old at the request (up to 954), and with `start=next` in 414 ms (80 to
877) a picture as new as go2rtc's (within a few milliseconds, its worst case 39 ms against 117);
with 6.4 s groups go2rtc 2731 ms (146 to 6368), oxrtc 71 ms (57 to 88) with a picture 3.6 s old
(up to 6.0 s), `start=next` 1379 ms (143 to 4531) as new as go2rtc's. Both waits are the time
to the camera's next keyframe; the defaults differ on purpose (D60).

Measured against go2rtc 1.9.15 on the same sources (2026-11-24, release build, go2rtc as the
camera: a 1280x720 test pattern at 25 a second as H.264, and as an MJPEG stream over RTSP; the
second go2rtc configured as its README asks, `ffmpeg:h264#video=mjpeg` beside the camera; F5's
report): the numbers are in D46. In short: the same headers and part layout; the first picture
of an H.264 stream in 418 ms against 3.5 s; `ffmpeg -xerror` decodes 100 pictures with no error
from both; an `<img src>` in headless Edge and go2rtc's player in `mode=mjpeg` and
`mode=hls,mjpeg` show changing 1280x720 pictures from both (the player 35 pictures in 4 s from
oxrtc, 17 from go2rtc; again in the review, in Firefox 159 and Edge, 35 and 36 against 13 and
14); the server's own CPU for 1 and 5 readers 1.2 % and 2.8 % of a core against 1.9 % and 3.3 %
(measured again in the review: 1.97 % and 4.09 % against 2.74 % and 3.71 %, oxrtc's readers
getting 25 pictures a second and go2rtc's 20 - a tie at five readers, lower per picture), one
FFmpeg for the five on both. Firefox 159 and Edge draw a webcam's pictures that carry no Huffman
tables from both servers; oxrtc writes the standard tables into them anyway (D46).

Not served: go2rtc's `POST /api/stream.mjpeg?dst=` (an MJPEG pushed into a stream: an ingest, M6),
`stream.ascii` (M6). `stream.aac` is served by F14 TSOUT1 (D76) and `stream.y4m` (YUV4MPEG2) by P7 (D69, [API.md](API.md)): go2rtc's `stream.y4m` is an empty `200` for a stream that is not raw already (measured), oxrtc's decodes the picture in one FFmpeg a reader (4 at once); with `format=gray8|yuv420p|yuv422p|yuv444p` (go2rtc's `raw/` names), `fps` and `start` it writes a constant-rate file whose header names its rate, where go2rtc's `YUV4MPEG2 W640 H360 Cmono` names none and its `Content-Type` is `text/plain` (F16 FFRAW3, D225).

## `stream.ts` (F14 TSOUT2, D183)

oxrtc 0.3.0 + this change, go2rtc 1.9.15, FFmpeg 8.0.1 (Windows), a go2rtc camera (H.264 and AAC, 720p).

| Client | go2rtc 1.9.15 `stream.ts` | oxrtc `stream.ts` |
|---|---|---|
| `ffmpeg -v warning -xerror -i URL -f null -` (5 s) | exits 0, says `non-existing PPS 0 referenced` and `no frame!` for each picture before the first keyframe it can decode (its PAT and PMT are written once, at the start, and the parameter sets are not repeated) | exits 0 and says nothing |
| `ffprobe` on the URL | not measured | `mpegts`, h264 and aac |
| ffprobe on a cut that starts at a byte that is no packet's, 20 001 bytes before a keyframe | not measured (it writes its tables once, at the start, which a cut does not hold) | `mpegts`, h264 and aac, and 10 or more pictures decoded from the cut |
| time to the first bytes of the body, a camera already read | 18 ms | 8 ms |
| mpegts.js 1.8.2 in headless Edge (MSE, `crates/api/tests/browser/stream_ts.mjs`, 6 s, a 720p H.264 and AAC camera) | plays: first picture 0.75 s, time follows the wall clock, 143 frames decoded, 0 dropped, no error | plays: first picture 0.76 s, 151 frames decoded, 0 dropped, no error |
| an H.265 camera, `ffprobe` on `stream.ts?video=h264` (oxrtc only: go2rtc has no transcode on demand for a plain reader) | not measured | `hevc` by default, `h264` for `video=h264` (the stream's transcode, D57), FFmpeg decodes 3 s in silence |

go2rtc's muxer (`pkg/mpegts/muxer.go`) writes no program clock reference at all; oxrtc writes one on every picture.
Not tried yet: ffplay (needs a window), VLC, a set-top box (TSOUT2's next step).

## HLS and DASH (`stream.m3u8`, `stream.mpd`, M5 F6, D47)

| Request | oxrtc | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|---|
| `GET /api/stream.m3u8?src=` | go2rtc's master playlist (`hls/playlist.m3u8?id=`, `CODECS`, `BANDWIDTH=192000`), MPEG-TS (H.264 or H.265, AAC) | the same | `/<path>/index.m3u8` |
| `...&mp4` (or `video`/`audio`) | fMP4 in the codecs the query names, as `stream.mp4` (the PCM family as FLAC with `mp4=flac`) | fMP4 | fMP4 (`hlsVariant`) |
| Segments | cut at a keyframe once 1 s long, `EXTINF` their length, 7 kept, `PROGRAM-DATE-TIME` each | two "segments" of 0.5 s of whatever was buffered | at a keyframe once 1 s, 7 kept |
| Low-Latency HLS | parts of up to 100 ms in fMP4 and MPEG-TS, `PART-HOLD-BACK` 2 parts, blocking reload, preload hint | none | fMP4 parts of 200 ms (`lowLatency` variant) |
| A part's address | `segment.m4s?id=&n=&p=` (`.ts` for MPEG-TS), the preload hint too (D53): the WebRTC Camera card plays a session opened over `/api/ws` through Home Assistant's `/api/webrtc/hls/`, which forwards `playlist.m3u8`, `init.mp4`, `segment.m4s` and `segment.ts` alone; `part.m4s`/`part.ts` still answer | no parts | `<id>_video1_part<N>.mp4` (no such proxy in front of it) |
| `GET /api/stream.mpd?src=` | a dynamic MPD over the same fMP4 segments, the picture and the sound in an adaptation set each (each track's init segment and segments alone, `track=video`/`track=audio`: dash.js refuses one representation of both, FFmpeg reads its sound as the picture), addressed by their start (`$Time$`, `segment.m4s?t=`), a reader that has read the newest segment answered once the next exists (FFmpeg reads each segment once: F6P, D47) | none | none |
| The session's routes | read with the session's 128-bit id alone | its 8-character id | the path, behind its auth |
| `{"type":"hls"}` on `/api/ws` | the master playlist of an fMP4 session in the list's codecs | the same | - |

Players, measured on the release build (F6's report, `f6-work/proof.py` and `play.mjs`: bench's synthetic camera, 1280x720 H.264 at 25 pictures a second, a keyframe a second, no sound, its frame code read off the picture in headless Edge; one pass each): hls.js 1.7.4's latency to the camera, mean and P95 - oxrtc fMP4 (Low-Latency) 506 and 525 ms, 0 pictures dropped, against go2rtc 1.9.15's fMP4 488 and 506 ms with 9 dropped and MediaMTX 1.21.3's Low-Latency 598 and 614 ms; oxrtc MPEG-TS 1542 and 1561 ms, against go2rtc's MPEG-TS which hls.js refuses (`fragParsingError`) and MediaMTX's `mpegts` variant 6715 and 6733 ms; dash.js 5.3.0 on oxrtc's DASH 2420 and 2530 ms (neither go2rtc nor MediaMTX has DASH); FFmpeg 8.0.1 reads all three (ffprobe `h264` 1280x720, `ffmpeg -xerror` decodes 8 s silently; a TS segment alone 1.000 s and 25 pictures for an `EXTINF` of 1.000). Since the F6 review, parts of 100 ms: measured again in the F6 review (the builder's `proof.py` and `play.mjs`, the same camera, four passes A B B A of the part target, 200 ms then 100 ms, mean and P95 in ms, pictures dropped): oxrtc's fMP4 at 200 ms parts 532/550 (0) and 498/517 (0), at 100 ms 292/310 (0) and 293/311 (0), against go2rtc 1.9.15's fMP4 500/522 (10), 490/506 (6), 504/528 (6), 492/510 (7) and MediaMTX 1.21.3's Low-Latency 742/760, 766/783, 759/778, 662/682; oxrtc's MPEG-TS 1971 and 1598 at 200 ms, 343 and 1370 at 100 ms (go2rtc's: `fragParsingError`; MediaMTX's `mpegts` 6669); dash.js on oxrtc's DASH 2472/2634 (24 dropped). With 6.4 s groups of pictures (the owner's cameras) FFmpeg reads all three (a TS segment alone 6.400 s and 160 pictures for an `EXTINF` of 6.4), hls.js plays oxrtc's fMP4 71 ms behind go2rtc's fMP4 and 214 ms ahead of MediaMTX's Low-Latency (relative within one run: the bench's calibration reads no frame at that group length), and its first picture comes 5.5 s after the start where go2rtc's comes at 0.4 s (one sample each, a cold source: oxrtc's first playlist waits for a complete segment, which a 6.4 s group makes 6.4 s long; go2rtc's pseudo-segments start anywhere). Measured again over six players each (M5 D2, D47 as amended): on a camera that is always read (openIVR's case) 3218 +/- 1980 ms against go2rtc's 3239 +/- 2114, the same (both wait for the camera's next keyframe); on a camera nobody reads 5181 +/- 2570 against 3073 +/- 2031 (oxrtc's first segment runs to the second keyframe). hls.js 1.7.4 refuses a playlist of parts alone (`levelEmptyError`), so answering it with parts first changes nothing. Since HLS1C (D47 as amended 2026-12-01) an HLS session's first segment is its first keyframe alone (its `EXTINF` one picture's length, segment 0) and segment 1 starts at that same keyframe again, so that a first playlist has a complete segment at the camera's first keyframe; a player reading both decodes that picture twice (FFmpeg's output drops the second; MSE replaces it; VLC 3.0.23 shows it twice). DASH is unchanged. Measured on cold cameras (twelve hls.js runs a player, D47 as amended): 1 s groups, oxrtc's fMP4 823 +/- 295 ms and MPEG-TS 897 +/- 213 against go2rtc's fMP4 720 +/- 305 and MediaMTX's Low-Latency 1509 +/- 267 (oxrtc before: 1880 +/- 242); 6.4 s groups, 3959 +/- 1768 and 2982 +/- 1319 against go2rtc's 3636 +/- 2095 (no picture in 2 runs of 12) and MediaMTX's 10140 +/- 1942 (before: 9427 +/- 1007) - the same as go2rtc within the spread, but 0.32 s after the camera's keyframe where go2rtc's is 0.1 s, about 0.22 s later (a Low-Latency start needs `PART-HOLD-BACK` of parts). MPEG-TS with sound whose keyframe part holds none still waits for a group of the camera's own. FFmpeg's first frame still waits for the camera's second keyframe (its probing reads more than one picture): 12.8 s with 6.4 s groups, as MediaMTX's, go2rtc's 3 to 4.5 s. go2rtc's own player in `mode=hls` shows no picture in headless Edge from either server (Edge answers `canPlayType('application/vnd.apple.mpegurl')` "maybe" but plays no HLS natively); Safari, iOS and Chromecast are not run here.

Measured again in three passes A B B A of every row (F6P, `f6p-work/abba.py` and `play3.mjs`, the same camera and players, six runs of each, mean +/- sd and P95 in ms): with 1 s groups oxrtc's fMP4 271 +/- 13 / 288 and MPEG-TS 273 +/- 11 / 290 (0 dropped), go2rtc's fMP4 497 +/- 7 / 518 (3 to 10 dropped a run; its MPEG-TS `fragParsingError`), MediaMTX's Low-Latency 675 +/- 50 / 692 and `mpegts` 6056 +/- 1180, oxrtc's DASH 2835 +/- 637 (0 or 1 dropped); with 6.4 s groups oxrtc's fMP4 and MPEG-TS about 170 ms ahead of go2rtc's fMP4 and 585 ahead of MediaMTX's Low-Latency. The first picture was behind both until HLS1C (the paragraph above). With AAC sound (FFmpeg encodes the camera's sound to AAC 16 kHz) hls.js plays oxrtc's fMP4 and MPEG-TS and decodes the sound.

## FFmpeg

oxrtc meets FFmpeg on two sides: as a reader of its RTSP server (openIVR's
recorder, analysis decoder and probes are FFmpeg and ffprobe), and as its own
child for the `ffmpeg:` sources and the snapshots (`ffmpeg.bin`). Three
release lines are supported (D32). Each is a job of `.github/workflows/ci.yml`
that runs the whole test suite with it on every push - the server read by
FFmpeg over TCP and with the fall-back from UDP, H.264, H.265, G.711 and
Motion JPEG, a publication with `-f rtsp`, the transcodes and their
confinement, the binary end to end:

| FFmpeg | Where it comes from | The job |
|---|---|---|
| 6.1 (`6.1.1-3ubuntu5`) | Ubuntu 24.04, `apt` | `test (ubuntu-24.04)`, on the runner |
| 7.1 (`7.1.5-0+deb13u1` on 2026-11-17) | Debian 13 "trixie", `apt`: what a Raspberry Pi 5 on Debian 13 installs | `test (ubuntu-24.04, debian:trixie)`: a `debian:trixie` container on the same runner, the image and its packages unpinned so that the job follows Debian |
| 7.1, arm64 (the same package, built for arm64) | Debian 13 "trixie" on arm64, `apt`: a Raspberry Pi 5's architecture and userland | `test (ubuntu-24.04-arm, debian:trixie)`: the same container on GitHub's arm64 runner |
| 8.0 (`8.0.1`) | Windows, Chocolatey's package | `test (windows-2025)` |

A test that does not find FFmpeg, ffprobe, go2rtc or MediaMTX skips itself and
passes on a developer's machine; in these jobs it fails (`OXRTC_NO_SKIP`, set by
`ci.yml`), so a green job ran the suite with the FFmpeg its row names.

Three of the four jobs run on x86-64. The fourth runs the Debian 13 container
on an arm64 machine: the architecture, the system calls and the userland of a
Raspberry Pi 5 - FFmpeg's arm64 build, and `oxrtc-exec` confining it on an
arm64 kernel. It is not a Raspberry Pi: the kernel is the runner's (4 KiB
pages, where the Pi 5's has 16 KiB), and the binary it tests is built there,
not the cross-built `linux-arm64` archive of a release, which is checked by
its ELF headers (ARCHITECTURE, "Releases").

**Under an emulator (qemu-user: an arm64 image run on an x86-64 machine with
Docker) every FFmpeg oxrtc starts is refused.** Seen on 2026-11-17 with the
release workflow's `linux-arm64` archive: qemu-user serves `/proc/self/maps`
from a temporary file it writes, FFmpeg may write no file at all (its
file-size limit is zero), so it dies of `SIGXFSZ`, and oxrtc says `oxrtc-exec
refuses to start FFmpeg`; qemu-user also has no Landlock system calls. Neither
is true of a kernel. There, removing `oxrtc-exec` from beside `oxrtc` starts
FFmpeg unconfined (said at startup), which is how the rest was read under the
emulator: the relay of an RTSP camera copied, probed and decoded by FFmpeg
7.1.5 arm64, the H.264 and Opus transcodes, a snapshot.

**`#hardware` (F16 FFHW3, D226).** The argument line of a source with `#hardware=<engine>`
is go2rtc 1.9.15's, word for word, read on the reference binary (its child's
command line, 2026-12-27) and on `internal/ffmpeg/hardware/hardware.go`:
`#video=h264#hardware=vaapi` runs `-hwaccel vaapi -hwaccel_output_format vaapi
-hwaccel_flags allow_profile_mismatch ... -c:v h264_vaapi ... -vf
"format=vaapi|nv12,hwupload,scale_vaapi=out_color_matrix=bt709:out_range=tv:format=nv12"`
on both. Where they differ, oxrtc's line is the one that runs on FFmpeg 8.0.1
here (this PC, an RTX 4080 SUPER):

| Source | go2rtc 1.9.15 | oxrtc |
|---|---|---|
| `#video=mjpeg#hardware=cuda` | `-hwaccel cuda -hwaccel_output_format cuda ... -an -f mjpeg -`: no encoder at all (its table has no `mjpeg/cuda`), which FFmpeg 8.0.1 refuses ("Impossible to convert between the formats supported by the filter") | software Motion JPEG as written |
| `#rotate=180#hardware=cuda` (any `transpose`, `drawtext`, inline `-vf`) | `-hwaccel_output_format nv12 ... -vf "...,hwupload"`: `hwupload` ends in "A hardware device reference is required to upload frames to" on 8.0.1 | the same flags with no `hwupload`: NVENC reads system-memory pictures itself (measured) |
| `#hardware=dxva2` with a rotation or a filter of the operator's | the pictures mapped to QSV and `transpose` run on them (its own test of it is switched off) | `-hwaccel dxva2` and the filters on system-memory pictures |
| `#hardware=videotoolbox` with a filter | `scale=` run on VideoToolbox pictures (its own test is switched off) | `-hwaccel videotoolbox` and the filters on system-memory pictures |
| `#hardware=<a word that is no engine>` | ignored: the source runs in software | refused with the list of engines |
| `#hardware` alone | `h265` is never probed (a "temporary" skip): software | H.265 is probed and taken like H.264 |
| `-threads:v 2` (D49) | none | an x264 encode only: a hardware encoder is given none |

Measured on this PC, a 1080p25 H.265 or H.264 source for 20 s (`-re`) to a
640x360 or 1080p H.264, the child FFmpeg's CPU: x264 `superfast` with two
threads 14.1 to 14.3 s (H.265 in, no scale) and 10.1 to 11.0 s (H.264 in);
`h264_nvenc` with `h264_cuvid`-class decode and the picture kept on the GPU
(`scale_cuda`) 0.8 to 1.2 s, 70 MiB more resident (the CUDA context); the
same with the picture brought back for a CPU `scale` 3.9 to 4.4 s.

A line older than 6.1 (Debian 12's 5.1, Ubuntu 22.04's 4.4) is neither
refused nor tested.

Read by hand as well on 2026-11-17, in containers of `ubuntu:24.04` and
`debian:trixie` (kernel 6.18) and on Windows 11, the binary relaying go2rtc's
25 pictures a second test pattern and the system's FFmpeg reading
`rtsp://127.0.0.1:<port>/cam` for 3 s: 76 packets copied (`-c copy -f
framecrc`), 76 counted by `ffprobe -count_packets`, 76 pictures decoded, 76
from the `ffmpeg:` transcode of the same stream (on Linux FFmpeg under
`oxrtc-exec`, `landlock=partial abi=7`), 76 with FFmpeg's default transport
after the `461`, and 101 packets in a 4 s copy to MP4 - the same six numbers
with 6.1.1, with 7.1.5 and with 8.0.1.

Whatever the FFmpeg, an x264 encode whose templates say no thread count is
given two (`-threads:v 2` before the output, D49), where go2rtc leaves x264 its
default of one and a half sliced threads per logical CPU: the same quality
setting at 38 to 43 % less CPU for a 1080p transcode; a `-threads` among the
output options or a `threads=` in `-x264-params` of the operator's template is
left as it is (a `-threads` before `-i` is FFmpeg's decoder count, and x264
still gets two); in go2rtc's multi-codec mode only the stream x264 codes gets
it (`-threads:v:0 2` for `#video=h264#video=h265`).

One thing differs between the lines in what oxrtc gives FFmpeg: a transcode
of a stream read by name is told not to guess the frame rate (`-fpsprobesize
0`) only by FFmpeg 8.0 and later, the first to read the relay's
`a=framerate` (D36); with 6.1 and 7.1 it guesses from 20 pictures as before,
which costs a webcam's first picture up to 20 s. The `DESCRIBE` of a reader
whose query says `source=ffmpeg:` (what the `ffmpeg:` driver, like
go2rtc's, writes for a stream read by name) is answered once the pace of
the pictures is known, 4 s at most: three gaps after the first picture a
source ever sent, at once from then on. Never later than a second before
that FFmpeg's own timeout, counted from its request, the source's start
included: the first `#timeout=N` the source says, which the relay reads in
the same `source=`, else the configuration's `ffmpeg.timeout` template (5 s
unless the file says another; a camera that took 2.5 s to answer is then
waited for 1.5 s more, one that took 4 s not at all). A relay URL written in a source
(`ffmpeg:rtsp://127.0.0.1:8554/x#video=...`) is read as go2rtc reads it,
with FFmpeg's guess.

Three things a client written against FFmpeg should know; all are FFmpeg's,
the same in front of go2rtc:

- **FFmpeg 7.1 copies no AAC read over RTSP** unless it is told
  `-copyinkf:a`. It marks none of those packets as a keyframe, a stream copy
  waits for one, and the output carries the picture with no sound (or nothing,
  for sound alone) while FFmpeg exits 0. Measured on 2026-12-06 with Debian
  13's 7.1.5, from go2rtc 1.9.15's RTSP server as from oxrtc's: `-t 5 -c copy`
  wrote 111 video packets and no audio, with `-copyinkf:a` 126 and 76. FFmpeg
  6.1 and 8.0 copy it as it is, and so does `stream.aac` read by 7.1.
- **FFmpeg 6.1 and 7.1 cannot RTP-mux AV1** (`[rtp] Unsupported codec av1`,
  measured on 2026-12-27 with Debian 13's 7.1.5): a camera simulated by
  `ffmpeg -f rtsp` publishing AV1 needs 8.0 (with `-strict experimental`, as VP9
  does on every version). oxrtc reads AV1 from any server that sends it; the
  `go2rtc_serves_av1...` row of `rtsp-client/tests/web_video.rs` probes the
  muxer and skips itself on 7.1 (the AV1 depacketizer is proven on captured
  packets by `oxrtc-depacketize`'s `web_video_rtp.rs`, which needs no muxer).
- **`frame=` of `-progress` with `-c copy`** is not printed by FFmpeg 6.1 (it
  counts encoded pictures only there; 7.1 and 8.0 count copied packets too).
  A reader that counts frames that way reads none with 6.1 from any server.
  `out_time_us` is printed by all three.
- **The first packet has no timestamp.** FFmpeg gives the first packet of an
  RTSP H.264 stream neither `pts` nor `dts`, whatever the server. oxrtc's first
  packet is a keyframe (the GOP cache), so a copy to MP4 starts with it and
  FFmpeg warns once, 6.1, 7.1 and 8.0 alike ("Timestamps are unset in a packet
  for stream 0", "Non-monotonic DTS ... changing to 1"); the recording is
  whole (101 packets in 4 s). In front of go2rtc the first packet is not a
  keyframe, the copy drops it and waits for the next one: no warning, and
  2.3 s recorded of the same 4.

## Telephony and PCM codecs: what the references do (F30 AUD1, D118)

Measured on 2026-12-14 on go2rtc 1.9.15 and MediaMTX 1.21.3, FFmpeg 8.0.1 standing in for a camera over RTSP
(`-rtsp_transport tcp`) in 59 cases: G.722, G.711, G.726 (both packings, four rates), L16 and L24 (8, 16, 44.1 and 48 kHz,
mono and stereo), 16-bit little-endian and 8-bit PCM (`pcm_s16le`, `pcm_u8`: FFmpeg sends them as a dynamic type with no
`rtpmap`), Speex, AMR-NB and Vorbis, plus 12 cases of 20 ms packets. For each case and reference: the camera's own RTP,
the reference's DESCRIBE and a window of its RTP (same bytes, byte-swapped, repacketised), FFmpeg reading the reference's
RTSP, the other outputs, and headless Edge 158 over WebRTC with the bench's beep detector. The instruments are
`bench/audio_refs/` (`run.py`, `flac.py`, `summarize.py`); the corpora (the camera's RTP and a window of each reference's,
JSON, gzip), the sources and the per-case results are in `crates/depacketize/tests/data/audio/` (`results.json` holds
every cell below; the PCM sources of the long cases are kept for 0.5 s only, see `fixtures.py`).

| Row | MediaMTX 1.21.3 | go2rtc 1.9.15 |
|---|---|---|
| G.722 (static type 9, no `rtpmap`) | relays `G722/8000` byte for byte; Edge negotiates `audio/G722` and the beeps are heard | the stream exists, but its DESCRIBE says `m= 0 RTP/AVP 96` / `a=rtpmap:96 9/0`: no audio media for a reader, and a WebRTC offer is refused (`codecs not matched: audio:9 => OPUS, G722, PCMU, PCMA, S16B, S16L`): `UnmarshalCodec` has no case for type 9 |
| G.711 | relays identically; Edge plays it | relays identically; Edge plays it |
| G.726, `AAL2-G726-xx` (FFmpeg `g726`) and `G726-xx` (`g726le`), 16 to 40 kbit/s | relays the RTP and the name, nothing decodes it: FFmpeg reads `adpcm_g726` / `adpcm_g726le` from it, a WebRTC offer is refused (`the stream doesn't contain any supported codec`) | the stream exists with no readable media; WebRTC refused (`codecs not matched: audio:AAL2-G726...`) |
| L16, 8 to 48 kHz mono and stereo | relays the samples identically but repacketises (same bytes, other packet sizes); static types 10 and 11 at 44.1 kHz are named `L16/44100/2` and `/1`; WebRTC answers `audio/L16` only when the browser's offer carries it: **Edge's own offer does not** (400 `codecs not supported by client`), with the L16 lines added to the offer Edge negotiates `audio/L16` (pt 100 to 107) and the beeps are heard at 8, 16 and 48 kHz; 44.1 kHz is refused (`unsupported clock rate`) | relays as `L16/<rate>` and converts for WebRTC to `PCMA` 8 kHz mono (every L16 row, beeps heard); `stream.mp4?mp4=flac` packs it as FLAC; a stereo 48 kHz source is described by that FLAC as mono at **96000 Hz** (FFmpeg reads `sample_rate 96000`, `channels 1`) |
| L24 | relays the samples identically; WebRTC refused (`unsupported LPCM bit depth`) | no readable media (`codecs not matched: audio:L24`) |
| `pcm_s16le`, `pcm_u8`: dynamic type, **no `rtpmap`**, `b=AS` set | the ANNOUNCE is refused: `invalid SDP: media 1 is invalid: clock rate not found` (18 of the 59 cases) | guesses the rate from `b=AS` (128 to 8000 Hz, 256 to 16000, 384 to 24000, 512 to 32000, 705 to 44100, 768 to 48000, 1411 to 44100 stereo, 1536 to 48000 stereo), byte-swaps and relays it as L16: right for `pcm_s16le` at a listed value, wrong for the others (`b=AS:256` is 16 kHz mono for it and 8 kHz stereo for the camera, `pcm_u8` is taken for 16-bit and plays as noise); any other `b=AS` (64, 352: `pcm_u8` mono at 8000 and 44100 Hz) falls through to a clock rate of **0** and **the process dies with `panic: runtime error: makeslice: len out of range` (`pkg/pcm/pcm.go:43`) as soon as a WebRTC viewer connects**: three of the cases above kill go2rtc (exit 2) |
| Speex, AMR-NB, Vorbis | relays identically (FFmpeg reads `speex`, `amr_nb`, `vorbis`); WebRTC refused | no readable media (`codecs not matched: audio:SPEEX`, `AMR`, `VORBIS`) |
| FLAC | no RTP payload exists (FFmpeg's RTP muxer refuses it); published over RTMP in FLV (`fLaC`) it is accepted and served as an `application` media with an `rtpmap flac/<rate>` line and as HLS fMP4 (`flac`, ffprobe reads it back); an HLS fMP4 source is pulled; WebRTC refused; its RTMP read ends in an I/O error | none of the five ways works: an FLV over HTTP (`streams: unknown error`), an RTMP pull, an HLS pull (`mpegts: wrong sync byte`: no fMP4), `ffmpeg:<file>` with or without `#audio=copy` (the RTP muxer); its own FLAC exists only as a packing of PCM for `stream.mp4?mp4=flac` |
| Other outputs of a PCM or G.711 source | HLS: `muxer instance not available` (no video); RTMP: G.711 yes, LPCM only at 5512, 11025, 22050 and 44100 Hz mono or stereo (`internal/protocols/rtmp/from_stream.go:423`, measured: 44.1 kHz L16 reads back as `pcm_s16le`, 24 bits are cut to 16), G.722 and the others closed with `the stream doesn't contain any supported codec` | `stream.mp4`, `stream.ts`, `stream.aac`: 500 (`codecs not matched`); `stream.mp4?mp4=flac` 200 for PCMA, PCMU, L16 and the little-endian PCM (not G.722, G.726, L24); `stream.flv` and `stream.m3u8?mp4` answer 200 with no bytes; the MSE socket answers `video/mp4; codecs="flac"` and sends FLAC fMP4 for G.711, L16 and the little-endian PCM (24 of the 59 cases), nothing for the others |

What this means for oxrtc (D118): the two references split the work. MediaMTX carries the largest set of codecs through
unchanged and decodes none; go2rtc decodes and converts the G.711 and L16 family only. Neither gives a browser without
the codec a sound it can play for G.722 (go2rtc), G.726, L24, Speex, AMR-NB, Vorbis or FLAC, and MediaMTX's one
conversion-free path for L16 depends on an offer Edge does not make. The rows oxrtc must hold, and the one defect of
go2rtc it must not copy (a clock rate of 0), are listed in D118; the fixtures above are the contract tests' input.

## What each egress does when the shape changes (slate to source and back, F24A3, D169)

A stream whose source is away shows a slate in the same channel (D130); when the source returns, or goes again, its consumers are told a new track list. What
each egress does with it, read from the code (`crates/rtsp-server/src/reader.rs`, `crates/webrtc/src/session.rs`, `crates/api/src/{ws,mp4}.rs`, the HLS
and DASH playlists). **Measured on the real path: not yet** (P4 and P5 fill the last column with a real reader of each kind against a camera that drops and
returns in the same codec and in another).

| Egress | The shape is the same (kinds, codecs, clock rates, channels) | The shape changes | Measured |
|---|---|---|---|
| RTSP reader | goes on, the frames follow on the same session | the session ends (`stream tracks changed`), the client reconnects | pending |
| WebRTC | goes on | `set_tracks`; the session ends when the browser cannot be sent the new list | pending |
| MSE (`/api/ws`) | goes on | a new init segment | pending |
| MP4 over HTTP (`stream.mp4`) | goes on | the response ends (`the stream's tracks changed`) | pending |
| HLS, DASH | goes on | a discontinuity in the playlist | pending |
| Motion JPEG | goes on | goes on (pictures only) | pending |

The slate's parameter sets differ from the camera's even in the same codec; no egress above treats that as a change of shape, which is by kinds, codecs,
clock rates and channels.

## What openIVR relies on

The audit of 2026-11-16, read from openIVR's code at `c23aeee` (v2026.11.16.1),
one row per behaviour, checked against oxrtc and against the reference go2rtc
1.9.15 (`bench-bin/go2rtc-1.9.15/go2rtc.exe`, run on free ports with the
configuration openIVR writes). `go2rtc_manager.py` is `app/services/streaming/
go2rtc_manager.py`, `managed_server.py` is `app/services/ai/managed_server.py`.
Status: **ok** covered by a test that exists; **new** covered by a test added
by this audit; **fixed** a defect the audit found, with a test that failed
before; **R*n*** open, in the [ROADMAP](ROADMAP.md); **openIVR** a change on
openIVR's side of the switch (listed in the ROADMAP too).

### Process and lifecycle

| Behaviour | openIVR | oxrtc | Status |
|---|---|---|---|
| Spawned as `<bin> -config <path>`, the file written first, at every start | `go2rtc_manager.py:735` | `cli_tests.rs` (`-config`, `--config`, `-c`, `=`, a path with a space), `apps/oxrtc/tests/cli_run.rs` | ok |
| `-version` prints a line whose word after `version` is the version | `install.py:1627` (`version (\S+)`) | `cli::version_line`; `apps/oxrtc/tests/start.rs` `dash_version_prints_the_version_after_the_word_version` | new |
| Ready when `GET /api` answers 200 to the Basic credential, polled every 0.5 s, 10 s without progress | `managed_server.py:160-230`, `go2rtc_manager.py:116` | `routes.rs:132`; `e2e.rs` `wait_healthy` | ok |
| The listener on the API port is the child's own pid (a launcher stub would fail the start); on Linux `setpriv` execs oxrtc, same pid | `managed_server.py` `_listener_is_ours`, `process_guard.py:84` | one process, no launcher | ok |
| The log is on stdout, `HH:MM:SS.mmm LVL message`, the level the second word (`TRC DBG INF WRN ERR`); a line without one is relayed as a warning | `go2rtc_manager.py:72-110`, `:751` | `logging.rs`; `e2e.rs` `go2rtc_shaped` over every line | ok |
| Both pipes are drained for the life of the child; an unread pipe wedged go2rtc | `go2rtc_manager.py:751` docstring | `log_writer.rs`: a bounded, lossy queue that never blocks a worker (R25) | ok |
| A start that fails exits non-zero with the reason in its last lines (the 40 kept are quoted) | `managed_server.py` "exited immediately" | `e2e.rs` `a_port_in_use_exits_1_naming_the_address`, `no_credentials_no_start` | ok |
| Stop: `terminate()` on Windows, SIGTERM on Linux, 5 s, then kill | `managed_server.py:388-405` | `e2e.rs` `stop` (listeners and FFmpeg gone within 5 s); a Ctrl+Break to its console group, sent by a launcher child process as `run_all.py` sends one: exit 0 in a few ms with an FFmpeg held, "stopped" logged, listeners and FFmpeg gone (`ctrl_break.rs`, R14) | ok |
| The media server runs in a console group of its own (`CREATE_NEW_PROCESS_GROUP`), so the CTRL_BREAK `run_all.py` sends to the backend's group does not end it before its consumers | `go2rtc_manager.py:87-103` | `ctrl_break.rs` `ctrl_break_to_another_group_does_not_reach_it`: a break to another group ends that group's process and leaves oxrtc serving, with its FFmpeg | new |
| The child is put in a kill-on-close job object of the backend right after the spawn, and in a console group of its own: oxrtc's job for each FFmpeg is nested in that one | `process_guard.py:243`, `go2rtc_manager.py:85-102` | `killed.rs` `inside_its_parents_job_a_killed_oxrtc_still_takes_its_ffmpeg_along` (no `no job object` warning, FFmpeg gone) | new |
| A killed oxrtc takes its FFmpeg along (go2rtc's outlive it) | `run_all.py:448` kills them by name | `killed.rs` `a_killed_oxrtc_takes_its_ffmpeg_along_within_a_second` | ok |
| Each FFmpeg runs with no console and no `conhost.exe` beside it when `ffmpeg.bin` is the real binary's absolute path, as openIVR writes it, or a bare name whose first file in FFmpeg's `PATH` is it (`DETACHED_PROCESS`, D60; a launcher, or a name found nowhere in that `PATH`, keeps a hidden console: a detached launcher opens a visible one, D36); go2rtc's share its console | `go2rtc_manager.py` writes `ffmpeg.bin` | `console.rs` `ffmpeg_runs_with_no_console_host_beside_it` | new |
| Exit by itself: logged, restarted on the shared back-off, every stream registered again from the new file, holds forgotten | `managed_server.py:360-420`, `go2rtc_manager.py:1169` | openIVR's `tests/integration/test_go2rtc_process.py` against oxrtc, 4 of 4 (2026-11-15) | ok |
| Stale sweep: every process running exactly the binary's file is killed before a start and at a stop; `oxrtc-exec` is another file and never matched | `process_guard.py:50` | `oxrtc-exec` execs FFmpeg, so no stub outlives a stop | ok |

### Configuration written to `config/go2rtc.yaml`

| Behaviour | openIVR | oxrtc | Status |
|---|---|---|---|
| `api: {listen: 127.0.0.1:P, username: openivr, password: <derived>, local_auth: true}` | `go2rtc_manager.py:1840` | `apps/oxrtc/tests/openivr_files.rs` `what_openivr_writes_is_read_whole_and_without_a_warning`; `config.rs` `local_auth_true_is_what_oxrtc_does_and_false_is_not_followed` | new |
| `rtsp: {listen: 127.0.0.1:P}`, `webrtc: {listen: ":P", candidates: [<lan ip>]}` | `:1846-1862` | the same | new |
| `webrtc.ice_servers: [{urls: [stun:, turn:?transport=udp, turn:?transport=tcp], username, credential}]`, one entry, rewritten and the server restarted at each rotation (oxrtc needs no restart: `PUT /api/webrtc/ice`, **R44**, below) | `:1741-1757`, `main.py:321` | `openivr_files.rs` `the_ice_servers_openivr_writes_are_read_as_one_entry`; `app.rs` `the_ice_servers_reach_the_webrtc_server_as_openivr_writes_them`; `remote.rs`; the TCP URL's allocation by `turn_tcp.rs` (D21, **R39**: a session whose only path is the TCP-relayed one plays; both URLs allocate; a reset connection is made again; a release goes out on shutdown; refused credentials, a server that never answers and one that speaks HTTP; a 20 kB datagram from a viewer does not end the shared allocation) | ok |
| `ffmpeg: {bin: <Windows path>, h264: <template>, dedup_input: <template>}` | `:1863-1891` | `openivr_files.rs` (backslashes kept, both templates read) | new |
| `log.level` | `:1892` | `apps/oxrtc/src/logging/tests.rs` `levels` | ok |
| `streams:` in PyYAML flow style, sorted keys: a `_src`, a `_rec` and a public stream per camera, a `_sub` for a camera that declares a substream | `:1789-1806` | `openivr_files.rs` (five cameras, 16 streams; the server starts on the file and serves each of the 16 streams, the webcams' own sources included) | new |
| The same file after go2rtc saved it (block lists, a `preload:` section, credentials stripped): the same sources, the section warned and ignored | `go2rtc_manager.py:563-578` (why flow style) | `openivr_files.rs` `a_file_go2rtc_wrote_back_reads_the_same_streams` | new |
| The file is rewritten whole at every start, so a stream an API call added and go2rtc saved is gone: oxrtc never writes the file | `:1902-1925` | `config.rs`: "read, never written back" | ok |

### Sources of a stream

| Behaviour | openIVR | oxrtc | Status |
|---|---|---|---|
| `rtsp://user:pass@host:554/path#timeout=15`; `#timeout=` added only when the URL has no `#` | `go2rtc_manager.py:217-225` | `crates/rtsp-client/tests/fake_camera.rs`, `refused_credentials_are_auth_and_travel_decoded_outside_the_url` | ok |
| `http(s)://` camera (an MJPEG webcam: three of the owner's six cameras, two plain `http`, one `https`) as the only source of `camera_N_src`, with no `#` option | `camera_url.py:30`, `go2rtc_manager.py:1789`, `:217-225` | `crates/http-client` (`tests/webcam.rs`: stream, picture per request, Basic, Digest, redirects, stalls, the bounds; `tests/https.rs`; `multipart_tests.rs`); `crates/rtsp-server/tests/jpeg.rs` (FFmpeg decodes the RTP/JPEG to the same picture as the file, 4:2:0, 4:2:2, restart intervals, and with Huffman tables of the picture's own: FFmpeg's `-huffman optimal` and libjpeg's `optimize_coding`); `crates/rtsp-server/src/recode_tests.rs` (the scan coded again, symbol for symbol, on real files and on random blocks); `crates/http-client/src/connect_tests.rs` (an address that never answers does not use up the time of the next); `apps/oxrtc/tests/webcam.rs` (the binary, in openIVR's layout: `camera_N_src?video` read by ffprobe as `mjpeg,640,360`, the recorder's re-encode, `/api/streams` listing `video, recvonly, JPEG`, `frame.jpeg`, a WHEP viewer through the H.264 transcode, the recorder's hold refused for sound then taken on the video, no password in the log or the listing) | ok (R1, D19, R41); pictures RTP/JPEG cannot describe (progressive, 4:4:4, sides over 2040 pixels) **R42** |
| `rtsps://` camera, which the TLS policy `preferred` rewrites a camera to when it answers in TLS (the probe checks no certificate, the URL carries no option) | `tls_policy.py:235-300`, `go2rtc_manager.py:895-908` | `crates/rtsp-client/tests/rtsps.rs`: a camera with a self-signed certificate plays with the bare URL (the request line names `rtsps://`, no password in any request, media over TCP interleaved) and is torn down over TLS; `#verify` refuses it with the reason in the error and no RTSP request sent, accepts a certificate the configuration trusts for the host, refuses a trusted one made for another host; a port that speaks plain RTSP, a handshake that never ends and a camera that drops the connection are each named; the password of a camera that refuses it travels in the `Authorization` header only; the flags are checked at creation; `crates/net/src/tls_tests.rs`: a 1024-bit RSA signature (rustls refuses to verify it) and a certificate that is not DER are taken without `#verify` | ok (R8, D20); no key in the file for the extra roots or for a default of `#verify` yet |
| `rtsp://127.0.0.1:<own port>/camera_N_src?video#timeout=20`, and `…/camera_N_rec?audio=opus`: relays between streams | `:228-249`, `:402-428` | aliases (D14): `crates/core/tests/relay.rs`, `aliases.rs`; `start.rs` `a_loopback_url_on_our_own_port_is_read_in_process` | ok |
| `ffmpeg:camera_N_src#video=h264#width=1920#height=1080#timeout=20` with the `h264` template of the file. It feeds WebRTC viewers, so it is a live reader of `camera_N_src` (`&queue=live` in the URL the driver reads, 2 s) where go2rtc's lags up to 10 s on a loaded CPU, and, with FFmpeg 8.0 or later, it reads the relay with `-fpsprobesize 0` (no 20-picture frame-rate guess; a slow webcam's rate is in the relay's `a=framerate`, which FFmpeg reads since 8.0, D36: a webcam's transcode starts in 0.1-0.3 s where it took 0.75 s at 30 pictures a second and 20 s at one, with 28 MiB less, the output's rate as before): x264 given two threads when the template says none (D49): the three differences from go2rtc's own line, which `args_tests.rs` states | `:420-428` | `crates/ffmpeg/tests/transcode.rs` `a_stream_by_name_is_transcoded_to_h264_and_scaled`; `openivr_layout.rs`; `args_tests.rs` `a_video_transcode_of_a_stream_reads_its_input_as_a_live_reader`; `queue_class.rs` `a_video_transcode_that_falls_behind_is_cut_to_a_keyframe` (real FFmpeg, 6 s without reading, listed `live`, cut); `paused_reader.rs` `a_video_transcodes_input_is_cut_to_a_keyframe_after_5_s` | ok (R23b; not measured on a loaded Pi, phase D) |
| `ffmpeg:rtsp://127.0.0.1:P/camera_N_src#audio=opus#timeout=20`: the plain sound transcode, both tracks in, Opus out. openIVR records its output (`camera_N_rec`), so it stays a recorder reader (10 s): a sound cut to a keyframe is a hole in a file | `:395-399` | `transcode.rs` `pcma_from_an_rtsp_url_is_transcoded_to_opus`; `openivr_layout.rs`; `args_tests.rs` `a_transcode_with_sound_keeps_the_recorder_class`, `a_url_input_is_left_as_it_is`; `queue_class.rs` `a_sound_transcode_keeps_the_recorder_class` | ok |
| `ffmpeg:http://127.0.0.1:<port>/camera_N_src#audio=opus#input=dedup_input`: an endless WAV of G.711 at 16 kHz over HTTP/1.0, through the named input template; a `415` makes the run fail | `audio_dedup.py:228-247, 470-490`, `:1890` | `transcode.rs` `the_deduplicated_sound_served_over_http_is_transcoded_with_openivrs_input_template`, `a_deduplicator_that_answers_415_fails_the_run` | new |
| A stream's sources are tried in order and a failing one falls through to the next (the de-duplicated sound, then the plain one; the picture does not wait for the sound, nor for a sound its input declined that is waiting out its backoff: a webcam's viewer was answered after up to 8 s, D36) | `:362-399` | `crates/core/tests/fallback.rs` (`a_viewer_that_comes_while_a_declined_sound_waits_out_its_backoff_is_answered_at_once`) | ok |
| `camera_N_sub`: one source, never an `ffmpeg:` fallback | `:922-958` | as `_src` | ok |

### HTTP API

| Call | openIVR | oxrtc | Status |
|---|---|---|---|
| `PUT /api/streams?name=N&src=A&src=B`, 200 or 201 read as success; a `400` whose body holds `yaml:` makes openIVR rewrite the file and restart (no oxrtc answer says `yaml:`) | `:2094`, `:2156` | `routes.rs:147`; `routes.rs` `streams_put_get_delete` | ok |
| `DELETE /api/streams?src=N` for the stream and its `_sub`, `_rec`, `_src`; only the main one's `200` or `204` is read | `:979-993` | `routes.rs:168` | ok |
| `GET /api/streams`: `producers[].medias` strings (`"audio, recvonly, PCMA/16000"`, direction seen from the server), `producers[].receivers[].codec.codec_type` and `.packets` (omitted at 0), `consumers[].format_name == "preload"`, `consumers[].medias` (`"audio, sendonly, OPUS"`) | `:252-355` | `info.rs`; `routes.rs` `streams_json_shape` | ok |
| `GET /api/streams` gains `available`, `online` (MediaMTX's two words) and `sources[].slate` while a slate runs or one is set (F24P3); a slate is no producer: its `producers` entry keeps the `url` alone, so a client reading the go2rtc shape (Home Assistant's `go2rtc-client` takes `url`, openIVR's liveness takes `medias`) never reads it as a camera that delivers; `POST`/`DELETE /api/slate` has no equivalent in either reference (D215) | none (additive keys; go2rtc 1.9.15 and MediaMTX 1.21.3 have no maintenance slate) | `slate_routes.rs`, `routes.rs` `streams_put_get_delete` | new |
| `PUT /api/preload?src=camera_N_rec&audio=opus` and `&video=` (an empty value): `200` once the tracks are known, `500` with a reason when a wanted media cannot be produced, waited for up to 90 s; one at a time from openIVR, but oxrtc takes them in parallel | `:1328`, `:189` | `preload.rs` (every case) | ok |
| A preload of a stream that does not exist: go2rtc answers `500 streams: stream not found: N`. A `404` would be read as "no preload in this server" and every hold given up until the next restart (`_holds_unsupported`) | `:1089-1098` | `routes.rs:184`; `preload.rs` `a_preload_of_an_unknown_stream_is_a_500_not_a_404` | fixed |
| A second preload replaces the first once it holds; a failed one leaves the first | `:1119-1167` | `preload.rs` `a_new_preload_holds_before_the_old_one_is_released`, `a_replacement_that_fails_leaves_the_hold` | ok |
| `DELETE /api/preload?src=camera_N_rec`, the answer ignored | `:1548` | `routes.rs:213` | ok |
| `GET /api/frame.jpeg?src=camera_N_sub` (or `_src`)`&width=320`, `200 image/*` or nothing, 4 s, at most two at a time | `:1632-1647` | `routes.rs` `frame_jpeg_route`; `stills.rs`; `e2e.rs` `check_still`. A cold camera inside the 4 s is **R35** | ok |
| `POST /api/webrtc?src=camera_N`, `Content-Type: application/sdp`, the browser's offer (IPv6 candidates already filtered), `201`, the answer as `application/sdp` with an IPv4 host candidate | `:1662`, `streaming.ts:427-460` | `routes.rs` `webrtc_route`; `crates/webrtc/tests/whep.rs`; `e2e.rs` `check_whep` | ok |
| The answer names ONE stream for the picture and the sound (`a=msid`, `a=ssrc ... msid:`, `a=msid-semantic`), as go2rtc's does: a player that sets `srcObject = event.streams[0]` at each `track` event keeps its picture. openIVR's player took `streams[0]` until 2026-11-17 and was black with oxrtc 0.1.x; it now builds a stream of its own from the tracks, and plays either way | `streaming.ts` (`ontrack`) | `crates/webrtc/src/msid.rs`; `crates/webrtc/tests/one_stream.rs`; in a real browser, `bench/stream_check.py` (headless Edge) | fixed (W1, D30) |
| The offer's `User-Agent: openIVR-whep/<id>` is the consumer's `user_agent` in `GET /api/streams`; the consumer is `webrtc/whep` | `:1664`, `whep_sessions.py:19` | `routes.rs` `webrtc_route` and `streams_json_shape`; `whep.rs` | new |
| A `404` whose body says `stream not found` makes openIVR register that camera and retry once; a `500` whose body holds `streams:` is "camera unreachable" (503), any other failure a `502` | `:1701-1714` | `routes.rs` `webrtc_route` (the `404` and the `streams: …` `500`) | ok |
| An offer for a camera whose transcode is slow to start is answered, not refused: the owner's `camera_4` (an HTTPS Axis webcam, one picture a second) is H.264 only through `ffmpeg:camera_4_src#video=h264`, FFmpeg reads 20 of its pictures before it opens the input, and go2rtc answered after 28.6 s. openIVR waits 30 s for the answer (`timeout=30.0`), and a `500` is read as "camera unreachable" | `go2rtc_manager.py:1685-1760` (`whep_offer`, `_locked_whep_post`) | the answer waits 29 s, the subscription 28 s while a source is still starting and none has failed (`first_track_timeout`), the FFmpeg driver gives its transcode 30 s to its first frame (D27); a camera that refuses the connection is still answered at 8 s, one that does not answer at all when its attempt fails (16 s measured). Measured on the real camera 2026-11-16: answer 20.7 s, first picture a keyframe; `crates/core/tests/slow_start.rs`, `apps/oxrtc/tests/cold_transcode.rs`, `apps/oxrtc/tests/real_cameras.rs` (ignored: the owner's cameras) | fixed |
| A viewer's consumer goes when the browser closes its peer connection: go2rtc has no call to remove one, and openIVR relies on that (the `DELETE` of its own resource only forgets the session). oxrtc also has the call (R45): the `Location` of its answer takes a `DELETE` that frees the consumer at once, and a `PATCH` for trickled candidates, so openIVR's own `DELETE`/`PATCH` can forward them (below) | `whep_sessions.py:3-20`, `streaming.ts:536-560` | `whep.rs` (`client.stop(Control::Close)`: session and consumer gone); `crates/webrtc/tests/resource.rs`; `crates/api/tests/whep_resource.rs`; `e2e.rs` `check_session_resource` | ok |
| The session resource (R45, D23): `Location: /api/webrtc/<id>`, `PATCH` with `application/trickle-ice-sdpfrag` `204`, `DELETE` `200`, an unknown id `404`; an answer with the body and every header go2rtc clients read (`201`, `application/sdp`); a client that ignores `Location` plays as before | `whep_sessions.py`, `whep.py` (Q1-07) | `crates/api/tests/whep_resource.rs` (headers, media type, bounds, statuses, authentication, malformed ids stopped at the API); `crates/webrtc/tests/resource.rs` (an id per answer, 128 bits; a client whose candidates come by `PATCH` alone plays; a trickled candidate is checked by a full-ICE server and gets its TURN permission; a `DELETE` leaves no consumer and no session when it returns, the viewer is told, a second one is `404`; a session that ended by itself is `404`; unknown ids; ICE restart `200`; the bounds; a `DELETE` gives the caller's place back); `e2e.rs` `check_session_resource` (the binary over HTTP) | ok |
| The Basic credential on every call, the loopback ones included; none is `401` | `:744`, `:1840` | `routes.rs` `every_route_requires_authentication` | ok |
| The browser with no usable candidate in its offer (IPv6 filtered, mDNS names): the server never starts checks, and learns the viewer's address from its own | `streaming.ts:427` | ICE-lite, R27 `a_binding_request_reaches_its_session_and_teaches_it_the_route`; `candidates.rs:221` (an mDNS name is read and skipped); every test of `whep.rs` | ok |

### RTSP readers (`rtsp.listen`, TCP interleaved)

| Reader | openIVR | oxrtc | Status |
|---|---|---|---|
| The recorder's segmenter: FFmpeg, `-rtsp_transport tcp -timeout 20 s -fflags +genpts+discardcorrupt -i rtsp://127.0.0.1:P/camera_N_rec?video=copy&audio=opus` (or `?video=copy` for a camera held by its picture), `-map 0:v:0 -map 0:a:0?`; it must lose nothing when paused for seconds | `segmenter.py:405-436`, `:1959-1987` | `crates/rtsp-server/tests/ffmpeg.rs`; `paused_reader.rs` `a_reader_paused_5_s_loses_nothing`; `protocol.rs` `queries_select_the_described_media` | ok |
| The analysis decoder (OpenCV's FFmpeg and the Go sidecar's FFmpeg): `-rtsp_transport tcp -i rtsp://127.0.0.1:P/camera_N_sub?video&queue=live`, or `camera_N?video&queue=live` when no substream is read; the sidecar's FFmpeg (and the `ffprobe` that precedes it) reads `camera_N?video&queue=live` too (before R36: no query, and no class). It shows what it reads, so it wants the live budget (2 s), not the recorder's (10 s) | `go2rtc_manager.py:1989-2042`, `frame_capture.py:245-275`, `sidecar/internal/source/stream.go:330-390` | `queue=live` (D18): `paused_reader.rs` `a_reader_that_asks_for_the_live_queue_is_cut_to_a_keyframe`. openIVR says `?video&queue=live` since `v2026.11.16.4` (`analysis_url()`, and `capture_url()` for the sidecar); FFmpeg and OpenCV send the query in `DESCRIBE` (measured). Reviewed 2026-11-16 with the real readers on the binary: `apps/oxrtc/tests/openivr_analysis.rs` (real FFmpeg and ffprobe on both URLs: the picture alone, listed as `queue: live` while it reads, `recorder` without the key, and the reference go2rtc 1.9.15 answering the same URL), `openivr_readers.rs` `the_analysis_decoders_url_is_the_picture_alone_read_as_a_live_reader`, `ffmpeg.rs` `ffmpeg_reads_the_analysis_url_as_a_live_reader` | ok (R36) |
| The sound de-duplicator: its own RTSP session (`audio_dedup.py`): the picture described alone on a connection kept open, the plain URL on a second, the sound alone set up on the channel pair twice its section's index, `PLAY` on the URL without the trailing slash, `OPTIONS` in-band every 20 s, `User-Agent: openIVR-audio` | `audio_dedup.py:140-460` | `crates/rtsp-server/tests/openivr_readers.rs` `the_sound_deduplicators_session_carries_the_sound_alone`, every step replayed | new |
| No query: every track the stream can give, the picture first (the capture sidecar's `camera_N`); a query naming one media excludes the other. **Differs from go2rtc on openIVR's layout** (measured 2026-11-16, 1.9.15, the three streams openIVR writes for one camera with sound): `rtsp://…/camera_N` and `…/camera_N?video&audio` answer the picture alone, the sound being started only by a consumer that names its codec (`audio=opus`, a browser's offer); oxrtc answers both. The sidecar's FFmpeg drops the sound (`-an`), so the cost is the sound transcode it starts when nothing holds `camera_N_rec` with sound, and on a camera with no sound a DESCRIBE that waits for the sound's walk (measured cold: 7.7 s in oxrtc, 12.0 s in go2rtc, so not a regression). The sidecar's URL says `?video&queue=live` since openIVR `v2026.11.16.4` (R36), so the sound is no longer asked for | `go2rtc_manager.py` `capture_url()`; `capture_sidecar.py`, `main.py` (`_start_capture_sidecar`) | `protocol.rs` `queries_select_the_described_media` | ok (R36) |
| A camera restarted or a sound transcode restarted under a steady picture does not move a long-lived reader's clock; sender reports dated by arrival | `segmenter.py:370-395` | `crates/rtsp-server/tests/timeline.rs` (D12) | ok |
| A reader asking for a source that is still cold waits for its tracks; the first reader decides nothing about the order | `go2rtc_manager.py:228-249` | `crates/core/tests/fallback.rs` `the_first_track_list_arrives_within_the_deadline_of_the_subscribe_call`; tracks always video first | ok |

### RTSP credentials (R28): what each openIVR reader would need

openIVR sets no `rtsp.username` (`go2rtc_manager.py:1880`: the `rtsp:` section
holds `listen: 127.0.0.1:P` only), so with the file it writes today **nothing changes**
and every reader below works with the URL it builds. If the owner sets a pair
(by hand, or later from the settings), the readers must carry it; none does
today, because go2rtc never asked of loopback. In oxrtc's terms (checked: the
server's tests read each shape with real FFmpeg and the two raw sessions):

| Reader | URL built at | Carries a credential? | With `rtsp.username` set |
|---|---|---|---|
| Recorder segmenter (FFmpeg) | `go2rtc_manager.py:2010` `recording_url` | no | `rtsp://user:pass@127.0.0.1:P/camera_N_rec?...`; FFmpeg answers the challenge itself (Digest) |
| Analysis decoder, OpenCV and the sidecar's FFmpeg and `ffprobe` | `:2062` `analysis_url`, `:1976` `relay_url`, `:2067` `capture_url` | no | the same, userinfo in the URL; the sidecar passes `RelayURL` whole to FFmpeg and to `ffprobe` (`sidecar/internal/source/stream.go:344`, `:415`), so it needs no change, but its logs and OpenCV's must not print the URL |
| The sound de-duplicator's raw session (`audio_dedup.py:506`, `_connect`) | its own sockets, no FFmpeg | no | it must send `Authorization: Basic <base64(user:pass)>` on every request (oxrtc accepts Basic from the first request, no challenge needed; a `401` ends the session) |
| `ffmpeg:` sources inside the media server (`go2rtc_manager.py:400`, `:259`, `:436`) | written in the stream sources | n/a | nothing: oxrtc gives each run its own credential (above), and the plain `rtsp://127.0.0.1:P/...` sources are in-process |
| `rtsp.local_auth: false` | `rtsp:` section of the file | n/a | go2rtc's rule: loopback readers need nothing, everyone else the pair |

The lowest-risk way to protect a machine whose RTSP port is reachable from the
LAN, with no change to any openIVR reader: `rtsp.username`/`rtsp.password` with
`rtsp.local_auth: false`. The way that also covers a local process (SSRF through
the backend, another account): the pair, `local_auth` left at `true`, and the
three URL builders above adding the userinfo (one helper, so the password is
written once and redacted by `app/core/redact.py` like a camera's).

### openIVR's side of the switch (changes in openIVR, not in oxrtc)

| Behaviour | openIVR | What must change | Status |
|---|---|---|---|
| openIVR's `DELETE`/`PATCH` of its own session (`whep_sessions.py`, `whep.py`, Q1-07) cannot free or feed go2rtc's consumer, which goes only when the peer connection closes | `whep.py:124` (`Location`), `go2rtc_manager.py:1672` (`whep_offer`, which returns the answer only) | with oxrtc, `whep_offer` keeps the `Location` of the media server's `201` (a path, `/api/webrtc/<id>`) beside its own session id; openIVR's `DELETE` sends `DELETE` there (a `404` is "already closed"; any other failure is logged and the session forgotten as today), its `PATCH` forwards the `application/trickle-ice-sdpfrag` body (`204`; `200` with a fragment when it restarted ICE, D256). With go2rtc there is no `Location` and nothing changes. The `User-Agent` mapping stays as the fallback. The id is a capability: not logged | oxrtc side done (R45); **openIVR** not yet |
| A rotation of the TURN credentials restarts the media server: `set_ice_servers` returns `True` for a pair that differs, then `restart()`, which cuts every recording and every live view for a few seconds, at most once per credential lifetime (24 h by default) | `main.py:321` (`_apply_turn_credentials`), `go2rtc_manager.py:1764` (`set_ice_servers`), `:817` (`restart`) | with oxrtc, after `set_ice_servers` returned `True`, `PUT /api/webrtc/ice` with the entry it just remembered (`ice_servers()`, a JSON list, Basic credential as every call) instead of `restart()`; an answer other than `200` (go2rtc's `404`, a failed call) falls back to the restart, which is correct for both servers. The file is still rewritten at the next start from the same `_ice_servers`. oxrtc side done (R44, D22): the call, the retirement of the old allocation, the tests in `crates/webrtc/tests/remote.rs` (`new_credentials_serve_new_sessions_and_the_old_session_keeps_playing`: a session made before keeps playing, one made after is allocated with the new user name; `the_old_allocation_is_released_once_its_last_session_ends`; `refused_new_credentials_leave_the_old_allocation_offered`; `retired_allocations_are_bounded`), `crates/api/tests/ice.rs`, `apps/oxrtc/tests/ice_update.rs` | oxrtc done; **openIVR** the call in `_apply_turn_credentials` (R44) |
| The running version is compared with `deps/GO2RTC_VERSION` and a warning says to run `install.py` to replace `bin/go2rtc`; the system page shows the version as `go2rtc` | `go2rtc_manager.py:767-787`, `system.py:159-169` | oxrtc reports `0.1.0`: the check must name the server it expects (a spurious warning at every start otherwise). Done in openIVR `v2026.11.16.5` (`c0dcb7c`): the program is told by its binary's name (`app/services/streaming/media_server.py`: `oxrtc*` is oxrtc), each is compared with its own pin (`deps/GO2RTC_VERSION`; `deps/OXRTC_VERSION` is `0.1.0` since R38, and with no pin file nothing is warned), the warning names the server, and the system page row keeps the id `go2rtc` with the running server's name and version. Still naming go2rtc, listed in openIVR's ROADMAP: the live view's subtitle and `updates.warnGo2rtc` (14 languages) and the licence page's component row | ok (R37) |
| `install.py` downloads go2rtc by a pinned version and checks its SHA-256 (`deps/GO2RTC_SHA256SUMS`); `Dockerfile` does the same | `install.py:1525-1700`, `Dockerfile:97-123` | an oxrtc archive per platform (`oxrtc` and, on Linux, `oxrtc-exec` beside it) with its own pin; a release of a private repository cannot be downloaded without a token. Done in openIVR `v2026.11.16.7` (`522da7d`): `install_oxrtc()` (a step after go2rtc, optional, never fatal) reads `deps/OXRTC_VERSION` (`0.1.0`), fetches `oxrtc-v<version>-<windows-amd64.zip, linux-amd64.tar.gz, linux-arm64.tar.gz>` from `$OXRTC_RELEASE_SOURCE` (a directory or an `https://` folder) or the line of `deps/OXRTC_SOURCE`, deletes an archive whose SHA-256 is not the one in `deps/OXRTC_SHA256SUMS`, installs nothing from a Linux archive that lacks `oxrtc-exec`, and renames `oxrtc` and `oxrtc-exec` into `bin/` together (the notices go to `bin/oxrtc-licenses/`); the version is read by go2rtc's own reader (`oxrtc version 0.1.0 windows/amd64`); `python -m app.scripts.pin_oxrtc_release <release directory>` writes the two pin files from a `release_local.py` output and refuses to re-pin a version to other bytes. Run end to end here on the three real archives (Windows: `bin/oxrtc.exe -version` prints `oxrtc version 0.1.0 windows/amd64`; Linux: both executables placed, not run). Still open: **where the archives are published** (owner question 2: `deps/OXRTC_SOURCE` is empty, so a fresh clone installs nothing and keeps go2rtc until it is filled; the pinned archives are `oxrtc-release/v0.1.0/` beside the repositories, built from `489b3b2`), and the `Dockerfile` stage (no Docker here) | done, source open (R38) |
| `run_all.py` kills stale processes by image name on Windows (`ffmpeg.exe`, `go2rtc.exe`) and by project ownership elsewhere | `run_all.py:405-460, 985-995` | add `oxrtc.exe` (and `oxrtc-exec`) to both. Done in openIVR `v2026.11.16.5`: `taskkill /IM oxrtc.exe` beside `ffmpeg.exe` and `go2rtc.exe` (`WINDOWS_STALE_IMAGES`, `kill_windows_images()`), and `is_stale_project_process` recognises a process whose image starts with `go2rtc` or `oxrtc` (`oxrtc.exe`, `oxrtc-exec`) when it belongs to the checkout; pinned to the backend's list by `test_the_list_agrees_with_the_one_the_backend_reads`. The taskkill is by image name, as go2rtc's was, so it also reaches an oxrtc of another checkout or of a bench | ok (R37) |
| `/health` reports `checks.go2rtc`, and the updater warns when it is `false` | `main.py:1363`, `updater/runner.py:69` | a key named after go2rtc: a rename is a change of both sides, otherwise nothing | ok |
| The first run of a new executable on Windows: Windows Defender Firewall asks, per program path, whether `oxrtc.exe` may listen (the rule go2rtc has is `go2rtc.exe`'s, at its path; the owner's machine holds one such rule per copy that ever listened). An unanswered prompt on a machine that starts the NVR at logon leaves the WebRTC port (`webrtc.listen`, TCP and UDP) closed to every other device on the LAN, while a browser on the same machine still plays: the phone and the other PCs lose the live view and nothing in either log says why | `go2rtc_manager.py:1846` (`webrtc.listen`), `install.py` (no firewall step) | nothing in oxrtc can answer it: a rule is the installer's (`netsh advfirewall firewall add rule name="oxrtc" dir=in action=allow program=<bin\oxrtc.exe> enable=yes profile=private,public`, administrator) or the operator's click | **R40** |

## Native control API v1 against MediaMTX's `/v3/paths` (F21C1, D99)

A path item of MediaMTX 1.21.3 (`GET /v3/paths/get/cam`, an FFmpeg publisher and one RTSP reader, measured 2026-12-14)
and what `GET /api/v1/streams/cam` answers for the same camera. go2rtc 1.9.15 has no equivalent route (its
`GET /api/streams` is one unbounded object per name).

| MediaMTX `/v3/paths/get` | oxrtc `/api/v1/streams/{name}` | |
|---|---|---|
| `name` | `name` | same |
| `confName` | none | oxrtc has no path patterns yet (F24) |
| `ready`, `available`, `online` (booleans) | `available`, `online` (booleans), as `GET /api/streams` | `available` is MediaMTX's (`ready` is its deprecated twin, not repeated). `online` means a source delivers its own media: a configured camera nobody reads is `online: false`, where MediaMTX (and `GET /v3/paths/get`, which follows it) says `true` |
| `readyTime`, `availableTime`, `onlineTime` | none | **missing**: the hub does not date a stream's states (ROADMAP F21C1) |
| `source{type,id}` (`rtspSession`, `rtspSource`...) | `source{type,index}`: the URL's scheme and its place in `sources` | no id until the sessions registry (F21O1) |
| `tracks` (`["H264"]`) | `tracks[].codec` | |
| `tracks2[].codec`, `codecProps{width,height,profile,level}` | `tracks[]`: `codec`, `codec_string`, `width`, `height`, `profile`, `level`; sound: `sample_rate`, `channels` | same words (`Baseline`, `3`); read from the SPS |
| `readers[{type,id}]` | `consumers{kind: count}` | **missing**: ids wait for F21C2 |
| `inboundBytes`, `outboundBytes`, `inboundFramesInError` | `inbound_bytes`, `outbound_bytes`, `inbound_frames_in_error` | |
| `bytesReceived`, `bytesSent` (deprecated duplicates) | none | not copied |
| a list: `{itemCount, pageCount, items}`, `page`, `itemsPerPage` | `{item_count, page_count, items}`, `page`, `per_page` | MediaMTX unbounded (a million answered whole), oxrtc 1 to 1,000 and refused above |
| `400 {"status":"error","error":"strconv.ParseUint: parsing \"abc\"..."}` | `400 {"status":"error","error":"page is invalid"}` | oxrtc never echoes the value |
| `404 {"status":"error","error":"path not found"}` | `404 {"status":"error","error":"unknown stream"}` | |
| `/v3/info {version, started}` | `/api/v1/info`: `oxrtc_version`, `go2rtc_api_version`, `started`, `uptime_seconds`, `build_target`, `features` | a superset |

## One file, both sections: `streams:` with `paths:` (N-PATHS-REGEX PF2, D196)

A go2rtc file runs as written, and so does a MediaMTX path section (`paths:` and `pathDefaults:`, copied from a
`mediamtx.yml`); a file may hold both. A literal `paths:` entry that gives a source is a stream; a name in both
sections is one stream (sources from `streams:`, settings from `paths:`) and giving it sources twice is refused. A
`paths:` source is pulled and held from the start as MediaMTX does (`sourceOnDemand: no`, its default), a `streams:`
source waits for a reader as go2rtc's does, and a `sourceOnDemand` the file writes decides for both. Where oxrtc
refuses what MediaMTX accepts: a source template naming a group its pattern lacks (`~^cam(\d+)$` with `$G2`, or a plain
name with `$G1`), measured accepted by 1.21.3 and refused when the file is read. Patterns and `all_others` are read and
checked and do not serve a name yet.

## Runtime paths: `GET /api/paths` against MediaMTX's `/v3/paths` (N-PATHS-REGEX PA1, D148)

MediaMTX 1.21.3's `GET /v3/paths/list` and `/v3/paths/get/<name>` recorded from the binary
(`scripts/paths_golden_diff.py record`: eight publications that between them carry H.264 at two profiles, H.265, Motion
JPEG, VP9, AV1, AAC, G.711 of both laws, Opus and 16-bit PCM, one FFmpeg reader, and a configured on-demand source nobody
reads), committed in `crates/api/tests/data/paths_api/`; `crates/api/tests/paths_api.rs` reads each golden into oxrtc's
model and writes it back to the same JSON, so a key, a type or a null that differs fails there. What the binary does that
the documentation does not say, measured:

- a path nobody reads whose source is configured is listed `online: true, available: false` with `source:
  {"type":"rtspSource","id":""}`, no track and `readyTime: null`: `online` means "a source is attached", not "it is
  playing";
- every key is always present (Go's encoder here has no `omitempty`): a codec with no properties is `"codecProps":
  null`, a path with no track `[]`;
- the times are RFC 3339 in the host's local zone with up to nine fraction digits (`2026-12-15T01:34:14.7792058+01:00`);
  oxrtc's will be UTC with milliseconds when it dates its states;
- the H.264 profile is named by `profile_idc` alone (`Baseline` whatever the constraint flags: no `Constrained
  Baseline`), an unnamed one is the number, the level is `level_idc / 10` and a dot and the rest unless the rest is 0 (level
  1b is `0.9`); an H.265 level is `general_level_idc / 30` with one decimal; AV1's `width` and `height` are always 0;
- a number of the query is `strconv.ParseUint(s, 10, 31)`: `-1`, `+5`, `1_0` and `abc` are `strconv.ParseUint: parsing
  "<value>": invalid syntax`, `2147483648` is `... value out of range`, `itemsPerPage=0` is `invalid items per page`, an
  empty value is the default, a page past the end is an empty list with the real `pageCount`.

| MediaMTX `/v3/paths/list` and `get` | oxrtc `GET /api/paths[?name=]` | |
|---|---|---|
| every key above | every key above, in the same order, same JSON types | same |
| `readyTime`, `availableTime`, `onlineTime` | `null` | **missing**: the hub does not date its states (ROADMAP, PC6) |
| `confName` the pattern, `all_others` | the stream's name | until the path table resolves patterns (PC3) |
| `source.type` of a publisher: `rtspSession`, `rtmpConn`, `srtConn`, `webRTCSession` | the same words, by the protocol the publisher came in on | same |
| `source.type` of a configured source: `rtspSource`, `rtmpSource`, `hlsSource`, `srtSource`, `mpegtsSource`, `rtpSource`, `webRTCSource`, `moqSource`, `rpiCameraSource` | the same words by scheme (`rtsps`, `rtspx` are `rtspSource`); any other scheme is `<scheme>Source` | oxrtc has sources MediaMTX has none of (`ffmpeg:`, `onvif:`, `exec`...) |
| `readers[].type`: `rtspSession`, `rtspsSession`, `webRTCSession`, `hlsSession`, `rtmpConn`, `srtConn`, `moqSession`, `hidden` (never listed) | the same words by kind; `<kind>Session` for a reader only oxrtc has (`mp4`, `mjpeg`); its own probes, preloads, keep-alives and talk lines are not listed | |
| `readers[].id` a random UUID | a UUID of the stream and the reader, stable | |
| `tracks`, `tracks2[].codec` the label (`H264`, `MPEG-4 Audio`, `M-JPEG`, `G711`, `LPCM`...) | the same labels; E-AC-3, which MediaMTX has no format for, is `E-AC3` | |
| `tracks2[].codecProps` read from the SPS, the SDP or the config | read from the track's parameter sets: H.264 and H.265 the SPS (size, profile, level), AV1 the sequence header's profile, level and tier (zeros when it carries timing information), VP9 the profile, sound the track's rate and channels | |
| a list is unbounded (`itemsPerPage` up to 2^31-1) | 1 to 1,000, refused above, not cut | a page of a million paths is a million items in one answer; the native control API v1 has the same bound |
| the error echoes the value it refused, in full | the value quoted at 64 characters | |
| `inboundBytes` and the others reset when a source restarts | cumulative since the stream was made (the hub's counters) | |
| `GET /v3/paths/get/<name>` | `GET /api/paths?name=<name>`; `/v3/...` itself is PA4's | |

## Path configuration: `/api/paths/config` against MediaMTX's `/v3/config/paths` (N-PATHS-REGEX PA2, D191)

Measured on MediaMTX 1.21.3 (`GET /v3/config/paths/get/<name>` and `/v3/config/pathdefaults/get` recorded into
`crates/api/tests/data/paths_api/config_*.json`; `crates/api/tests/paths_config.rs` replays the sequence of calls).

| MediaMTX | oxrtc | |
|---|---|---|
| `GET .../paths/list`, `get/<name>`: every key with its value in force, `name` first | the same keys and JSON types, held to the goldens; the keys of oxrtc's own (`sources`, `allowCaptureInHost`, `captureHosts`, `maxDynamic`) come with them | the legacy per-path credentials (`readUser` ...) are in neither |
| a duration is `10s`, `1h0m0s`, `2d`, `1d12h0m0s`, `""` for zero; a size `50M`, `1.5G`, `0B` | the same, by the same rules (`bytefmt.ByteSize`, `time.Duration.String` with a day unit) | same |
| `add`, `replace`, `patch`, `delete`, the defaults: status and words | the same (`path already exists`, `path not found`, `path configuration not found`, `json: unknown field "x"`, `json: cannot unmarshal ...`, `invalid path name '...'`) | same |
| a value the file's rules refuse: the rule's words, sometimes quoting the value (`time: invalid duration "xx"`) | the rule's words from the file's parser, never quoting the value | differs, on purpose: a value can be a password |
| a patch that fails stays in the running configuration; every later change fails with its error | a failed change changes nothing | **better** (measured: a `source` of `<redacted>` poisons MediaMTX until restart) |
| passphrases, bearer tokens and credentials returned as they are | `<redacted>`; sent back as shown, kept | **better** |
| any `Content-Type`, no switch, no bound beyond Go's | `application/json` (`415`), `api.allow_path_changes` (`403`), 64 KiB, 20 changes a minute per address (`429`), 1024 entries | stricter, on purpose |
| every key of the path struct settable, hooks and `recordPath` included (a command runs as the server's user) | the hooks, `recordPath`, `alwaysAvailableFile`, `rpiCameraTuningFile` and `forward` keep the file's value: `403` naming the key | **better**, on purpose (D191) |
| a `source` is checked as the file's rules do, an unsupported scheme at start | each source is also handed to the hub's check (`exec:`, `file:`, a bad URL, a `$Gn` past the groups: `400`, source redacted) | same or better |
| the sizes `K` to `E` | the same (`P` and `E` added to the file's parser) | same |
| a size past 2^63 wraps | refused | D141 |
| the change reaches the running paths | yes, for which names exist and where they pull from (D250): an added entry plays, a deleted one ends its streams, a repointed one keeps its readers; the other settings of an entry wait for PC4 | same for sources; better on a repoint (MediaMTX ends the readers); the rest until PC4 |
| the file is never written | not yet written either (PF5 writes it when `allow_config_write` holds) | same until PF5 |
| `/v3/config/paths/...`, `/v3/config/pathdefaults/...` | PA4 mounts the same handlers under `/v3` | PA4 |

## Web video codecs: VP8, VP9 and AV1 on go2rtc 1.9.15 and MediaMTX 1.21.3 (F30 WEB1, D116)

What each reference does with the three codecs, measured on the binaries on 2026-12-14 (Windows, FFmpeg 8.0.1 as the
camera: libvpx, libvpx-vp9 and libaom-av1 pushed over RTSP TCP with `-strict experimental`, which FFmpeg's RTP muxer
requires for VP9 and AV1; headless Edge 158 with the bench's frame code). The clips, the scripts and the captures are
`bench/web_video/` and `crates/depacketize/tests/data/web_video/` (its README lists the files); the packets of every
reference are kept as JSON, the SDP and the answers as text. Nothing here is a ranking: one pass per cell on a PC with
other work running, so a first-picture time is a size of magnitude. WEB2 to WEB9 build oxrtc's side against this table.

### Over RTSP (what a reader or a second server receives)

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | FFmpeg 8.0.1's muxer (the camera) |
|---|---|---|---|
| DESCRIBE, VP8 | `VP8/90000`, no fmtp | `VP8/90000`, no fmtp | same |
| DESCRIBE, VP9 | `VP9/90000`, **no fmtp: no `profile-id` even for the 10-bit clip** | the same | no fmtp |
| DESCRIBE, AV1 | `AV1/90000`, `profile=0;level-idx=5;tier=0` as the camera wrote it | `level-idx=5; profile=0; tier=0`: re-written, other order, spaces after the semicolons | `profile=0;level-idx=5;tier=0` |
| the RTP | the camera's packets untouched (`vs_ffmpeg_loop`: 72 of 72, 89 of 89, 70 of 70 packets identical) | re-packetised: no packet identical, the same 50 pictures, payload at most 1440 bytes (1460 for the camera) | descriptors: VP8 X=1 with a 15-bit picture id, VP9 none (I=0, P=0, B and E only), AV1 Z, Y, W=1 |
| VP8 descriptor | as the camera's | X=0: no picture id, no TL0PICIDX | X=1, 15-bit picture id on every packet |
| VP9 descriptor | as the camera's | I=1 with a 15-bit picture id on every packet, P set on inter pictures, **V (a scalability structure) on the first packet of a key frame**, B and E | I=0, P=0 even on inter pictures |
| a reader that joins | gets the packets from the next key frame on: 39 to 101 packets arrive before it on a clip with a key frame every 2 s (1.2-1.3 s), 321 to 370 with one key frame in 10 s (8.8-9.0 s) | the same (39 to 98 packets, 1.2-1.3 s; 8.9 s with the 10 s group) | |
| ffprobe's track list | `vp8`; `vp9` Profile 0 and Profile 2 (`yuv420p10le`); `av1` Main, level 5 | the same | |

The 10-bit VP9 clip and the two-temporal-layer clip are relayed by both (ffprobe reads the profile from the bitstream, not
from the SDP). A key frame that changes the picture size (the `vp9_ressw` clip) goes through both unchanged: ffprobe reads
1280x720 after the switch.

### Over WebRTC (headless Edge 158, WHEP, the offer Edge builds itself and the same offer cut to one codec)

Edge's own offer lists VP8, VP9 profile-id 0, 2, 1 and 3, AV1 (`level-idx=5;profile=0;tier=0`), H.264 and H.265 lines
(`edge/edge_capabilities.txt`).

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| Edge's whole offer (`any`) | **plays all three**: VP8 (5 clips), VP9 profile 0 and 2, AV1: 0.2-3.1 s to the first picture on a clip with a key frame every 2 s, every presented picture read back through its frame code; but the answer lists **H.264 only** (payload types 102, 108, 118) while the RTP carries the camera's codec on the payload type of Edge's own offer, which Edge decodes (`getStats` says `video/VP8`, `video/VP9 profile-id=0`, `video/AV1`). The answer does not say what is sent: the browser plays it because it remembers its own offer, a client that reads the answer does not | **plays all three**, answer and media agree: `m=video ... 96`/`100`/`45` with `VP8`, `VP9` `profile-id=2` (the offer's type for the clip's profile), `AV1` `level-idx=5;profile=0;tier=0`; 0.9-5.4 s to the first picture, every picture read |
| the offer cut to one codec (`setCodecPreferences`) | **`500 unable to populate media section, RTPSender created with no codecs`** for VP8, VP9 (profile 0 and 2) and AV1, 14 of 14 runs: go2rtc's server registers only Opus, PCMU, PCMA, H.264 and H.265 (`pkg/webrtc/api.go:240-310`), so the answer works only when the offer also holds a codec it knows | `201`, the one codec |
| pictures lost to the viewer | 0 to 2 gaps in the frame code per 8 s run (7 in 14 runs), 1 freeze in 14 runs | VP8 6 gaps in 10 runs, AV1 12 in 6, **VP9 48 gaps and 5 freezes in 12 runs**; the VP9 path of MediaMTX is the one that drops pictures in Edge (`edge/edge_summary.json`) |
| a transcode to H.264 (go2rtc's documented row: a second stream `ffmpeg:cam#video=h264`, the offer cut to H.264) | plays: the answer waits 2.6-10.2 s for FFmpeg, the first picture comes 2.7-10.4 s after the offer, 168-201 pictures in 8 s, a freeze in 5 of 12 runs (the browser's own freeze counter); a second FFmpeg decode and an x264 encode per stream | none (MediaMTX has no transcode) |
| the 10-bit VP9 clip | plays (profile-id=0 in Edge's stats: the answer does not carry the clip's profile) | plays, `profile-id=2` in the answer |

Neither turns a PLI into a key frame: Edge's `pliCount` reached 1 to 3 in 8 s on a live clip and 7 to 46 in 14 s on one
that joined 4 s after the publisher; both relay a source's packets and keep no group of pictures to replay to a viewer
that joins late. What that costs is in the next table.

### A viewer that joins between two key frames (one key frame in 10 s, joined 4 s after the publisher started)

Three passes (go2rtc, Edge's whole offer: its cut offers are refused) or six (MediaMTX, whole and cut offer), 14 s each,
the offer POSTed 4 s after FFmpeg started publishing a 10 s clip that has its only key frame at the start of each loop.
The time is from the offer to the first picture Edge presented; nobody controls where in the loop the join falls, so the
spread is the group of pictures, not noise. `pliCount` is Edge's own counter at the end of the run.

| codec | MediaMTX: first picture | MediaMTX: PLIs | go2rtc: first picture | go2rtc: PLIs |
|---|---|---|---|---|
| VP8 | 4.5-13.1 s, median 8.8 s | 7-46 | 0.6-6.3 s, median 6.1 s | 2-28 |
| VP9 | 0.6-8.7 s, median 5.1 s | 2-40 | 1.7-7.4 s, median 5.0 s | 44-183 |
| AV1 | 1.0-8.7 s, median 4.4 s | 4-40 | 0.6-6.0 s, median 1.3 s | 1-25 |

Against 0.2-3.1 s on a clip with a key frame every 2 s: a viewer that joins a camera with a long group waits for it, and
13.1 s once is longer than the group (the first key frame after the join was not enough).

### HLS, MSE, `stream.mp4`, snapshots and recording

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| HLS | `stream.m3u8` answers `200` with an empty body for all three | VP9 and AV1: fMP4 and Low-Latency HLS (`#EXT-X-VERSION:10`, 2 s segments): `CODECS="vp09.00.10.08"` (profile 0), `"vp09.02.10.10"` (profile 2), `"av01.0.01M.08.0.110.01.01.01.0"`; the init segment holds `vp09` + `vpcC` or `av01` + `av1C` (`media/hls/*.init.mp4`, boxes dumped in `media/mediamtx__*.json`); the first segment decodes in ffprobe. **VP8: `500 muxer instance not available`** (`internal/protocols/hls/from_stream.go:27` lists AV1, VP9, H.265, H.264, Opus, MPEG-4 audio, KLV). The segment of the Low-Latency variant needs the session cookie: `401` without it |
| the `vpcC` level of VP9 | | `0x0a` (level 1.0) for a 640x360 clip: not computed from the picture (the VP9 level table puts 640x360 at 2.1 or above); `av1C`: marker/version `0x81`, `seq_profile` 0, level 1, the sequence header OBU as `configOBUs`, `initial_presentation_delay` 0 |
| MSE (`/api/ws`, `{"type":"mse"}`) | `{"type":"error","value":"mse: streams: codecs not matched: video:VP9 => video:H264, video:H265, audio:AAC"}`: the page (`www/video-rtc.js:24-30`) offers `avc1.*`, `hvc1.*`, `mp4a.*`, `flac`, `opus` and nothing for VP8, VP9 or AV1 | no MSE |
| `stream.mp4` | `500 streams: codecs not matched: video:VP9 => video:H264, video:H265, audio:AAC` (`pkg/mp4/muxer.go:35-95` knows H.264, H.265, AAC, Opus, MP3, PCM, FLAC) | no such output |
| `frame.jpeg` | `200` with an empty body | no such output |
| recording | none of its own | fMP4 recorder: VP9 (profile 0 and 2) and AV1 write `vp09`/`vpcC` and `av01`/`av1C` files that ffprobe reads (`vp9` Profile 2 `yuv420p10le`); **VP8 writes nothing**: `internal/recorder/format_fmp4.go:298` is `case *rtspformat.VP8: // TODO` (0 files in the run) |
| the stream API's track list | `/api/streams`: `codec_name` `vp8`, `vp9`, `av1` (`pkg/core/codec.go:60-72`) | `/v3/paths/get`: `tracks ["VP9"]`, `tracks2 [{codec, codecProps{profile}}]` (VP8: `codecProps null`; AV1: `{width 0, height 0, profile, level, tier}`: the size is not read) |

### What oxrtc has to match or beat (the inputs of WEB2 to WEB9 and of the CDC3 table)

- RTSP out: carry the camera's rtpmap and fmtp; AV1 fmtp in FFmpeg's and go2rtc's order (`profile=0;level-idx=5;tier=0`);
  write `profile-id` for VP9 (neither reference does: a reader cannot tell a 10-bit stream from the SDP).
- WebRTC: a negotiated answer (MediaMTX's way, and better than go2rtc's H.264-only answer that works through the
  browser's memory of its offer), the VP9 profile matched to the offer's own `profile-id` line, VP8, VP9 and AV1 together
  in one answer, no `500` for an offer cut to one codec (go2rtc's), and fewer lost pictures than MediaMTX's VP9 path.
- A viewer that joins late: both references make it wait for the next key frame (up to the whole group); oxrtc's cached
  group of pictures (`replay.rs`) is the way to be better, for the three codecs.
- HLS and recording: VP8 is a hole in MediaMTX (HLS refused, recorder TODO) and in go2rtc (no HLS, MSE or MP4 for any of
  the three); VP9 and AV1 fMP4 as MediaMTX writes them, with a `vpcC` level that follows the picture.
- MSE and `stream.mp4`: go2rtc offers none of the three; oxrtc's `MediaSource.isTypeSupported` list gains `vp09.PP.LL.DD`
  and `av01.P.LLT.DD` and the page asks the browser.

### RTSP in: what oxrtc's client does with the three (F30 WEB3, D193)

The references as cameras (measured in WEB1, above): go2rtc relays the camera's packets untouched; MediaMTX re-packetises them (no packet identical, the
same pictures). Both serve a reader the three codecs. oxrtc's client reads the packets either sends and turns them into frames:

| | oxrtc 0.3.0 reading go2rtc or MediaMTX |
|---|---|
| the track | `vp8`, `vp9`, `av1` rows of `codec_table.rs`; the parameters (size, profile, depth, sequence header) from the first key frame |
| a stream joined mid-GOP | nothing is handed on before a key frame (`own/run.rs`): no consumer is given a picture it cannot decode |
| a lost packet inside a picture | the picture and every one up to the next key frame are dropped |
| a resolution switch | the key frame says `new_parameters`: the track list is published again with the new size |
| the AV1 unit | no delimiter, every OBU sized, the sequence header first on every key frame (D193) |

Measured with FFmpeg 8.0.1's libvpx, libvpx-vp9 and libaom-av1 publishing over RTSP into each server (`crates/rtsp-client/tests/web_video.rs`): the
client hands on the encoder's own frames, byte for byte, and FFmpeg decodes them (go2rtc: 3 of 3, MediaMTX: 3 of 3). The packets of the three
sources (42 captures) and FFmpeg's muxer's packets for 31 clips all depacketize with no error.

## MPEG codecs and data tracks on the references (F30 MPG1, D119)

What go2rtc 1.9.15 and MediaMTX 1.21.3 do with MPEG-4 Visual, MPEG-1/2 video, MPEG audio (MP2, MP3), AC-3, E-AC-3,
AAC in LATM and a SMPTE ST 336 KLV track, measured 2026-12-14 on this PC by `bench/mpeg/matrix.py`: one FFmpeg 8.0.1
camera (`bench/mpeg/clips.py`: the clips carry the bench's frame code and beep) into MediaMTX as the camera server,
go2rtc relaying MediaMTX's RTSP answer, then every output of each server read by ffprobe, FFmpeg and a headless Edge
158. The fixtures (`crates/depacketize/tests/data/mpeg/`: the SDP each reader is given, the first packets as JSON,
one second of each elementary stream, ffprobe's oracle of it, the two KLV transport streams) are written by
`bench/mpeg/fixtures.py`; the tables below are rewritten from the run by `bench/mpeg/docs.py --update`. The cells
say what was measured, never what the sources suggest; where a cell is a reading of the sources, it says so.

**How a camera of each codec reaches the servers.** FFmpeg's RTP muxer sends MP4V-ES (dynamic type, `config=` and
`profile-level-id=1` in the fmtp), MPV (static type 32, no rtpmap), MPA (static type 14, no rtpmap, MP2 and MP3 alike)
and MP4A-LATM (`cpresent=0;config=...`). It has no payloader for AC-3, E-AC-3 or FLAC, and its MPEG-TS muxer refuses a
stream of E-AC-3 whatever its origin ("frame size not set", measured on a copied stream, on the Matroska copy and on
the encoder's own output). AC-3 and the KLV track therefore reach the servers as an MPEG-TS push into MediaMTX
(`source: udp+mpegts://`), and E-AC-3 only over enhanced RTMP (`eac3_refusal.py`).

**What a reader is told and what FFmpeg makes of it** (`rtpmap`, `static N` = the payload type is static and the answer
has no rtpmap; the FFmpeg column is `ffprobe` on the server's RTSP URL):

<!-- mpeg-table:rtsp -->
| clip | MediaMTX DESCRIBE | MediaMTX track name | FFmpeg on it | go2rtc DESCRIBE | FFmpeg on it |
|---|---|---|---|---|---|
| aac_48k_st | 96 MP4A-LATM/48000/2 | MPEG-4 Audio LATM | aac | 96 MP4A-LATM/48000/2 | no: no stream |
| ac3_51 | 96 AC3/48000/6 | AC3 | ac3 | 96 AC3/48000 | no: no stream |
| ac3_st | 96 AC3/48000/2 | AC3 | ac3 | 96 AC3/48000/2 | no: no stream |
| klv_async | 96 H264/90000<br>96 SMPTE336M/90000 | H264, KLV | h264+None | 96 H264/90000 | h264 |
| klv_sync | refused: the stream doesn't contain any supported codec, which are currently H265, H264, MPEG-4 Video, MPEG-1/2 Video,  | - | - | - | - |
| mp2_24k_mono | static 14 | MPEG-1/2 Audio | mp2 | 96 MPA/90000 | mp2 |
| mp2_44k_st | static 14 | MPEG-1/2 Audio | mp2 | 96 MPA/90000 | mp2 |
| mp3_cbr_22k_mono | static 14 | MPEG-1/2 Audio | no: ffprobe timed out after 25 s | 96 MPA/90000 | no: ffprobe timed out after 25 s |
| mp3_cbr_44k_st | static 14 | MPEG-1/2 Audio | mp3 | 96 MPA/90000 | mp2 |
| mp3_cbr_48k_st | static 14 | MPEG-1/2 Audio | mp3 | 96 MPA/90000 | mp2 |
| mp3_vbr_44k_st | static 14 | MPEG-1/2 Audio | mp3 | 96 MPA/90000 | mp2 |
| mpeg1_bf2 | static 32 | MPEG-1/2 Video | mpeg1video | 96 32/0 | no: no stream |
| mpeg2_422_bf2 | static 32 | MPEG-1/2 Video | mpeg2video | 96 32/0 | no: no stream |
| mpeg2_interlaced_bf2 | static 32 | MPEG-1/2 Video | mpeg2video | 96 32/0 | no: no stream |
| mpeg2_prog_bf2 | static 32 | MPEG-1/2 Video | mpeg2video | 96 32/0 | no: no stream |
| mpeg4_bf0 | 96 MP4V-ES/90000 | MPEG-4 Video | mpeg4 | 96 MP4V-ES/90000 | no: no stream |
| mpeg4_bf2 | 96 MP4V-ES/90000 | MPEG-4 Video | mpeg4 | 96 MP4V-ES/90000 | no: no stream |
<!-- /mpeg-table -->

**The other outputs, read by ffprobe** (`no: HTTP 5xx` is the server's own error status; `no: invalid data` is a 200
answer whose body FFmpeg cannot read; `none` = the recorder wrote no file):

<!-- mpeg-table:outputs -->
| clip | MediaMTX RTMP | HLS (low latency, fMP4) | HLS (mpegts) | recording fMP4 | recording MPEG-TS | go2rtc stream.mp4 | stream.ts | stream.flv | stream.aac | HLS mp4 | HLS ts |
|---|---|---|---|---|---|---|---|---|---|---|---|
| aac_48k_st | aac | aac | aac | mp4: aac | ts: aac | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| ac3_51 | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: ac3 | ts: ac3 | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| ac3_st | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: ac3 | ts: ac3 | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| klv_async | h264 | h264 | h264+klv | mp4: h264 | ts: h264+klv | h264 | h264 | None+h264 | no: HTTP 5xx | h264 | h264 |
| klv_sync | - | - | - | none | none | - | - | - | - | - | - |
| mp2_24k_mono | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: mp3 | none | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mp2_44k_st | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: mp3 | ts: mp2 | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mp3_cbr_22k_mono | no: ffprobe timed out after 25 s | no: HTTP 5xx | no: HTTP 5xx | none | none | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mp3_cbr_44k_st | mp3 | no: HTTP 5xx | no: HTTP 5xx | mp4: mp3 | ts: mp3 | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mp3_cbr_48k_st | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: mp3 | ts: mp3 | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mp3_vbr_44k_st | mp3 | no: HTTP 5xx | no: HTTP 5xx | mp4: mp3 | ts: mp3 | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mpeg1_bf2 | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: mpeg1video | ts: mpeg1video | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mpeg2_422_bf2 | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: mpeg2video | ts: mpeg2video | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mpeg2_interlaced_bf2 | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: mpeg2video | ts: mpeg2video | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mpeg2_prog_bf2 | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: mpeg2video | ts: mpeg2video | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mpeg4_bf0 | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: mpeg4 | ts: mpeg4 | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
| mpeg4_bf2 | no: I/O error | no: HTTP 5xx | no: HTTP 5xx | mp4: mpeg4 | ts: mpeg4 | no: HTTP 5xx | no: HTTP 5xx | no: invalid data | no: HTTP 5xx | no: invalid data | no: invalid data |
<!-- /mpeg-table -->

**What headless Edge plays**, each path in its own browser context, 10 s each (`bench/clients/codec_probe.mjs`;
`picture` is the first decoded frame, `sound` the first audible sample of the beep when no picture exists):

<!-- mpeg-table:browser -->
| clip | go2rtc webrtc | go2rtc mse (player list) | go2rtc mse (no codec named) | go2rtc hls fmp4 | go2rtc hls ts | go2rtc stream.mp4 | mediamtx webrtc | mediamtx hls (lowLatency) | mediamtx hls (mpegts) |
|---|---|---|---|---|---|---|---|---|---|
| aac_48k_st | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | plays, sound 298 ms | plays, sound 274 ms |
| ac3_51 | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| ac3_st | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| klv_async | plays, picture 2168 ms | plays, picture 1103 ms | plays, picture 1085 ms | plays, picture 1148 ms | no: fragParsingError | plays, picture 1898 ms | plays, picture 2958 ms | plays, picture 663 ms | plays, picture 305 ms |
| klv_sync | - | - | - | - | - | - | - | - | - |
| mp2_24k_mono | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mp2_44k_st | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mp3_cbr_22k_mono | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mp3_cbr_44k_st | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mp3_cbr_48k_st | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mp3_vbr_44k_st | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mpeg1_bf2 | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mpeg2_422_bf2 | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mpeg2_interlaced_bf2 | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mpeg2_prog_bf2 | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mpeg4_bf0 | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
| mpeg4_bf2 | no: WHEP 500 | no: codecs not matched | no: codecs not matched | no: empty playlist | no: empty playlist | no: format error | no: WHEP 400 | no: playlist HTTP 5xx | no: playlist HTTP 5xx |
<!-- /mpeg-table -->

**What this browser decodes on this PC** (MediaSource.isTypeSupported, canPlayType, WebCodecs, the WebRTC receiver's
list; `results/support.json`):

<!-- mpeg-table:support -->
| probe | answer |
|---|---|
| ua | Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/158.0.0.0 Safari/537.36 Edg/158.0.0.0 |
| mse | {"audio/mp4; codecs=\"mp3\"": false, "audio/mp4; codecs=\"mp4a.6B\"": false, "audio/mp4; codecs=\"mp4a.69\"": false, "audio/mp4; codecs=\"mp4a.40.2\"": true, "audio/mp4; codecs=\"ac-3\"": false, "audio/mp4; codecs=\"ec-3\"": false, "audio/mp4; codecs=\"mp4a.A5\"": false, "audio/mp4; codecs=\"mp4a.A6\"": false, "audio/mp4; codecs=\"opus\"": true, "audio/mp4; codecs=\"flac\"": true, "audio/mpeg": true, "video/mp4; codecs=\"mp4v.20.9\"": false, "video/mp4; codecs=\"mp4v.61\"": false, "video/mp4; codecs=\"mp4v.6A\"": false, "video/mp4; codecs=\"mp4v.20.240\"": false, "video/mp4; codecs=\"avc1.640029\"": true, "video/mp4; codecs=\"hvc1.1.6.L153.B0\"": true, "video/mp4; codecs=\"vp09.00.10.08\"": true, "video/mp4; codecs=\"av01.0.04M.08\"": true, "video/mp2t; codecs=\"avc1.640029,mp4a.40.2\"": true, "video/mp2t": true, "video/mpeg": false, "audio/mp2t": false} |
| canPlay | {"audio/mpeg": "probably", "audio/mp4; codecs=\"mp3\"": "probably", "audio/mp4; codecs=\"ac-3\"": "no", "audio/ac3": "no", "audio/mpeg; codecs=\"mp2\"": "no", "audio/mp2": "no", "video/mp4; codecs=\"mp4v.20.9\"": "no", "video/mpeg": "no", "video/mp2t": "no"} |
| webcodecs | {"video mp4v.20.9": false, "video mp4v.61": false, "video mp4v.6A": false, "audio mp3": true, "audio mp4a.6B": true, "audio mp4a.69": true, "audio ac-3": false, "audio ec-3": false, "audio mp4a.40.2": true, "audio opus": true} |
| webrtc | {"video": ["video/VP8", "video/rtx", "video/VP9 profile-id=0", "video/VP9 profile-id=2", "video/VP9 profile-id=1", "video/VP9 profile-id=3", "video/H264 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42001f", "video/H264 level-asymmetry-allowed=1;packetization-mode=0;profile-level-id=42001f", "video/H264 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f", "video/H264 level-asymmetry-allowed=1;packetization-mode=0;profile-level-id=42e01f", "video/H264 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=4d001f", "video/H264 level-asymmetry-allowed=1;packetization-mode=0;profile-level-id=4d001f", "video/H264 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=f4001f", "video/H264 level-asymmetry-allowed=1;packetization-mode=0;profile-level-id=f4001f", "video/AV1 level-idx=5;profile=0;tier=0", "video/AV1 level-idx=5;profile=1;tier=0", "video/H264 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=64001f", "video/H264 level-asymmetry-allowed=1;packetization-mode=0;profile-level-id=64001f", "video/red", "video/ulpfec", "video/flexfec-03 repair-window=10000000"], "audio": ["audio/opus minptime=10;useinbandfec=1", "audio/red", "audio/G722", "audio/PCMU", "audio/PCMA", "audio/CN", "audio/telephone-event"]} |
<!-- /mpeg-table -->

What the numbers say, with the line of the reference that explains each:

- **go2rtc relays an MPEG codec it does not know by name, and announces it unreadably.** `pkg/core/media.go:93-101`
  (`GetKind`) lists no MPEG-4 Visual, MPEG-1/2 video, AC-3, LATM or KLV, and `MarshalSDP` (`media.go:125-140`) writes the
  kind into the `m=` line: the reader is given `m= 0 RTP/AVP 96` and FFmpeg opens no stream (`no: no stream` above).
  MPEG-1/2 video is worse: go2rtc has no static type 32 (`pkg/core/codec.go:166-215`: the table stops before it), names
  the track `32` and announces `96 32/0`. MPEG audio is the exception: type 14 is named MP3 (`codec.go:182`, "MPA"),
  re-announced as the dynamic `96 MPA/90000`, and FFmpeg reads it.
- **go2rtc serves none of them anywhere else.** `stream.mp4`, `.ts`, `.flv`, `.aac` answer 5xx or an unreadable body;
  both HLS forms return an empty playlist; WebRTC answers 500 and the MSE socket an error, both
  `codecs not matched` (its WebRTC server registers only Opus, PCMU, PCMA, H.264 and H.265, `pkg/webrtc/api.go:244-310`,
  and its MSE player lists H.264, H.265, AAC, FLAC and Opus). The MPEG-TS demuxer reads only H.264, H.265, AAC, Opus
  (0xEB) and the Tapo G.711 types (`pkg/mpegts/demuxer.go:327-334`), so none of these can be pushed to it as TS.
  go2rtc's MP4 writer writes MP3 as an `mp4a` esds (`pkg/iso/codecs.go:86`, `WriteEsdsMP3`) and its FFmpeg template
  encodes `mp3` (`internal/ffmpeg/ffmpeg.go:109`), but a stream of MP3 gave no MP4, MSE or HLS answer here.
- **MediaMTX reads them all and relays them over RTSP.** Its RTSP and MPEG-TS publishers know MPEG-4 Video, MPEG-1/2
  Video, MPEG-1/2 Audio, AC-3, LATM and KLV (`internal/protocols/mpegts/to_stream.go:77-239`), keeps a static payload
  type static (14 and 32, no rtpmap) and gives AC-3 its channel count in the rtpmap (`AC3/48000/6`). It refreshes an
  MPEG-4 Video config from the stream (`internal/stream/format_updater.go:89-116`). FFmpeg decodes every one of
  these from MediaMTX's RTSP.
- **MediaMTX has no E-AC-3 at all.** `eac3_refusal.py`: a publisher pushing `ec-3` over RTMP is closed with
  `unsupported fourCC: 1700998451` (`0x65632D33`, "ec-3"); the TS reader has no case for it; go2rtc has no E-AC-3 in
  its sources either (searched: eac3, e-ac-3, ec-3).
- **MediaMTX's WebRTC and HLS carry none of them**: the WHEP answer is 400 `the stream doesn't contain any supported
  codec`; its HLS muxer carries AV1, VP9, H.265, H.264, Opus, LATM and AAC and, in the MPEG-TS variant only, KLV
  (`internal/protocols/hls/from_stream.go:66-197, 231, 311-368, 397`), so an MP3, MP2 or AC-3 stream's HLS is `muxer
  instance not available` (HTTP 500) and LATM plays. A KLV track is sent to a WebRTC viewer as the data channel
  `KLV` (`internal/protocols/webrtc/from_stream.go:824-852`; this probe asks for audio and video only, so the channel
  is not measured here).
- **MediaMTX's recorders**, in its own words (`log_notes` of each run): the fMP4 recorder writes `mp4v` (MPEG-4 Video:
  but `MPEG-4 Video streams with B-frames are not supported (yet)`, `format_fmp4.go:472-533`), MPEG-1 Video (`:534`),
  MPEG-1 Audio (`:715`, and `only MPEG-1 audio is supported`: the 24 kHz MP2 is refused) and AC-3 (`:765`); it labels a
  Layer II stream as `mp3` in the sample entry (ffprobe says `mp3` for the MP2 clips). The MPEG-TS recorder writes all
  of them, KLV included (`format_mpegts.go:404`). go2rtc records nothing of its own.
- **RTMP**: MediaMTX serves MP3 and AC-3 only (`internal/protocols/rtmp/from_stream.go:317-381`): MPEG-4 Video and
  MPEG-1/2 Video answer `the stream doesn't contain any supported codec, which are currently AV1, VP9, H265, H264,
  Opus, FLAC, MPEG-4 Audio (AAC), MPEG-1/2 Audio (MP3), AC-3, G711, LPCM`, MP2 `RTMP only supports MPEG-1 layer 3
  audio`, AC-3 an I/O error for FFmpeg's plain RTMP client (it must announce the `ac-3` FourCC), MP3 at 48 kHz an I/O
  error and at 22.05 kHz mono nothing (see next); MP3 plays at 44.1 kHz only here, FLV's rate field having no 48 kHz.
- **An MPEG-2 Layer III camera (22.05 kHz mono, FFmpeg's RFC 2250 payload type 14) gives neither server a packet**:
  MediaMTX logs `sync word not found: f36` and `invalid packet` on every packet, go2rtc relays what MediaMTX gives it
  (nothing). The camera's own RTP is kept (`mp3_cbr_22k_mono.camera.json`) so MPG3 reads the frames itself.
- **KLV**: with an H.264 picture in the same transport stream (`klv_async`, stream type 0x06, `KLVA` registration),
  MediaMTX keeps the track in RTSP (`SMPTE336M/90000`, media `application`), in its MPEG-TS HLS and in its MPEG-TS
  recording (ffprobe: `klv`, tag `KLVA`), and skips it over RTMP (`skipping track 2 (KLV)`); go2rtc ingests the SDP
  and drops the track from every answer it gives (its reader's SDP lists the H.264 picture alone). Every browser path
  plays the picture and none shows the data (the data channel `KLV` of MediaMTX's WHEP is not asked for by this
  probe). With the synchronous form alone (`klv_sync`, stream type 0x15 with a metadata descriptor, ST 1402) MediaMTX's
  MPEG-TS source gives up on every attempt: `the stream doesn't contain any supported codec, which are currently H265,
  H264, MPEG-4 Video, MPEG-1/2 Video, Opus, MPEG-4 Audio, MPEG-1/2 Audio, AC-3` (the message lists neither KLV nor
  LATM, which the code handles, so the list is stale; the refusal is of a stream with no other track or of type 0x15,
  the one clip cannot say which), and FFmpeg 8.0.1 reads that stream type as no codec at all. `bench/mpeg/udp_ts.py`
  sends such a file as it is.

**The reference cells of the codec matrix (CDC3 reads this table)**, each `go2rtc 1.9.15 / MediaMTX 1.21.3`, from the
tables above; `n/a` = the server has no such output:

| codec | RTSP read from it | WebRTC | MSE and `stream.mp4` | HLS | RTMP / FLV | recording |
|---|---|---|---|---|---|---|
| MPEG-4 Visual | relayed, SDP unreadable / relayed, decodes | no / no | no / n/a | no / no | n/a / no | none / fMP4 without B-frames, TS |
| MPEG-1/2 video | relayed as `96 32/0`, unreadable / relayed (static 32), decodes | no / no | no / n/a | no / no | n/a / no | none / fMP4, TS |
| MP2 | relayed as `96 MPA/90000`, decodes / relayed (static 14), decodes | no / no | no / n/a | no / no | n/a / no (Layer III only) | none / fMP4 (MPEG-1 rates only), TS |
| MP3 | as MP2 / as MP2 | no / no | no / n/a | no / no | n/a / 44.1 kHz only | none / fMP4, TS |
| AC-3 | relayed, SDP unreadable / relayed, decodes | no / no | no / n/a | no / no | n/a / only to a reader that announces `ac-3` | none / fMP4, TS |
| E-AC-3 | no / no (RTMP `unsupported fourCC`) | no / no | no / n/a | no / no | no / no | no / no |
| AAC in LATM | relayed, SDP unreadable / relayed, decodes | no / no | no / n/a | no / plays | n/a / aac | none / fMP4, TS |
| KLV (ST 336) | track dropped / kept (`SMPTE336M/90000`) | no / data channel `KLV` (source) | no / n/a | no / MPEG-TS variant only | n/a / skipped | none / TS |

## MPEG codecs read over RTSP: what the senders put on the wire (F30 MPG3, D195)

The six depacketizers of D195 read the MPG1 captures of FFmpeg 8.0.1's RTP muxer (the camera), MediaMTX 1.21.3 and go2rtc
1.9.15 (`crates/depacketize/tests/mpeg_rtp.rs`). What each sender does, as the packets say:

| Codec | FFmpeg as a camera | MediaMTX 1.21.3 | go2rtc 1.9.15 | oxrtc reads |
|---|---|---|---|---|
| MP4V-ES | dynamic type, `config=` and `profile-level-id=1`, a VOP ends at the marker | the same, `config=` first | the same, empty media type (`m= 0`) | all three: frames equal the packets cut at the markers; the layer ahead of every intra VOP |
| MPV | static type 32, no rtpmap, 4-byte header, a sequence header in the first GOP | static type 32; **no sequence header in the first GOP** (18 pictures) | `rtpmap:96 32/0`: not read (retina refuses a clock rate of 0), see ROADMAP | camera and MediaMTX; the first pictures of MediaMTX's stream are left out until a sequence header comes |
| MPA | static type 14, no rtpmap, fragmentation offset 0, dated to the tick | static type 14; frames aggregated, dated by its own increment (14976 over three on a VBR MP3), 22.05 and 24 kHz stamped in samples | `MPA/90000`; the same low-rate stamps, its own clock otherwise | all three: frames equal the payload bytes split by the parser |
| AC-3 | no payloader | `AC3/48000/2`; type 1 with `NF` 2 carrying three frames cut at 1448 bytes (not RFC 4184's frame boundaries) | `AC3/48000/2`, the same cut | the bytes held, every whole frame out, 1536 ticks apart |
| E-AC-3 | no payloader | not carried | not carried | RFC 4598 read on packets cut from FFmpeg's encoder output (no server sends it) |
| MP4A-LATM | `cpresent=0;config=`, one element a packet | `config=; cpresent=0; object=2; profile-level-id=41` | the same | all three: access units equal the payloads without their length, the ASC from `config=` |

## MPEG codecs served over RTSP: what oxrtc writes (F30 MPG4, D251)

| Codec | SDP | Packets | go2rtc 1.9.15 and MediaMTX 1.21.3 as servers |
|---|---|---|---|
| MPEG-4 Visual | `96 MP4V-ES/90000`, `profile-level-id=N; config=HEX` | RFC 3016: the VOP and what comes ahead of it, cut at a start code where one falls in the second half of a packet, marker on the last; the configuration ahead of a key frame that lacks it | go2rtc writes `m= 0` (FFmpeg opens nothing); MediaMTX writes the same lines |
| MPEG-1/2 video | `32 MPV/90000` (static type, with its rtpmap) | RFC 2250: 4-byte header (temporal reference, S, B, E, type, vector codes), whole slices while they fit, a cut slice ends its packet, marker on the picture's last | go2rtc writes `96 32/0` (refused by strict clients); MediaMTX writes static 32 without rtpmap |
| MPEG audio | `14 MPA/90000` | RFC 2250 section 3.5: fragmentation offset, whole frames of one access unit together, dates exact to the sample | go2rtc `MPA/90000` on a dynamic type; MediaMTX static 14 |
| AC-3 | `96 AC3/48000/2` | RFC 4184: FT 0 with NF whole frames; a frame too large in pieces (FT 1 or 2 by the 5/8 rule, then 3), marker on the last | MediaMTX cuts at 1448 bytes, not at frame boundaries (FT 1, NF 2 over three frames); go2rtc writes `m= 0` |
| E-AC-3 | `96 EAC3/48000/2` | RFC 4598: F 0 whole syncframes, F 1 pieces; the frames of one access unit share its time | neither carries E-AC-3 |

A frame the codec's parser does not read (a damaged one from MPEG-TS, RTMP or WHIP) is not sent; it is counted and
said in the log at the first, second, fourth... An AAC stream that came in as LATM leaves as `mpeg4-generic`, like any other.

## Home Assistant as a source: what each release speaks, and what the references do with it (N-HASS HASRIG1, D126)

Measured on 2026-12-14: Home Assistant 2026.11.3 running in the rig (`scripts/hass/`), and the wheels of 30 releases
(2024.10.0 to 2026.12.2, from PyPI, sha256 checked, read and deleted: `python scripts/hass/releases.py`). Every cell is a
yes or no found in the release's own `components/` list and `components/camera/*.py`.

| Home Assistant releases | `rtsp_to_webrtc` integration | `camera/web_rtc_offer` | `camera/webrtc/offer` and `camera/capabilities` | `frontend_stream_type` attribute | go2rtc 1.9.15 `hass://` |
|---|---|---|---|---|---|
| up to 2024.10.x (last: 2024.10.4, 2024-10-25) | yes | **yes** | no | yes | works (the one window) |
| 2024.11.0 (2024-11-06) to 2025.5.3 (2025-05-23) | yes | no | yes | yes | **fails**: `unknown command` |
| 2025.6.0 (2025-06-11) to 2026.12.2 (2026-12-10, the newest read) | no | no | yes | no | fails (and no Home Assistant client of the shim is left) |

A release that still has the integration, run for real (HASSHM3, 2026-12-28: Home Assistant 2024.10.4, its own frontend in
headless Edge on a live camera card, the camera's `frontend_stream_type` `web_rtc`). Home Assistant 2026.11 does not use these
routes; they serve older releases and RTSPtoWeb clients.

| Server behind the integration | What Home Assistant calls | The card |
|---|---|---|
| oxrtc | `GET /streams`, `POST /stream/<entity>/add`, `POST /stream/<entity>/channel/0/webrtc` (the library's `WebClient`); the answer in 0.2 to 0.5 s | 1280x720, 21 to 26 fps decoded, no packet lost, first picture 2.2 and 2.6 s after the dashboard opened; the stream is removed after `api.rtsp_to_web_idle_s` with no viewer |
| go2rtc 1.9.15 | the same routes (it answers `add` and the offer) | 1280x720, no loss, first picture 3.0, 2.1 and 3.1 s |
| none | nothing: the integration is not set up | `frontend_stream_type` is `hls`, no WebRTC card, no `RTCPeerConnection` |

The first-picture times are from a PC at 100 % CPU and are not a ranking. go2rtc 1.9.15's `hass://` source against the same
Home Assistant: with go2rtc as the provider Home Assistant answers `RTSPtoWeb server communication failure: Server
disconnected` and the source fails in 5 s with `hass: wrong response`; with oxrtc as the provider the session is negotiated
and go2rtc's RTSP reader gets no track in 25 s (open, see ROADMAP HASSHM3).

What Home Assistant 2026.11.3 answers, as recorded by `python scripts/hass/record_fixtures.py` (the files are
`crates/hass/tests/fixtures/real_*.json`, with the tokens and this PC's addresses replaced):

| command | answer |
|---|---|
| `camera/capabilities` | `{frontend_stream_types: ["web_rtc","hls"], two_way_audio: false}` for an RTSP camera; `["web_rtc"]` for a camera with its own WebRTC (a Nest, Ring or Matter camera: the rig's `oxrtc_probe_cam`); `home_assistant_error "Camera not found"` for an unknown entity |
| `camera/webrtc/get_client_config` | `{configuration: {iceServers: [{urls: ["stun:stun.home-assistant.io:3478", "stun:stun.home-assistant.io:80"]}]}}`, plus `dataChannel: "<label>"` for a camera that wants one; `webrtc_get_client_config_failed` for a camera without WebRTC |
| `camera/webrtc/offer` | result `null`, then events `session {session_id}`, `answer {answer}` and `candidate {candidate: {candidate, sdpMLineIndex}}` as many as the provider sends (a native camera: the answer 0.5 s after the offer; through the go2rtc integration: 2.8 s with go2rtc as the provider) |
| `camera/webrtc/candidate` | result `null` |
| `camera/stream` | `{url: "/api/hls/<token>/master_playlist.m3u8"}`; `start_stream_failed "Camera not found"` for an unknown entity |
| `subscribe_entities` | `{a: {camera.x: {a: {access_token, entity_picture, friendly_name, supported_features}, c, lc}}}`; an unknown entity is a success with an empty event |
| a body of the wrong shape | `invalid_format "expected str at 'offer'. Got 7"` |

What the two references do with them:

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| `hass://` against 2026.11.3 | `streams: hass: wrong response` after 0.3 to 1.9 s (four runs, a shared PC), for a WebRTC camera, an RTSP camera and an unknown entity alike | no such source |
| the token | in clear in `/api/streams` | - |
| `GET /api/hass` | the generic entry's `stream_source` with its password and a HomeKit entry's private key in `location`, to any caller | 404 |
| RTSPtoWeb routes | `add` 200; `info`, `edit`, `delete` 500; `/streams` always empty; `POST /stream` 307 then 400 | 404 on every route (91 API route patterns, none names Home Assistant or RTSPtoWeb) |

What oxrtc's `hass:` source speaks of that (N-HASS HASAPI3, D230; each row is tested against the stand-in, whose answers are diffed
against the recordings above, and the offer through the engine against a real provider):

| Home Assistant releases | mode `webrtc` of oxrtc | go2rtc 1.9.15 `hass://` |
|---|---|---|
| 2024.11.0 and newer (`camera/capabilities` lists `web_rtc`) | `get_client_config`, the offer whole at once as the `camera/webrtc/offer` subscription, the events `session`, `answer`, `candidate` and `error`, `camera/webrtc/candidate` for later candidates of this side, `unsubscribe_events` to end; the ICE servers Home Assistant gives join the configured ones; a named `dataChannel` is offered | fails (`unknown command`) |
| up to 2024.10.x (`camera/capabilities` answers `unknown_command`) | the legacy command (HASAPI4: not built yet) | works |
| a camera whose `camera/capabilities` has no `web_rtc` (an HLS-only camera) | refused, naming the modes it offers (`hls`); HASAPI5 reads it over HTTP | fails |

Another fact the rig found: Home Assistant 2026.x moves a YAML `http:` block into storage as a *pending* configuration and
reverts it, with a restart, five minutes later unless `http/config/promote` is sent. The decision is D126.

## HLS as a source on the references (N-HLS-SRC HSPR1, D28)

What go2rtc 1.9.15 and MediaMTX 1.21.3 do when a stream's source is an HLS URL, so that oxrtc's own HLS source (HSEN) is
built against measured behaviour and not against memory. The tool is `bench/hls_src/` (README of the bench): an origin
the bench controls (`origin.py`: Range, ETag, gzip, content types, redirects, cookies, a token, Basic and Digest, delays,
statuses, truncated, endless and dropped answers, a TLS mode that logs the ClientHello's ALPN, a proxy; `replay.py`: a VOD
playlist shown as a live one), 37 FFmpeg 8.0.1 fixtures (`fixtures.py`: MPEG-TS and fMP4 from 1 to 10 s, byte ranges, AES-128,
masters, demuxed audio, packed audio with and without the ID3 timestamp, H.265, VP9, AV1, 33-bit wrap, a discontinuity), 67
runs (`cells.py`) read by go2rtc, go2rtc through `ffmpeg:` and MediaMTX, and 77 rows (`rows.py`) that quote them. Every
cell says what it is: measured on the named binary, or read in `refs/<file>:<line>`; gohlslib (MediaMTX's client) is not in
`refs/`, so every MediaMTX cell is measured.

**Read in the source (go2rtc 1.9.15, `refs/go2rtc/pkg/hls/reader.go` and `internal/http/http.go`).** The HLS reader is 165
lines: it loads the master and takes the first `EXT-X-STREAM-INF` by regular expression (`:31-41`), ignores `EXT-X-MEDIA`, loads the
media playlist at most once a second (`:93-95`), starts at the first segment of the playlist, the oldest (`:115-120`), fetches each
segment whole with `io.ReadAll` and no size limit and without looking at the status (`:134-141`), reads the playlist the same way
(`:103`), and hands the bytes to an MPEG-TS demuxer: it has no `EXT-X-MAP`, `EXT-X-KEY`, `EXT-X-BYTERANGE` or discontinuity
handling, and a fragmented-MP4 segment is refused by the demuxer (measured: `mpegts: wrong sync byte`). Every request has a 5 s
timeout (`pkg/core/helpers.go:13`). A URL is taken for HLS when its Content-Type is `application/vnd.apple.mpegurl` or its path ends
in `.m3u8` (`http.go:85`); request headers come from the `#header=Key: value` fragment (`http.go:43-46`). MediaMTX: its source
(`refs/mediamtx/internal/staticsources/hls/source.go:70-110`) gives gohlslib an `http.Client` with `readTimeout` (10 s) as its timeout, a cookie
jar, and a transport with its own `TLSClientConfig` (Go then does not offer h2); there is no key for request headers
(`internal/conf/path.go`).

**Measured, and what is not yet stable.** Two full passes of the matrix (2026-12-14, 67 runs by 3 servers each) did not agree on 70 of 77 rows,
and the cause is one the tool had: a live origin whose playlist gains a segment at exactly 2.00 s, 4.00 s... from the reader's first
request meets a reader that reloads every 1.98 s. MediaMTX then asks for the next segment a few milliseconds before the origin
publishes it and stops with `next segment not found or not ready yet` (MediaMTX logged it in 15 of the 67 runs of the first pass and in 31 of the second, each time a stream of about 4 s instead of 20 s). A real origin has no phase in common with its readers. `Replay.lead` now starts the
origin 55 % into its current segment (a segment appears at 0.9 s, 2.9 s...); the first two runs repeated with it play the whole 19 s
on MediaMTX. The table below is written by `python bench/hls_src/docs.py <session> --update docs/COMPATIBILITY.md --json
bench/hls_src/matrix.json` and is left empty until two passes made after that fix agree (`docs.py --compare`: a row agrees when its
words are equal and its figures are within 25 %). Nothing in it is quoted before.

<!-- hls-src-matrix -->
(not published yet: two passes after the `Replay.lead` fix must agree first, HSPR1's remaining work)
<!-- /hls-src-matrix -->

### HLS through FFmpeg: go2rtc's `http` template against oxrtc's `hls` (N-HLS-SRC HSPR2, D223)

go2rtc 1.9.15 gives FFmpeg the same template for every http input, a playlist included: `-fflags nobuffer -flags low_delay
-i URL` (its README: `ffmpeg:http://...m3u8#video=copy` is the advised way to read what its own reader cannot).
MediaMTX 1.21.3 has no FFmpeg path (its HLS source is gohlslib). oxrtc has carried go2rtc's template since M5 and gives a
playlist its own, `hls` (`-re -extension_picky 0 -rw_timeout {timeout}` before the same two flags; `-extension_picky` is left out for
an FFmpeg whose HLS demuxer does not list it, such as Ubuntu 24.04's 6.1.1, which refuses the option). Measured
2026-12-27 with FFmpeg 8.0.1 and `bench/hls_src/ffmpeg_path.py` (a live FFmpeg packager, 2 s segments, window of 6, the
bench's origin; the reader started cold; packets timed as they leave it; A B B A, 3 repetitions, on a PC that other
builds were using, so the figures are said to the tenth of a second only):

| Row | What | go2rtc's template | oxrtc's `hls` |
|---|---|---|---|
| a segment URL with no extension (`/seg0`, a token path) | go2rtc 1.9.15 `ffmpeg:http://.../noext.m3u8#video=copy`, FFmpeg 8.0.1 | refused: `URL .../seg0 is not in allowed_segment_extensions` (go2rtc's log, no stream) | read |
| first picture, cold, TS | seconds to the first video packet | 0.51 | 0.48 |
| age of a picture once flowing | seconds behind the packager (the constant of the packager's start delay is in every figure) | 2.87 | 2.93 |
| a segment that answers `500` once | pictures received in 30 s (25 fps, 2 s segments), largest jump between two pictures' timestamps | 798, 0.04 s (no hole: FFmpeg asks again by itself) | 798, 0.04 s |
| a segment the origin holds for 60 s | the last picture of a 32 s run, the longest silence | none after 12.6 s (the reader is blocked for the rest of the run, 3 runs of 3) | 30.1 s, 7.2 s (flowing again, 3 runs of 3) |
| the playlist answers `503` for 10 s | the reader | exits, as every template does (`-reconnect` did not help: it is for connections, not for answers) | exits: oxrtc starts it again |
| `-live_start_index -1` or `-2` instead of FFmpeg's default of `-3` | first picture, age once flowing | | 2.37 s and 0.78 s to the first picture against 0.48 s; no difference once flowing (2.9 to 3.2): the default is kept |

What was measured and found to change nothing, so left out of the template: `-http_persistent 1` (FFmpeg's default
already: 4 connections for 31 requests with or without it), `-http_multiple 1`, `-reconnect*` (a playlist that answers an
error is not a dropped connection), `-seg_max_retry 3` (a segment that answers `500` once or drops its connection leaves
no hole in the timestamps with FFmpeg's default of 0, three runs of 3 each), `-live_start_index -3` (the default). The `hls` template applies to a URL whose path
ends in `.m3u8` (and `#input=hls`), unless the file has its own `http` template, which wins for every http input
(go2rtc's rule); the playlist read in full on the real path is `apps/oxrtc/tests/hls_source_ffmpeg.rs`.

**Pacing (`-re`, D270, 2026-12-31).** Unpaced, FFmpeg takes each segment of a live playlist as fast as the origin
serves it and the server hands a viewer 2 s of pictures in a few milliseconds. Measured with bench HS01's own harness (a
1080p 25 fps camera packaged into 2 s MPEG-TS segments, a headless Edge WebRTC viewer, one run of 20 to 40 s each, on a
shared PC: a smoke, not a published session):

| Server and path | Pictures shown a second (of 25) | Dropped by the browser | First picture | Glass-to-glass latency |
|---|---|---|---|---|
| go2rtc 1.9.15 `ffmpeg:...#video=copy` (unpaced) | 4.8 | 217 | 472 ms | 1.2 s |
| oxrtc `ffmpeg:...#video=copy`, unpaced (`hls` before D270) | 9.2 | 204 | 2179 ms | 2.2 s |
| oxrtc `ffmpeg:...#video=copy`, `-re` | 24.4 | 0 | 747 ms | 6.2 s |
| oxrtc, `-re -live_start_index -2` | 25.0 | 0 | 628 ms | 5.3 s |
| MediaMTX 1.21.3 (its own reader, on demand) | 24.9 | 0 | 1039 ms | 6.9 s |

`-re` is kept with FFmpeg's default start (three segments from the end, as RFC 8216 asks of a client): the reader
measured at its own output (`ffmpeg_path.py`, rows `re`, `re-1`, `re-2`) then has no gap between pictures over 0.1 s,
where starting two segments back leaves gaps of 0.7 s and one segment back 1.2 s. The latency of the unpaced path is
had with `#input=http`.

**Hardening, measured.** FFmpeg 8.0.1's HLS demuxer refuses by itself, for a playlist read over HTTP, a segment, a key or a
map that names `tcp:`, `udp:`, `rtp:`, `file:`, `concat:`, `subfile` or `data:` (it opens only `http`, `https`, `crypto`
and, for a local playlist, `file`; "Invalid data found when processing input", no connection made, with and without
`-extension_picky 0` and with `-protocol_whitelist` of go2rtc's kind): measured with a listening socket as the
witness. go2rtc 1.9.15 passes the URL to that same FFmpeg unchecked, so it is as safe as the FFmpeg it runs. oxrtc's own
`-protocol_whitelist http,https,tcp,tls,crypto` (F16 FFIN3, D203) is the layer that holds for an `ffmpeg.bin` that is
older or built differently; the test names nine hostile playlists (a socket, a datagram, a file, `concat:`, `subfile`,
`crypto:`, `data:` with real pictures) and asserts no picture and no connection, beside a lawful playlist of the same shape
that plays. `-allowed_extensions` is left at FFmpeg's own default: only the extension filter `-extension_picky` is
off, and only for a playlist.

## The metrics page against MediaMTX's (F21O3, D166)

| | MediaMTX 1.21.3 | oxrtc |
|---|---|---|
| Switch and address | `metrics: no`, `metricsAddress: :9998` | `metrics.enabled: false`, `metrics.listen` (empty: the API's listener at `metrics.path`) |
| Default access | the internal user lets 127.0.0.1 and ::1 read it with no credential (`conf.go` 236-249) | none: a credential, or `allow_unauthenticated: true` in the file, loopback included |
| Credential | any user with the `metrics` action | `metrics.token` or `metrics.username`/`metrics.password`, which read this page only |
| Wrong credential | `401` after a delay | `401`, and `429` after five a minute from one address group |
| Other origins | `metricsAllowOrigins` | `metrics.origin` (the rules of `api.origin`), the preflight `204` without a credential |
| Names | untyped, camelCase labels | the same names and labels under `metrics.compat`, with `# HELP`/`# TYPE` and OpenMetrics added |
| Filters | `type=`, `path=`, `rtsp_session=`... | the same |
| Size | unbounded | `metrics.max_series` and the cache |

A MediaMTX dashboard that reads `paths`, `paths_readers`, `paths_inbound_bytes`,
`paths_outbound_bytes`, `rtsp_sessions` and `webrtc_sessions` finds them; the
families of servers oxrtc has no session registry for yet (`rtmp_*`,
`srt_*`, `hls_*`, `moq_*`) are absent, not zero. RTSP counters other than
bytes and frames sent are 0 until the RTSP lane exposes them (F21O5).

## The profiler against MediaMTX's `pprofAddress` (F21D2, D152)

Measured on MediaMTX 1.21.3 with `pprof: yes` and `pprofAddress: 127.0.0.1:<port>`
(Windows, loopback) and against oxrtc's `profiling:`.

| | MediaMTX 1.21.3 | oxrtc |
|---|---|---|
| Default | off (`pprof: no`); on, loopback callers profile with no credential (`/debug/pprof/` 200 with none) | off; on, a credential of its own is required or `allow_unauthenticated: true` is written (and logged) |
| Listener | `pprofAddress` (default `127.0.0.1:9999`), always its own | `profiling.listen` of its own, or empty for the API's listener |
| `go tool pprof .../profile?seconds=N` | CPU samples of N seconds; **any N is accepted** (`seconds=100` is held), a `seconds` that is not a number is read as 30 | span profile (`busy`/`nanoseconds` and `count` per span path); N from 1 to `profiling.max_seconds` (60), above it or not a number is `400`, `0` or none is 30 |
| `.../heap` | Go allocation sites, `inuse_space` | owners, `inuse_space` and `inuse_objects`: `stream <name>;gop cache`, `;consumer queues`, `api.output_memory;held outside queues`, `api.log ring`, `api.stills cache`, `process;unattributed` (the process's resident memory no account claims) |
| `allocs`, `goroutine`, `threadcreate`, `block`, `mutex`, `trace` | 200 | `threadcreate` a thread table (Linux), the others `404` with what oxrtc has instead (it has no Go runtime) |
| `cmdline` | the whole command line, arguments included | the program's file name, never an argument |
| Second capture while one runs | CPU profile already running: `500` | `429` with `Retry-After` |
| CORS (`pprofAllowOrigins`), TLS (`pprofEncryption`) | yes | on the API's listener, the API's (`api.origin`, `api.tls_listen`); on `profiling.listen`, neither: a loopback or tunnelled tool, not a browser |
| Extra | none | `GET /api/v1/profile?seconds=N&format=folded|top|pprof` for a person with `curl` |

## WHIP ingest: what a publisher is answered (F11 WHIPE2, D179)

`WebRtcServer::accept_publisher` answers a publisher's offer: H.264, H.265, Opus, PCMA and PCMU are received, in that
order (the answer's order, not the offer's: Edge 158 offers VP8 first, publishes H.264 to go2rtc 1.9.15 and VP8 to
MediaMTX 1.21.3, which answer as described in D179; Edge against oxrtc's answer is the ignored test `whip_edge`,
not written yet). A line that sends and receives is answered `recvonly`. Lines that only receive, or that send
nothing oxrtc receives, are refused in the answer (port 0); an offer with no usable line is refused with the codec lists
of both sides (go2rtc's `codecs not matched` form). The offer comes over HTTP (below, and MediaMTX's `/<name>/whip`)
or `/api/ws?dst=`. Keys: `webrtc.max_publishers`, `webrtc.max_publishers_per_ip`, `webrtc.publish_max_mbps`,
`webrtc.track_gather_timeout_ms`, `webrtc.handshake_timeout_ms` (see CONFIGURATION.md);
go2rtc and MediaMTX cap none of them.

**What the answer says of the rate and what is listed (F11 WHIPE3, D202).** Each picture section of the answer
carries `b=AS:<webrtc.publish_max_mbps * 1000>` (none when the key is `0`): a browser or a camera that honours the remote
description's ceiling sends no more than the server takes; MediaMTX 1.21.3 writes `b=TIAS` only from its own page's
`videoBitrate`, go2rtc 1.9.15 none. Transport-wide feedback is negotiated (`transport-cc` and its header extension) and
`goog-remb` is not (this side sends no estimate). A keyframe whose SPS or PPS differ from the track's re-announces the
track list: the readers of a stream whose publisher switched camera are told and keep their subscriptions (what
MediaMTX does on a changed SPS is not measured here). The listing of the publishers is `WebRtcServer::publishers()`; its HTTP form is WHIPR4's.

## go2rtc's WHIP: `POST /api/webrtc?dst=` (F11, D268)

Measured on go2rtc 1.9.15 (`streams: {cam:}`, curl); oxrtc's answers are held by
`crates/api/tests/mediamtx_paths/go2rtc_whip.rs`.

| Request | go2rtc 1.9.15 | oxrtc |
|---|---|---|
| `POST ?dst=<name>`, any `Content-Type` | `201`, `application/sdp`, `Location: webrtc?id=<base36>` | `201`, `application/sdp`, `Location: /api/webrtc/<id>`, `Accept-Patch`; a JSON offer is also taken (`200`) |
| unknown `dst` | `404 stream not found` | the same |
| a body that is no SDP | `500` the parser's reason | `400` the parser's reason |
| neither `src` nor `dst` | `400`, empty | `400 src is required` |
| `OPTIONS` | `204` | `204`, `Allow` |
| `DELETE ?id=` | `200`; unknown `404`; none `400` | the same |
| `GET`, `PUT` | `405` | `405` |
| `PATCH ?dst=` | `405` | `405`; candidates go to `/api/webrtc/<id>` |
| a second publisher of the stream | accepted, both listed | replaces the first, or `409` (D80) |
| `POST ?src=<name>` with an offer that only sends | registered as a producer | **not done**: read as a viewer's offer, refused; `dst=` publishes |

## MediaMTX's WebRTC URL layout: `/<name>/whip`, `/whep`, `/publish` (F11 WHIPR3, D224)

Measured on MediaMTX 1.21.3 (`webrtcAddress`, `all_others` path, curl) against oxrtc's own routes
(`crates/api/tests/mediamtx_paths.rs`, `api.mediamtx_routes`, default `true`).

| Request | MediaMTX 1.21.3 | oxrtc | Why |
|---|---|---|---|
| `OPTIONS /<name>/whip`, `/whep` | `204`, `Accept-Post: application/sdp`, `Access-Control-Allow-Methods: OPTIONS, GET, POST, PATCH, DELETE`, `-Allow-Headers: Authorization, Content-Type, If-Match`, `-Expose-Headers: Accept-Post, Link`; no stream checked | `204`, `Accept-Post: application/sdp`, `Allow: OPTIONS, POST`; the credential is checked first, then the stream (`404`); the CORS headers are the API's (`api.origin`: the preflight of a listed page is answered by the CORS layer, `Access-Control-Expose-Headers` there is `Location, Accept-Patch, ETag`) | MediaMTX's are open to every page; oxrtc's are the operator's list |
| `POST` with a `Content-Type` other than `application/sdp` (parameters allowed) | `400 {"status":"error","error":"invalid Content-Type"}` | the same | |
| `POST` with an SDP that does not parse | `400` the parser's reason (`sdp: syntax error at pos 1: "a"`) | `400` the engine's reason | the words are each engine's |
| `POST` with an SDP with no usable media | `406 no valid tracks found` | `406` with the codec lists of both sides (`/whip`), `400 streams: codecs not matched` (`/whep`) | oxrtc's answers are go2rtc's (D43) |
| `POST /whep` of a path nobody publishes | `404 no stream is available on path 'cam'` | `404 stream not found` | there is no path to make up |
| `POST` | `201`, `Content-Type: application/sdp`, `ETag: *`, `ID: <uuid>`, `Accept-Patch`, `Location: /cam/whip/<uuid>`, `Link: <stun:...>; rel="ice-server"` | `201`, the same but `ID` and `Link` (the ICE servers of WHIP's specification are not sent yet: WHIPR1's, with the `client` flag that keeps a TURN password from a caller that did not ask), `Location: /cam/whip/<32 hex>` under `X-Forwarded-Prefix` and `api.base_path` | the id is the session resource of D23, 128 random bits |
| `GET`, `PUT`, `HEAD`, `PATCH`, `DELETE` on `/whip`, `/whep` | `405 method not allowed` (JSON) | the same, with `Allow` | |
| `DELETE`, `PATCH` on `/whip/<id>`, `/whep/<id>` | `400 invalid secret` for an id that is not a UUID, `404 session not found` for an unknown one; `OPTIONS`, `GET`, `POST` there `404` | `400 invalid secret` for an id that is not 32 hexadecimal digits, `404 session not found` for an unknown one; any other method `405`; `PATCH` needs `application/trickle-ice-sdpfrag` (`415`) | the id of an oxrtc session is not a UUID; a name segment that differs from the session's stream is **not** compared (the id is the capability, D23) |
| `GET /<name>` | `302 Location: /cam/` for any name, the query kept | the same for a name that is a stream, under the proxy's prefix; `404 stream not found` otherwise | MediaMTX makes a path up (`all_others`) |
| `GET /<name>/`, `/<name>/whip/` | `200 text/html`, `no-cache`, MediaMTX's reader page (`/cam/whip/` answers it too) | `200`, oxrtc's player page for `/<name>/` (`/<name>/whip/` is `404`); `404 stream not found` for a name no stream has | the page is oxrtc's own, `stream.html` with `src=<name>` |
| `GET /<name>/publish`, `HEAD` | `200 text/html`, `no-cache`; `HEAD` `404` (Go's mux), `POST` and `OPTIONS` `404` | `200`, oxrtc's publish page (`publish.html` with `dst=<name>`); `HEAD` is a `GET` without a body; `POST` and `OPTIONS` `405` | |
| a name with a slash (`cam/sub`, `live/cam1`) | accepted: `^/(.+?)/(whip\|whep)$`, so `OPTIONS /a/b/c/whip` is `204` | accepted on the offers, the session routes and `index.m3u8` (D244): segments of letters, digits, `-`, `_`, `.`, 256 bytes in all, the first none of another route's; the pages (`/a/b/`, `/a/b/publish`) take one segment | MediaMTX has no other route to clash with |
| `GET /<name>/index.m3u8` (its HLS listener, port 8888) | `302` to `?cookieCheck=1`, then `200` the multivariant playlist (H.264 and Opus measured); `500 path 'nobody' is not configured` for an unknown name | `307` to `/api/stream.m3u8?src=<name>&video&audio=aac,opus`, on the API's listener, then `200` the master playlist (fMP4); `404 stream not found` | one HLS in this server, not two; a player that follows redirects (FFmpeg, hls.js) needs no cookie |
| a credential in the query (`?user=&pass=`) | not read (checked in `internal/auth` and `internal/servers/webrtc/http_server.go`: the `Authorization` header only) | not read: `401` | the same, said here because a client may try: a URL is logged by proxies and browsers |
| auth | Basic, a Bearer token (user:pass), JWT | Basic, the token as a Bearer (OBS's field), the web session's cookie for pages; JWT is F20's, plugged into the same function | |

The pages are this server's own, not MediaMTX's (`publish_index.html` is not copied or served). Under `/<name>/` a
relative address would resolve under the name, so the copy of the page that is served names the root as its `<base
href="../">` (a relative base: a reverse proxy's prefix is followed), carries the stream in `<meta
name="oxrtc-query">` (read by `common.js`, a query of the address overrides it), and its Content-Security-Policy says
`base-uri 'self'` instead of `'none'`: nothing else in the policy changes.

## MediaMTX control API: route by route, field by field (F21C3, D177)

`/v3` of oxrtc against `/v3` of MediaMTX 1.21.3, asked the same 33 routes by `scripts/v3_diff.py` (FFmpeg publishing
four cameras into MediaMTX, oxrtc pulling the same four, an RTSP reader on each; both servers on loopback, ports
probed): status code, keys and JSON type of every answer, the words of every error, and each answer validated against
MediaMTX's own `api/openapi.yaml` (jsonschema, `oneOf` read as `anyOf`: the file's alternatives have no discriminator
and two of them match the same object). Result: no unexplained difference. Routes bound: `GET /v3/info`,
`/v3/paths/list`, `/v3/paths/get/*name`, `/v3/paths/forward-dests/list|get`, the deprecated `/v3/paths/forward/list|get`,
`/v3/paths/static-sources/get/*name`.

| MediaMTX | oxrtc | |
|---|---|---|
| served on `apiAddress` (9997), a listener of its own; loopback `any` has the `api` action with no credential | on the API's listener, behind its credential (D7: loopback is authenticated too), `api.v3` | same routes, same answers; a script changes a port and adds a credential |
| `/v3/info` `{version, started}` | the same two keys; `version` is oxrtc's release, `started` RFC 3339 UTC | same |
| a list: `page` and `itemsPerPage` as `strconv.ParseUint(s, 10, 31)`, `itemsPerPage=0` is `invalid items per page`, no upper bound | the same refusals word for word; `itemsPerPage` over 1,000 is `items per page is over 1000` | oxrtc bounds a page (a million paths are a million items in one answer) |
| `/v3/paths/list`, `get/*name`: the path item | the same item (the function behind `GET /api/paths`, PA1): `source.type` is `rtspSource` where oxrtc pulls the camera and MediaMTX has an `rtspSession` for the publisher; `readyTime`, `availableTime`, `onlineTime` are `null` until the hub dates its states (PC6). A path whose slate plays is `available` (with the slate's tracks) and not `online`, as an `alwaysAvailable` path of MediaMTX (`path.go`, `isAvailable` and `isOnline`; measured on 1.21.3 with an unreachable source: `available: true`, `online: false`, the source named, one H.264 track); its `inboundBytes` stays the camera's bytes, where MediaMTX counts the offline segment's too | listed, with its reason |
| `get/*name` of a name with a slash | the same (`/v3/paths/get/live/cam`, `%2F` too) | same |
| `get/` with no name: `400 invalid name`; `get//cam`: `404 path not found` | the same two answers | same |
| `forward-dests/list?path=`: `400 invalid path`, `404 path not found`, a list | the same; always an empty list until the forwarding lane (F25) registers destinations | waits for F25 |
| `forward-dests/get?path=&id=`: the id is read first (`uuid.Parse`: `invalid UUID length: 3`, `invalid UUID format`, `invalid urn prefix: "urn:uuix:"`), then the path, then `404 forward destination not found` | the same order and the same words (`v3/uuid.rs`, held by 33 routes of `v3_diff.py`, 5 forms, fuzz target `v3_path`) | same |
| `static-sources/get/*name`: `{created, state, lastError, type, typeSpecific}`, `typeSpecific` the RTSP counters (RTP packets, lost, in error, jitter, RTCP) or the RTMP, SRT, WebRTC, MoQ ones | the same five keys; `typeSpecific` is `{inboundBytes}`, the one counter the hub keeps; `created` is the server's start while the hub does not date a source | the counters wait for F21O1's records |
| `404 path has no static source` for a path a publisher feeds | the same | same |
| a kind's routes (`/v3/rtsp/sessions`, `/v3/rtsp/conns`, `/v3/rtmp/conns`, `/v3/srt/conns`, `/v3/webrtc/sessions`, `/v3/hls/muxers`, `/v3/hls/sessions`, `/v3/moq/sessions` and their aliases) exist when the server runs | `404` today: a kind is bound when a source of it exists (F21O1's record, F21C2) | listed: `/v3/rtsp/conns/list` and `/sessions/list` are `200` on MediaMTX in the run, `404` here |
| `POST .../kick/:id`, `/v3/config/*`, `/v3/recordings/*`, `/v3/auth/jwks/refresh`, `/v3/config/internal-users` | not bound (F21C2, F21G4, PA2 to PA4, F19, F20) | listed, each with its lane |
| `MediaMTX`'s own answer for an M-JPEG track has `codecProps: null`, which its `openapi.yaml` does not allow | the same `null` (golden of PA1) | the reference's defect, kept: a client written against the binary reads `null` |

## Stream configuration objects against MediaMTX's `/v3/config/paths` and go2rtc's `/api/streams` (F21G3, D189)

Measured on go2rtc 1.9.15 and MediaMTX 1.21.3, 2026-12-22 (the table of D189 has the answers). oxrtc keeps go2rtc's `/api/streams` as it is (D48) and
adds `/api/v1/config/streams/{name}` beside it; `/v3/config/paths/*` (the same objects in MediaMTX's own 92-key notation) is F21G4's, built on the same
`Turn`.

| MediaMTX 1.21.3 | oxrtc | Note |
|---|---|---|
| `POST /v3/config/paths/add/{name}` (`400 path already exists`) | `PUT` with `If-None-Match: *` (`412` when it exists) | a plain `PUT` replaces, as go2rtc's does |
| `POST .../replace/{name}` | `PUT` | `201` when the stream is new, else `200` |
| `PATCH .../patch/{name}` (a merge over the stored object, `404 path not found`) | `PATCH` (RFC 7386, `404 stream not found`) | `null` removes a key; a body that is not a merge patch's media type is `415` |
| `DELETE .../delete/{name}` (`404`) | `DELETE` (`404`) | the stream's consumers end, as `DELETE /api/streams` |
| `GET .../list?page=&itemsPerPage=` (`pageCount`, `itemCount`, `items`) | `GET .../streams?page=&per_page=` (`page_count`, `item_count`, `items`) | snake_case like every v1 route; `per_page` up to 1,000 and refused above, never cut |
| a path's 92 keys | `sources` and the registered options (`preload`) | the keys a stream does not have yet join through `options::OPTIONS` |
| no validator, no `If-Match`, no history | `ETag`, `If-Match`, `If-None-Match`, `/history`, `/rollback`, `/validate`, `?dry_run=true` | what neither reference has |
| an unknown key: `400 json: unknown field "x"` | `400 unknown key "x"` | the key named, never a value |

Differences kept on purpose: oxrtc answers a write with the object and its new tag (`{"status":"ok","change":n,"persisted":bool,"stream":{...}}`, MediaMTX's
`{"status":"ok"}`), keeps the readers of a stream whose sources change (MediaMTX recreates the path and ends them, also while the new source does not answer; go2rtc leaves them
on the replaced source; measured 2026-12-30, D189), and writes the file only with `?persist=true`.

## Playing a sound on a camera against go2rtc 1.9.15 (F12C2, D213)

MediaMTX 1.21.3 has no route of the kind. go2rtc's were measured on its binary
(a stream `cam` with an unreachable camera, so with no speaker); oxrtc's are in
`crates/api/tests/talk.rs`. The difference is on purpose where it is listed.

| Request | go2rtc 1.9.15 | oxrtc |
|---|---|---|
| `POST /api/ffmpeg` with no `dst` | `404` | `404` |
| `GET /api/ffmpeg?dst=cam&file=a.wav` | `405` | the facts of the FFmpeg (`GET /api/ffmpeg`, F16); `PUT` etc. `405` |
| `dst=nope&file=a.wav` | `404` | `404` |
| `dst=cam` (no file, live or text) | `400`, empty body | `400` with the reason |
| `dst=cam&text=it's` | `400` (a quote, `&`, `%` or `$` cannot be spoken: go2rtc writes the phrase into FFmpeg's filter syntax) | spoken as written (F12C3: the phrase is a file the filter reads, or a percent-encoded value) |
| `dst=cam&file=a.wav`, camera with no speaker | `500 can't find consumer` | `500 streams: cam: no speaker` (a codec in common missing: `streams: codecs not matched: ... => ...`) |
| `text=` with a speaker (go2rtc 1.9.15 and oxrtc, FFmpeg 7.1.5 flite in Debian, the speaker-camera fixture) | `200`, 2.72 s of speech on the camera | `200`, 2.75 s of speech on the camera |
| `text=` with `'` and `&`, with a speaker | `400` | `200`, spoken |
| `text=..&voice=slt`, with a speaker | `200` and **no sound** (FFmpeg refuses its `:voiceslt`) | `200`, spoken by `slt` |
| `dst=cam&text=hello` | `500 can't find consumer` | `500 streams: cam: no speaker`; on a camera with a speaker, spoken (`flite`, or `talk.tts.url` where FFmpeg has no `flite`) |
| a file outside any directory the operator named | played (any path of the host) | `403` naming `talk.media_dirs` (`talk.go2rtc_input_policy: true` plays it as go2rtc) |
| `POST /api/streams?dst=cam&src=ffmpeg:a.wav#audio=pcma#input=file` | `500 can't find consumer` | the same request, `500` with the reason; with a speaker `200` and the destination's listing |
| `POST /api/streams?dst=cam&src=` and `?dst=cam` | `200`, stops, the destination's listing | the same |
| `src=ffmpeg:a#input=-f lavfi` | `400 streams: source with spaces may be insecure` | `400` (`#input=: only file and live are played`) |
| `src=<another stream>` | `500 can't find consumer` (no speaker) | played on the speaker, the sound read through this server's own RTSP address |
| neither `dst` nor `src` a stream | `404` | `404` |
| what plays, and stopping it by name | nothing (empty `src` only) | `GET /api/talk`, `DELETE /api/talk?dst=` |

Left as go2rtc has them: the status codes, an empty or missing `src` stopping,
the replacement of a sound by a newer one on the same camera, `file=` before
`live=` before `text=`. Different on
purpose: a phrase may hold any character, no file outside `talk.media_dirs`, nothing a request says is an FFmpeg
option, `api.allow_talk` and `talk.*` keys to switch it off or narrow it, a
second of go2rtc's wait before closing replaced by the line's own queue age.

## `POST /api/stream.ts` and `POST /api/stream` (F14 TSOUT3, D218)

oxrtc 0.3.0 + this change, go2rtc 1.9.15, FFmpeg 8.0.1 (Windows), `-re` H.264 (libx264 ultrafast, 320x240 at 25) and AAC pushed with FFmpeg's chunked HTTP muxer.

| Sender or case | go2rtc 1.9.15 | oxrtc |
|---|---|---|
| `ffmpeg -re ... -c copy -f mpegts http://host/api/stream.ts?dst=cam` | a producer of `cam` 1.44 s after FFmpeg starts; the push ends `200`, FFmpeg exits 0 | the stream feeds `ffprobe` (h264, aac) over `stream.ts` and RTSP; the push ends `200`, FFmpeg exits 0; needs `api.allow_ingest: true` and the API's credential |
| `-f h264` / `-f adts` to `/api/stream?dst=cam` | read (`magic.Open`) | read: told from the first bytes, tracks H264 and MPEG4-GENERIC in the listing |
| `-f hevc`, `-f wav` (A-law), `-f mpegts` to `/api/stream?dst=` (2026-12-30) | read | read, tracks listed in 2.0 to 2.9 s (go2rtc 2.5 to 4.5 s) |
| `-f flv`, `-f yuv4mpegpipe` to `/api/stream?dst=` | read | `415`: no FLV or YUV4MPEG2 reader yet |
| `-f mjpeg`, `-f mpjpeg` to `/api/stream?dst=` | not taken: FFmpeg's write fails, no producer | read (D259): the pictures as sent, `JPEG` in the listing and over RTSP |
| a push into a stream whose camera answers | readers keep the camera's picture | the same |
| a push into a stream whose camera is down | readers get the pushed picture | the same |
| `dst` with a space, a slash, an accent (a declared stream) | `yard/sub` and an accented name are fed; `front door` is not | all three are fed (before this review: `400`) |
| a `dst` that is unknown or empty | `404 stream not found` | `404 stream not found` |
| 4,096 zero bytes as the body | `500 mpegts: wrong sync byte` (`stream.ts`), `500 magic: unsupported header: 00000000` (`stream`) | `400` with the reason; nothing of the body printed |
| two pushes to one stream | both are producers at once, both end `200` | the second replaces the first, whose request ends `409` (FFmpeg exits non-zero); one publisher a stream |
| a sender that stops writing | no limit (the connection stays) | ends after 15 s |
| without the opt-in | pushes allowed with the API credential alone | `403` naming `api.allow_ingest` |
| MediaMTX 1.21.3 | has no HTTP ingest | - |

## JWT signing keys from a JWKS against MediaMTX 1.21.3 (F20X3, D216)

Measured with `scripts/auth_jwks_rotation_mtx.py`: MediaMTX 1.21.3 on a Python identity-server stand-in that counts its requests, `authMethod: jwt`, tokens sent as `Authorization: Bearer` to HLS (404 authenticated, 401 refused). go2rtc 1.9.15 has no JWT.

| Case | MediaMTX 1.21.3 | oxrtc |
|---|---|---|
| The identity server answers 500, 20 requests in a row | 20 fetches, 20 answers of 401, the first request after it recovers passes | 1 fetch, 20 answers of 503 with a `Retry-After`, the next attempt after 1 s, 2 s... up to 60 s |
| A key is published; a token of the new key arrives at once | 401, and 5 s later; accepted after `POST /v3/auth/jwks/refresh` (1 fetch), otherwise after an hour | refused until a minute after the last fetch (`refresh_min_s`), then the fetch happens on that request and the token is accepted; `POST /api/auth/jwks/refresh` at once |
| 200 tokens with invented kids | 0 fetches | at most 1 fetch a minute (300 tokens: 2 requests at the stand-in, `tests/jwks_socket.rs`) |
| The renewal fails an hour after the last good fetch | an error from the first request | the keys that work keep serving for `max_stale_s` (24 h), then 503 |
| `oct` keys in a JWKS | cannot be used ("key is of invalid type") | from a file, or a pinned `https` source |
| Discovery (`issuer_discovery`) | none: the operator copies `jwks_uri` | `jwks_uri` on the issuer's origin, the document's `issuer` equal to the configured one |

Keycloak itself was not run (no Docker on the machine that built this): its mapper's multivalued JSON attribute and its string-shaped permissions claim are covered by the fixtures of F20X2 (`perms_as_string`, `aud_array`) and by the stand-in; the `https` and pinned paths wait for the binary's `HttpTransport` (F20X1), so the cases above were measured over `http` on loopback.

## The HTTP authentication backend against MediaMTX 1.21.3 (F20X4, D260)

A backend written for MediaMTX's `authHTTPAddress` receives the same ten keys
with the same values (measured on nine requests, `scripts/auth_backend_mtx.py`),
and `authMethod: http`, `authHTTPAddress`, `authHTTPFingerprint` and
`authHTTPExclude` are read under those names. What differs:

| | MediaMTX 1.21.3 | oxrtc |
|---|---|---|
| a 3xx from the backend | followed as a `GET`, the page's status decides | refused |
| a 200 whose body is not JSON, or whose `expireAt` cannot be read | allowed | refused (MediaMTX's documentation says so too) |
| a backend that is down or answers 5xx | 401 | 503 with `Retry-After` |
| `authHTTPFingerprint` written with colons | never matches | matches |
| connections to the backend | one per question | kept and reused |
| Digest over RTSP | refused at start | never offered |

A backend that answers `200 OK` with a text body must send an empty body or a
JSON object. go2rtc has no such method.

## The RTMP listener today (`rtmp.listen`, F10 SRV3)

FFmpeg 8.0.1 handshakes, its `connect` is answered `NetConnection.Connect.Success`, and its
`publish` or `play` is answered `NetStream.Publish.Failed` or `NetStream.Play.Failed` with "not
served by this version", which FFmpeg prints before it exits. No client publishes or plays yet:
SRV4 and SRV5 add that, and this section then lists each client. go2rtc 1.9.15 and MediaMTX 1.21.3
serve both.

## RTMP pull: what the servers do (F10 CLI3)

Measured with FFmpeg 8.0.1 as the camera and `crates/rtmp/tests/pull.rs`
(2026-12-30), oxrtc the player.

| Server | What it does | What oxrtc does |
|---|---|---|
| go2rtc 1.9.15 | drops a `connect` that holds an AMF strict array (`fourCcList`) without a word; it says only its Set Chunk Size | sends the `connect` again without the list 150 ms later, and remembers |
| go2rtc 1.9.15 | a stream it does not have: closes at `play`, no status | declined, the slow retry |
| MediaMTX 1.21.3 | sends H.265 only to a player whose `connect` lists `hvc1` in `fourCcList` (an ECMA array or `videoFourCcInfoMap` is not read) | lists `avc1` and `hvc1` |
| MediaMTX 1.21.3 | writes its Enhanced RTMP H.265 frames with no frame type (`0x83` for a keyframe too) | a picture that holds an IDR or IRAP NAL unit is a keyframe |
| MediaMTX 1.21.3 | a path it does not have: closes at `play`, no status | declined, the slow retry |
| FFmpeg 8.0.1 `-listen 1` | plays to one client | read as any server |

## MediaMTX's command hooks as web hooks (F23 HKB3, D263)

MediaMTX 1.21.3 running `curl -s "http://h/hook?path=$MTX_PATH&type=$MTX_READER_TYPE&id=$MTX_READER_ID"`
on an FFmpeg RTSP reader, and oxrtc's engine sending the translation of the same line:

| | MediaMTX 1.21.3 | oxrtc |
|---|---|---|
| request | `GET /hook?path=cam1&type=rtspSession&id=...` | the same |
| reader id | a UUID | oxrtc's own id |
| process | one `curl` per event | none |
| failure | logged, not retried | retried, counted, shown by `GET /api/hooks` |

The oxrtc column is the engine fed the event by the test: the server binary does not emit hooks
yet. A `runOn*` value that starts another program is refused at load.

