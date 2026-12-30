#!/usr/bin/env bash
# addon_smoke.sh <app image>: what ci.yml and release.yml run of a built app
# image. The binary and FFmpeg of the image answer (on any architecture the
# machine can run), and, once the app wires the Ingress listener, the harness of
# scripts/addon starts it behind the stand-in Supervisor with a camera of
# scripts/smoke_camera.py: it answers through Ingress and gives a still of it.
# Run from the repository's root, where Docker runs.
set -euo pipefail
image=${1:?usage: addon_smoke.sh <app image>}
config=packaging/home-assistant-addon/oxrtc/config.yaml

docker run --rm --entrypoint /bin/sh "$image" -ec 'oxrtc -version; ffmpeg -hide_banner -version | head -n 1'

if ! grep -q ingress_allow_from "$config"; then
  echo "::warning::the app does not wire the Ingress listener (ROADMAP F33, HA3): the harness is not run"
  exit 0
fi

work=$(mktemp -d)
cleanup() {
  python3 scripts/addon/run_app.py down || true
  rm -rf "$work"
}
trap cleanup EXIT
python3 scripts/addon/run_app.py up --image "$image" --app-config "$config" --result "$work/app.json"
python3 scripts/addon/run_app.py probe
url=$(python3 -c 'import json, sys; run = json.load(open(sys.argv[1])); print(run["base_url"] + run["prefix"])' "$work/app.json")
curl --fail --silent --show-error --max-time 60 -o "$work/frame.jpg" "$url/api/frame.jpeg?src=cam"
test -s "$work/frame.jpg"
echo "a still of the camera through Ingress: $(wc -c < "$work/frame.jpg") bytes"
