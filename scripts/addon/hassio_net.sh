#!/bin/bash
# The Docker bridge a Home Assistant machine has for its apps: `hassio`,
# 172.30.32.0/23, the gateway 172.30.32.1, on a host interface of the same name
# (go2rtc's app looks for it by that name).
#
#   hassio_net.sh up|down|status
#
# It runs where Docker runs (on the development PC: WSL2 Debian, as root). It
# refuses to touch a network it did not make, and refuses to make one when the
# addresses are already routed elsewhere.
set -euo pipefail

name=hassio
subnet=172.30.32.0/23
gateway=172.30.32.1
label=io.oxrtc.harness

ours() {
    [ "$(docker network inspect "$name" --format "{{index .Labels \"$label\"}}" 2>/dev/null)" = "1" ]
}

exists() {
    docker network inspect "$name" >/dev/null 2>&1
}

case "${1:-}" in
up)
    if exists; then
        ours || { echo "a network named $name exists and is not the harness's: left alone" >&2; exit 1; }
        echo "$name is up"
        exit 0
    fi
    routes=$(ip -4 route show)
    if grep -qE '^172\.30\.(32|33)\.' <<<"$routes"; then
        echo "$subnet is already routed on this machine: not created" >&2
        exit 1
    fi
    docker network create --driver bridge --subnet "$subnet" --gateway "$gateway" \
        --opt "com.docker.network.bridge.name=$name" --label "$label=1" "$name" >/dev/null
    echo "$name created: $subnet, gateway $gateway"
    ;;
down)
    exists || { echo "$name is not there"; exit 0; }
    ours || { echo "a network named $name exists and is not the harness's: left alone" >&2; exit 1; }
    docker network rm "$name" >/dev/null
    echo "$name removed"
    ;;
status)
    if ! exists; then echo absent; elif ours; then echo up; else echo foreign; fi
    ;;
*)
    echo "usage: hassio_net.sh up|down|status" >&2
    exit 2
    ;;
esac
