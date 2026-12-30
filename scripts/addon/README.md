# scripts/addon: a Home Assistant app without Home Assistant

Runs an oxrtc Home Assistant app the way the Supervisor starts it, behind a
stand-in Supervisor on a `hassio` network of the Supervisor's own addresses.
Standard library Python, one shell script, one Playwright script. It proves what
`docker run` with a folder mounted as `/data` cannot: bashio's API calls, the
token `with-contenv` hands to a run script, `/network/info`, and Ingress.

**A stand-in is not the Supervisor.** Installing, the options form, the
watchdog, `boot: auto`, AppArmor, backups and the security rating need the real
one (the Home Assistant development container, ROADMAP F33).

## The pieces

| file | what it does |
|---|---|
| `hassio_net.sh` | `up`, `down`, `status` of the Docker bridge `hassio`: 172.30.32.0/23, gateway 172.30.32.1, on a host interface of that name; refuses a network it did not make, or addresses already routed |
| `supervisor_standin.py` | in a container at 172.30.32.2: `/addons/self/info`, `/addons/self/options/config`, `/info`, `/core/info`, `/network/info`, `/network/interface/*/info`, `/supervisor/ping`, `/core/api/` and `/core/websocket` to `crates/hass/examples/fake_ha.rs` |
| `ingress_proxy.py` | same container: `/api/hassio_ingress/<token>/...` to the app's `ingress_port`, with the headers Core and the Supervisor send, WebSockets passed through |
| `run_app.py` | `up` (network, stand-in, the app with `/data/options.json`, `SUPERVISOR_TOKEN`, the maps, `--stop-timeout`), `probe`, `down` |
| `probe.sh` | what a run script asks, asked by the bashio of `ghcr.io/home-assistant/base-debian:trixie` |
| `edge_pages.mjs` | every web page under the Ingress prefix in headless Edge: console errors, failed requests, requests that leave the prefix, and the video of the stream page |

Access is the Supervisor's: no token 401, another token 403, an app without
`hassio_api: true` gets 403 on `/network/info`, the Core proxy needs
`homeassistant_api: true`.

## Run it

Docker is needed; `run_app.py` runs where Docker runs (on a Windows PC: in WSL2,
as root). Linux binaries of oxrtc and of the stand-in Home Assistant:

```sh
cargo build -p oxrtc -p oxrtc-hass --bin oxrtc --example fake_ha --locked
python3 scripts/addon/run_app.py up \
    --binary target/debug/oxrtc --fake-ha target/debug/examples/fake_ha \
    --result /tmp/run.json
python3 scripts/addon/run_app.py probe
node scripts/addon/edge_pages.mjs <playwright package dir> /tmp/run.json /tmp/pages --video cam
python3 scripts/addon/run_app.py down
```

With an app folder or image instead of a binary:

```sh
python3 scripts/addon/run_app.py up --build <app folder> --app-config <app folder>/config.yaml
```

Every listener the harness configures is between 31000 and 32000, not oxrtc's
own ports: WSL2 forwards a port bound inside it to the Windows host.
The camera is
the image smoke test's (`scripts/smoke_camera.py`); `--camera file.h264` plays
another (15 frames a second). `--binary` takes a go2rtc binary too (it reads the
same file), for a side by side behind the same Ingress and network.
`--option key=value` overrides a default option, `--old-ingress-headers` sends
what Home Assistant sent before 2026.12 (no `X-Forwarded-Prefix`).

`down` removes the two containers and the network it made, and its work folder
(`oxrtc-addon-harness` under the temporary folder, or `--work`). The pulled images stay:
`python:3.13-slim-trixie` and `ghcr.io/home-assistant/base-debian:trixie`.

## Where it differs from the real thing

* The Ingress proxy relays bytes. Core and the Supervisor read and re-frame
  answers and WebSocket messages; the request's headers are theirs.
* The `ingress_session` cookie is not checked: the browser counts as signed in.
* `/core/websocket` of an app without `homeassistant_api` answers 403; the
  Supervisor answers `auth_invalid` in the WebSocket.
* The `manager` role is not modelled.
* `fake_ha` speaks the WebSocket API only, so `/core/api/` answers what it
  answers (nothing useful); give `standin.json` a `core` address for a real one.

## Tests

`python -m unittest discover -s scripts/tests` covers the access rules, the
routes, the headers and the tunnels over real sockets, the `config.yaml` reader
and the `docker run` of the app; on Linux it runs `bash -n` and `shellcheck`
over the scripts.
