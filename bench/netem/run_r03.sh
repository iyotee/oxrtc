#!/bin/bash
# Runs the bench's R03 (one WebRTC viewer behind netem) inside the WSL2 netem lab, from the distribution's own
# shell, as root. Everything the run needs sits under /root/oxn (see "Setting the lab up" in README.md); the
# repository is read through /mnt/<drive>, and the results land in its bench/results/ as on Windows.
#
#   wsl.exe -d Debian -u root -- bash /mnt/k/.../bench/netem/run_r03.sh --servers go2rtc,oxrtc,mediamtx \
#       --reps 1 --duration 40 --session nt3-smoke
#
# Arguments after the script name go to bench/run.py after `--scenarios R03` (`R03_SCENARIO=<id>` names another scenario file: the control run of the NT3 notes). The binaries are the ones
# README.md names; a variable already set wins (OXRTC_BIN, OXRTC_GO2RTC, OXRTC_MEDIAMTX, OXRTC_FFMPEG,
# OXRTC_BROWSER_CHANNEL, OXRTC_PLAYWRIGHT_FROM). The machine's bench lock is not taken here (the lock is a
# Windows-side script); a measured run holds it first: `bash oxrtc-lanes/bench-lock.sh acquire <who>`.
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
BENCH=$(cd "$HERE/.." && pwd)
REPO=$(cd "$BENCH/.." && pwd)
OXN=${OXN_HOME:-/root/oxn}

export OXRTC_BIN=${OXRTC_BIN:-$OXN/bin/oxrtc/oxrtc}
export OXRTC_GO2RTC=${OXRTC_GO2RTC:-$OXN/bin/go2rtc/go2rtc}
export OXRTC_MEDIAMTX=${OXRTC_MEDIAMTX:-$OXN/bin/mediamtx/mediamtx}
# The bench's camera publisher needs FFmpeg 8 (`-readrate_catchup`); Debian 13 ships 7.1, so a static 8.x build
# sits beside the other binaries.
export OXRTC_FFMPEG=${OXRTC_FFMPEG:-$OXN/bin/ffmpeg/ffmpeg}
export OXRTC_FFPROBE=${OXRTC_FFPROBE:-$OXN/bin/ffmpeg/ffprobe}
# Playwright's own package (pure JavaScript) comes from the openIVR frontend's node_modules; its browser is the
# distribution's Chromium, reached through the `chrome` channel (/opt/google/chrome/chrome -> /usr/bin/chromium).
export OXRTC_BROWSER_CHANNEL=${OXRTC_BROWSER_CHANNEL:-chrome}
if [ -z "${OXRTC_PLAYWRIGHT_FROM:-}" ]; then
  for d in "$REPO/.." "$REPO/../.." "$REPO/../../.."; do
    if [ -f "$d/openIVR/frontend/package.json" ]; then
      OXRTC_PLAYWRIGHT_FROM=$(cd "$d/openIVR/frontend" && pwd)/package.json
      export OXRTC_PLAYWRIGHT_FROM
      break
    fi
  done
fi
export OXRTC_BENCH_HOOK=${OXRTC_BENCH_HOOK:-}

bash "$HERE/lab.sh" check || exit 3
cd "$REPO" && exec python3 bench/run.py --scenarios "${R03_SCENARIO:-R03}" "$@"
