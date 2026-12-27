#!/usr/bin/env bash
# Stops the Home Assistant rig by the PIDs start.sh recorded (never by name) and removes its state file.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec python "$here/rig.py" down
