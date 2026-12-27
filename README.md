<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/banner-dark.svg">
    <img src="docs/brand/banner-light.svg" alt="oxrtc: real-time infrastructure, open source high-performance routing" width="100%">
  </picture>
</p>

<p align="center">
  <strong>One connection to each camera. Every viewer served.</strong><br>
  A real-time media gateway for IP cameras, written in Rust.
</p>

<p align="center">
  <a href="#start-in-two-minutes">Start</a> ·
  <a href="#what-it-does-against-go2rtc-and-mediamtx">Features</a> ·
  <a href="#measured">Measured</a> ·
  <a href="docs/CONFIGURATION.md">Configuration</a> ·
  <a href="docs/API.md">API</a> ·
  <a href="docs/ROADMAP.md">Roadmap</a>
</p>

oxrtc reads your cameras (RTSP, RTSPS, HTTP Motion JPEG webcams), keeps one
connection to each, and serves them to browsers over WebRTC, MSE, HLS,
Low-Latency HLS, DASH and Motion JPEG, and to recorders and players over RTSP
and MP4. It speaks go2rtc's API, so Home Assistant and other software built for
go2rtc can use it. It transcodes with FFmpeg only for the viewer that needs it,
starts sources on demand, bounds every buffer, and never opens its
administration API without a password.

> **Status: 0.3.0** (released 2026-11-30), before 1.0: the configuration and the
> API may still change. `main` is well ahead of the release; what this page
> marks *next release* is there today and builds from source.

## Why

