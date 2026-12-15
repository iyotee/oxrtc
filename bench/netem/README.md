# The netem lab (bench scenario R03)

R03 measures one viewer behind a bad link (delay, jitter, loss, a rate cap)
against each contender. Windows has no equivalent of Linux's `netem`, so the
scenario is `needs-linux` (`bench/scenario.py`) and runs in a WSL2 Debian.
This folder holds the lab's script, `lab.sh`, and this description of the
one-time setup and of the teardown. The harness piece that uses it
is "The harness" below; the first measurements are the next step (see "What is not
here yet").

## What was confirmed (2026-12-14)

On the owner's PC, WSL2 distribution `Debian` (Debian 13 "trixie", kernel
6.18.33.1-microsoft-standard-WSL2, systemd on, 16 processors, 64 GiB):

| Needed | State |
|---|---|
| `ip` and `tc` (iproute2 6.15.0), `nft` (1.1.3) | present, in `/usr/sbin` |
| network namespaces (`CONFIG_NET_NS=y`) | a namespace was created and removed |
| veth pairs (`CONFIG_VETH=y`) | a pair was created, one end moved into the namespace, 3 of 3 pings crossed it |
| `sch_netem` (`CONFIG_NET_SCH_NETEM=m`, loaded on first use) | `tc qdisc add ... netem delay 40ms 10ms loss 1% rate 2mbit` applied, a ping across the pair, shaped both ways, took 62-138 ms |
| nf_tables (`CONFIG_NF_TABLES=y`, `CONFIG_NFT_NAT=y`) | a table and a chain were created and removed |
| `python3`, `ffmpeg`, `gcc` | present |
| `cargo`, `node` | absent (see "Where the servers run") |

`lab.sh check` re-proves the four kernel rows on any machine, with a
throwaway namespace and pair that it removes at once.

## One-time setup

Nothing has to be installed on the reference distribution. On another Debian
or Ubuntu, as root:

```sh
apt-get update && apt-get install -y iproute2 nftables
```

(`tc` ships in `iproute2`; `sch_netem` is a kernel module, in the stock WSL2
kernel and in every distribution kernel.) Then, from the repository root, from
Windows:

```powershell
wsl.exe -d Debian -u root -- bash /mnt/k/LABS/CascadeProjects/oxrtc/bench/netem/lab.sh check
```

The path is the repository's, seen from WSL (`/mnt/<drive>/...`). WSL2
distributions reach Windows drives at `/mnt`. `check` exits 0 when the lab can
run, and says which row is missing when it cannot.

The veth pair is not persistent on purpose: it lives in the kernel and goes
when WSL shuts down (the distribution stops after a few idle seconds, and
`wsl --shutdown` stops it at once). A pair kept across that would need a
systemd unit, and a lab that is always there is a lab somebody trips over. The
bench's R03 driver calls `lab.sh up` before a run and `lab.sh down` after it,
and `up` is idempotent, so a run that was killed leaves nothing that stops
the next one.

## The topology

```
  root namespace                         namespace oxn-viewer
  +-------------------+   veth pair     +--------------------+
  |  the server       |                 |  the viewer        |
  |  10.77.0.1        |== oxn-s  oxn-v ==|  10.77.0.2         |
  +-------------------+  (netem both)   +--------------------+
```

- The viewer runs in `oxn-viewer` (`lab.sh run <command>`); the server listens
  in the root namespace on `10.77.0.1` or on all addresses, on a port the
  driver probes free just before (never a fixed one).
- `lab.sh shape delay 40ms 10ms loss 1% rate 2mbit` puts the same netem on the
  egress of both ends, so the link is bad both ways. Any `tc ... netem`
  argument list works (`delay`, `loss`, `duplicate`, `reorder`, `corrupt`,
  `rate`, `limit`); `lab.sh clear` takes them off and keeps the pair.
- The `10.77.0.0/30` network is a private lab network: it is not routed
  anywhere and nothing is masqueraded, so no packet of the lab leaves WSL.

### Where the servers run

WSL2's default network is NATed behind Windows, so a viewer in the namespace
cannot reach a server on the Windows side without routing through `eth0` and
Windows' firewall, which would put the owner's network and his firewall rules
in the measurement. The lab therefore keeps both ends in WSL: the contenders
(oxrtc, go2rtc, MediaMTX) run as Linux binaries in the root namespace and the
viewer in `oxn-viewer`. `cargo` and `node` are absent from the reference
distribution; the Linux build of oxrtc and the Linux binaries of the two
references are the driver's step (step NT2), installed under the distribution's own
home, never on a Windows drive and never in the owner's tree.

## Teardown

```sh
bash bench/netem/lab.sh down
```

