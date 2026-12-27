#!/usr/bin/env bash
# The netem lab of bench scenario R03 (one viewer behind a bad link).
# Read bench/netem/README.md first. Linux only (WSL2 Debian is the reference).
#
#   lab.sh check            what the machine has: tools, kernel features, privileges
#   lab.sh up               create the namespace and the veth pair (idempotent)
#   lab.sh shape ARGS...    put a netem qdisc on both ends (ARGS go to `tc ... netem`)
#   lab.sh clear            take the qdiscs off, keep the pair
#   lab.sh status           what exists and what is applied
#   lab.sh run CMD...       run CMD inside the viewer's namespace
#   lab.sh down             remove everything this script created
#
# Everything it creates carries the prefix oxn- (namespace oxn-viewer, links
# oxn-s and oxn-v, nft table oxn_lab) and sits on 10.77.0.0/30. It never
# touches another interface, namespace, table or process, and binds no port.
set -euo pipefail

NS=oxn-viewer
SIDE_S=oxn-s # root-namespace end: the server's side
SIDE_V=oxn-v # namespace end: the viewer's side
ADDR_S=10.77.0.1
ADDR_V=10.77.0.2
PREFIX=30
TABLE=oxn_lab

need_linux() {
  [ "$(uname -s)" = "Linux" ] || { echo "lab.sh: Linux only" >&2; exit 2; }
}

need_root() {
  [ "$(id -u)" = "0" ] || { echo "lab.sh: run as root" >&2; exit 2; }
}

have_ns() { ip netns list 2>/dev/null | grep -q "^${NS}\b"; }
have_link() { ip link show "$1" >/dev/null 2>&1; }

cmd_check() {
  need_linux
  local bad=0
  for t in ip tc nft; do
    if command -v "$t" >/dev/null; then echo "tool  $t: $(command -v "$t")"; else echo "tool  $t: MISSING"; bad=1; fi
  done
  [ "$(id -u)" = "0" ] && echo "root: yes" || { echo "root: NO"; bad=1; }
  # A throwaway namespace and pair prove the three kernel features at once,
  # whatever the config says (a module may be built in or loadable).
  local probe=oxn-probe-$$
  if ip netns add "$probe" 2>/dev/null; then
    echo "kernel NET_NS: ok"
    if ip link add oxn-pa$$ type veth peer name oxn-pb$$ 2>/dev/null; then
      echo "kernel veth: ok"
      if tc qdisc add dev oxn-pa$$ root netem delay 1ms 2>/dev/null; then
        echo "kernel sch_netem: ok"
      else echo "kernel sch_netem: MISSING"; bad=1; fi
      ip link del oxn-pa$$ 2>/dev/null || true
    else echo "kernel veth: MISSING"; bad=1; fi
    ip netns del "$probe" 2>/dev/null || true
  else echo "kernel NET_NS: MISSING (or not root)"; bad=1; fi
  if nft add table inet "${TABLE}_probe$$" 2>/dev/null; then
    echo "kernel nf_tables: ok"; nft delete table inet "${TABLE}_probe$$"
  else echo "kernel nf_tables: MISSING"; bad=1; fi
  return "$bad"
}

cmd_up() {
  need_linux; need_root
  if ! have_ns; then ip netns add "$NS"; fi
  if ! have_link "$SIDE_S"; then
    ip link add "$SIDE_S" type veth peer name "$SIDE_V"
    ip link set "$SIDE_V" netns "$NS"
  fi
  ip addr replace "${ADDR_S}/${PREFIX}" dev "$SIDE_S"
  ip link set "$SIDE_S" up
  ip netns exec "$NS" ip addr replace "${ADDR_V}/${PREFIX}" dev "$SIDE_V"
  ip netns exec "$NS" ip link set "$SIDE_V" up
  ip netns exec "$NS" ip link set lo up
  echo "up: server side ${ADDR_S} (${SIDE_S}), viewer side ${ADDR_V} in ${NS}"
}

cmd_shape() {
  need_linux; need_root
  [ "$#" -gt 0 ] || { echo "lab.sh shape: give the netem arguments (delay 40ms loss 1% ...)" >&2; exit 2; }
  have_ns && have_link "$SIDE_S" || { echo "lab.sh shape: run 'up' first" >&2; exit 2; }
  # Egress shaping on each end: the link is bad both ways.
  tc qdisc replace dev "$SIDE_S" root netem "$@"
  ip netns exec "$NS" tc qdisc replace dev "$SIDE_V" root netem "$@"
  echo "shaped both ends: netem $*"
}

cmd_clear() {
  need_linux; need_root
  have_link "$SIDE_S" && { tc qdisc del dev "$SIDE_S" root 2>/dev/null || true; }
  have_ns && { ip netns exec "$NS" tc qdisc del dev "$SIDE_V" root 2>/dev/null || true; }
  echo "cleared"
}

cmd_status() {
  need_linux
  have_ns && echo "namespace: $NS" || echo "namespace: absent"
  have_link "$SIDE_S" && tc qdisc show dev "$SIDE_S" || echo "$SIDE_S: absent"
  have_ns && ip netns exec "$NS" tc qdisc show dev "$SIDE_V" 2>/dev/null || true
}

cmd_run() {
  need_linux; need_root
  have_ns || { echo "lab.sh run: run 'up' first" >&2; exit 2; }
  exec ip netns exec "$NS" "$@"
}

cmd_down() {
  need_linux; need_root
  # Deleting one end of a veth pair removes the other; the namespace goes after.
  have_link "$SIDE_S" && ip link del "$SIDE_S"
  have_ns && ip netns del "$NS"
  nft delete table inet "$TABLE" 2>/dev/null || true
  echo "down"
}

sub=${1:-}
[ "$#" -gt 0 ] && shift
case "$sub" in
  check) cmd_check ;;
  up) cmd_up ;;
  shape) cmd_shape "$@" ;;
  clear) cmd_clear ;;
  status) cmd_status ;;
  run) cmd_run "$@" ;;
  down) cmd_down ;;
  *) sed -n '2,13p' "$0" >&2; exit 2 ;;
esac
