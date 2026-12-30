# The netem lab (bench scenario R03)

R03 measures one viewer behind a bad link (delay, jitter, loss, a rate cap)
against each contender. Windows has no equivalent of Linux's `netem`, so the
scenario is `needs-linux` (`bench/scenario.py`) and runs in a WSL2 Debian.
This folder holds the lab's script, `lab.sh`, and this description of the
one-time setup and of the teardown. The harness piece that uses it
is "The harness" below; the smoke run through it, and what the full round still needs,
are "Setting the lab up for a run, and running R03" at the end.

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
viewer in `oxn-viewer`. The Linux builds of oxrtc, go2rtc and MediaMTX, FFmpeg 8, Node and Chromium sit under the
distribution's own home and system packages (the table under "Setting the lab up for a run"), never on a Windows
drive and never in the owner's tree.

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
6. The tables (`bench/netem_rows.py`, read by `report.py` and `tables.py`) keep the two sides apart: the ordinary
   viewer figures of a netem run are those of the unshaped viewers alone (rows "other viewers: ..."), and the slow
   viewer has its own `shaped_*` figures (rows "slow viewer: ..."). The browser's lost and NACK counts are
   information, not verdicts.

A WSL2 distribution runs the whole bench, the contenders included, for this scenario: the lab keeps both ends in
WSL (see "Where the servers run"). Off Linux, `needs-linux` skips R03 as before; on Linux without root the run
is an error that says so.

What was run on the real path (2026-12-15, WSL2 Debian, `bench/tests/test_netem_harness_live.py`, the same `Lab`
class the runner uses, a python client in place of the browser): behind `Lab.wrap` a TCP connect to 10.77.0.1
takes 0.61 s (the 300 ms each way), beside it 6-19 ms; 2000 datagrams sent from inside arrive 1964-1969 (1.6-1.8 %
lost), 2000 of 2000 from beside; `stop()` leaves no `oxn-` object. While a lab run lasts, the contenders' WHEP
listener is on every address of the distribution (WSL2's NAT does not forward the LAN to it; on a distribution in
mirrored networking mode, run R03 with the Windows firewall on).

## Setting the lab up for a run, and running R03 (NT3)

Everything a run needs sits under the distribution's own home, `/root/oxn`, never on a Windows drive and never in
the owner's tree. What was installed on the reference `Debian` on 2026-12-22 (and what the 2026-12-22 smoke run
used):

| What | Where | How |
|---|---|---|
| oxrtc 0.3.0, `linux/amd64` | `/root/oxn/bin/oxrtc/oxrtc` | cross-built on Windows: `cargo zigbuild --release --locked -p oxrtc --target x86_64-unknown-linux-gnu.2.35` with `CMAKE_GENERATOR=Ninja` and ninja on the `PATH` (libopus is built by CMake, and Visual Studio's generator puts MSVC objects in a Linux binary: `scripts/release_local.py`, `cmake_environment`) |
| go2rtc 1.9.15 (`7c05066`) | `/root/oxn/bin/go2rtc/go2rtc` | the release asset `go2rtc_linux_amd64` |
| MediaMTX 1.21.3 | `/root/oxn/bin/mediamtx/mediamtx` | `mediamtx_v1.21.3_linux_amd64.tar.gz` |
| FFmpeg 8.1.4 and ffprobe | `/root/oxn/bin/ffmpeg/` | a static `n8.1` build; Debian 13 ships 7.1, and the camera publisher needs `-readrate_catchup` (8.0+). The Windows runs used 8.0.1 |
| Node 20.19 and Chromium 156 | `/usr/bin/node`, `/usr/bin/chromium` | `apt-get install nodejs chromium`; `/opt/google/chrome/chrome` is a link to Chromium, which is what Playwright's `chrome` channel launches (`OXRTC_BROWSER_CHANNEL=chrome`) |
| Playwright | the openIVR frontend's `node_modules`, read through `/mnt/k` | pure JavaScript: `OXRTC_PLAYWRIGHT_FROM` |
| `python3-yaml`, `python3-psutil` | the distribution's | `apt-get install` |

Then, from Windows (the machine's bench lock first, for a measured run: `bash oxrtc-lanes/bench-lock.sh acquire <who>`;
the lock is a Windows-side script, so the runner does not take it):

```powershell
wsl.exe -d Debian -u root -- bash /mnt/k/LABS/CascadeProjects/oxrtc/bench/netem/run_r03.sh `
    --servers go2rtc,oxrtc,mediamtx --reps 1 --duration 45 --session nt3-smoke
```

`run_r03.sh` points the bench at those binaries (every path can be overridden by its `OXRTC_*` variable), runs
`lab.sh check` and then `bench/run.py --scenarios R03` with the arguments it was given; the harness brings the lab up
and down around each run. `R03_SCENARIO=<id>` names another scenario file: a control run is `R03.yaml`
with a 1 ms delay and no loss, copied to `scenarios/R03C.yaml` for the run and not kept.

### What the smoke run proved (2026-12-22)

One repetition of 45 s per server, WSL2 Debian as root, one synthetic H.264 1080p25 camera (about 4 Mbit/s), four WebRTC
viewers (copy, no transcode) of which the first runs in the lab's namespace behind 300 ms and 2 % loss each way and the other three beside it:

- The chain works on the real path: the servers' WHEP answers carry the lab address as a candidate, a Chromium
  inside `oxn-viewer` (no sandbox: root) connects to it through the shaped link and presents pictures, the other
  three connect over the machine's own route, the two answers merge into one record, and the lab leaves no `oxn-`
  object. The first attempts found two things, both fixed: the Debian FFmpeg is too old for the camera
  publisher, and Chromium refused the probe's same-origin fetch to 10.77.0.1 (the page is fulfilled by Playwright's
  router, so it counts as a public insecure context and its local-network checks block a private address): the
  probe switches those checks off when its origin is not loopback.
- The shaping is real and visible in the browser's own counters: the shaped viewer's first picture comes after 3.3-4.7 s
  against 0.4-0.9 s for the others, and it counts 384-411 RTP packets lost, 1339-1566 NACKs, against none for the others.
- The figures per server are in [BENCHMARKS.md](../../docs/BENCHMARKS.md), "R03".

### What is not proven yet, and what the closing round needs

- The six-repetition A B B A pass at the scenario's 120 s: this was one repetition of 45 s, on a machine the other
  lanes' compilers were still using (the bench lock was held anyway after its 20 minute wait: lanes were
  compiling beside it), so no figure of it is a measurement; each is a smoke reading and none is a verdict.
- The headless Chromium in WSL decodes 1080p in software and presents 13-17 of the 25 pictures a second to the
  unshaped viewers, whichever server sends them; "frames presented" is therefore not a row of this scenario until
  the browser is given a decode it can keep up with (a smaller picture, or the Windows Edge as the unshaped viewers' browser).
- That the unshaped viewers are unaffected by the shaped one: it needs a control, the same run with the link
  clean. One was made (`R03C`, 1 ms and no loss, 2026-12-22) and is not usable: it ran without the bench lock
  while other lanes were compiling, and its three unshaped viewers read 1.4-2.2 s of latency with 5-9 pictures a
  second against 0.17-0.2 s and 13-17 in the smoke run (go2rtc 0.6 s, whose jitter buffer is 550 ms by itself), which
  shows the size of the machine's noise and nothing about the servers. The comparison has to be made inside
  A B B A passes under the lock.
- Who wins the slow-viewer row: the three servers answered differently (see the table), but one repetition cannot
  say whether the gap is oxrtc's, MediaMTX's or the machine's.
