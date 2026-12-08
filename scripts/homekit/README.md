# HomeKit test rig (PLAN-F27-HOMEKIT, step HKRTP1)

HomeKit peers on this PC, for the `crates/srtp` and `crates/homekit` lanes (HKRTP2-5)
to prove SRTP and the HomeKit media plane against, instead of a fake HAP stack. Python,
not Rust (HKRTP1 itself has no Rust); a venv of its own, never the openIVR venv and
never a global install:

```
"<python 3.12>" -I -m venv K:/LABS/CascadeProjects/oxrtc-lanes/work/hkrtp/venv
K:/LABS/CascadeProjects/oxrtc-lanes/work/hkrtp/venv/Scripts/python.exe -I -m pip install \
  HAP-python aiohomekit zeroconf tlv8 cryptography psutil PyYAML opencv-python-headless
```

The venv is not committed (`.gitignore` covers `work/`); only this directory and its
README are.

Every script binds to one interface only, given by `--interface`, so the rig never
talks on the real LAN: on this PC, the Hyper-V/WSL vEthernet address
(`172.26.112.1` here - find yours with `ipconfig` / `ip addr`), never the Wi-Fi/Ethernet
one. mDNS names are prefixed `oxrtc-proof-` so a capture is recognisable at a glance.

## Scripts

| Script | Status | What it does |
|---|---|---|
| `hk_camera.py` | done, proven | A HAP-python `Camera` accessory (fixed or random pin, state in a temp directory, TCP port probed and reported on stdout as JSON, `--interface`) streaming synthetic H.264 (`testsrc2` + the bench's frame code, `libx264 -profile:v main -level 3.1`, no B-frames) and a 1 kHz beep as Opus (FFmpeg's native `opus` encoder: see "FFmpeg note" below), SRTP-encrypted to the controller's `SetupEndpoints` addresses and keys. `get_snapshot` renders one frame of the same source as a JPEG. `--motion-every N` toggles a `MotionSensor`. `--max-streams` refuses sessions past the cap. |
| `mdns_probe.py` | done, proven | `browse` / `register` / `resolve` for `_hap._tcp.local.` through `zeroconf`, NDJSON output, `--interface` required for anything other than loopback. |
| `mdns_sniff.py` | done, proven | A raw UDP 5353 multicast listener (no mDNS parsing) that dumps every packet as hex plus a JSON header, for a test that needs the exact bytes. |
| `hk_controller.py` | **not done** | A minimal HAP controller for the bench (pair-setup/pair-verify without `aiohomekit`'s zeroconf-centred API, an SRTP receiver, RTCP receiver reports, frame-code decoding, JSON results). This is the piece HKRTP2's SRTP interoperation proof and HKRTP3/4's real-path proofs lean on most; writing RFC 3711 key derivation plus the HAP pair-setup SRP6a/Curve25519/ChaCha20-Poly1305 exchange correctly, from scratch, needs more session time than this step had left. Left for the next pass on this item. |
| `go2rtc_rig.py` | **not done** | go2rtc 1.9.15 as a HAP accessory and as a HAP controller, with its own pairing endpoints. |
| `capture_go2rtc.py` | **not done** | Recording go2rtc's real HAP exchanges (both roles) and mDNS answers as fixtures for the other crates' tests. Needs `hk_controller.py` or `go2rtc_rig.py` first to have something to capture against. |

## What is proven so far (real path, this PC, loopback/Hyper-V interface)

- `hk_camera.py --no-advertise --interface 127.0.0.1 --port 0`: binds a probed TCP
  port, prints `{"event": "listening", "port": <port>, "pincode": "...", ...}`,
  HAP-python's pairing code is live and waiting (confirmed by the printed pincode
  prompt). SRTP streaming itself (full `SetupEndpoints` → `start_stream` → the
  FFmpeg command above) is implemented but **not yet exercised end to end**, because
  that needs a working controller (`hk_controller.py`, below) to drive the
  `SetupEndpoints`/`SelectedStreamConfiguration` characteristics - a `start_stream`
  unit test with a hand-built `stream_config` dict would prove less than the real
  negotiation, so it was not substituted for it.
- `mdns_probe.py register` + `mdns_probe.py browse` + `mdns_probe.py resolve`: a
  round trip on `172.26.112.1` finds the registered `_hap._tcp.local.` service with
  its TXT record in both `browse` and `resolve`.
- `mdns_sniff.py`: captured 7 real multicast packets of a `register` run's
  announcement traffic on the same interface, written as hex to a JSONL file.

## FFmpeg note (checked on this PC, FFmpeg 8.0.1-essentials, gyan.dev build)

The plan this rig follows says FFmpeg 8.0.1 has neither `libopus` nor `libfdk_aac`,
so HAP-python's own `opus`/AAC path needs an override. On this PC's build,
`-enable-libopus` **is** set (`ffmpeg -encoders` lists `libopus`) - only
`libfdk_aac` is really missing (confirmed: absent from `-encoders`). `hk_camera.py`
still uses the native experimental `opus` encoder (`-c:a opus -strict -2 -ar
{rate} -ac {channels} -application lowdelay -frame_duration 20`), matching the
plan's documented command line exactly rather than forking behaviour between
builds that do and do not carry `libopus`; AAC-ELD (HKRTP5) stays out of reach on
this PC either way, consistent with the plan's own point (3) for that step.

## Next steps (not this session)

1. `hk_controller.py`: pair-setup (SRP6a against HAP-python's accessory, `srptools`
   if needed), pair-verify (Curve25519 + HKDF + ChaCha20-Poly1305, RFC per
   HAP §5.6), `GET /accessories`, event subscription, `SetupEndpoints` +
   `SelectedStreamConfiguration`, the RFC 3711 SRTP receiver (`cryptography`
   AES-CTR/HMAC-SHA1), RTCP receiver reports, frame-code decoding via an `ffmpeg`
   pipe, JSON results.
2. Re-run `hk_camera.py`'s streaming path end to end once the controller exists.
3. `go2rtc_rig.py`, `capture_go2rtc.py`.
4. ROADMAP item HKRTP1: keep "in progress" until (1)-(3) land; do not tick it from
   this partial state.
