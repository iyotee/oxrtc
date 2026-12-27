#!/usr/bin/env bash
# Starts the Home Assistant rig (see README.md): start.sh [oxrtc|go2rtc]  (the provider Home Assistant's go2rtc integration
# uses). The rig is a supervisor process kept alive in the background (it owns the camera server and the publishers);
# this script returns when Home Assistant is onboarded and the cameras are configured. Log: scripts/hass/.rig/up.log.
# The heavy steps belong behind the lane's lock: bash <lanes>/lane-run.sh <lane> bash scripts/hass/start.sh
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
mkdir -p "$here/.rig"
nohup python "$here/rig.py" up --provider "${1:-oxrtc}" > "$here/.rig/up.log" 2>&1 &
exec python "$here/rig.py" wait --timeout 900
