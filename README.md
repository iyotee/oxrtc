# oxrtc

A real-time media gateway for IP cameras, written in Rust. It reads your
cameras (RTSP, RTSPS, HTTP Motion JPEG webcams), keeps one connection to each,
and serves them to every kind of viewer: browsers over WebRTC, MSE, HLS,
Low-Latency HLS, DASH and Motion JPEG, recorders and players over RTSP and MP4,
Home Assistant and anything else built for go2rtc's API. It transcodes with
FFmpeg only for the viewer that needs it, starts sources on demand, bounds
every buffer, and never opens its administration API without a password.

> **Status: 0.3.0** (released 2026-11-30). It is the media server of
> openIVR since 2026-11-17, in place of go2rtc. Its arm64 build is tested in a
> Debian 13 arm64 container in CI, and 0.2.0's has run on a Raspberry Pi inside
> openIVR since 2026-11-21 (this release's not yet); releases from the next one are
> signed ([docs/SECURITY.md](docs/SECURITY.md#verifying-a-release)), and there is no
> stability promise for the configuration or the API before 1.0
> ([ROADMAP.md](docs/ROADMAP.md)).

## Why

[go2rtc](https://github.com/AlexxIT/go2rtc) and
[MediaMTX](https://github.com/bluenviron/mediamtx) are excellent, and they are
what oxrtc measures itself against. The goal is to be the union of the two -
go2rtc's camera side and browser formats, MediaMTX's protocol depth and
operations - and to measure better than both on the same machine, with the
same cameras, on every row of a public bench. What it changes today:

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
  parameters and answers: openIVR, Home Assistant's `go2rtc` integration and
  go2rtc's own player work against it.

## Start in two minutes

Download the archive for your machine from the
[latest release](https://github.com/iyotee/oxrtc/releases/latest), check it,
and write a configuration file. Save this as `oxrtc.yaml`, with your camera's
address and a password of your own:

```yaml
api:
  username: "admin"
  password: "change-me"
streams:
  garden: "rtsp://user:pass@192.168.1.100:554/stream1"
```

Then open `http://127.0.0.1:1984/` on the same machine, log in, and click
the stream. The API listens on loopback by default; to reach it from the LAN
set `api.listen: ":1984"` - and read [SECURITY.md](docs/SECURITY.md) first.

### Linux (x86-64) and Raspberry Pi

The Linux binaries need glibc 2.35 or newer (Ubuntu 22.04, Debian 12,
Raspberry Pi OS Bookworm) and nothing else: no OpenSSL. Use `arm64` on a
Raspberry Pi 3, 4 or 5 with a 64-bit system, `armv7` on a Pi 2 or later with a
32-bit one, `armv6` on a Pi Zero or Pi 1, `amd64` on a PC.

```sh
v=v0.3.0; arch=arm64
curl -LO https://github.com/iyotee/oxrtc/releases/download/$v/oxrtc-$v-linux-$arch.tar.gz
curl -LO https://github.com/iyotee/oxrtc/releases/download/$v/SHA256SUMS
sha256sum -c --ignore-missing SHA256SUMS
tar -xzf oxrtc-$v-linux-$arch.tar.gz
cd oxrtc-$v-linux-$arch
sudo apt install ffmpeg        # for transcodes and stills; the system's FFmpeg
./oxrtc -config oxrtc.yaml
```

Keep **`oxrtc-exec` beside `oxrtc`**: FFmpeg starts through it, confined and
killed with oxrtc (without it oxrtc says so and runs FFmpeg unconfined).
FFmpeg 6.1, 7.1 and 8.0 are tested in CI.

### Windows (10 and later, x86-64)

```powershell
$v = "v0.3.0"
Invoke-WebRequest "https://github.com/iyotee/oxrtc/releases/download/$v/oxrtc-$v-windows-amd64.zip" -OutFile "oxrtc-$v-windows-amd64.zip"
Invoke-WebRequest "https://github.com/iyotee/oxrtc/releases/download/$v/SHA256SUMS" -OutFile SHA256SUMS
(Get-FileHash "oxrtc-$v-windows-amd64.zip" -Algorithm SHA256).Hash.ToLower()   # the same as its line in SHA256SUMS
Expand-Archive "oxrtc-$v-windows-amd64.zip" -DestinationPath .
cd "oxrtc-$v-windows-amd64"
winget install Gyan.FFmpeg      # or: choco install ffmpeg
.\oxrtc.exe -config oxrtc.yaml
```

The binary carries its C runtime (no Visual C++ Redistributable). When
Windows asks, let `oxrtc.exe` through the firewall on private networks: a
viewer's WebRTC media arrives on its port 8555, UDP and TCP.

### macOS (11 and later)

```sh
v=v0.3.1; arch=arm64            # the first release with a macOS archive; amd64 on an Intel Mac
curl -LO https://github.com/iyotee/oxrtc/releases/download/$v/oxrtc-$v-macos-$arch.tar.gz
tar -xzf oxrtc-$v-macos-$arch.tar.gz && cd oxrtc-$v-macos-$arch
brew install ffmpeg             # for transcodes and stills
./oxrtc -config oxrtc.yaml
```

The binary is not notarized: a browser's download carries a quarantine mark
Gatekeeper refuses until `xattr -d com.apple.quarantine oxrtc` ([docs/PACKAGING.md](docs/PACKAGING.md)).

### Running it

- `oxrtc -c <file>` (go2rtc's flags: `-c`, `-config`, `--config`, `-c=<file>`; given more than
  once the files, `{yaml: or json}` texts and `key.sub=value` pieces are merged in order).
  With no `-c`, `oxrtc.yaml` and then `go2rtc.yaml` of the working directory are read;
  `oxrtc --check <file>` says whether a file would start (exit 0 or 1) and starts nothing;
  `oxrtc -v` (or `--version`) prints `oxrtc version 0.3.0 linux/arm64`.
- FFmpeg is `ffmpeg.bin` of the file, else `$OXRTC_FFMPEG`, else `ffmpeg` from
  the `PATH`.
- Logs go to standard output, one line an event, go2rtc's shape:
  `HH:MM:SS.mmm LVL [module] message key=value` (`log.level`).
- Ctrl+C or `SIGTERM` stops it with exit code 0 (on Windows Ctrl+Break and
  closing the console too); a port already in use or an unusable file exits
  with 1 and says why; a usage error with 2.
- As a service: a hardened systemd unit is in every Linux archive
  (`packaging/systemd/oxrtc.service`: a dynamic user, a read-only system, the
  configuration as a credential), and on Windows `oxrtc service install -config
  C:\ProgramData\oxrtc\oxrtc.yaml` then `oxrtc service start` (from an
  administrator's prompt) starts it at boot as `LocalService`, restarts it after
  a failure and keeps its log in a file of 10 MiB at most.
- In a container: `docker run -v "$PWD/config:/config" -p 1984:1984 -p
  8554:8554 -p 8555:8555/tcp -p 8555:8555/udp ghcr.io/iyotee/oxrtc` (`:ffmpeg`
  for the image with FFmpeg), for amd64, arm64 and 32-bit ARM.
  [docs/PACKAGING.md](docs/PACKAGING.md) says how each is installed.

## Release archives

A release is ten archives, an SBOM per binary, one checksum file, and a
signature bundle beside each archive and the checksum file:

| Asset | For |
|---|---|
| `oxrtc-v<version>-linux-amd64.tar.gz` | Linux on x86-64: `oxrtc`, `oxrtc-exec` |
| `oxrtc-v<version>-linux-arm64.tar.gz` | Linux on 64-bit ARM (Raspberry Pi 3 to 5 with a 64-bit system): `oxrtc`, `oxrtc-exec` |
| `oxrtc-v<version>-linux-armv7.tar.gz` | Linux on 32-bit ARM with NEON (Raspberry Pi 2 and later with Raspberry Pi OS 32-bit): `oxrtc`, `oxrtc-exec` |
| `oxrtc-v<version>-linux-armv6.tar.gz` | Linux on ARMv6 (Raspberry Pi Zero and 1): `oxrtc`, `oxrtc-exec` |
| `oxrtc-v<version>-linux-386.tar.gz` | Linux on 32-bit x86: `oxrtc`, `oxrtc-exec` |
| `oxrtc-v<version>-windows-amd64.zip` | Windows 10 and later on x86-64: `oxrtc.exe` |
| `oxrtc-v<version>-windows-386.zip` | 32-bit Windows: `oxrtc.exe` |
| `oxrtc-v<version>-windows-arm64.zip` | Windows 11 on ARM: `oxrtc.exe` |
| `oxrtc-v<version>-macos-arm64.tar.gz` | macOS 11 and later on Apple silicon: `oxrtc` |
| `oxrtc-v<version>-macos-amd64.tar.gz` | macOS 11 and later on Intel: `oxrtc` |
| `*.cdx.json` | a CycloneDX SBOM per binary (also in each archive's `sbom/`) |
| `SHA256SUMS` | the SHA-256 of every asset |
| `*.sigstore.json` | a Sigstore bundle: the signature of each archive and of `SHA256SUMS`, made keylessly by the release workflow |

Each archive also holds both licences, this README and
`THIRD_PARTY_NOTICES.txt`, the licences of every crate compiled in; the Linux
ones the systemd unit. `SHA256SUMS` proves an asset intact; the bundle proves
the release workflow of this repository made it, and
[docs/SECURITY.md](docs/SECURITY.md#verifying-a-release) says how to check one
with `cosign verify-blob` (releases up to 0.3.0 are not signed).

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
| Publishing into the server (RTSP, RTMP, WHIP, SRT) | yes | yes | not yet (M6) |
| Two-way audio | yes | no | not yet (M6) |
| Recording and playback | no | yes | not yet (M7) |
| go2rtc's HTTP API, Home Assistant | yes | no | yes ([API.md](docs/API.md)) |
| Web interface | yes | a page per path | yes, its own, under a strict Content-Security-Policy |
| API never open without a credential, loopback included | no | no | yes |
| Every buffer and connection count bounded | unbounded queues in places | a write queue per reader | yes, each with a test |
| Metrics (Prometheus) | no | yes | not yet (M7) |
| Platforms | Windows, Linux, macOS, FreeBSD; many architectures | Linux, Windows, macOS | Windows x86-64, Linux x86-64 and arm64 |

## Measured

The bench (`bench/`) runs go2rtc, MediaMTX and oxrtc one at a time on the same
machine, the same cameras and the same minutes, interleaved A B B A, six
repetitions, the owner's real cameras and synthetic ones with a frame code
read off the picture in headless Edge. A row is **won** only when oxrtc's 95 %
interval is clear of both others', and a transcode's row is judged only on
the runs whose viewers received the bitrate imposed (D29). The
latest full session (round 2, 2026-11-24 to 2026-11-30, every transcode given
the same bitrate): **343 rows: 130 won, 155 tied, 2 tied behind, 7 lost, 49
without verdict.**

- **Latency**, glass to glass, with lip sync on: 70.5 +/- 10.3 ms against
  MediaMTX's 110.6 +/- 5.5 and go2rtc's 605.1 (won).
- **HLS**, hls.js 1.7.4 (measured apart, six runs each A B B A; not yet a
  scenario of the bench): 271 +/- 13 ms behind the camera against go2rtc's
  fMP4 497 +/- 7 and MediaMTX's Low-Latency 675 +/- 50; the first HLS
  picture on a camera nobody reads comes with go2rtc's within the spread and
  before MediaMTX's (the first keyframe is a segment of its own), about 0.2 s
  after go2rtc's once the camera's keyframe is there.
- **Lost**: two cameras' recorder rate under MediaMTX,
  the browser's frames dropped on the owner's cameras (their keyframes arrive
  late), and the memory of B03 and B07 (ten cameras each; their CPU rows are
  won).

Every row, lost ones included, is in [BENCHMARKS.md](docs/BENCHMARKS.md) and
[PARITY.md](docs/PARITY.md) ("The bench"); how to run the bench is
[bench/README.md](bench/README.md). The generated tables of each session
(`bench/tables.py`) are published in openIVR's repository, `results_bench/`.

## Documents

| Page | What |
|---|---|
| [CONFIGURATION.md](docs/CONFIGURATION.md) | every key of the file: type, default, range, example |
| [SOURCES.md](docs/SOURCES.md) | every source scheme and its options, with examples |
| [OUTPUTS.md](docs/OUTPUTS.md) | every way to read a stream, with examples |
| [API.md](docs/API.md) | every HTTP route; the same in OpenAPI at `/api/openapi.yaml` |
| [BROWSERS.md](docs/BROWSERS.md) | which codec each browser gets through each output |
| [SECURITY.md](docs/SECURITY.md) | what is open by default and what to set before exposing it |
| [COMPATIBILITY.md](docs/COMPATIBILITY.md) | the wire against go2rtc, measured, and what openIVR relies on |
| [PARITY.md](docs/PARITY.md) | every feature of go2rtc and MediaMTX, and where oxrtc stands |
| [BENCHMARKS.md](docs/BENCHMARKS.md) | the bench's rules, scenarios and sessions |
| [ARCHITECTURE.md](docs/ARCHITECTURE.md), [DECISIONS.md](docs/DECISIONS.md), [THREAT_MODEL.md](docs/THREAT_MODEL.md), [ROADMAP.md](docs/ROADMAP.md) | how it is built, why, against what, and what comes next |

## Building from source

```sh
cargo build --release            # target/release/oxrtc
cargo test --workspace           # FFmpeg, ffprobe and go2rtc (OXRTC_GO2RTC) make more tests run
```

The toolchain is pinned in `rust-toolchain.toml`. The release assets build
with `scripts/release_local.py` (the three platforms on one Windows machine,
the Linux ones cross-compiled with cargo-zigbuild; `--platform linux-amd64
--platform linux-arm64` on Linux), which `.github/workflows/release.yml` runs
on a `v*` tag; the script itself publishes nothing.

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
| `bench/`, `fuzz/`, `scripts/` | the comparison bench, the fuzz targets, the release scripts |

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at
your option.