[go2rtc](https://github.com/AlexxIT/go2rtc) and
[MediaMTX](https://github.com/bluenviron/mediamtx) are excellent, and they are
what oxrtc measures itself against. The goal is the union of the two - go2rtc's
camera side and browser formats, MediaMTX's protocol depth and operations -
measured better than both on the same machine, with the same cameras, on every
row of a public bench. What it changes today:

- **Secure by default.** Every API call needs the credential, loopback
  included; no source can run a command (`exec:`, `echo:`, `expr:` do not
  exist); what changes the server is off until the file allows it; FFmpeg
  runs confined on Linux and dies with the server. go2rtc trusts any local
  process and runs commands through its API.
- **A picture at once.** A viewer joining a running camera starts on the
  cached group of pictures, not at the camera's next keyframe (up to 6 s on
  cameras with a long group).
- **Transcodes only when needed.** A transcode declares its output, so a
  browser that decodes the camera's H.265 gets it with no FFmpeg running, and
  one that does not gets the H.264 transcode, started for it alone.
- **go2rtc's API, unchanged.** The same configuration file, routes, query
  parameters and answers. An editor checks the file as it is typed: a JSON
  Schema generated from the key registry (`oxrtc --schema`,
  [docs/oxrtc.schema.json](docs/oxrtc.schema.json), `GET /schema.json`).

## Not there yet

Say so before you install, not after:

- **No recording or playback**, and no Prometheus metrics (M7).
- **Cameras over TCP only**: no RTSP over UDP or multicast, no RTMP, SRT,
  WebRTC or HLS inputs, no ONVIF, HomeKit or vendor protocols (M6, M8).
- **Publishing is RTSP over TCP only** (`rtsp.publish`, off until you turn it on): no RTMP, WHIP or
  SRT publishing, and there is no two-way audio (M6).
- **No hardware video encoder**: a transcode uses the processor.
- **Browsers**: measured mostly in Edge, with a few checks in Chrome and
  Firefox, all on Windows. Safari, iPhone, Android and Chromecast have not been
  tried ([BROWSERS.md](docs/BROWSERS.md)).

The order in which these come is the [roadmap](docs/ROADMAP.md).

## Start in two minutes

### 1. Download

**Linux** (x86-64, or 64-bit ARM such as a Raspberry Pi 3 to 5; glibc 2.35 or
newer: Ubuntu 22.04, Debian 12, Raspberry Pi OS Bookworm):

```sh
v=v0.3.0; arch=amd64            # arm64 on a Raspberry Pi
curl -LO https://github.com/iyotee/oxrtc/releases/download/$v/oxrtc-$v-linux-$arch.tar.gz
curl -LO https://github.com/iyotee/oxrtc/releases/download/$v/SHA256SUMS
sha256sum -c --ignore-missing SHA256SUMS
tar -xzf oxrtc-$v-linux-$arch.tar.gz
cd oxrtc-$v-linux-$arch
sudo apt install ffmpeg         # for transcodes and stills
```

**Windows** (10 and later, x86-64), in PowerShell:

```powershell
$v = "v0.3.0"
Invoke-WebRequest "https://github.com/iyotee/oxrtc/releases/download/$v/oxrtc-$v-windows-amd64.zip" -OutFile "oxrtc-$v-windows-amd64.zip"
Invoke-WebRequest "https://github.com/iyotee/oxrtc/releases/download/$v/SHA256SUMS" -OutFile SHA256SUMS
(Get-FileHash "oxrtc-$v-windows-amd64.zip" -Algorithm SHA256).Hash.ToLower()   # the same as its line in SHA256SUMS
Expand-Archive "oxrtc-$v-windows-amd64.zip" -DestinationPath .
cd "oxrtc-$v-windows-amd64"
winget install Gyan.FFmpeg      # or: choco install ffmpeg
```

There is no macOS download yet (*next release*), and nobody has run oxrtc on a
Mac so far.

### 2. Write `oxrtc.yaml`

In the folder you are now in, with your camera's address and a password of your
own:

```yaml
api:
  username: "admin"
  password: "change-me"
streams:
  garden: "rtsp://user:pass@192.168.1.100:554/stream1"
```

### 3. Run

```sh
./oxrtc -config oxrtc.yaml      # Windows: .\oxrtc.exe -config oxrtc.yaml
```

Open `http://127.0.0.1:1984/` on the same machine, give the user name and
password, and click the stream. The API listens on loopback by default; to reach
it from the LAN set `api.listen: ":1984"` - and read
[SECURITY.md](docs/SECURITY.md) first.

Keep **`oxrtc-exec` beside `oxrtc`** on Linux: FFmpeg starts through it,
confined and killed with oxrtc (without it oxrtc says so and runs FFmpeg
unconfined). On Windows, when the firewall asks, let `oxrtc.exe` through on
private networks: a viewer's WebRTC media arrives on port 8555, UDP and TCP.

## Running it

- `oxrtc -config <file>` (go2rtc's flag; `--config` and `-config=<file>` too);
  `oxrtc --version` prints `oxrtc version 0.3.0 linux/arm64`.
- FFmpeg is `ffmpeg.bin` of the file, else `$OXRTC_FFMPEG`, else `ffmpeg` from
  the `PATH`. FFmpeg 6.1, 7.1 and 8.0 are tested in CI.
- Logs go to standard output, one line an event, go2rtc's shape:
  `HH:MM:SS.mmm LVL [module] message key=value` (`log.level`).
- Ctrl+C or `SIGTERM` stops it with exit code 0; a port already in use or an
  unusable file exits with 1 and says why; a usage error with 2.

*Next release*, described in [PACKAGING.md](docs/PACKAGING.md):

- `-c`, several files and `key.sub=value` pieces merged in order, `oxrtc.yaml`
  or `go2rtc.yaml` found by itself, `oxrtc --validate-conf` (what a start would say, starting nothing).
- A hardened systemd unit in every Linux archive, and on Windows
  `oxrtc service install` to start it at boot.
- Container images on `ghcr.io/iyotee/oxrtc`, with or without FFmpeg.

## Release archives

0.3.0 is three archives (`linux-amd64`, `linux-arm64`, `windows-amd64`), a
CycloneDX SBOM per binary and `SHA256SUMS`. Each archive holds both licences and
`THIRD_PARTY_NOTICES.txt`. `SHA256SUMS` proves a download intact, not who built
it: this release is not signed.

*Next release*: `linux-armv7`, `linux-armv6`, `linux-386`, `windows-386`,
`windows-arm64`, `macos-arm64` and `macos-amd64` as well, and a Sigstore
signature beside each archive
([how to verify it](docs/SECURITY.md#verifying-a-release)).

## What it does, against go2rtc and MediaMTX

Read from their sources and checked on their binaries (go2rtc 1.9.15,
MediaMTX 1.21.3); every row, with what is planned for the gaps, is in
[PARITY.md](docs/PARITY.md).

| | go2rtc | MediaMTX | oxrtc 0.3.0 |
|---|---|---|---|
| RTSP and RTSPS cameras (TCP) | yes | yes | yes, the certificate checked on request (`#verify`) |
| RTSP over UDP, multicast | no | yes | not yet (M6) |
| HTTP Motion JPEG webcams | yes | no | yes |
| RTMP, SRT, WebRTC, HLS as inputs; ONVIF; HomeKit; vendor protocols | most | RTMP, SRT, WebRTC, HLS | not yet (M6, M8) |
| FFmpeg transcodes | yes, hardware too | through hooks | yes, declared before they run, confined on Linux; no hardware encoder yet |
| Sources that run a command (`exec:`, hooks) | yes | hooks | none |
| Several sources per stream, chosen by the viewer's codecs | yes | no | yes, H.265 by the browser's profile and level |
| WebRTC (WHEP) and go2rtc's WebSocket API | yes | WHEP | yes, both, with the session's own resource (trickle, end) |
| RTSP out | yes | yes, UDP too | yes (TCP) |
| MSE | yes | no | yes |
| MP4 over HTTP, one-frame MP4 | yes | its playback server only | yes |
| Motion JPEG and stills (`frame.jpeg`) | yes | no | yes, any stream (an encode shared by its readers) |
| HLS | yes (non-standard, by its own word) | yes | yes, MPEG-TS and fMP4 |
| Low-Latency HLS | no | fMP4 | fMP4 and MPEG-TS, parts of 100 ms |
| MPEG-DASH | no | no | yes |
| Publishing into the server (RTSP, RTMP, WHIP, SRT) | yes | yes | RTSP over TCP; RTMP, WHIP and SRT not yet (M6) |
| Two-way audio | yes | no | not yet (M6) |
| Recording and playback | no | yes | not yet (M7) |
| go2rtc's HTTP API, Home Assistant | yes | no | yes ([API.md](docs/API.md)) |
| Web interface | yes | a page per path | yes, its own, under a strict Content-Security-Policy |
| API never open without a credential, loopback included | no | no | yes |
| Every buffer and connection count bounded | unbounded queues in places | a write queue per reader | yes, each with a test |
| Metrics (Prometheus) | no | yes | not yet (M7) |
| Platforms | Windows, Linux, macOS, FreeBSD; many architectures | Linux, Windows, macOS | Windows x86-64, Linux x86-64 and arm64 |

## Measured

The bench ([`bench/`](bench/README.md)) runs go2rtc, MediaMTX and oxrtc one at a
time on the same machine, the same cameras and the same minutes, interleaved
A B B A, six repetitions, with real IP cameras and with synthetic ones whose
frame code is read off the picture in headless Edge. A row is **won** only when
oxrtc's 95 % interval is clear of both others', and a transcode's row is judged
only on the runs whose viewers received the bitrate imposed (D29). The latest
full session (round 2, 2026-11-24 to 2026-11-30, every transcode given the same
bitrate): **343 rows: 130 won, 155 tied, 2 tied behind, 7 lost, 49 without
verdict.**

- **Latency**, glass to glass, with lip sync on: 70.5 +/- 10.3 ms against
  MediaMTX's 110.6 +/- 5.5 and go2rtc's 605.1 (won).
- **HLS**, hls.js 1.7.4 (measured apart, six runs each; not yet a scenario of
  the bench): 271 +/- 13 ms behind the camera against go2rtc's fMP4 497 +/- 7
  and MediaMTX's Low-Latency 675 +/- 50.
- **Lost**: two cameras' recorder rate under MediaMTX, the browser's frames
  dropped on the real cameras (their keyframes arrive late), and the memory of
  B03 and B07 (ten cameras each; their CPU rows are won).
- **A choice with a cost**: with `webrtc.lip_sync: false` the picture is shown
  as soon as it is decoded and the sound trails it by its own buffer (195 ms
  measured, against MediaMTX's 101 ms with sync). The default keeps the two
  together.

Every row, lost ones included, is in [BENCHMARKS.md](docs/BENCHMARKS.md) and
[PARITY.md](docs/PARITY.md) ("The bench").

## Documents

| Page | What |
|---|---|
| [CONFIGURATION.md](docs/CONFIGURATION.md) | every key of the file: type, default, range, example |
| [PATHS.md](docs/PATHS.md) | every key of a `paths:` entry, MediaMTX's notation |
| [SOURCES.md](docs/SOURCES.md) | every source scheme and its options, with examples |
| [OUTPUTS.md](docs/OUTPUTS.md) | every way to read a stream, with examples |
| [API.md](docs/API.md) | every HTTP route; the same in OpenAPI at `/api/openapi.yaml` |
| [PLAYBACK.md](docs/PLAYBACK.md) | recordings over HTTP: the on-disk format, the catalog, `list`/`get` and what remains |
| [BROWSERS.md](docs/BROWSERS.md) | which codec each browser gets through each output |
| [CODECS.md](docs/CODECS.md) | every codec against every way in and out, in oxrtc, go2rtc and MediaMTX; held to the code by a test |
| [PROFILING.md](docs/PROFILING.md) | where the CPU and the memory go: the span profile, the native sampler, the heap profile, and each system's own tools |
| [SECURITY.md](docs/SECURITY.md) | what is open by default and what to set before exposing it |
| [COMPATIBILITY.md](docs/COMPATIBILITY.md) | the wire against go2rtc, measured |
| [PARITY.md](docs/PARITY.md) | every feature of go2rtc and MediaMTX, and where oxrtc stands |
| [BENCHMARKS.md](docs/BENCHMARKS.md) | the bench's rules, scenarios and sessions |
| [ARCHITECTURE.md](docs/ARCHITECTURE.md), [DECISIONS.md](docs/DECISIONS.md), [THREAT_MODEL.md](docs/THREAT_MODEL.md), [ROADMAP.md](docs/ROADMAP.md) | how it is built, why, against what, and what comes next |
| [BRAND.md](docs/BRAND.md) | the logo, the colours and how to use them |
| [CHANGELOG.md](CHANGELOG.md), [CONTRIBUTING.md](CONTRIBUTING.md) | what each release changed, and how to propose a change |

## Building from source

```sh
cargo build --release            # target/release/oxrtc
cargo test --workspace           # FFmpeg, ffprobe and go2rtc (OXRTC_GO2RTC) make more tests run
```

The toolchain is pinned in `rust-toolchain.toml`. The release assets build with
`scripts/release_local.py`, which `.github/workflows/release.yml` runs on a `v*`
tag; the script itself publishes nothing.

| Path | What |
|---|---|
| `crates/core` | streams, fan-out, the group-of-pictures cache, source supervision; no network I/O |
| `crates/rtsp-client`, `crates/http-client`, `crates/net` | camera ingest (on [retina](https://github.com/scottlamb/retina)) and what they share |
| `crates/depacketize` | RTP to frames, bounded |
| `crates/rtsp-server` | the RTSP server and the transcoders' publications |
| `crates/webrtc` | WHEP, on [str0m](https://github.com/algesten/str0m) (pure-Rust DTLS) |
| `crates/mp4`, `crates/mpegts`, `crates/audio` | fragmented MP4 (FLAC included), MPEG-TS, sound in process (G.711, G.722, Opus, resampling) |
| `crates/ffmpeg` | transcodes and stills through FFmpeg, confined on Linux |
| `crates/api` | the HTTP API, the WebSocket, MSE, MP4, MJPEG, HLS, DASH, the web interface |
| `apps/oxrtc`, `apps/oxrtc-exec` | the binary, and FFmpeg's confinement on Linux |
| `bench/`, `fuzz/`, `scripts/` | the comparison bench, the fuzz targets, the release and brand scripts |

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at
your option.
