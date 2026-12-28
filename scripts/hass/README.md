# The Home Assistant rig

A real Home Assistant (2026.11.3) with real cameras behind it, started and stopped by two commands, for every proof
that oxrtc and a Home Assistant meet (decision D126; N-HASS in `docs/ROADMAP.md`). Nothing here is part of a cargo build.

## What it is

| piece | what | where |
|---|---|---|
| Home Assistant 2026.11.3 | the WSL1 distribution `ivr-test` (`OXRTC_HASS_DISTRO`), its venv `/root/m5-clients/ha-venv` **read only**, a configuration directory of its own: `/root/hass-lane/ha-config`, wiped at every start | `rig.py` |
| the cameras' server | a go2rtc 1.9.15 with two synthetic cameras published by FFmpeg (`bench/cams`, 640x360, H.264, PCMA) | `rig.py`, `bench/` |
| the provider | the server Home Assistant's `go2rtc` integration points at: `oxrtc` (`OXRTC_BIN`) or `go2rtc` 1.9.15 | `rig.py up --provider` |
| `camera.cam1` | a generic camera by config flow (its stream source is RTSP; the entry is titled `127_0_0_1`, as Home Assistant derives it) | `rig.py` |
| `camera.cam2` | an `ffmpeg` platform camera written in YAML | `rig.py` |
| `camera.cam3` | an `mjpeg` camera by config flow (go2rtc re-encodes the substream) | `rig.py` |
| `camera.probe` | `custom_components/oxrtc_probe_cam`: a camera that answers `camera/webrtc/offer` itself and names a data channel, as a Nest, Ring or Matter camera does (it forwards the offer to a WHEP address and logs each call to `/root/hass-lane/probe.jsonl`) | `custom_components/` |
| a long-lived access token | made by `auth/long_lived_access_token` for the onboarded user, written to `.rig/ha-token.json` (git-ignored, never printed) | `wsl/ha_tools.py` |

Every port is probed free (TCP and UDP for a listener that binds both) and is none of the owner's NVR's, none of the CLIENTS
rig's (44721, 44722, 44702, 44711). They are in `.rig/rig.json`. Everything heavy goes through the lane lock.

## Two commands

```bash
# from the repository root; <lanes> is the folder that holds lane-run.sh
bash <lanes>/lane-run.sh <lane> bash scripts/hass/start.sh go2rtc    # about 4 minutes; prints "ready"
bash scripts/hass/stop.sh
```

`start.sh [oxrtc|go2rtc]` starts a supervisor process in the background (it owns the camera server and the publishers: they
live as long as it does), onboards Home Assistant, configures the cameras and returns when `READY` is in `.rig/up.log`.
`stop.sh` asks the supervisor to stop (a stop file), waits, and kills what is left **by the PIDs it recorded**, never by
name. The Home Assistant process is stopped through the PID file of its own run script.

Environment: `OXRTC_GO2RTC` (go2rtc 1.9.15), `OXRTC_BIN` (oxrtc, for the provider), `OXRTC_HASS_WORK` (default `.rig/`),
`OXRTC_HASS_DISTRO`. Python 3.12 on Windows with `pyyaml` and `psutil` (the bench's).

## The tools

| command | what |
|---|---|
| `python scripts/hass/rig.py status` | the ports and which processes are alive |
| `python scripts/hass/rig.py tool ha_tools.py entries\|states camera.\|get /api/...` | a question to Home Assistant, in the WSL |
| `python scripts/hass/rig.py tool ha_ws.py script.json out.json` | a websocket conversation recorded as a fixture, every secret replaced (`wsl/ha_ws.py` says how) |
| `bash scripts/hass/smoke.sh` | every measurement of D126, one after the other, each printed |
| `python scripts/hass/measure_go2rtc.py` | go2rtc 1.9.15 against the live Home Assistant: `hass://`, `/api/hass`, `/api/streams`, the RTSPtoWeb routes |
| `python scripts/hass/measure_mediamtx.py` | MediaMTX 1.21.3: no Home Assistant, hass or RTSPtoWeb route |
| `python scripts/hass/releases.py 2024.10.4 ...` | which releases ship `rtsp_to_webrtc` and speak `camera/web_rtc_offer` (a wheel read from PyPI, then deleted) |
| `python scripts/hass/old_release.py up --server oxrtc\|go2rtc\|none` / `down` | HASSHM3: Home Assistant 2024.10.4 (the last release with `rtsp_to_webrtc` and `camera/web_rtc_offer`; `/root/hass-old` in the WSL2 distribution `OXRTC_OLD_DISTRO`, default `Debian`; its venv needs `josepy<2`) with the integration pointed at the server and a camera on the synthetic camera; WSL2 reaches the server through `wsl/reverse_relay.py` (Windows dials in: no firewall rule) |
| `node scripts/hass/old_browser.mjs <ha url> <password> <seconds> <out.json> [shot.png]` | the old Home Assistant's own frontend in headless Edge on the live camera card: resolution, fps, packets lost, first picture time (`.rig-old/secret.json` has the password) |
| `bash scripts/hass/old_hass_source.sh [seconds]` | go2rtc 1.9.15's `hass://` source against that Home Assistant (legacy protocol): the wait for a first answer |
| `python scripts/hass/record_fixtures.py` | the real conversations as `crates/hass/tests/fixtures/real_*.json`; stops before copying if a token is still in them |

## What it taught (also in D126 and `docs/COMPATIBILITY.md`)

- Home Assistant 2026.x moves a YAML `http:` block into storage as a *pending* configuration and reverts it, with a
  **restart, five minutes later**, unless `http/config/promote` is sent: the rig sends it.
- A camera that overrides `async_handle_async_webrtc_offer` is a native WebRTC provider only when it also has
  `CameraEntityFeature.STREAM`; without it `camera/capabilities` answers `[]` and every `camera/webrtc/*` command fails.
- The generic camera's entity is `camera.127_0_0_1` (named from its host); the rig renames it `camera.cam1`.
- The bench's `Child` ties a process to the one that started it (a Windows job): a rig that returned would lose its cameras,
  hence the supervisor.

## Not here

A real Supervisor and its add-ons (Docker does not answer here), a Nest, Ring or Matter camera and Frigate. The native
WebRTC path is proven with the probe camera, which uses the same `camera/webrtc.py` contract; the owner's own check is the
last word for a real WebRTC-only camera. Nothing of the owner's NVR (7998, 7999, 1984, 8554, 8555) or of the CLIENTS rig is
touched. No credential is printed: the token file is written, never echoed, and the fixtures are scanned for it.