removes the namespace `oxn-viewer`, the link `oxn-s` (its peer `oxn-v` goes
with it) and the nft table `oxn_lab` if one was made. It is idempotent and it
names only those three objects, which carry the prefix `oxn-` / `oxn_`
precisely so that nothing else can match. `bench/tests/test_netem_lab.py`
holds it to that: the script contains no `wsl`, `--unregister`, `nft flush`,
`iptables`, `kill`, `eth0` or `docker0`, and every deletion names one of its
own variables.

If WSL was shut down with the lab up there is nothing to do: the kernel took
the objects with it. To check from Windows that nothing is left:

```powershell
wsl.exe -d Debian -u root -- bash -c "ip netns list; ip -o link | grep -c oxn-"
```

### What the lab never touches

- The owner's other WSL distributions: `ivr-test`, `Ubuntu-20.04`,
  `docker-desktop` (and `Ubuntu`). The lab is run with `wsl.exe -d Debian`
  only, never `--shutdown`, `--terminate`, `--unregister` or `--import`, and no
  other distribution is started by it.
- The owner's ports. The lab binds none itself; the servers it hosts use port
  0 or a port probed free just before. The ports of the owner's NVR (1984,
  8554, 8555, 7998, 7999, 8000, 8443) are in the Windows host's network, which
  the lab's network does not reach.
- `eth0`, `docker0` and the routing table of the distribution: the lab adds
  one pair and one namespace, no route and no rule.
- Any process: nothing is killed by the script; the driver stops the
  processes it started by their own PIDs.

## The harness: one viewer behind the link (NT2)

`bench/netem_lab.py` is what `bench/run.py` calls; it runs `lab.sh` and nothing else (no `tc`, `ip` or `nft` command
of its own, no device name: `test_netem_harness.py` holds it to that). A scenario asks for it with a `netem:` key
(`bench/netem_keys.py`), as R03 does:

```yaml
netem:
  viewer: 1       # the 1st of the scenario's WebRTC viewers lives in the namespace; no other does
  delay_ms: 300   # in each direction (lab.sh shapes both ends)
  loss_pct: 2     # in each direction
  # jitter_ms: 0, rate_kbit: none
```

On Linux as root, in a run of such a scenario:

1. `Lab.start()` runs `lab.sh check`, `up` and `shape delay 300ms loss 2%` before the server is configured.
2. The server under test gets `viewer_host = 10.77.0.1` (`servers/base.py`): WHEP URLs name that address, the
   WHEP listener (go2rtc's and oxrtc's `api.listen`, MediaMTX's `webrtcAddress`) listens on every address and the
   WebRTC candidates include `10.77.0.1` (go2rtc's and oxrtc's `webrtc.candidates`, MediaMTX's
   `webrtcAdditionalHosts`; MediaMTX's `authInternalUsers` also lets 10.77.0.0/30 in). RTSP, the camera side and
   every other listener stay on `127.0.0.1`. Every viewer URL is checked by `check_target`: loopback or
   10.77.0.0/30, nothing else.
3. Two browsers are started: the shaped viewer's, run as `lab.sh run node whep_probe.mjs ...` (inside
   `oxn-viewer`, with `--no-sandbox` because it runs as root), and the other viewers' in the root namespace. The
   others reach the same address over the machine's local route, which no qdisc sits on, so they are not shaped.
4. The two answers are merged in the order the viewers were built, and each viewer of the record carries
   `shaped: true|false`; `record["netem"]` says what was applied (arguments, addresses, which viewer).
5. `Lab.stop()` (`lab.sh down`) runs in the run's cleanup after the server and the browsers have stopped, an error
   or not.

A WSL2 distribution runs the whole bench, the contenders included, for this scenario: the lab keeps both ends in
WSL (see "Where the servers run"). Off Linux, `needs-linux` skips R03 as before; on Linux without root the run
is an error that says so.

What was run on the real path (2026-12-15, WSL2 Debian, `bench/tests/test_netem_harness_live.py`, the same `Lab`
class the runner uses, a python client in place of the browser): behind `Lab.wrap` a TCP connect to 10.77.0.1
takes 0.61 s (the 300 ms each way), beside it 6-19 ms; 2000 datagrams sent from inside arrive 1964-1969 (1.6-1.8 %
lost), 2000 of 2000 from beside; `stop()` leaves no `oxn-` object. While a lab run lasts, the contenders' WHEP
listener is on every address of the distribution (WSL2's NAT does not forward the LAN to it; on a distribution in
mirrored networking mode, run R03 with the Windows firewall on).

## What is not here yet

NT3 is the R03 smoke run against go2rtc, oxrtc and MediaMTX, and it needs what the reference distribution does not
have yet: `node`, a Chromium-family browser (`OXRTC_BROWSER_CHANNEL`) with Playwright, FFmpeg's camera
publisher inputs, and Linux builds of oxrtc, go2rtc and MediaMTX, all under the distribution's own home, never
on a Windows drive and never in the owner's tree. Until NT3 runs the scenario R03 stays `needs-linux` and the
scoreboard counts it as a row without verdict, said as such.
