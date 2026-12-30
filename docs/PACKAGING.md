# Packaging: containers, services, and what is signed

oxrtc ships as archives (Linux on x86-64, x86, 64-bit ARM, 32-bit ARM; Windows on
x86-64, x86 and ARM64; macOS on Apple silicon and Intel),
as container images, and with a hardened systemd unit and a Windows service
mode. Every release asset and image is signed with Sigstore, keylessly, and
attested by GitHub; how to check one is in
[SECURITY.md](SECURITY.md#verifying-a-release). The reasons for
the choices are [D64](DECISIONS.md).

## Platforms

| Archive | For | Notes |
|---|---|---|
| `linux-amd64` | PCs and servers | glibc 2.35 or newer |
| `linux-arm64` | Raspberry Pi 3 (64-bit system), 4 and 5, ARM servers | pages of 4 to 64 KiB |
| `linux-armv7` | Raspberry Pi 2 and later with a 32-bit system (Raspberry Pi OS 32-bit), other ARMv7 boards | needs NEON and VFPv3: every Pi 2 and later has them; an ARMv7 chip without NEON (the Tegra 2) does not run it |
| `linux-armv6` | Raspberry Pi Zero and Pi 1 (ARM1176) | the libopus' NEON code is left out |
| `linux-386` | 32-bit x86 systems (Debian i386, old PCs) | glibc 2.35 or newer; SSE2 |
| `windows-amd64` | Windows 10 and later | the C runtime is linked in |
| `windows-386` | 32-bit Windows 10 and 64-bit Windows | the C runtime is linked in |
| `windows-arm64` | Windows 11 on ARM (Snapdragon X, a Mac in a virtual machine) | the C runtime is linked in |
| `macos-arm64` | macOS 11 and later on Apple silicon | loads the system's libraries only; see below for the first run |
| `macos-amd64` | macOS 11 and later on Intel | built across from Apple silicon, the same |

The macOS binaries are not notarized (that needs an Apple developer account, a
decision of the owner of the project): the linker signs them ad hoc, which is
enough to run one built on the machine, and a browser's download carries a
quarantine mark that Gatekeeper refuses until `xattr -d com.apple.quarantine
oxrtc` (or a download with `curl`, which sets none) is run. `oxrtc-exec`, which
confines FFmpeg with Linux's own mechanisms, is a Linux file only: on a Mac
FFmpeg is started directly and stopped with oxrtc (a child that is killed when
oxrtc stops cleanly; an oxrtc killed hard leaves it to the operator, as on
BSD systems generally), on Windows it is held in a job object.

All Linux archives carry `oxrtc`, `oxrtc-exec` and the unit file
(`packaging/systemd/oxrtc.service`). The 32-bit ARM builds are checked at
build time for the ARM level their ELF attributes name (a single ARMv7 object
linked into the ARMv6 build would stop a Pi Zero at its first instruction).

## Containers

`ghcr.io/iyotee/oxrtc`, for `linux/amd64`, `linux/arm64` and `linux/arm/v7`:

| Tag | What |
|---|---|
| `0.3.1`, `0.3`, `latest` | oxrtc and `oxrtc-exec` on a distroless base (glibc, certificate authorities, no shell): for cameras and sources that need no FFmpeg |
| `0.3.1-ffmpeg`, `0.3-ffmpeg`, `ffmpeg` | the same on Debian 13 with its FFmpeg 7.1 (a line the CI tests): transcodes, stills, `ffmpeg:` sources, Motion JPEG from H.264 |

There is no `linux/arm/v6` image (MediaMTX and go2rtc have one, as their Go
binaries need no libc): no distribution ships a glibc built for ARMv6 with
hardware floating point, Debian's armhf being ARMv7, and the ARMv7 one stops a
Pi Zero at its first instruction. On a Pi Zero or Pi 1 use the `linux-armv6`
archive with the unit below.

After the first push of a tag, check the visibility of the package `ghcr.io/iyotee/oxrtc`:
GitHub may create a new package private (Package settings, Change visibility, public, once),
and `docker pull` needs a login for as long as it is.
A pre-release tag (`0.4.0-rc1`) is published under its own name only. The images
are made from the release archives (the checksum of each is read from
`SHA256SUMS` before it is unpacked), by the release workflow, after each image
has run on each architecture (`scripts/smoke_image.py`: `--version`, `GET /api` 200
with the credential and 401 without it, an RTSP `DESCRIBE` answered 200 with a
video track, FFmpeg present or absent as the tag says, a user that is not root).

- The configuration is `/config/oxrtc.yaml` (the image's `CMD` is `-config
  /config/oxrtc.yaml`); mount a directory there. The process runs as user and
  group 65532 and the directory must be readable by it (writable too to let
  `api.allow_config_write` rewrite the file).
- Ports: `1984/tcp` the API and web interface, `8554/tcp` RTSP, `8555` UDP and TCP
  WebRTC media. The defaults listen on loopback: in a container set
  `api.listen: ":1984"`, `rtsp.listen: ":8554"` (and a credential, which oxrtc
  asks for), and publish only what you need.
- WebRTC from outside the host needs the media port reachable and the right
  address offered: `--network host` is the simplest on a Linux host, else publish
  `8555` on both protocols and set `webrtc.candidates` to the host's address. A
  host port other than 8555 (`-p 46974:8555/tcp -p 46974:8555/udp`) is named with it:
  `webrtc.candidates: ["192.168.1.20:46974"]` is advertised at that port for UDP and for
  ICE over TCP both, as go2rtc does, so a viewer that reaches the host by TCP only still
  connects (proven in headless Edge against the image, below).

```sh
docker run -d --name oxrtc --restart unless-stopped \
  -v "$PWD/config:/config" \
  -p 1984:1984 -p 8554:8554 -p 8555:8555/tcp -p 8555:8555/udp \
  ghcr.io/iyotee/oxrtc:latest
```

```yaml
# compose.yaml
services:
  oxrtc:
    image: ghcr.io/iyotee/oxrtc:ffmpeg
    restart: unless-stopped
    volumes: ["./config:/config"]
    ports: ["1984:1984", "8554:8554", "8555:8555/tcp", "8555:8555/udp"]
```

```yaml
# config/oxrtc.yaml
api:
  listen: ":1984"
  username: "admin"
  password: "change-me"
rtsp:
  listen: ":8554"
streams:
  garden: "rtsp://user:pass@192.168.1.100:554/stream1"
```

There is no `HEALTHCHECK`: the plain image has no tool to run one, and the API
asks a credential on every request. Probe `GET /api` with it from the
orchestrator, or the RTSP port with a `DESCRIBE`.

To build the images yourself, put the release assets (or `python
scripts/release_local.py --out dist`) in `dist/` and run `docker buildx build
--target plain|ffmpeg .` (`--platform linux/amd64,linux/arm64,linux/arm/v7`
for several at once). The base images are pinned by digest.

## The Home Assistant app image

`ghcr.io/iyotee/oxrtc-app:<version>`, `linux/amd64` and `linux/arm64`, is the
image of the Home Assistant apps in `packaging/home-assistant-addon/`, made from
the `-ffmpeg` image of the same release. `release.yml` makes it when the tag
holds an app (D254): each architecture runs it first (`scripts/addon_smoke.sh`),
then it is pushed, signed by digest and attested, before the release is created.
A manual run publishes nothing: the image goes to a registry inside the job,
where it is signed and the signature verified. `ci.yml`'s `addon` job builds it
from the commit's own binary when the app changes.

The repository users add to Home Assistant is written from this tree by
`python3 scripts/addon_export.py v0.4.0 <folder>` (the release's version and
image in each `config.yaml`, the bases pinned by digest, read with `docker
buildx imagetools inspect`; `--base-digest` and `--oxrtc-digest` give them
without Docker). It creates and pushes nothing, and prints the commands that do.
Make the package `ghcr.io/iyotee/oxrtc-app` public after its first push.

## systemd (Linux)

`packaging/systemd/oxrtc.service` is in every Linux archive:

```sh
sudo install -m 755 oxrtc oxrtc-exec /usr/local/bin/
sudo install -d -m 755 /etc/oxrtc
sudo install -m 600 oxrtc.yaml /etc/oxrtc/oxrtc.yaml     # holds passwords: root's only
sudo install -m 644 packaging/systemd/oxrtc.service /etc/systemd/system/
sudo systemctl enable --now oxrtc
journalctl -u oxrtc -f
```

The unit runs oxrtc as a `DynamicUser` (no account to create or keep), reads
the configuration as a credential (`LoadCredential`: the file stays root's,
mode 600, and the service sees a copy: `systemctl restart oxrtc` after editing
it; `POST /api/restart` re-reads the copy the service started with), and may
write only `/var/lib/oxrtc`. Of what systemd offers it sets `NoNewPrivileges`,
`ProtectSystem=strict`, `ProtectHome`, `PrivateTmp`, `PrivateDevices`, `ProtectProc`,
`ProtectKernelTunables`, `ProtectKernelModules`, `ProtectKernelLogs`,
`ProtectControlGroups`, `ProtectClock`, `ProtectHostname`, an empty capability set,
`RestrictAddressFamilies` (IP, Unix and netlink), `RestrictNamespaces`,
`RestrictRealtime`, `RestrictSUIDSGID`, `LockPersonality`, `MemoryDenyWriteExecute`,
`SystemCallArchitectures=native` and `SystemCallFilter=@system-service`; the exit
codes 1 and 2 (a configuration that cannot start, a usage error) are not
restarted, anything else is. `systemd-analyze security oxrtc` scores it.

Changes the unit does not make for you, as a drop-in
(`systemctl edit oxrtc`):

- a **webcam** (`/dev/video0`): `PrivateDevices=no` and `DeviceAllow=/dev/video0 rw`
  (or `SupplementaryGroups=video`);
- the API **rewriting the configuration** (`api.allow_config_write`): run with
  `-config /var/lib/oxrtc/oxrtc.yaml` (an empty `ExecStart=` line first, then the
  new one, and drop the `LoadCredential` line), the file owned by the service's
  user (`systemd-run`'s `DynamicUser` is mapped to a name by `ls -l /var/lib/private`);
- ports under 1024: **both** `CapabilityBoundingSet=CAP_NET_BIND_SERVICE` and
  `AmbientCapabilities=CAP_NET_BIND_SERVICE`, or keep them above. The unit's bounding
  set is empty, so the ambient line alone changes nothing: the service still fails with
  `cannot listen ... Permission denied (os error 13)` (measured on Debian 13, systemd 257).

### Rotating the log file

`log.output: file` (or `log.destinations: [file]`) writes `oxrtc.log` in the working directory and, with
`log.file_max_mib` and `log.file_keep` set, rotates it itself: at the limit it is renamed to `oxrtc.log.1`, the older files up
by one and the oldest beyond `file_keep` removed, in the writer thread and on Windows too. To let `logrotate` do it instead
leave `log.file_max_mib` at `0` and send `SIGUSR1`, which makes oxrtc open the file again after `logrotate` renamed it (no
line is lost between the rename and the signal, and none is written twice; `copytruncate` is not needed):

```
/var/log/oxrtc/oxrtc.log {
    weekly
    rotate 8
    missingok
    notifempty
    postrotate
        systemctl kill --signal=SIGUSR1 oxrtc.service
    endscript
}
```

`SIGHUP` keeps meaning "read the configuration again".

## Windows service

```bat
oxrtc service install -config C:\ProgramData\oxrtc\oxrtc.yaml
oxrtc service start
oxrtc service stop
oxrtc service uninstall
```

From a prompt opened as administrator. The service is installed to start at boot
(delayed, once the network is up), as `NT AUTHORITY\LocalService` (no privilege;
`-account networkservice` or `localsystem` choose another), restarts after a
failure (5 s, 5 s, then every 30 s) and logs to `oxrtc.log` beside the
configuration (`-log <file>`; at most 10 MiB, then `oxrtc.log.1` replaces the
older). The configuration is checked when the service is installed, so a typo is
said at the prompt and not in the log of a service that will not start;
LocalService must be able to read it and write the log, which a directory under
`C:\ProgramData` allows. `-name` installs more than one. The service control
manager's stop ends it as Ctrl+C does.

## Reproducible, and no path of the builder in a binary

A build writes no path of the machine that made it: `--remap-path-prefix` for
rustc and `-ffile-prefix-map` (`/d1trimfile` for MSVC) for the C code map the
checkout, cargo's and rustup's directories to `/oxrtc`, `/cargo` and `/rustup`.
`scripts/release_paths.py` looks for the builder's home, workspace, cargo and
target directories in every binary `release_local.py` builds and in every
archive the release workflow is about to publish, and fails on one; CI's
`release-paths` job does the same on a release build of every push. A path is
looked for in its 8.3 form too (`C:\Users\RUNNER~1\CARGO~1\...`: cmake hands the C
compiler short paths, and the first workflow run's Windows binaries carried aws-lc's
source paths that way past a check that knew only the long names), and the Windows
build trims the short form of each directory as well as the long one (Windows on ARM
compiles aws-lc with clang-cl and libopus with MSVC's cl: each is given its own option,
`/clang:-ffile-prefix-map` and `/d1trimfile`).
