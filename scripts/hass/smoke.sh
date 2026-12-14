#!/usr/bin/env bash
# The HASRIG1 smoke: every measurement of D126 in one run, each printed as it is taken. The rig must be up (start.sh go2rtc).
#   bash <lanes>/lane-run.sh <lane> bash scripts/hass/smoke.sh
# 1-4 go2rtc 1.9.15 against the live Home Assistant: hass:// dials, /api/hass, /api/streams, the RTSPtoWeb routes
# 5   which Home Assistant releases ship rtsp_to_webrtc and speak camera/web_rtc_offer (three wheels, about 100 MB)
# 6   MediaMTX 1.21.3: its API has no Home Assistant, hass or RTSPtoWeb route
# 7   the real conversations of the current Home Assistant, to a temporary folder (not into crates/)
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
: "${OXRTC_GO2RTC:=K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe}"
: "${OXRTC_MEDIAMTX:=K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe}"
export OXRTC_GO2RTC OXRTC_MEDIAMTX PYTHONIOENCODING=utf-8
out="$(mktemp -d)"
echo "== 1-4 go2rtc"; python "$here/measure_go2rtc.py" --out "$out/go2rtc.json" | python -c "
import json,sys; d=json.load(sys.stdin)
print('dials', {k:(v['ffprobe_exit'],v['seconds']) for k,v in d['1_dials'].items()}, 'time_to_fail_ms', d['1_time_to_fail_ms'])
print('ha log:', [l.split('] ',1)[-1] for l in d['1_ha_log'] if 'unknown command' in l.lower()][:1])
print('token in /api/streams:', d['3_streams_has_token'], '| /api/hass echoes password:', d['2_hass']['echoes_password'], 'homekit key:', d['2_hass']['echoes_homekit_key'])
print('shim:', {k:v.get('status') for k,v in d['4_shim'].items()})"
echo "== 5 releases"; python "$here/releases.py" 2024.10.4 2025.5.3 2025.6.0
echo "== 6 MediaMTX"; python "$here/measure_mediamtx.py" | python -c "
import json,sys; d=json.load(sys.stdin); print(d['version'], d['statuses_on_the_api_port'], 'routes in source', d['api_routes_in_source'], 'naming hass/rtsptoweb', d['routes_naming_hass_or_rtsptoweb'])"
echo "== 7 fixtures"; python "$here/record_fixtures.py" --out "$out/fixtures" | tail -7
rm -rf "$out"
