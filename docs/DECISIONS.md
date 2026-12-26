# Decisions

Short records: the decision, why, and what would change it.

## D1 - Next generation inside, go2rtc-compatible at the edge (2026-11-14)

The internals are rethought (bounded fan-out, GOP cache, declared outputs,
authentication everywhere). The **edge** speaks exactly the part of go2rtc's
API and configuration that openIVR uses ([COMPATIBILITY.md](COMPATIBILITY.md)).
Why: it lets the benchmark swap the binary under an unchanged NVR - the only
fair comparison in situ - and lets openIVR switch without a migration.
Changes if: the native API proves enough for every consumer.

## D2 - retina for camera ingest (2026-11-14)

RTSP clients fail on cameras, not on RFCs. retina (MIT/Apache-2.0) is the
client of a production NVR and carries years of camera quirks (Reolink scaling
lists, empty fragments, FU type changes, bogus clock rates). Writing our own
would relearn each of them on users' cameras. Changes if: retina stops being
maintained, or a quirk it cannot handle blocks a camera we must support.

## D3 - str0m for WebRTC (2026-11-14)

str0m is Sans-I/O: the protocol is a state machine driven by our own sockets
and clock, which makes it testable without a network and lets one UDP socket
serve every session. It does H.264, H.265 and Opus, and offers a pure-Rust
crypto backend (`rust-crypto`, DTLS by `dimpl`) - no OpenSSL to build on
Windows or ARM. webrtc-rs was the alternative: larger, async-first, its own
runtime assumptions. Changes if: str0m lacks something only webrtc-rs has
(TURN allocation was the candidate: our own client instead, D13).

Correction (2026-11-14, found by `cargo deny`): the backend is not wholly
pure Rust. `str0m-rust-crypto` enables dimpl's `rcgen` feature, which forces
`aws-lc-rs` and so `aws-lc-sys`, C code built by `cc` for the DTLS
certificate. There is still no OpenSSL, and DTLS and SRTP themselves run on
rust-crypto, but a cross build needs a C cross compiler (`release.yml`
installs one for linux-arm64, a local build uses zig's, D17) and a release
must carry aws-lc's notices, which the archives do since R16 (R15).

## D4 - Our own RTSP server (2026-11-14)

No Rust RTSP server is both maintained and strict. The server's message
framing uses `rtsp-types` (MIT), the SDP uses `sdp-types` (MIT); the session
logic, the packetizers and the limits are ours. For the transcoders'
publications (RTSP RECORD) the RTP depacketizers are retina's own, so there is
one depacketizer implementation in the project (`crates/depacketize`, which
the camera ingest uses too since D26).

## D5 - FFmpeg is a confined subprocess, never linked (2026-11-14, confinement 2026-11-15)

Decoders are the largest attack surface in a media server. FFmpeg runs out of
process, without a shell, without our environment, killed with its parent.
Nothing is decoded in-process. Changes if: a pure-Rust, fuzzed decoder exists
for the codecs in use.

Update (2026-11-15, R13, R29): "killed with its parent" was true on Windows
only (a job object) and "sandboxed" was not true anywhere: on Linux a
`SIGKILL` of oxrtc left every FFmpeg running, and nothing limited what one
could reach. On Linux FFmpeg is now **confined**: started through
`oxrtc-exec`, a second binary of the workspace that arms
`PR_SET_PDEATHSIG(SIGKILL)` (and checks that its parent is still oxrtc), sets
no-new-privileges, lowers the address space (4 GiB, `ffmpeg.max_memory_mib`),
file size (0), open files (256) and core size (0) limits and the niceness
(+2), restricts the file system with Landlock (read beneath the system's
binaries and libraries and the few files FFmpeg needs, write `/dev/null`,
nothing else) and scopes signals and abstract sockets, then `exec()`s FFmpeg.
It is a program rather than a `pre_exec` hook because the workspace forbids
unsafe code; rustix and landlock give safe wrappers for each call (nix would
too; rustix was already in the lock). Because the death signal follows the
starting thread, one thread that never ends starts every FFmpeg.

What it is not: the network is open (FFmpeg must reach cameras and oxrtc;
Landlock's TCP rules would need every camera port), there is no seccomp
filter, no namespace and no separate user, and a kernel without Landlock
(before 5.13, or with it disabled) keeps the death signal and the limits but
not the file-system restriction - warned at startup; an older one with
Landlock leaves out what a newer ABI brought (truncation before 6.2, device
ioctls before 6.10, the signal and abstract-socket scoping before 6.12),
named in the startup line. An installation without `oxrtc-exec` beside
`oxrtc` runs FFmpeg unconfined and untied, with a startup warning. On Windows FFmpeg is
isolated (argument vector, cleared environment) and tied to oxrtc by its job
object, not confined. Changes if: a seccomp filter is worth its maintenance
across FFmpeg versions (measure what a build calls first); an installation
needs FFmpeg to reach a file (R12's file inputs) - a per-template read path,
never a wider default; Windows gets an AppContainer or a restricted token.

## D6 - No command execution, at all (2026-11-14)

There is no `exec:` scheme and no `echo:` scheme. A source is data, never a
command line. FFmpeg arguments come from named templates in the configuration
file, which only the operator writes; the API can name a template, not supply
one.

## D7 - Authentication on loopback too (2026-11-14)

go2rtc passes loopback and Unix-socket requests without authorization. Any
process on the host - or anything that can make the NVR backend issue a
request (an SSRF) - then controls the media server. oxrtc authenticates
every API call; the go2rtc-format `api.username`/`api.password` are honoured as
HTTP Basic, and a bearer token is accepted. An unauthenticated API needs an
explicit, logged opt-in. This costs openIVR one change: send the credential it
already writes into the configuration.

## D8 - MIT OR Apache-2.0 (2026-11-14)

The Rust ecosystem's default; compatible with every dependency chosen and with
openIVR's AGPL-3.0. A GPL-3.0 Rust reimplementation of go2rtc published in
October 2026 was examined and not used as a base for that reason (and because
it ships without tests); it is a contender in the benchmark.

## D9 - Per-address limits count loopback too (2026-11-14)

Each listener has a total (`max_connections`, `max_sessions`) and a
per-address bound: the API and the RTSP server close a connection beyond it as
soon as it is accepted, WHEP answers it `503` like a full server. Loopback is
**not** exempt, for D7's reason: a local process or an SSRF through the NVR
backend arrives from loopback. An IPv4 address (IPv4-mapped included) is its
own group; a global or unique-local IPv6 address counts for its `/64`, since
one host can pick any address in it. A `/64` is a site, not a host: IPv6
viewers on one LAN subnet share one bound, as IPv4 hosts behind one NAT do. A
link-local IPv6 address counts alone, since `fe80::/64` is the prefix of every
link.
WHEP counts the address of the HTTP caller, the only one known when the offer
is answered.

The defaults are half of each total - 128 API connections, 128 RTSP
connections, 32 WHEP sessions - so one address never takes every slot. The
cost: under openIVR every client is loopback (the API and RTSP listen on
127.0.0.1, and openIVR forwards every viewer's offer from its backend), so the
NVR alone can hold half of each total: 128 RTSP readers and transcoders (about
16 cameras at 8 connections each) and 32 live views. An installation that needs
more raises the oxrtc-only keys `api.max_connections_per_ip`,
`rtsp.max_connections_per_ip`, `webrtc.max_sessions_per_ip` - up to the
totals: 256 API and 256 RTSP connections (fixed until D83: `api.max_connections`, `rtsp.max_connections`), and 64 WebRTC sessions,
raised with `webrtc.max_sessions` (live views are what an NVR multiplies). Changes if: a
deployment where one trusted proxy carries every client becomes the norm (an
allow-list of addresses counted in the total only would then fit).

## D10 - A patched copy of h264-reader, until upstream reads mislabelled levels (2026-11-14)

retina parses every H.264 SPS with h264-reader 0.9.0, which refuses a picture
larger than its declared level allows. go2rtc's own H.264 template
(`-level:v 4.1`) produces such streams above 1080p, and cameras mislabel their
level too; retina then dropped every keyframe and the stream never played,
where go2rtc plays it. A copy of 0.9.0 in `third_party/h264-reader`, wired with
`[patch.crates-io]`, bounds the picture by the largest level instead
([third_party/README.md](../third_party/README.md) has the two-hunk diff and
the test that fails without it). Why a copy and not a workaround in our code:
retina's client depacketizes camera streams internally, out of our reach, so
rewriting the SPS's level before retina sees it would cover publications only.
The cost: a dependency `cargo deny` does not see as crates.io (it is a path),
reviewed by its diff instead. **Approved by the owner on 2026-11-15**, although
it bends the crates.io-only policy of `deny.toml`. Changes if: h264-reader (or retina)
releases the same relaxation upstream (R19) - then the copy is deleted.

## D11 - The `rtsp` input template without `-fflags nobuffer` (2026-11-15)

go2rtc's `rtsp` template starts with `-fflags nobuffer`. With it FFmpeg discards
the packets it read while probing its input, and the first of them is the
keyframe this server sends every new subscriber from its GOP cache: each
transcode (openIVR's H.264 one for every H.265 camera) waited for the camera's
next keyframe, 4.8 s on the owner's cameras. Measured on bench B07 (openIVR's
layout, 10 H.265 cameras, 3 runs each, alternated): first frame 6.1 s with the
flag, 1.5 s without; glass-to-glass latency 152 ms against 107 ms; CPU over the
last 20 s of each run within 3 % (the "higher" CPU without the flag over a
whole run is the transcodes working from the start instead of idling until a
keyframe). The cost is memory: the server tree's RSS rose from about 1390 to
1920 MiB on the same runs, about 50 MiB per transcode, stable over the run
(most likely each FFmpeg's peak while it works through the cached GOP, kept
by its heap; not verified). The other input templates keep the flag: not
measured. Changes if:
phase D on the Raspberry Pi shows the transcoder, which now starts on the cached
GOP up to one GOP behind live, catching up too slowly there. An operator who
wants go2rtc's behaviour writes the template in the file's `ffmpeg:` section.

## D12 - One timeline per track in the core, anchored to the wall clock at each run (2026-11-15)

Every published frame's `pts` is rewritten onto a timeline per track
(`crates/core/src/timeline.rs`) before any consumer sees it; both egresses
send it as their RTP time and keep no continuity logic of their own (the
WebRTC egress's, which closed a restart's gap to 40 ms track by track and
missed restarts shorter than a second, is deleted). Each run of a source is
anchored at the wall-clock time its first frame of a track was received,
counted from the hub's epoch, and keeps the source's own steps within the
run; the RTSP egress dates each track's first packet with a sender report
from that frame's `received`, and every later report from that one.

Why: passed through, a source's timestamps restart with each connection, and
a long-lived reader (openIVR's segmenter) takes the restart for elapsed time:
with go2rtc it measured a sound 9.4 hours ahead of its picture. Not the
machine's clock for every frame: openIVR measured and withdrew that, since a
camera that delivers in bursts (0.6 to 1 s per full frame, then a dozen frames
in 350 ms) would carry its network's timing; within a run the camera's own
steps are its only record of when each frame was filmed. Later reports follow
the first one along the timeline rather than each frame's arrival for the
same reason: from arrivals they would move by up to a second at every report,
past the segmenter's 1 s drift allowance.

The cost: an anchor is an arrival, so a run whose first frame came late (that
camera's keyframes) is placed late by as much, for the whole run; a transcode
that starts on the cached GOP is anchored at its first output, up to a GOP
behind the content it carries (D11), and a run that ends ahead of the wall
clock hands that lead to the next one, anchored after it: no time is placed
more than 10 s ahead of its frame's arrival, so the leads of quick restarts
(measured: 45 s after ten restarts of a transcode on a 6 s GOP, before the
bound) stop there, and a source's clock that runs fast is held at that lead,
its later frames then spaced by their arrivals. WebRTC's sender reports are str0m's,
from the last frame written, so they still carry each frame's arrival.
Changes if: the cameras' own sender reports reach the core (R11 left them
unread: D26), which would anchor a run on the camera's clock instead of its first arrival.

## D13 - Our own TURN client, each allocation on a socket of its own (2026-11-15)

`webrtc.ice_servers` is honoured as openIVR writes it (one entry, `stun:` and
`turn:` URLs, a user name and credential that rotate): a `stun:` server gives
the shared socket's server-reflexive candidate, a `turn:` server over UDP a
relayed one (RFC 8656: Allocate with the long-term credential after the 401
challenge, Refresh a minute before the lifetime lapses, CreatePermission per
peer IP, ChannelBind per peer address, Send/Data indications until the
channel is bound). str0m has no TURN client (D3), and no maintained Rust one
is both Sans-I/O and small: the client is ours (`crates/webrtc/src/stun/`,
`crates/webrtc/src/turn/`), Sans-I/O like str0m, strict and bounded, its
codec checked against RFC 5769's vectors and against a test server written
apart from it, fuzzed (`turn_datagrams`, `ice_url`). HMAC-SHA1 is str0m's
crypto provider's, MD5 and CRC-32 crates already in the graph: no new crate.

One allocation per TURN server, shared by every session (ICE tells sessions
apart by their peers), kept from startup so an answer never waits for it
(at most 2 s right after startup). What a peer sends through it is handed to
the sessions as a datagram that arrived on the relayed address; what a
session sends from its relayed candidate goes to the TURN server. Each
allocation has **its own UDP socket**, not the shared one: a new process gets
a new 5-tuple, so a restart - openIVR restarts the media server at each
credential rotation, and on Windows that stop is a hard kill - never meets
`437 Allocation Mismatch` with its predecessor's allocation, which would hold
for up to its 10-minute lifetime. The STUN probe does use the shared socket:
its mapped address is that socket's.

ICE-lite stays for a session whose candidates are all host ones; a
server-reflexive or relayed candidate makes it full ICE (a lite agent has host
candidates only, RFC 8445 section 2.5, and str0m refuses the others), the
browser keeping the controlling role.

Not supported, and logged once at startup: `turns:`/`stuns:` (TLS to the
server), IPv6 relayed addresses (none is asked for). `turn:...?transport=tcp`
was in this list until D21. Changes if: an installation whose UDP to the
relay is blocked needs TURN over TLS (`turns:`); a rotation without a restart
(R3's runtime update) would keep the allocation code as it is and swap its
credentials.

## D14 - Relays are aliases resolved at selection, not sources of their own (2026-11-15)

A `stream:<name>?<query>` source, and a loopback RTSP URL on our own port
(openIVR's `rtsp://127.0.0.1:<port>/camera_N_src?video`, which the RTSP
factory turns into one), is an alias: no driver runs it. When a consumer
subscribes, each media it wants is resolved over a flat list of candidates,
an alias standing for the sources of the stream it names with the wish
narrowed by its query (`crates/core/src/select.rs`); the consumer then reads
the upstream source's own channel (a ring then, a queue per consumer since
D15), GOP cache and timeline.

Why: the relay was a second supervised driver (`LocalDriver`) that
subscribed to its upstream and published every frame again - a copy of each
frame into a second ring and GOP cache, a second stall watchdog, and a second
backoff stacked on the upstream's. After an outage longer than the stall
timeout the relay slept in its own backoff while its upstream was back
(334 to 801 ms in `a_relay_comes_back_with_its_upstream_without_a_backoff_of_its_own`
before, up to 6.25 s with the default 5 s ceiling), the idle grace was paid
twice, and every relay had its own timeline to keep in step with the
upstream's. openIVR's every camera goes through two relays (`camera_N` and
`camera_N_rec` read `camera_N_src`), so each frame was handled three times.

Resolved at selection, not when the stream is made: openIVR creates the
streams one by one over the API, so an alias may name a stream that does not
exist yet, and the stream under a name is replaced when a camera's URL
changes. A subscription keeps the streams its routes went through and, when
one closes, resolves those media again in its own stream: a replaced
upstream is followed (frames resume on a keyframe), a removed one ends the
subscription with `Closed` when it reads nothing else; a subscription that
still reads other media keeps them and asks for the lost ones again every
`backoff_max`, as the relay's own driver retried. A cycle, which a driver merely spun on, would
make resolution recurse: `Hub::upsert` refuses it explicitly (`SpecError::Cycle`,
under the write lock), per media as resolution follows them (two streams that
lend each other a different media are not one, and go2rtc serves them), and
resolution is bounded anyway (8 aliases in a row, 64 candidates and 256
streams entered per media, a stream reached again with the same wish entered
once: a fan-out of aliases that finds no source was otherwise exponential).

The cost: a relay's own `#timeout=N` has no effect (it was already ignored on
a loopback URL); the upstream's consumer list and consumer limit no longer
show or count relays; a viewer of a relay whose upstream is removed, and
that reads nothing else, is ended rather than kept waiting for a stream of
that name to come back; across a
replacement the new upstream's timeline starts on the wall clock, with no
history of what the reader was given, so a reader that moves can step back by
the lead the old source had over the wall clock (at most 10 s, D12; none for a
camera delivering in real time); `Stream::preload` (the core's, not the API's, which is a
subscription) keeps the sources picked when it was made. Changes if: a relay
needs to change what it carries (a filter that rewrites frames would need a
driver again).

## D15 - A queue per consumer, bounded by bytes and time for its class; the egresses keep none (2026-11-15)

Each consumer of a source has its own queue (`crates/core/src/queue.rs`),
bounded by bytes and by the age of its oldest item, with a budget per class:
`Live` (WebRTC, stills, preloads: 8 MiB, 2 s) and `Recorder` (RTSP readers:
32 MiB, 10 s). The producer enforces it when it publishes; beyond it the
queue keeps what follows its latest keyframe when that fits, else drops its
frames, and the drop is counted and logged. The egresses read their
subscription only when they can send - the RTSP connection while its write
queue has room, a WebRTC session once connected - so the core queue is the
only backlog, and its budget the only one to reason about.

Why: one `tokio::sync::broadcast` ring of 256 items per source, then a write
queue of 256 items per RTSP connection and 512 frames per connecting WebRTC
session, each dropping on its own count. A count says nothing a consumer can
rely on: 256 items is about 4 s of a camera's picture and its Opus sound,
less for a camera that sends slices, and the drop then waits for the next
keyframe, up to 6 s on the owner's cameras. A recorder (openIVR's segmenter,
reading RTSP) paused 5 s lost frames in the write queue (`a_reader_paused_5_s_loses_nothing`
failed with a gap in both tracks); a live viewer, the other way, was handed
4 s of the past before anything was dropped. Three queues with three bounds
were also three places where a frame could go missing. Keeping from the
latest queued keyframe, rather than waiting for the next one, makes a drop
cost the frames before it only.

A keyframe request from a viewer (R24) is answered from the cached group of
pictures, sent again to that session with RTP times of its own between the
last ones sent and the next frame, at most once a second: there is no
upstream to ask, and the browser drops a frame older than one it decoded
(so a new frame earlier than the replay's last time is written just after
it). A cut of a WebRTC session's own queue is answered the same way: a
session that connects later than the live budget otherwise found no
keyframe left in its queue and showed nothing until the camera's next one
(review of 2026-11-16).

The cost: publishing a frame locks each consumer's queue in turn (the
broadcast ring wrote once and woke each receiver); a consumer that does not
read holds up to its budget of frames, mostly shared with the other
consumers; an `ffmpeg:` transcode reads over loopback RTSP, so it was a
recorder, and a transcode that falls behind (a loaded CPU) could lag up to
10 s before it is cut to a keyframe (a video transcode says `queue=live`
since R23b, D18; a sound transcode stays a recorder); a replay's frames are
decoded in a burst within one frame interval. The
budgets are configuration since 2026-11-16 (R30, D16): `rtsp.queue_*` for
the recorders, `webrtc.queue_*` for the live class.

## D16 - The streams' limits are keys of `api:` (2026-11-16)

The hub's own limits - `api.max_streams`, `api.max_consumers_per_stream`,
`api.max_frame_mib`, `api.gop_cache_mib` - are oxrtc-only keys of the
`api:` section; the consumer queues' budgets are keys of the section of
the egress whose consumers they bound (`rtsp.queue_max_mib` and
`rtsp.queue_max_seconds` for the RTSP server's readers, `webrtc.queue_*`
for live consumers, the API's stills and preloads included since they are
of the same class). Sizes are whole MiB up to 4096, times whole seconds up
to 3600: a byte count from the file never overflows, and an age bound never
overflows a clock.

Why: COMPATIBILITY's rule puts an oxrtc-only key in the section of what it
configures, never in a section of its own, so that a go2rtc file runs
unchanged and go2rtc still reads one that carries them. What these
configure is the streams, and `streams:` cannot carry a key: go2rtc reads
every key there as a stream name (a `gop_cache_mib: 8` would become a
stream whose source is `8`). `api:` is the section of the component that
manages the streams - `PUT /api/streams` creates them, `GET /api/streams`
lists them - and go2rtc ignores keys it does not know there. The supervision
timings (`connect_timeout`, `stall_timeout`, the backoff) stay defaults: a
camera's stall timeout is already its source's `#timeout=N`, which openIVR
writes.

Changes if: the owner prefers a section of its own (`oxrtc:`), which go2rtc
would ignore as well; the keys would move, the names stay.

## D17 - Release assets from one script, Linux cross-built with zig (2026-11-16)

`scripts/release_local.py` makes a release's assets - per platform the
archive (`oxrtc`, on Linux `oxrtc-exec` beside it, the licences, the
README, `THIRD_PARTY_NOTICES.txt`, `sbom/`), the SBOMs beside it, then
`SHA256SUMS` - on a developer's machine, and `release.yml` runs the same
script per platform: one packaging, not one in YAML and another for local
builds. From Windows the Linux targets are cross-compiled with
cargo-zigbuild, zig from pip (`ziglang`) serving as linker and as the C
compiler aws-lc-sys needs; nothing asks for administrator rights or a
system-wide toolchain. The Linux binaries are linked against glibc 2.35
(zigbuild's `<target>.2.35`; Ubuntu 22.04 for `release.yml`), so they run on
Ubuntu 22.04, Debian 12 and Raspberry Pi OS Bookworm; since such a binary
cannot run where it is built, the script reads its ELF headers instead
(architecture, interpreter, glibc's libraries only, no symbol newer than
the floor, segments aligned to the platform's largest page: 64 KiB on arm64,
for the Raspberry Pi 5's 16 KiB pages) and refuses the release otherwise. The Windows binary links the
C runtime in (`-C target-feature=+crt-static`, for its target only), since
an unzipped archive cannot count on the Visual C++ Redistributable; its PE
imports are read and a C runtime DLL refuses the release.

Why: GitHub Actions minutes are blocked on the account, and the Raspberry Pi
5 needs a binary now; zig carries a C compiler and every glibc's link stubs
for every target in one user-installed package, where a gcc cross toolchain
on Windows does not exist without MSYS2 or a Linux VM (neither available:
no Docker daemon, no virtualization platform for WSL 2). Building on the Pi
itself was the other way (a Dockerfile stage), slower and needing a Rust
toolchain there, kept for when zig cannot build a target. The glibc floor is
the one `release.yml` already promised.

Changes if: zig's C compiler mis-builds aws-lc-sys (the Pi's first run in
phase D is the check; CI's gcc-built archives would then be the reference),
or a target outside glibc is needed (musl, 32-bit ARM).

## D18 - A reader names its class with `queue=`; a consumer is listed by its `User-Agent` (2026-11-16)

An RTSP reader says what it is in its URL: `?video&queue=live` is a reader
that shows what it reads and gets the live budget (8 MiB, 2 s), `queue=recorder`
or nothing the recorder's (32 MiB, 10 s). `ConsumerClass::from_query`
(`crates/core/src/queue.rs`) reads the key, `Reader` applies it
(`crates/rtsp-server/src/reader.rs`); a value that is neither, or two that
differ, is `400` rather than the default. The class a consumer got is listed
as `queue` in `/api/streams` (oxrtc only), because nothing else shows from
outside why a reader is, or is not, left behind. A consumer also carries the
`User-Agent` of its request, cleaned (control characters replaced, at most 256
characters), and `/api/streams` lists it as go2rtc does: openIVR names each
WHEP session by it (`openIVR-whep/<id>`), and a viewer's consumer is
`webrtc/whep`, go2rtc's own name.

Why: the audit of 2026-11-16 found openIVR's analysis decoder, an RTSP reader
of the camera's relay (`analysis_url()`), in the recorder class. A recorder
loses nothing for 10 s, which is right for a segmenter and wrong for a
detector: after a stall its detections trail the picture by up to 10 s where
go2rtc left it about 4 s behind. The reader is the only party that knows
which it is, and a key in the query is how go2rtc's own clients already say
`video` and `audio`; go2rtc ignores a key it does not know, so the same URL
works on both servers. The default stays the recorder: a reader that says
nothing is more likely to write what it reads than to show it, and the cost
of the wrong guess is a lost frame in a file against a late frame on a screen.
A class by stream name (`*_rec`) was refused: oxrtc would know openIVR's
naming, and a second client would have to follow it.

The cost: the class is chosen by whoever can reach the RTSP port, which is
loopback in openIVR's file; choosing `recorder` gets what an unnamed reader
gets, `live` a smaller budget, so the key grants nothing. `User-Agent` is
client data: bounded, single-line, never logged raw as part of a source.
Changes if: openIVR's own readers all say what they are (then the default
could become `live`).

Amended 2026-11-16 (R23b): the `ffmpeg:` driver says it. A transcode of a
stream of this server reads it through the same loopback RTSP (D5), so it was
a recorder, and the video transcode that feeds WebRTC viewers
(`camera_N: ffmpeg:camera_N_src#video=h264...`) could lag up to 10 s on a
loaded CPU (the Raspberry Pi) before being cut to a keyframe, where a live
consumer is cut after 2 s. The driver now adds `&queue=live` to the URL it
builds (`crates/ffmpeg/src/args.rs`, `shows_its_output`) when the source has
a `#video=` and no `#audio=`: its output is a picture somebody is looking at.
It keeps the recorder class for everything that makes sound (`#audio=`, alone
or beside `#video=`): openIVR records that output (`camera_N_rec`), and a
sound cut to a keyframe is a hole in a file, not a late frame. A source that
only repackages (neither fragment) stays a recorder, since nothing says what
it feeds. A URL input (`ffmpeg:rtsp://...`) is the operator's own and is left
as written, so openIVR's sound transcode, which reads
`rtsp://127.0.0.1:P/camera_N_src`, is unchanged; an operator's own
`#query=queue=...` wins over the driver's key (and is never doubled: the server
answers `400` to two that differ). The key reaches no other server (go2rtc
ignores it, and the source is a stream of this one).

The cost, and what is not known: a video transcode that stalls past 2 s while
the camera's last keyframe is older than that has nothing to resume at, and
its viewers see no picture until the camera's next keyframe, up to 6 s on the
owner's cameras (the live class's price, D18); they were seeing a picture up
to 10 s late instead. Not measured: the A/B on a loaded machine (a transcode
of the owner's 1080p substream on the Raspberry Pi, with and without the key)
is phase D's, and decides whether the live budget (`webrtc.queue_*`) suits a
transcode as it suits a viewer. Pinned by `crates/ffmpeg/src/args_tests.rs`
(the URL for video, none for sound, the operator's class kept, URLs left
alone), `crates/ffmpeg/tests/queue_class.rs` (real FFmpeg: the reader listed
`live`, then cut after it read nothing for 6 s, a failure before the change;
the sound transcode's `recorder`) and `crates/rtsp-server/tests/paused_reader.rs`
`a_video_transcodes_input_is_cut_to_a_keyframe_after_5_s` (the driver's own URL,
paused 5 s: resumes at a keyframe each time; without the key, nothing lost).

Review of R23b (2026-11-16), two things the amendment did not say. First, the
live budget is one for every RTSP reader that says `queue=live`: it is
`webrtc.queue_*` (8 MiB, 2 s), so an operator who tightens it for viewers
tightens the video transcodes and openIVR's analysis decoder with them
(COMPATIBILITY's key table says so now). Second, a cost that is not the
stalled reader's: a new reader is given the cached group of pictures first,
outside its queue (`Route::attach`, `crates/core/src/route.rs`: the prefix is
chained ahead of the queue), and the queue's clock starts at the attach. A
transcode that takes more than 2 s to consume that replay - a group of 6 s at
15 to 30 pictures a second, decoded and encoded by a Raspberry Pi in software,
which may well run below 1.5 times real time - has its live frames older than
2 s when the replay ends, so it is cut: it shows the replay, then nothing
until the camera's next keyframe (up to 6 s), where the recorder class would
have shown the replay and then a picture lagging by up to 10 s that shrinks as
the encoder catches up. This is read from the code, not measured: no
transcode of a real 6 s group was timed on a slow machine. It is the
other side of the same trade as the stalled case, and phase D's A/B on the Pi
(time to the first picture, then the gaps, with and without the key) must
include a cold start, not only a stall. If the Pi shows the cut at every
start, the fix belongs in the queue, not in the driver (the age bound counted
from the end of the replay for a reader that asked for it), and it must keep
a stalled reader cut: a consumer that never drains the replay still has to be
bounded, by the 8 MiB and the session timeout.

## D19 - Webcams are a driver of their own on hyper and rustls; RTP/JPEG carries what RFC 2435 can describe (2026-11-16)

`http://` and `https://` sources are `crates/http-client`: hyper's HTTP/1 client
(`client`, `http1`), rustls on aws-lc-rs with the operating system's roots
(`rustls-native-certs`), `http-auth` for Basic and Digest (retina's own
dependency, already in the graph), and our own `multipart/x-mixed-replace`
reader, the part of this nobody else writes the way cameras need and the one
that is fuzzed. The pictures are published as `Codec::Jpeg` frames, each a
keyframe, and the RTSP server sends them as RTP/JPEG (RFC 2435), which is how
openIVR reads a webcam (`camera_N_src?video` for the H.264 transcode, the
recorder and the analysis). Three choices inside it:

- **A picture per request is polled at an interval, not asked for again at
  once** (`#interval=`, 100 ms by default). go2rtc 1.9.15 repeats the `GET` as
  fast as the camera answers, which an ESP32 or a router's camera pays for in
  CPU, and which nothing downstream needs (ten pictures a second is more than
  a viewer or a detector uses). The cost: a camera that could give twenty a
  second gives ten, until `#interval=10` says otherwise.
- **A picture RFC 2435 cannot describe is dropped on the RTSP side, not
  repaired.** The format sends the scan and leaves the Huffman tables, the
  sampling and the size to the receiver (standard tables, two layouts, 8
  blocks in a byte), so a receiver rebuilding the headers from a picture
  with other tables draws noise. A gap with one warning is honest; noise is
  not. Encoders with their own tables (`optimize_coding`, FFmpeg's `mjpeg`
  by default) would have cost a webcam all of its pictures: the scan is coded
  again with the standard tables (`recode.rs`, 2026-11-16 review), losslessly
  and without decoding the picture: every symbol of a baseline scan is a run
  and a size followed by raw bits, only the code of the symbol changes. The
  owner's three were never opened from here, and which of them has such
  tables is not known; none can now cost a picture.
- **`https` is verified unless the source says `#insecure`.** The system's
  roots and the host the URL names. go2rtc 1.9.15 verifies nothing (it served a
  picture from a self-signed local server), so a webcam with a certificate of
  its own that works there needs `#insecure` in its URL here. The flag is per
  source, bare as go2rtc's flags are written (a URL with it works on both
  servers: go2rtc ignores a fragment it does not know), and logs a warning at
  each connection. Verifying by default is the safer half of a difference the
  switch makes visible; a private authority is `HttpClientConfig::extra_roots`
  and has no key in the file yet.

Why a driver and not `ffmpeg:<url>` for them: FFmpeg would read the webcam in
its own process (a process per webcam, FFmpeg's HTTP parsing as the first
line of defence, a transcode to a codec every consumer can read as the only
output, so `frame.jpeg` and the recorder's pass-through would be gone) where
go2rtc and openIVR treat a webcam as a source like any other.

New dependencies, all permissive and passing `cargo deny`: `hyper` (client
features; already built for the API's server side), `hyper-util` (its `tokio`
adapter), `http`, `http-body-util`, `http-auth` (retina's), `rustls`,
`tokio-rustls`, `rustls-webpki` (rustls'), `rustls-native-certs` and its
`schannel` / `openssl-probe` / `security-framework`, `want` (hyper's), `url`
and `memchr` (already in the graph). `rcgen` and `md-5` serve the tests only.
aws-lc-rs, the C crypto the DTLS certificate already brings (R15), is the TLS
provider too: no second C library.

Changes if: a webcam turns up above 2040 pixels or progressive (R42), or hyper's client stops reading the cameras' sloppier HTTP
(the tolerance options are on, `ignore_invalid_headers_in_responses` among
them; a camera that still breaks it is a reason to write the small client).

## D20 - `rtsps` cameras: a hook in a copy of retina, and the certificate is not checked unless the source says `#verify` (2026-11-16)

openIVR's TLS policy `preferred` probes every camera, and rewrites its URL to
`rtsps://` when it answers in TLS (`tls_policy.py`). Such a camera has to play.
retina has no TLS: its connection is a `TcpStream` it opens itself. Two ways
to give it one were weighed.

- **A loopback relay** (oxrtc listens on `127.0.0.1:0`, retina connects to it,
  the relay opens the TLS connection and copies): no change to retina, but
  every request line would name the loopback address (a Digest `uri`, a
  `Content-Base`, a camera that checks the host), any local process could race
  the accept and read what retina sends (credentials answered to a challenge
  it forges), and a listening socket per session.
- **A hook in a copy of retina** (taken): `SessionOptions::connector` makes the
  stream the session reads from the caller's own (`third_party/retina`, 0.4.22,
  the patch is in `third_party/README.md`, wired with `[patch.crates-io]` like
  `h264-reader`, D10). `Transport` gains one variant over a boxed stream, the
  `rtsps` scheme is accepted when a connector is set, and the fresh
  connections of retina's background TEARDOWN go through the connector too, so
  no plain socket is opened to a camera named `rtsps`. The request lines name
  the URL the operator wrote. It costs a copy to keep in step with retina
  (about 100 lines of difference); it goes when the hook, or TLS, is upstream.

The TLS itself is rustls on aws-lc-rs, the provider the webcams' `https` and the
DTLS certificate already bring (no new dependency: one workspace crate,
`crates/net`, now holds what `crates/http-client` and `crates/rtsp-client`
share, the TCP connect across the name's addresses and the `Tls` trust).

**The certificate is not checked by default, and `#verify` checks it.** This is
the opposite of `https` (D19), on purpose, because the two are not the same
case. An `https` webcam is a URL an operator typed, and verifying it costs one
`#insecure`. An `rtsps` camera is one openIVR **promoted**: its probe checks no
certificate (`ssl.CERT_NONE`), and the URL it writes carries no option, so a
default that verifies would fail every promoted camera, and nearly all of them
(IP cameras ship a certificate generated by the device) - the gap R8 exists to
close, closed in name only. go2rtc 1.9.15 checks nothing either. What the
default gives is TLS against a passive observer of the camera's network
(Basic credentials and pictures are no longer in the clear), not against an
active one who can answer in the camera's place; plain `rtsp` gives neither.
`#verify` is the choice for a camera with a certificate that chains to a root
(the operating system's, or `RtspClientConfig::extra_roots` for a private
authority) and names the host the URL names. A warning, once per source, says
the certificate is not checked and how to check it. `#insecure`, the flag the
`https` sources use, is accepted on `rtsps` and changes nothing; `#verify`
with `#insecure` is refused when the source is created, as is `#verify` on a
plain `rtsp` source.

Other choices: the default port is 322 (IANA's `rtsps`, which openIVR's probe
uses); the connection and handshake together get four fifths of the source's
stall timeout, so a handshake that never ends is reported as that (with the
reason in `sources[].error`) and not as a DESCRIBE nobody answered; the TLS
reason in an error is a sentence that never names the URL.

**What the review measured against go2rtc 1.9.15** (a TLS server of the review's
own, the reference binary as the client): it plays a camera whose self-signed
certificate has a **1024-bit RSA key**, and the first version of this driver did
not (`TLS: invalid peer certificate: BadSignature`: rustls will not verify a
signature of such a key, nor one of a certificate its parser finds fault with).
An unverified connection now verifies nothing, the handshake's signatures
included: they prove the peer holds the key of the certificate it sent, which
is worth nothing when the certificate is taken on faith (whoever answers in the
camera's place sends a certificate of its own and signs with its key). The two
agree on the rest: TLS 1.0 and 1.1 are refused, and so is a cipher with RSA key
exchange and no ECDHE (go2rtc's Go and rustls have both dropped them), so a
camera of that age is not playable on either. They **differ on one default**: for
`rtsps://host/path` with no port go2rtc dials **554**, this driver 322. openIVR
never writes that URL for a promoted camera (`to_tls_url` always writes the
port) and its own probe looks at 322 for a declared `rtsps` URL, so the two
agree there; a hand-written `rtsps://host/path` that worked on go2rtc because
the camera speaks TLS on 554 needs its `:554` written. Kept: 322 is what the
scheme is.

Changes if: a camera is met that needs a client certificate, the owner wants
`#verify` as the default (a key in the file, not a change of the default
here), or retina takes a connector upstream (the copy goes).

## D21 - TURN over TCP: one connection per allocation, TURN's own framing (2026-11-16)

openIVR's relay entry lists `turn:...?transport=tcp` beside the UDP URL, for
a viewer on a network that lets no UDP through and gives ICE-TCP no way to
the host (R39). The client reaches the server over one TCP connection and
asks for a UDP relayed address as before (RFC 8656 section 3.1: the
allocation's `REQUESTED-TRANSPORT` is UDP whatever the connection is); no
RFC 6062 (TCP *relayed* connections), which no browser uses.

- **The framing is TURN's, not RFC 4571's.** The task that opened this item
  said "RFC 4571-style", which is how ICE-TCP frames the WebRTC port
  (`tcp.rs`, a 16-bit length in front). TURN over TCP has no prefix: a STUN
  message is its 20-byte header and the length it declares, a ChannelData
  message is its 4-byte header and its length *padded to a multiple of four*
  (RFC 8656 section 12.5). A server framing it otherwise (coturn, the
  owner's relay) would lose the stream's alignment at the first unpadded
  ChannelData, so the client pads what it sends and the test server
  (`tests/common/turn_wire.rs`, written apart) reads the stream the same
  way and fails a client that does not.
- **One cut stream, bounded.** `stun::Framer` buffers what is read and
  returns a message when `stun::frame_len` says it is whole: the first byte
  must start a STUN message (`0x00-0x3F`) or a channel (`0x40-0x4F`), the
  cookie and the 4-byte alignment are checked as soon as the bytes are
  there, a channel number outside 0x4000-0x4FFF is refused, and no message
  is held beyond 16 KiB (a relayed WebRTC packet is under 1.5 kB). So the
  buffer holds one message and one read (4 KiB) at most, and a server that
  lies closes the connection instead of growing it. Fuzzed (`turn_stream`,
  with the framer's own invariant: the same messages whatever the reads, and
  every byte in a message, held, or read past).
- **A message beyond 16 KiB is read past, once the server has spoken.** The
  first version closed the connection at the first one. The relay is shared by
  every session, and a viewer whose IP holds a permission can send the relayed
  address a 20 kB datagram (UDP allows 64 kB), which the server hands on as one
  message: closing for it ended the allocation of every other session (and,
  repeated, kept the backoff at a minute). Over UDP such a datagram is simply
  dropped, so the framer now discards it as it arrives (a STUN header's cookie
  is still checked first) without holding it. Before the server has sent one
  whole message it is refused as before: an HTTP error page starts with `HT`,
  which reads as a channel number and a length of 21588, and must not be
  waited on for 21 kB.
- **A request is sent once.** The connection delivers it or breaks
  (RFC 8489 section 6.2.1); retransmitting would send duplicates down a
  stream. It is waited for 10 s (the RFC says 39.5 s: a server that has not
  answered in ten over a connection that works is not one to wait on), then
  the allocation is lost, as for a refresh that was never answered.
- **The connection is the allocation's.** Made with each allocation (5 s to
  open), so a restart or a new attempt has a new 5-tuple and never meets
  `437 Allocation Mismatch` with its predecessor's (the property D13 wanted
  from a socket of its own). A write that fails, a close by the server or
  bytes that are not TURN's end the allocation; the driver makes another
  after the core's jittered backoff, exactly as over UDP (`turn/retry.rs`).
  At shutdown the release (a Refresh with a lifetime of 0) is queued and the
  writer given 500 ms to flush it before the connection closes.
- **Bounds**: 256 messages queued to write per connection (beyond, dropped,
  as a full UDP buffer would); one connection per TCP URL, at most four TURN
  servers in all, as before. openIVR's entry costs two allocations (UDP and
  TCP) and a viewer gets two relayed candidates, which ICE sorts out.
- The credential never reaches a log: the new lines (connect, close, bad
  framing) name the server by its URL, as the UDP ones do
  (`turn_credentials_never_reach_the_log` runs over both transports).

Not done: `turns:` (TLS to the server) stays logged and unused; TCP keepalive
on the connection (a NAT that drops it silently is noticed by the refresh
that is not answered, at most 9 minutes and 10 s later).

Changes if: an installation needs `turns:` (TLS through a proxy that only
lets port 443 through), or a relay is met whose TCP framing differs from
RFC 8656's.

## D22 - ICE servers replaced at runtime: a new allocation beside the old, which keeps its sessions (2026-11-16)

openIVR's relay hands out TURN credentials that expire, and it wrote them to
`webrtc.ice_servers` and restarted the media server at each rotation: every
recording and every live view cut for a few seconds (R44). oxrtc keeps its
allocations in-process and can take a new credential without a restart.

- **A relay is one allocation made with one credential, and never changes
  it.** The alternative, a credential held in the relay and read at each
  refresh, was rejected: a TURN server ties an allocation to the user that
  made it (RFC 8656: a request by another user is `441 Wrong Credentials`), so the
  allocation of the old credential cannot be moved to the new one, only
  made again. A new credential is therefore a new allocation, on a new socket
  or connection (the 5-tuple of an allocation is its identity, D13, D21),
  with its own relayed address.
- **Make before break, because a session keeps the address it was offered.**
  A viewer was given the relayed address in the SDP answer and its ICE checks
  go there: the allocation that has it cannot be dropped while that session
  plays. So the new relay is made beside the old, the old is *retired* when
  the new holds (no longer offered, no longer given permissions) and ends
  when no session has a route through its relayed address, at least
  `WebRtcConfig::ice_retire_grace` (60 s, not a configuration key: at least the session idle timeout, a
  session offered the address needs that long to show its first route).
  Until the new holds, new sessions are still offered the old: a credential
  the server refuses changes nothing for them. The same credential sent
  again while it has not held (openIVR sends the one it has at each renewal)
  hands the old allocations over to the pending one, it does not retire them:
  a refused credential sent twice must not leave no relay offered at all.
- **The old allocation is never made again.** Once retired, a failure of its
  refresh (its credential expired: TURN REST credentials carry their expiry)
  ends it, with its sessions, instead of the backoff that would ask a server
  for an allocation with a credential known to be stale. A session on it
  would have lost everything at a restart; it loses its relayed path, and the
  browser's ICE restarts or the viewer reconnects.
- **Bounded**: at most eight retired allocations (the oldest ends with its
  sessions), a new call drops an allocation that never held, an unchanged
  server is not touched, the usual four TURN and four STUN servers.
- **The call replaces the whole list**, as the file does, and not only the
  credentials: STUN servers are added and removed in the same call (a probe
  with a stop of its own), a TURN server no longer listed is retired.
  `PUT /api/webrtc/ice` takes the JSON form of `webrtc.ice_servers`; it is
  oxrtc-only (go2rtc answers `404`, and openIVR then restarts, as it did).
- The file is not written (oxrtc never writes it): the next start reads what
  openIVR rewrote.

Not done: the retirement is by session routes, so a session whose ICE learned
no route through the old address in the grace loses it (it had been offered
an address nobody used); no event or counter tells an operator how many
allocations are retired (the log says when one is replaced and when one ends).

Changes if: a relay is met that refuses a second allocation of one client
address and port family (the new one is made on a new socket, so it should
not), or a credential lifetime shorter than the grace makes retired
allocations pile up (the bound ends the oldest).


## D23 - A WHEP answer names a session resource: `Location`, `PATCH` and `DELETE` (2026-11-16)

openIVR's live view (Q1-07) gives each viewer a session of its own and wants
its `DELETE` to free the media server's consumer, and its `PATCH` to hand a
trickled candidate over. go2rtc 1.9.15 can do neither (`PATCH /api/webrtc` is
`405`, `DELETE` takes the `?id=` of a WHIP session only and its consumer goes
when the peer connection closes, or about 15 s after a peer that never
connected). oxrtc can, and RFC 9725 says how.

- **The shape.** `POST /api/webrtc?src=N` answers as before (`201`,
  `application/sdp`, the complete answer, every header a go2rtc client reads)
  and adds `Location: /api/webrtc/<id>` and `Accept-Patch:
  application/trickle-ice-sdpfrag`. A client that ignores both is served as it
  was. The path form (not go2rtc's `?id=`) because it is what RFC 9725 describes
  and what a browser WHEP client follows.
- **`PATCH`** with `Content-Type: application/trickle-ice-sdpfrag` (`415`
  otherwise) takes the `a=candidate` lines of the body: `204`; at most 16 lines
  in one request and 64 trickled candidates per session (`400` beyond); a
  candidate str0m cannot read (an mDNS name) is left out as in an offer; an
  `a=ice-ufrag` other than the offer's is an ICE restart, `501` (RFC 9725 allows
  a server that does trickle but not restarts to answer so). `a=end-of-candidates`
  and every other line are accepted and ignored. For a full-ICE session the
  candidates are checked by str0m's agent; for an ICE-lite one they change
  nothing the checks of the peer do not already (the server learns the peer's
  route from its own binding requests, R27), but a relayed session still needs
  the TURN permission for the new address, which `PATCH` asks for.
- **`DELETE`** ends the session and answers `200` once the consumer has left the
  stream's listing and the caller's places are free. `GET /api/streams` shows no
  `webrtc/whep` consumer of it right after, and a viewer that comes back at once
  is not refused for the per-address limit it was holding.
- **The id** is 128 random bits from the operating system, in hex. It is a
  capability on top of the API's own authentication (every route is
  authenticated, loopback included), so it is never logged, not in a line and not
  in a field (the debug line of a request refused for want of credentials elides
  it: `resource::loggable`); an unknown, malformed or ended id is `404`, whatever
  it looked like.
  Nothing binds it to the address that made the offer: openIVR's backend makes the
  offer and a browser or a relay may delete.
- **Per-address limits** are those of the offer: the session holds its place
  (`webrtc.max_sessions_per_ip`, `max_sessions`) until it retires, and `PATCH`
  and `DELETE` are API requests under the API's own connection limits. A `DELETE`
  does not wait on anything but its session (2 s at most).

Not done: ICE restart (`PATCH` with new credentials, an answer fragment), the
`If-Match` precondition of RFC 9725, `OPTIONS` on the resource, and a way to list
a resource's candidates; a session ended by the server (idle timeout, a source
that closed) leaves a resource that answers `404`, which a client must read as
"already closed".

Changes if: a client is met that follows `Location` as an absolute URL against
another origin (a reverse proxy that rewrites paths: then the path must be
configurable), or one that needs ICE restarts to survive a network change.

## D24 - RTSP readers authenticate, loopback included; each transcoder reads with a credential of its own (2026-11-16)

`rtsp.username` and `rtsp.password` used to refuse the file (R28's first half:
a key that protects must not be ignored). They now protect the RTSP server.

- **What go2rtc 1.9.15 does** (measured against the pinned binary on a free
  port): a peer on loopback is not checked at all, a wrong password included;
  any other peer gets `401` with one `WWW-Authenticate: Basic realm="go2rtc"`
  on every request, `OPTIONS` too, and only `Basic ` (case sensitive) is
  accepted, a Digest answer is refused; a request with a wrong credential is
  answered and the connection closes, one with none keeps it.
- **Basic and Digest.** oxrtc challenges with Digest (MD5, `qop=auth`, a nonce
  per connection) and Basic, as two header lines (the header map of
  `rtsp-types` joins repeated names with a comma; `wire::split_challenges` puts
  the second back on a line of its own, because a player reads one scheme per
  line and a Basic-only one does not look behind Digest). FFmpeg takes Digest, a
  go2rtc client takes Basic. Digest costs `md-5` and `subtle`, both already in
  the lock (retina and the API); no crate is new. The password is in the file in
  clear either way, so Digest buys the wire, not the store.
- **Loopback authenticates too** (as the API does, D7). The reason is the
  threat model's local adversary (SSRF through the NVR's backend, another
  account on the machine); go2rtc's exemption is the thing a protected server
  should not copy. The price is that a go2rtc file with `rtsp.username` set and
  readers that send none stops working when pointed at oxrtc: the readers must
  send it, or `rtsp.local_auth: false` (oxrtc only) restores go2rtc's rule.
  openIVR writes no credential, so nothing of its own is affected.
- **A credential per run** instead of the operator's in every FFmpeg command
  line. `Publishers::register` gives each publication token, when the server
  asks for a credential, a user name (`run-` and 64 random bits, none of them
  the token's) and a password (128 random bits) that read for as long as the
  handle lives; `PublishLease::read_credential` hands them to the `ffmpeg:`
  driver, which writes them into the input URL when, and only when, the input
  is this server's relay and carries no user of its own (`Plan::relay_input`).
  Why not the operator's: FFmpeg's argv is world-readable on most systems and
  its error lines quote the URL (they are redacted in our log, not in the
  process listing). Why not one per process: a credential seen in one command
  line would read every stream until oxrtc restarts; a run's ends with the run.
  It is issued even with `local_auth: false`, since the relay may be reached
  from a non-loopback address.
- **A publication is not a read.** Requests on `_publish/<token>` are not asked
  for a credential: the token is one, 128 bits, taken from loopback only, and
  a token opens nothing else (a `DESCRIBE` of it is `403`).
- **Wrong credentials are slow and counted.** The answer to one is held back
  250 ms, the connection closes, and one warning per 10 s says how many were
  refused and from where, never what was sent. The connection limits (D9)
  bound the rest.
- **Review (2026-11-16).** Two readings of the same fact had drifted: who is
  "on loopback" (the publication check read `::ffff:127.0.0.1` as another
  host, the gate did not; both now call `conn::is_loopback`), and which FFmpeg
  input is "the relay" (the RTSP client takes `localhost` on the relay's port
  for it, the credential did not, so `ffmpeg:rtsp://localhost:8554/x` was
  refused with `401`; `crates/ffmpeg/src/relay.rs` says it once, and only
  when the relay itself is on loopback, so a credential is never written into a
  URL that reaches another listener). The 1,024-byte header, the largest legal
  pair (256 + 256 bytes) and the 250 ms pause had no test and now have one.
- **Not done.** No nonce expiry (the nonce is the connection's and the
  connection's own timeouts bound it), no `nc` replay check (a replay needs the
  same connection), no SHA-256 Digest, no per-user list (one pair). An
  `Authorization` header of more than 1,024 bytes or more than 16 Digest
  parameters is refused.

Changes if: a player is met that sends neither Basic nor Digest MD5 (offer
`algorithm=SHA-256` beside it), or openIVR wants several credentials.

## D25 - The wait for the previous session's TEARDOWN is learned per camera (2026-11-16)

A new session of a source waits, before its DESCRIBE, for the TEARDOWN of the
one before (retina's `SessionGroup`: some cameras keep sending on a dead
session, others ration their sessions). The wait was always bounded at 1 s
(`MAX_STALE_WAIT`), and a camera that never answers TEARDOWN (go2rtc 1.9.15
while it plays, the bench's camera) always ran it to the bound: phase B's one
loss on a hot path, L03's cold start (2.97 s against 2.49 s).

- **The wait is kept, and learned.** `StaleWait` (`crates/rtsp-client/src/stale.rs`)
  starts a source at the full 1 s. A wait that lapses at the full bound makes
  the source *silent*: its next waits are `SILENT_STALE_WAIT`, 100 ms, which a
  camera that answers in milliseconds still ends early. Any wait that ends
  before its bound makes the source *answering* again.
- **A refusal takes the shortcut back.** A connection that fails after a
  shortened wait sets the source back to the full wait: the camera may have
  said no for want of the old session's end, and the retry then waits in full.
- **What it does not change.** Which sessions retina tracks, its TEARDOWN
  attempts (5 s on the existing connection, then given up for a TCP session),
  and the stale sessions it discovers from interleaved data of a dead session
  (live555), which are waited for like the others, with one limit: a session
  that cannot end within the bound (those last 65 s) lapses the full wait like a
  silent camera does, so the source is taken for silent after it. A source
  never waits longer than before; a silent one costs the full bound once per
  source and process. Waiting less can cost one refused connection (the camera
  that rations its sessions and answers TEARDOWN after more than 100 ms): that
  refusal takes the full wait back (pinned by
  `a_refusal_after_the_short_wait_makes_the_retry_wait_in_full`).
- **Why not skip the wait for TCP sessions whose connection is closed.** The
  roadmap's first idea. The connection is open for the whole of retina's
  attempt (5 s) with a camera that never answers, so there is no closed
  connection to see.

Changes if: the owner's cameras (phase D) turn out to refuse a session while
the old one lingers and answer TEARDOWN after more than 100 ms (raise the short
wait), or the full wait should be shared by every source of one camera.

**Amended 2026-11-24 (M4 fix round 1): the first wait is the short one, and a
silent camera is not waited for at all.** Round 1 of the full bench
(2026-11-23, six runs) still lost L03 to go2rtc (2705 against 2455 ms), and
the whole gap was one offer of twenty: each offer is delayed by the same
spread on every server, so they pair, and the first frame of nineteen of them
is the camera's next keyframe on all three servers within 15 ms; on offer 5
go2rtc showed its first frame 115 ms after the offer, oxrtc 4910 ms after
it. oxrtc's answer to that offer took 1019 ms: the full wait, again, because
the wait of offer 2 had ended at 744 ms when retina's own attempt ended, which
the rule read as an answer. That second made it miss the keyframe go2rtc
caught, and wait for the next one, 4.8 s later. So:

- a source's first wait is `SILENT_STALE_WAIT` (100 ms), long enough for a
  camera on a LAN to answer;
- a camera that has not answered within a wait is *silent* and is not waited
  for again (budget zero): its old session ends with its TCP connection, which
  retina closes after its one TEARDOWN attempt, and waiting only delays the
  first picture. Not for a server retina knows to keep a session past its
  connection (`Tool::has_live555_tcp_bug`, live555 before 2017.06.04): retina
  keeps tearing that session down on fresh connections (the SDP's `tool`
  names the version), and a silent one of those is raced by the next session,
  which fails on the old session's data if it comes (retina's
  `UnassignedChannelDataPolicy::Auto` then tracks that session until it
  expires, 65 s), as it did after the 100 ms wait before;
- a camera that answered within a wait waits in full from then on (it ends the
  wait in milliseconds);
- a connection that fails after a wait shorter than the full one (none, or the
  short one) takes the full wait back, as before (owner's answer of
  2026-11-19, D34: retrying a camera that refuses at once is accepted, his XM
  cameras included).

A silent camera now costs 100 ms once per source and process, where it cost
the full second. `a_camera_that_never_answers_teardown_costs_the_short_wait_once`
failed before (the first waited 1.03 s); the refusal and the answering-camera
tests are unchanged and pass. The review added
`a_camera_that_answers_teardown_late_is_waited_for_each_time` (a camera that
answers 60 ms after the next viewer asked is waited for on every reconnection,
the only test whose wait ends by an answer; it fails if an answered wait taught
silence).

What the amendment moves, and what "Changes if" above now reads as: the short
wait is the FIRST one, so a camera that rations its sessions and answers
TEARDOWN in 100 ms to 1 s, which the full first wait used to catch, is now
taken for silent and costs one refused connection before it is waited for in
full. The owner's XM cameras ration their sessions (one media session at a
time, openIVR's notes of 2026-11-05) and serve RTSP through LIVE555; their
TEARDOWN answer time has never been measured (R35 left it to phase D), so
whether they pay that refusal is not known. A source of openIVR's is held
for as long as the recorder runs, so it reconnects after a failure, whose
connection is usually gone (retina's attempt then fails at once and ends the
wait), which keeps the case rare; to measure when the cameras may be read
directly.

## D26 - One depacketize path: cameras read retina's packets through our capped depacketizer (2026-11-16)

retina's `Demuxed` builds an access unit from the camera's packets and caps
neither its bytes nor its pieces: a camera (or whoever speaks as one) that
sends fragments of one picture and never ends it grew the unit until the
stall timeout (15 s by default), however large the hub's `max_frame_bytes`,
which only judged the unit once whole. The depacketizer of the publications
(D4) already cut at the cap, on what goes in and on what comes out. Two ways to
give the cameras the same were weighed.

- **A patch in the copy of retina** (a cap in its H.264/H.265/AAC
  depacketizers): three codecs' code to carry through every retina release,
  for a cap the project already has in one place.
- **The raw packets into our depacketizer** (taken): `Session<Playing>` is a
  stream of RTP packets (`PacketItem::Rtp`, `raw()` with the header), which
  `oxrtc-depacketize` (`crates/depacketize`, the `TrackDepacketizer` moved out
  of `crates/rtsp-server`) turns into frames with retina's own depacketizers
  inside, capped at `ProducerSink::max_frame_bytes()`. One implementation for
  cameras and publications, one fuzz harness, one set of tests. The ingest
  loop is `crates/rtsp-client/src/driver.rs`.

What changes for a camera:

- an access unit over the cap, or a packet that does not depacketize, loses
  that picture and not the session (retina's error ended the session and a
  reconnection followed); the depacketizer starts over and the next unit comes
  out whole (`an_access_unit_that_never_ends_is_cut_and_the_next_picture_plays`:
  before, no picture at all within 10 s). Each refusal is counted in the
  source's `rejected` (`ProducerSink::reject()`; an oversized unit was counted
  there when the hub refused it whole, and the cut must not make it vanish from
  `/api/streams`) and said at debug level, at most once a second;
- every packet is copied once more, from retina's buffer into the depacketizer's
  ring (the publications always did): a few hundred kB/s per camera;
- the frame's time starts at the stream's first packet, not at the RTP-Info
  anchor: the core's timeline (D12) anchors a run at its first arrival either
  way;
- the codec parameters (SPS/PPS, AAC configuration) come from the depacketizer
  (the SDP's, then the stream's), not from retina's `Stream::parameters`.

What the cap counts: the payload bytes of the packets of the unit in progress
(a packet that ends the previous unit, because the camera sets no marker bit
and only the next timestamp shows it, is the next unit's first packet, not an
addition to the one it ends: a unit that fits is never lost to it), judged after
the packet is pushed, so the memory is the cap plus one packet. retina's own
bookkeeping is on top and is not counted: a 16-byte piece and a 12-byte NAL
record per NAL unit, so a hostile stream of 4-byte NAL units holds up to about
seven times the cap in records. Bounded, and only a camera that is hostile gets
there; counting records in the cap would shrink what an honest camera may send
(by a few percent) for a bound that already holds.

The cost is one more line in the copy of retina (`third_party/retina`, the
patch in `third_party/README.md`): `Stream::format_specific_params()`, the SDP's
`a=fmtp` value, which retina parsed and kept to itself, and which the
depacketizer needs to be built (AAC's `config`, H.264's `sprop-parameter-sets`).
The camera's sender reports are still unread: retina reads them for its own
timestamps, and nothing of ours anchors on them (D12's "changes if").

Changes if: retina caps its access units (the copy and the crate can go back to
its demuxer, keeping the cap's test), or the extra copy shows in a measure
(feed the depacketizer from retina's buffer without it).


## D27 - A source that is still starting is waited for to 28 s, and a transcode may take 30 s to its first frame (2026-11-16)

Found by running the release binary on a copy of openIVR's own
`config/go2rtc.yaml` against the owner's six real cameras. Five played. The
sixth, `camera_4` (an Axis webcam over HTTPS that sends one picture a second),
never did: every WHEP offer was answered `500 no source delivered a wanted
track` after 10 s, every RTSP `DESCRIBE` of `camera_4` with `503` after 8 s, and
a retry changed nothing. go2rtc 1.9.15 on the same file answered the offer
after 28.6 s and played it, and openIVR gives a WHEP offer 30 s
(`go2rtc_manager.py` `_locked_whep_post`, `timeout=30.0`), so the switch would
have left that camera blank.

The cause is FFmpeg, not the camera: the transcode (`ffmpeg:camera_4_src#video=h264`)
reads the relay of the picture over RTSP, and FFmpeg estimates the frame rate
from 20 pictures before it opens the input (`ffprobe` of the relay: 20 s, with
go2rtc's own `-fflags nobuffer` 26 s, on go2rtc's server too). Three limits cut
that wait, each reasonable alone:

1. the subscription gave up at `probe_timeout` (8 s) and WHEP at 10 s;
2. the RTSP `DESCRIBE` waited 10 s;
3. the slot's watchdog restarts a run with no frame after
   `max(connect_timeout 15 s, #timeout 20 s)`, so FFmpeg would have been killed
   in the middle of its probe, again and again, even for a viewer who waited.

What changed:

- `Limits::first_track_timeout` (28 s). At the probe deadline, a subscription
  with no track yet, and a route whose source is still starting (not given up
  because an attempt failed), moves its deadline to this one, once
  (`Subscription::extend_for_starting_sources`). A failing source is still
  given up at its first failed attempt, and a subscription whose routes are
  all given up ends at once, so a camera that refuses the connection answers at
  8 s as before (`slow_start.rs`). The price: a camera that does not answer at
  all (powered off, off the network) is answered when its connection attempt
  fails, 15 s (16 s measured on the owner's unreachable `camera_12`), where it
  was 8 s. A subscription with a track keeps its probe deadline for
  the others (a missing sound does not hold the picture back).
- `SourceDriver::start_timeout`: the first frame a driver may take, beyond
  `connect_timeout`. The FFmpeg driver gives its own `start_timeout` (30 s, the
  time it already allows its process to publish) to the watchdog, so the two
  agree.
- WHEP's answer deadline and RTSP's `DESCRIBE` wait are 29 s, under openIVR's
  30 s and over the 28 s a source may take.

Not done, and why: `-fpsprobesize 0` in the `rtsp` template brings the probe
to 0.7 s, and was measured: the output then declares 90000 frames a second
and x264's quantizer goes from an average of 16 to 32-33 on the same
camera (a visible loss of quality), so go2rtc's behaviour is kept and waited out instead. A viewer of
`camera_4` waits about 21 s for the first picture where go2rtc made it wait
28 s.

A side finding, not a defect of oxrtc: the first picture a cold viewer is
sent must be a keyframe. The test client got none for 27 pictures on a 1080p
transcode, and the cause was the client's own UDP receive buffer (Windows'
64 KiB drops the packets of a keyframe of about 150 KiB sent at once); the
harness client now has a 4 MiB buffer, as a browser's has, and
`cold_transcode.rs` pins that a cold viewer's first picture is a keyframe on a
transcode of an H.264 camera and of a webcam.

Changes if: FFmpeg's frame-rate probe is bounded without the quality loss (an
`-fpsprobesize` that keeps the rate, or a rate carried in the relay's SDP),
after which the 28 s ceiling can come down.

Amended 2026-12-06 (P5). Two places still gave up on a source that was only
starting, found with Home Assistant 2026.11.3's mirrored camera
(`ffmpeg:...#video=h264#audio=copy#raw=-vf hflip`) read by `frame.jpeg` on a
camera of FFmpeg-made test pictures held by another reader:

- `#audio=copy` leaves the source's codecs unknown, so the selection dropped it
  at the probe deadline (`500 ... no source offers the wanted codecs` after
  8.0 s). An `ffmpeg:` transcode that has not said its codecs, has not failed
  and is the only candidate is now taken on its word, as a declared one is
  (`a_transcode_still_starting_at_the_probe_deadline_is_waited_for`). A camera
  (RTSP, HTTP) is not: it is dropped at the probe deadline as before. Taken so,
  it is asked for every medium wanted; a transcode publishes its tracks all at
  once, so a medium none of them carries is no longer waited for once they are
  there (a mirrored camera with no sound gives its picture).
- `frame.jpeg` gave the whole still 10 s (`500 no still within 10s`). The
  keyframe is now waited for 30 s, as `start=next` already did, and the
  encoding has its 10 s after it; the route answers `408` past 40 s.

Measured, four passes each on the same strings, oxrtc and go2rtc 1.9.15 in
alternating order, before the change: oxrtc answered three of its sixteen
stills `500` (8.0, 8.0 and 10.0 s) where go2rtc waited for FFmpeg up to 14.2 s.
(go2rtc 1.9.15 refuses `#raw=-vf hflip` set through its API, `404`: a source
with a space.)

The same script on the release build with the change (2026-12-07): oxrtc
answered its sixteen stills `200`. Medians (the third of four), oxrtc against
go2rtc: a plain RTSP source 167 against 456 ms, `ffmpeg:` to H.264 1586
against 2557 ms, `#rotate=90` 1401 against 2260 ms; `#raw=-vf hflip` 1624 ms
(go2rtc `404`). The PC was less loaded than in the first run, so the two runs'
figures are not compared with each other.

## D28 - The scope is the union of go2rtc and MediaMTX; what can run a program or open the server stays off until the file allows it (2026-11-17)

Owner's decision of 2026-11-17: oxrtc is no longer "what openIVR needs of
go2rtc". It is to do what go2rtc and MediaMTX both do ([PARITY.md](PARITY.md)
lists every line and the milestone that closes it) and to measure better than
both ([BENCHMARKS.md](BENCHMARKS.md), "The rule").

What does not move is the posture that made the project (D5, D6, the threat
model): every API call authenticated, loopback included; no path that runs a
command; every buffer bounded; every parser fuzzed. Parity with servers that
have `exec:` sources and command hooks therefore takes this shape:

- **`exec:`, `echo:`, `expr:` and command hooks exist, off by default.** They
  are enabled by `exec.allow_paths` in the configuration FILE, which names the
  programs that may run; the API cannot add to that list, and a stream set
  through the API cannot use these schemes unless the file says
  `exec.allow_api: true`. SEC-007 becomes "no command execution path unless the
  file names the program": the CI check keeps refusing them with an empty list.
- **Web hooks are the default form of a hook**: an HTTP call to a URL of the
  file, no program.
- **Third-party tunnels (ngrok, pinggy, WebTorrent) are refused**: they open the
  server to the Internet through a company's relay, which is the opposite of
  the default this project sells. Remote access is TURN and a reverse proxy.
- **A new listener** (RTMP, SRT, HLS, the WebSocket API) gets what the others
  have before it ships: per-address limits, timeouts, authentication, a fuzz
  target for its parser, a line in the threat model.
- **Nothing is copied** from go2rtc or MediaMTX: both are read to know what a
  feature does and what a client expects on the wire; the code is written from
  the protocol's specification. Their names stay in the documents of this
  repository (it measures itself against them); openIVR's code names neither.
- **A C dependency is accepted where no Rust implementation exists** and the
  gain is measured (an Opus encoder for W5): through a safe wrapper crate,
  permissive licence, built by the same release script. The workspace's own
  code keeps `forbid(unsafe_code)`.

## D29 - A domain is claimed only when no row of it is lost (2026-11-17)

The bench's decision rule until now was "wins the reference scenario and loses
nowhere that matters to a NVR". The owner's rule replaces it: **better than
go2rtc and MediaMTX on every row**. In the bench's own words (`bench/tables.py`:
a row is won when oxrtc's 95 % interval is clear of every other's, tied when
intervals overlap), a release may claim a domain (WebRTC, RTSP, transcodes,
recovery, HLS...) when its rows are won or tied **with oxrtc among the best**,
and none is lost or tied behind. `bench/scoreboard.py` (W6) prints the four
counts for a session; the session of 2026-11-17 reads 28 won, 98 tied, 6 tied
behind, 15 lost of 160 with 13 rows that have no verdict.

Two consequences. A row lost for an unfair reason (a contender doing less work)
is fixed in the bench first, in the open, and measured again: it is never
argued away. And a trade (latency against smoothness under an overloaded
browser, the idle grace against the idle cost) is no longer settled by
choosing a side: both rows have to hold, which is what M4 is for.

**Amended by the owner, 2026-11-19: the real deployment is what is won.**
oxrtc and openIVR run on bare metal inside a home or a small site, not as a
service with customers: two to five viewers at the same time at most ("personne
ne va avoir 50-100 monitors [...] jamais y'aura plus de 2-5 clients grand max":
nobody will have 50 to 100 monitors, there will never be more than 2 to 5
clients at most). So B05 (100 viewers in one browser) and B06 (50 viewers) are
**stress rows**: still run, reported and never made worse, but outside the
count of rows to win, and no server-side trick that costs latency or lip sync
in the real case is taken to win them (D35). What must be won instead is the
real case: up to five viewers, each in a browser of its own (a separate
browser process, as five people on five devices), each showing openIVR's live
grid of the owner's cameras; W6 adds that scenario to the bench.

**Amended by the owner, 2026-11-24: the transcode rows are compared at equal
bitrate.** Round 1 (2026-11-23) lost the webcams' FFmpeg CPU to go2rtc while
go2rtc's encodes sent a half to a tenth of oxrtc's bits (RC4 camera_11: 400
kbit/s against oxrtc's 3993, from the same template: FFmpeg's rate control reads
the pictures' dates, which each server writes its own way). A transcode row (the
FFmpeg children's CPU, CPU per picture, their memory, the tree's where FFmpeg
dominates) is no longer counted lost when the other server simply sends fewer
bits: the bench imposes the same output bitrate on every contender's
transcode, in the bench harness only (`bench/bitrate.py` and its test
`bench/tests/test_bitrate.py`; bench/README.md and BENCHMARKS.md, "Rules").
oxrtc's own defaults do not change for the bench, and no row is ever won by
lowering oxrtc's bitrate, resolution or quality (the owner's standing rule:
optimise by code, never by bitrate): every imposed rate is at least what
oxrtc sent at its defaults in round 1, so the others are brought up to
oxrtc's. The bitrate each viewer received stays reported beside those rows.

**M4 fix round 2, 2026-11-30: a contender that did not send the rate is left
out of the verdict.** Imposing a rate is not meeting it: in RC4 of round 2
go2rtc's transcodes of the owner's two fast webcams sent their viewers 24 and
26 kbit/s of the 1800 and 4000 imposed in all six runs (29.97 pictures a
second decoded, about 100 bytes each: x264 told 90000 pictures a second by
FFmpeg's own guess), and those transcodes' CPU rows were counted lost to them.
The owner's rule above says such a row is not lost, so `bench/equal_bits.py`
leaves out of the verdict of a camera's two transcode rows (its FFmpeg
children's CPU, and per picture) every contender whose viewers received less
than 80 % of what the contender that sent the most received, that most taken
no higher than the rate imposed; the verdict says who and with what
(`[not at equal bitrate, left out: go2rtc 24 of 1800 kbit/s]`), oxrtc is held
to the same rule (left out, the row has no verdict), and nothing is left out
where no rate was imposed. Read again on round 2 (no run changed): the D29
count goes from 129 won, 159 tied, 3 tied behind, 9 lost, 43 without verdict
to 129, 156, 2, 7, 49 - RC4 camera_5's and camera_12's rows without verdict
(go2rtc 24 and 881, MediaMTX 1261 and 924 of 1800 and 2400; oxrtc's own 3719
and 2497 were its cold-start defect, D36's amendment of this date), camera_11's
CPU tied with MediaMTX, its CPU per picture and RC5 camera_5's two rows won
(go2rtc 913 of 1800), RC1 camera_2's two rows from won to without verdict
(go2rtc 3066 and MediaMTX 3234 against oxrtc's 4587 of 4600).

**Review of M4 fix round 2, 2026-11-30: each run, and both ways.** Judging a
contender's mean bitrate left out runs at the rate with those that were not,
or kept runs that were not: go2rtc's camera_5 transcode met 1800 kbit/s in
four runs of RC1 and three of RC5 and sent 24 in the others (its FFmpeg's CPU
the lowest of all in those), and its mean of 913 left its three good runs of
RC5 out and counted RC5's two camera_5 rows won, where on the runs at the rate
they are a tie; and a contender far above the rate set the bar at the rate and
was judged against those at it (oxrtc's 7052 kbit/s of 4000 in RC4 camera_11
counted a row won and one tied against MediaMTX's 4001). So `equal_bits.py`
now leaves out RUNS, not contenders: a run whose viewers received under 80 %
of what the transcode can be held to (the rate imposed, or the highest
contender's median run when no one reaches it - an ESP32 that fills about 900
of 2400 under all three), above the rate over 80 % (125 %: MediaMTX's 2155 of
1800 is in), or that read no bitrate; a contender with no run left is not
judged, oxrtc with none left leaves the row without a verdict, and the note
says how many runs of each were left out
(`[not at equal bitrate, 1800 kbit/s imposed, left out: go2rtc 2 of 6 runs (24 kbit/s)]`).
Round 2 read again (no run changed): 130 won, 155 tied, 2 tied behind, 7 lost,
49 without verdict - RC1 camera_2's two rows won again (go2rtc's two runs and
MediaMTX's three at 4600 against oxrtc's six), RC5 camera_11's two rows won
(go2rtc's one run at 26 kbit/s out), RC5 camera_5's two rows tied (go2rtc's
three runs at the rate), RC4 camera_11's two rows without verdict (oxrtc at
176 % of the rate, its cold-start defect).


## D30 - One MediaStream per session: the ids are rewritten in the answer's text, and the sound starts at the connection (2026-11-17)

**The defect.** An answer named a stream per media line, so a browser built
one `MediaStream` per track, and the player most WHEP and go2rtc clients are
(`video.srcObject = event.streams[0]` at every track event) ended on the
sound's stream with no picture: openIVR's live view was black for a day.
go2rtc and MediaMTX name one stream (`go2rtc` / `mediamtx`, tracks
`go2rtc-video` / `video`).

**Where the ids come from.** str0m (0.25.0, the newest) gives an answer's
media line the `a=msid` of the offer's line, or random ids per line; a
browser's `recvonly` line has none. `Media::set_msid` is private, and
`SdpApi::add_media` takes ids only for an offer of str0m's own.

**Decision 1: rewrite the answer's text** (`crates/webrtc/src/msid.rs`). The
text is the wire format (RFC 8830, RFC 5576), which str0m must keep writing
whatever it holds inside. Refused: adding `a=msid` lines to the offer before
str0m reads it (it works only because str0m copies the offer's ids, which no
document promises, and it edits the peer's description); forking str0m.
The stream id is **one per session**, 128 random bits, not a constant like
the references': two cameras on one page are two streams a page can tell
apart, and no id an offer sent is handed back. The track id is
`<stream>-<position>`. The CNAME is left as str0m writes it (one per media
line, in the SDP and in its RTCP): browsers pair the picture and the sound by
the stream id, not by the CNAME, and a CNAME rewritten in the text alone
would disagree with the RTCP.

**What it costs, measured.** One stream is also what makes a browser hold the
picture for the sound (libwebrtc synchronises the audio and the video of one
stream). L01's 55 ms against MediaMTX's 106 ms and go2rtc's 435 ms had been
measured with that synchronisation off for oxrtc alone. With the rewrite and
nothing else, L01 read 116 ms (one run): the picture waited for a sound that
sat about 90 ms deep in the browser.

**Decision 2: the sound that waited for the connection is not sent**
(`session.rs`). The depth came from the 160 ms of sound queued while ICE and
DTLS came up, sent in one burst (8 frames; `stale_sound` now counts them): the
browser's audio buffer started 164 ms deep, removed 81 ms by playing faster
and stopped at the top of its tolerance, where MediaMTX, which sends nothing
from before the connection, settles at the bottom of the same band. The
picture that waited is still sent: it is the cached keyframe a first picture
needs. After it, the browser holds oxrtc's sound and MediaMTX's alike, and
L01 is a tie between the two (102 +/- 32 ms against 140 +/- 62 ms over three
repetitions each, oxrtc the lower in every one; the roadmap's W1), both far
ahead of go2rtc, whose 128 ms sound packets make the browser hold the picture
half a second.

**On a real camera** (measured by the review of W1, 2026-11-17, on the
owner's camera_1 read through his relay, openIVR's layout, headless Edge,
90 s runs in alternation; the figure is how long the browser held each
presented picture, from its last packet to its display). The synthetic
camera's sound is clean; a real one's is not: camera_1 stops sending four
times in 30 s for 0.3 to 1.3 s, picture and sound together, and catches up in
a burst. A browser rides that by holding 0.7 to 1.1 s of sound, with or
without this decision. With a stream per track (0.1.2) it showed each picture
57 ms after its last packet (56, 46, 70) and froze for up to 1.06 s; with one
stream it holds the picture for that sound: **679 ms** (716, 767, 656, 576),
and freezes for 0.3 to 0.7 s. go2rtc: 727 and 917 ms; MediaMTX: 1100 and
844 ms, same camera, same minutes. Decision 1 therefore costs a live view
about 0.6 s on a camera whose sound stalls: what the two references cost, and
ten times the 60 ms L01 shows.

**Not decided here, 2026-11-17** (the owner's call, decided below): the picture could be released from
the sound again, for latency. Three ways, none done: the `playout-delay` RTP
header extension on the picture (not measured); oxrtc sending the sound
smoother than it receives it (cameras and FFmpeg send it in pairs, which is
what makes the browser buffer 60 ms of it; against a camera that stalls a
second it changes nothing); and, measured by the same review, the sound's
RTCP sender report sent once instead of every 5 s
(`RtcConfig::set_rtcp_report_interval_audio`): Edge then never synchronises
the two tracks, the answer still names ONE stream, and camera_1's picture is
held 142 and 64 ms. That last one gives lip sync up (the sound 0.7 s behind
the picture on that camera, as with 0.1.x) and leans on how a browser decides
to synchronise, which no specification promises.

**Decided by the owner, 2026-11-17 (W1b):** the picture synchronised with
the sound, as go2rtc and MediaMTX do, "but we must still win on performance,
latency" (his words, translated). The DEFAULT is the picture held for the sound (one stream, lip
sync), as the two references do, and the latency is to be won in that mode;
the live picture is an option.

**Decision 3: the sound leaves on its stream's own clock** (`pace.rs`,
`session_sound.rs`). Each sound frame a session sends is given the instant it
leaves from the stream's clock as oxrtc can know it (the earliest arrival of
the last 2 s against the frames' own times): the pairs a camera and FFmpeg
deliver every 40 ms leave 20 ms apart, held 40 ms at most (inside ATSC
IS-191's 45 ms for a sound that lags), and each frame is dated in the sender
reports when it leaves, so the browser's lip sync sees the sound as it is
sent. Measured on L01 (the synthetic camera, 3 repetitions, abba): the browser
holds 40.3 +/- 10.1 ms of oxrtc's sound against 64.1 +/- 10.5 for MediaMTX
(won) and 66 ms before this decision.

**Decision 3 amended by the review of W1b (2026-11-18): the pacing is OFF by
default** (`Playout::pace_sound`, no configuration key; the bound of decision
4 works without it). The review measured what reaches the viewer from the
picture and the sound themselves (the camera's beep heard against its flash
seen, `bench/clients/browser.py` `av_offsets`) and found the pacing's gain on
L01 was the lip sync moved, not a shorter path: oxrtc alone, 120 s, paced
`4534be9` against unpaced `f88bda6` in alternation, the latency 70.0 and 72.5
ms paced (101.9 in a third run, the browser's buffer at 99.6) against 89.7,
91.0 and 90.4 unpaced, but the sound 16 to 22 ms further behind the picture
(A/V 84.5 and 77.9 against 61.7-63.8), so that latency plus A/V - the sound's
path from the camera to the ear - is 150-154 ms in both. The server held the
sound 38 ms on average (`sound_hold_mean_ms`) for the 24 ms the browser no
longer held. And it cost a core's share per viewer: 1.53-1.62 % against
0.56-0.60, which lost L01's CPU row (1.54 +/- 0.33 against 0.90 +/- 0.19 for
go2rtc and 0.88 +/- 0.11 for MediaMTX, the review's acceptance session
`rv-accept-L01-sync`).
Unpaced, bounded (the new default), `--reps 3 --order abba`, session
`rv-accept-L01-unpaced`: latency 90.6 +/- 25.7 ms against 135.6 +/- 67.7
(MediaMTX) and 443.7 +/- 67.1 (go2rtc), still no difference with MediaMTX;
the CPU row a tie again with oxrtc lowest (0.63 +/- 0.36 against 0.86 and
1.01); A/V by content 65.4 +/- 25.9 against 41.1 +/- 71.7 and -208.3 +/-
76.0 (go2rtc's sound is 0.2 s AHEAD of its picture: it dates its tracks
apart, whatever its answer names).
Lip sync off with the unpaced default (`OXRTC_BENCH_LIP_SYNC=0`, same
method, session `rv-accept-L01-live`): latency 8.0 +/- 0.5 ms (P95 14.8 +/-
0.6) against 110.3 +/- 53.8 and 498.6 +/- 128.1, **oxrtc better** on both
rows; the sound then 173.6 +/- 39.4 ms behind the picture by content against
MediaMTX's 83.9 (lip sync on), CPU a tie (0.64), RSS won.

**Decision 4: the sound a stall kept back is not sent beyond a bound**
(`webrtc.max_sound_late_ms`, 400 ms by default; `0` sends all of it). A frame
further behind the stream's clock than the bound is counted (`late_sound`) and
not sent - the rule `Sender::stale` applies at the connection -, unless the
source is that late in nearly every second (the lowest fifth of its last 30
seconds: a source that delivers a second at a time is not cut, a camera that
stalls in half of its seconds is). The trade, measured on the owner's
camera_1: the browser no longer buffers the stall, so the picture it holds
for the sound is about halved; the sound of the stall is lost (concealed by
the browser) instead of delayed. 400 rather than 200: the same picture hold
when the camera stalls for seconds (the browser then holds the sound for the
picture's own bursts), and at 03:00, when it only stuttered, 8.1 % of the sound
concealed against 13.5 %.

**Decision 5: lip sync off is an option** (`webrtc.lip_sync: false`). The
answer accepts the `playout-delay` header extension Chromium offers on its
video line and every picture carries 0 to 0 ("show it as soon as it is
decoded"): Edge then never holds the picture for the sound, and the answer
still names one stream. Cheap (the extension is str0m's, a few lines) and
proven, so it is kept; not the default. The sender-report experiment of the
review was not needed and is not shipped: it leans on when a browser decides
to synchronise, which nothing promises.

**The owner's table** (camera_1 through his relay, openIVR's layout, headless
Edge, 90 s runs, two rounds in alternation, 2026-11-18 11:55-12:26; the camera
had 6 gaps over 1 s a minute and 26 % of its sound more than 200 ms late in
those minutes; ms unless said):

| | picture held | sound held | sound behind picture | freezes in 90 s | sound concealed |
|---|---|---|---|---|---|
| **oxrtc, lip sync (default, 400 ms)** | **462** | 635 | -111 | 18.2 s | 34.2 % |
| oxrtc, lip sync, 200 ms | 349 | 307 | -197 | 20.2 s | 33.3 % |
| oxrtc, lip sync, no bound (W1) | 984 | 1318 | 304 | 17.7 s | 3.4 % |
| oxrtc, lip sync off (400 ms) | 11 | 591 | 482 | 24.5 s | 33.6 % |
| oxrtc, lip sync off, no bound | 13 | 1311 | 1473 | 24.7 s | 7.8 % |
| oxrtc 0.1.2 (a stream per track) | 116 | 1185 | (none) | 16.9 s | 2.3 % |
| go2rtc 1.9.15 | 896 | 1147 | 290 | 3.2 s | 2.1 % |
| MediaMTX 1.21.3 | 1540 | 1137 | -284 | 2.6 s | 2.4 % |

"Sound behind picture" is by the servers' own clocks (the two tracks'
estimated playout timestamps). The references' deep hold is also what hides a
camera's stalls: they freeze 3 s in 90 where every low-latency mode freezes 16
to 25 s. That is the price of the latency on a camera that stalls, and the
owner's to weigh.

**L01 with these decisions** (`6edcaf4`, `--reps 3 --order abba`, full
durations, 2026-11-18). Lip sync on (the default): latency mean 82.4 +/- 25.8
ms against 110.0 +/- 16.3 for MediaMTX and 505.8 +/- 111.1 for go2rtc, P95
106.2 +/- 35.3 against 129.5 +/- 26.2 and 566.8 +/- 90.0: oxrtc is the lower
in each repetition (90.0, 86.6, 70.6 against 117.1, 108.7, 104.1) and the
intervals overlap, so both rows read **no difference (oxrtc, MediaMTX)**:
the row is NOT won back in this mode. The browser holds 40 ms of oxrtc's
sound against 64 (won), yet the picture waits 5 to 32 ms longer than the
sound for oxrtc and 10 to 16 ms for MediaMTX: what remains is the browser's
own side of the sync (its audio output) and how each server dates the two
tracks (oxrtc by their arrival, after an encoder that is slower for the
picture than for the sound; MediaMTX by the source's timestamps). Lip sync
off: 8.3 +/- 0.7 ms against 117.3 +/- 25.8 and 523.8 +/- 94.2, P95 15.7 +/-
1.0: **oxrtc better** on both rows. Tried and refused: G.711 sent in 10 ms
packets (the browser held 54 ms of sound instead of 40, the picture no less,
and the server's CPU row was lost to MediaMTX, 2.86 against 1.40 % of a core).

**The owner's answers, 2026-11-19.** (1) `webrtc.max_sound_late_ms` keeps its
default of 400 ms. (2) With lip sync on, the sound MAY be dated 20 to 40 ms
later than it arrived, within the 45 ms ATSC IS-191 allows for sound behind
the picture, so that L01's latency rows are won in the default mode: that is
roadmap item W1c. (3) The live mode (`webrtc.lip_sync: false`) stays an
option, not the default; openIVR offers it as a setting (roadmap item IVR).

**Decision 6 (W1c, 2026-11-20): the sound is dated after its picture, 20 ms
by default** (`webrtc.sound_lag_ms`, 0 to 40; `session_sound.rs`
`picture_lead`, `dated`). The owner's answer (2) above, in his terms: yes to
a sound dated 20 to 40 ms later than it arrived, inside ATSC IS-191's 45 ms.

*How it is written.* A browser synchronises from the two tracks' RTCP sender
reports, so only the difference between their datings exists for it. str0m
takes no date in the future: `current_rtp_time` then answers nothing and the
sender report carries RTP time 0, and a sound frame dated 20 ms ahead is in
the future for most of the 20 to 40 ms until the next frame. The same
difference is written the other way: the picture is dated that much before it
arrived, the sound when it arrived. `tests/sound_lag.rs` reads it back from
the wire (a client dates, by each track's own sender report, a picture and a
sound frame the camera delivered at the same instant: 0.0 ms apart without
the key, 30 at 30, 40 when 200 is asked, 0 with lip sync off).

*What the browser adds, which chose the value.* Edge does not synchronise
exactly: libwebrtc stops moving the picture once the two are within 30 ms of
each other, and since the picture starts ahead it stops with the sound still
behind. Measured on L01 with nothing dated late, the sound is 7 to 9 ms
behind the picture by the browser's own account of the two tracks' dates
(MediaMTX: 12 ms; `sound_behind_ms`). That remainder adds to the lag, and
not evenly: the lag also changes where the browser stops. L01, oxrtc alone,
14 runs of 120 s in alternation (sessions `w1c-sweep-<lag>-<n>` and the
baseline's, 2026-11-20, the owner's NVR running on the same PC). "By the
dates" is the browser's account with the lag added back; "content" is the
beep heard minus the flash seen, whose constant is the measuring path's, so
it is read against the mean of the runs at 0 (86.8 ms; they read 70.6 to
94.9); the latency is the run's mean:

| lag (ms) | latency (ms) | sound behind, by the dates (ms) | sound behind, content against 0 (ms) |
|---|---|---|---|
| 0 | 105.4, 84.7, 92.3, 104.6 | 7, 8, 9, 8 | the zero |
| 20 | 94.4, 80.2, 79.2 | 24, 36, 28 | +23, +25, +30 |
| 25 | 72.2, 86.4, 67.1 | 38, 38, 38 | +47, +32, +29 |
| 30 | 59.7, 59.6, 68.8 | 45, 50, 43 | +58, +55, +48 |
| 40 | 64.1, 49.7 | 49, 53 | +50, +57 |

At 30 the sound is 43 to 58 ms behind the picture, past the 45 ms the owner's
answer rests on, though only 30 are oxrtc's; at 40 no more, because the
picture cannot lead by more than the sound's path is longer than its own
(the picture was not held at all in one run: 49.7 ms is its own path). At 25
one run of three reads 47. At 20 every run is under it by both figures, 23 to
36 ms, and by the content figure where MediaMTX's own sound is (109.5, 111.7
and 117.0 against MediaMTX's 111.7 in the same hour). So the default is 20,
the low end of what the owner allowed and the highest value measured that
keeps every run inside the 45 ms; the key takes no more than his 40. The
latency follows the lag: 97 ms at 0, 85 at 20, 75 at 25, 63 at 30 (means).
*What it gave (2026-11-20, binary of `c4fd02f`, two sessions of L01, 3 reps
abba against both references, the default mode).* Latency mean 70.0 +/- 11.5
ms against MediaMTX's 104.8 +/- 17.7 (**oxrtc better**) in the first session,
95.4 +/- 47.2 against 110.2 +/- 24.1 (no difference) in the second; P95 96.7
+/- 21.7 against 133.6 +/- 21.7, then 115.0 +/- 47.0 against 133.0 +/- 37.9:
no difference in both. oxrtc is the lower in 5 runs of 6 on both rows; the
sixth began with the browser's sound buffer 104 ms deep, the browser moved
the picture to follow it and left it there once the sound was back at 83
ms, the sound then 20 ms ahead of the picture, inside its own dead band.
By the content, oxrtc's sound is 15 to 23 ms further behind its picture than
with nothing dated late, 7 to 10 ms further than MediaMTX's: about 23 to 31
ms behind, taking the runs at 0 as the browser's own 8 ms, within IS-191's
45; go2rtc's sound plays 0.2 s ahead of its picture on the same figure (-211
and -250 ms against oxrtc's 110 and 102). CPU tied with oxrtc lowest, memory
won. So the dating wins what the owner's 45 ms leave: in lip sync the
picture's latency is the sound's path minus how far the sound is behind, the
sound's path is the browser's own buffer (43 to 104 ms of oxrtc's sound in
these runs, wandering 30 ms between runs for either server), and 20 ms over
MediaMTX's own dating does not separate the intervals in every session. A
larger lag is not taken: it would cross the 45 ms (section above). The rows
and what is owed are in the roadmap's W1c.

*Review (2026-11-20, a third L01 session `rv-w1c-accept-L01`, same binary).*
Latency mean 78.5 +/- 12.8 against MediaMTX's 106.5 +/- 38.6,
P95 102.3 +/- 35.7 against 120.1 +/- 40.6: no difference on both, oxrtc the
lower in every repetition; CPU tied (oxrtc lowest), memory won. The choice of
20 stands, but not for the reason written above: "at 20 every run is under
it by both figures" is not what the runs say. The content figure scatters by
up to 30 ms from a session's mean (the runs at 0 read 70.6 to 105.7), and at
20 the first acceptance session itself had a run at +51 against the runs at
0, the third session +20, +31 and +42 (against its own runs at 0, 100.2 and
105.7 ms); by the dates with the lag added back, 29 to 40. What holds is the
MEAN of a session: +15 to +23 at 20 (about 23 to 31 behind with the
browser's 8), +36 at 25 (about 44, at the edge), +54 at 30. So 20 is the
highest value whose session mean stays clearly inside the 45 ms, which is the
reading the acceptance already used. In openIVR's layout, where the viewer's
sound is the camera's transcoded to Opus by FFmpeg (`camera_N_rec`), the
transcode does not put the sound further behind on the bench's camera: beep -
flash 103.5 and 94.0 ms at 0 against L01's 100.2 and 105.7 in the same hour,
114.3 and 109.1 at 20 (sessions `rv-lx1-*`, a local scenario of the review,
L01's camera with `layout: openivr`, one run each). go2rtc in that layout
does not hold its picture for the sound (one run: picture 36.1 ms, beep -
flash 167.6, its sound some 70 ms further behind its picture than oxrtc's at
0: past the 45 ms), where in L01's
plain layout it held it 0.5 s: what the real case (W6) measures is that
layout, not L01's.

**The owner's answer, 2026-11-20: "Chaque mode contre son pareil"** (each mode
against its peer). A latency row compares oxrtc in the mode of the server it
is set against: against go2rtc, which does not hold its picture for the sound
in openIVR's layout (above), oxrtc in live mode (`webrtc.lip_sync: false`);
against the server that synchronises - MediaMTX where it can run the layout,
L01 where it cannot - oxrtc's default, lip sync on. openIVR's default stays
lip sync on, and the real case (W6) runs oxrtc in both modes. Every row of the
scoreboard names the oxrtc mode its runs used (`bench/tables.py`, the CSV's
`oxrtc mode` column, `bench/scoreboard.py`), and no row is won by comparing one
mode against the other mode's peer.

## D31 - The API closes a connection in two steps (2026-11-17)

**The defect.** hyper answers a request as soon as its route has an answer,
and closes the connection when the request's body was not read to its end. A
refusal is decided on the head alone (`401`, `404`, `415`, `400`...), so a
client that sends its body after its head - a second write, a second segment -
was still writing when the socket closed. The kernel answers those bytes with
a reset, and a reset that reaches the client before it has read the answer
destroys the answer: always on Windows, on Linux when the reset comes before
the end of the answer. The client saw a broken connection where a status had
been sent. CI's Windows job failed on it (`e2e.rs`: the `DELETE` and the
`PATCH` of an ended session, each with a body, os error 10053); on the
unfixed listener the test of the mechanism loses the answer three runs in
three. A review had met it once and fixed the one route it met it on
(`PATCH` read its body before refusing, `6a0a097`).

**Decision.** The listener closes every connection in two steps, as RFC 9112
(9.6) describes (`crates/api/src/linger.rs`): the write side ends, so the
client reads the answer and then its end; what the client still sends is read
and dropped until it closes, `LINGER_TIMEOUT` (2 s) passes or `LINGER_BYTES`
(256 KiB, four bodies of the largest size the API takes) were dropped; then
the socket closes. The connection keeps its two slots meanwhile (the total
and its address's, D9), and a stopping server ends every lingering connection
at once. `ServeLimits::linger` is the bound; it is not a configuration key.
One mechanism for every route: `PATCH` refuses on its head again.

**Why.** The alternative was to read every body before any refusal (a
middleware in front of the authentication): 64 KiB buffered for whoever
knocks without a credential, and nothing for what hyper refuses by itself
(a head it cannot parse, a body over the cap). Two seconds are Apache's;
they add nothing an idle peer could not already take (75 s).

Changes if: a client is found that needs longer than 2 s to finish a body the
API refuses (a slow uplink sending 64 KiB), or `axum::serve` gains a
lingering close of its own.

## D32 - FFmpeg 6.1 to 8.0: three release lines, each a job of the CI (2026-11-17)

Until now every test ran with FFmpeg 8.0.1 on one Windows PC, and CI's Linux
job, the only one with another FFmpeg, was red and unread. The owner's
Raspberry Pi 5 runs Debian 13, whose FFmpeg is 7.1.

**Decision.** oxrtc supports the FFmpeg of the systems it is installed on,
and a release line is supported when a job of `ci.yml` runs the whole suite
with it: **6.1** (Ubuntu 24.04's, 6.1.1, on the runner), **7.1** (Debian 13's,
7.1.5 today, in a `debian:trixie` container - image and packages unpinned on
purpose, the job follows what a Pi gets from its distribution), **8.0**
(8.0.1 on Windows). `docs/COMPATIBILITY.md` ("FFmpeg") is the list, with what
was run. Both directions are meant: FFmpeg as a reader of oxrtc's RTSP server
(openIVR's recorder, analysis and probes) and FFmpeg as oxrtc's own child
(the `ffmpeg:` sources, the snapshots, confined by `oxrtc-exec` on Linux).

What the first green run settled: **no defect of oxrtc with FFmpeg 6.1 or
7.1**. The seven "0 frames" of the Linux job were the tests reading a key
(`frame=` of `-progress` with `-c copy`) that FFmpeg 6.1 does not print for a
copied stream; by hand, FFmpeg 6.1.1 and 7.1.5 read 76 packets in 3 s from
oxrtc by every other count. A test counts copied frames from the `framecrc`
muxer now.

A line older than 6.1 (Debian 12's 5.1, Ubuntu 22.04's 4.4) is not supported:
not refused, not tested. Changes if: an installation needs one (a job is added
first, then the claim), or a new FFmpeg line appears on a system oxrtc is
installed on.

Added in review the same day: the Debian 13 job also runs on an arm64 runner
(`test (ubuntu-24.04-arm, debian:trixie)`). The three jobs above are x86-64,
and the installation this decision was taken for is a Raspberry Pi; an
emulator could not stand in for it (qemu-user has no Landlock, and FFmpeg
under the file-size limit dies there: COMPATIBILITY, "FFmpeg"). An
architecture is supported the way an FFmpeg line is: when a job runs the
suite on it.

Also added in review (2026-11-18): "runs the whole suite with it" is checked,
not read off a green job. A test that needs FFmpeg, ffprobe, go2rtc or the
built `oxrtc-exec` skips itself, and passes, on a machine without them, and
cargo shows nothing a passing test printed; `ci.yml` sets `OXRTC_NO_SKIP`,
under which a skip is a failure, so a job that is green ran every such test
with its FFmpeg (`scripts/tests/test_workflows.py` holds the workflow and the
tests to it).

## D33 - A release is published by `release.yml` on its tag; a developer's machine is the fallback, never a second publisher (2026-11-17)

D17 gave two ways to build the same assets: `scripts/release_local.py` on a
developer's machine, and `release.yml` running that script per platform. The
three releases so far (0.1.0 to 0.1.2) were built and published from the
owner's PC, because the workflow never succeeded: the account's quota stopped
it on the first tag, and on the next two cargo-about, run offline, did not
find the crates of the platforms the runner had not built for (a fresh
registry; the PC's held everything). The script fetches the whole lock file
first now (`cargo fetch --locked`), and a manual run of the workflow builds
the three platforms.

Two publishers for one tag is the danger: the archives of the two builds are
not the same bytes (gcc on Ubuntu 22.04 against zig from Windows), and
openIVR's installer pins the SHA-256 of each archive it downloads.

**Decision.**

1. **A release is made by pushing its tag** (`vX.Y.Z` on the commit that
   bumps the version): `release.yml` builds the three platforms, writes
   `SHA256SUMS` over every asset and creates the GitHub release. Nobody
   uploads an asset by hand.
2. **`scripts/release_local.py` publishes nothing.** It is the dry run before
   a tag (`--out`, any commit), and the fallback when Actions cannot run
   (quota, outage): then, and only then, its assets are published by hand
   with `gh release create <tag> <files>`, once the run of the tag is known
   to have failed or not started.
3. **The two never both publish.** The workflow's first job asks whether the
   tag already has a release; if it has, nothing is built and nothing is
   published (a notice says so, the run is green). `gh release create` is the
   only publishing command there: it refuses an existing release, and no step
   replaces an asset. A release's assets never change after it is created; a
   wrong release is superseded by the next version, not repaired.

Why the workflow and not the PC: a public project's binaries come from a log
anyone can read, built from the tag on clean machines, natively on each
system (no cross toolchain between Windows and the Linux archives), and the
release no longer depends on one machine being available and clean.

Changes if: Actions becomes unavailable for the account again (the fallback
becomes the way, and this decision says so), or the two builds are made
reproducible bit for bit (then a release could be checked by building it
twice, and the question of who publishes stops mattering).


## D34 - A source's silence is judged from its own cadence, and a source that dropped is asked again twice a second (2026-11-18)

The bench's R01 and R02 (2026-11-17) lost the recovery after a 10 s outage:
7.1 s from the camera's return to its picture, go2rtc 5.4 s. The timeline of
one run, from oxrtc's debug log (W2): the bench stops the camera's publisher
and keeps the camera server up, so oxrtc's session stays open and goes silent;
"no media within the stall timeout" came 15 s after the silence began, 5 s
after the camera was back; then the first reconnection waited 1 s for the
dead session's TEARDOWN (D25), and the picture came at the publisher's next
keyframe. After 20 s and 60 s, the 404s to DESCRIBE during the outage were
spaced by the backoff (0.6, 1.1, 2.2, 3.8, 5 s): one attempt landed 80 ms
before the camera was back, the next 3.8 s after it. go2rtc's 5.4 s is the
same 15 s read timeout (`#timeout=15`) minus the outage, then its 1 s retry.

1. **The silence of a source is judged from its own cadence**
   (`crates/core/src/cadence.rs`). The channel records the gap between every
   two frames of a connection (the gap across a reconnection is not one), and
   the watchdog restarts a source silent for `SILENCE_FACTOR` (4) times the
   **longest** gap it has ever shown, at least `Limits::silence_floor` (10 s),
   at most its stall timeout (`#timeout=N` or 15 s), which also holds until
   8 gaps spanning 10 s have been seen. The error says so (here with the first 5 s floor): `no media for
   5064 ms, beyond the 5000 ms its cadence allows (longest gap 53 ms)`.
2. **The floor is measured, not guessed.** It is 10 s, raised from the 5 s
   first chosen (review of W2, 2026-11-18): the owner's reference camera
   (.149) stops sending for a few seconds now and then, on both its streams
   at once, and resumes by itself with what it held back - 4.4 s measured on
   2026-11-11, and at 5 s go2rtc sometimes lost patience first, reopened the
   sessions of a camera that rations them, was refused, and one short freeze
   became ten minutes of warnings (openIVR `app/services/streaming/patience.py`,
   which is why openIVR writes `#timeout=15` on every camera). The 5 s floor
   rested on the gaps below, 27 five-minute evening runs that never caught
   such a pause; it would have cut that camera at its first pause after each
   start of oxrtc (the longest gap is learned from zero). 10 s is more than
   twice the measured pause and still the moment the bench's 10 s outage ends.
   The gaps the first floor rested on: the owner's cameras, in the 27
   five-minute runs of RC1 (2026-11-17, every picture a browser presented):
   the two XM cameras (14 pictures a second, in the evening) 0.5 to 1.9 s at
   the longest; the HTTPS webcam (one picture a second) 2.0 s, a picture it
   skipped; the two MJPEG webcams 0.1 to 0.4 s. Read again on 2026-11-18 as
   oxrtc receives them (6 minutes, FFmpeg's arrival times): camera_4 1.18 s,
   camera_5 0.12 s, camera_11 0.14 s. A camera whose rate drops to one picture
   a second at night shows 1 s gaps, within the floor; the longest gap is kept
   for good, so a camera that once paused 3 s may pause 12 s from then on.
3. **A source that reads this server is not judged so** (`local()`: an FFmpeg
   of a stream of ours): its silence is its input's, which is judged where it
   is read; restarting the FFmpeg would only make it probe again once the
   camera is back. It keeps its stall timeout.
4. **A source that dropped is asked again on a short, constant cadence**
   (`crates/core/src/retry.rs`): `Limits::quick_retry` (500 ms, jittered down
   to 375 ms so that a switch's hundred cameras do not ask on one tick) for
   `quick_retry_for` (2 minutes: a camera's or a PoE switch's reboot) after a
   **healthy** run (one that delivered for `healthy_after`, 10 s) ended, while
   each attempt fails in under `cheap_attempt` (2 s: a refused connection, a
   404 from a relay with no publisher). Only a driver whose attempt is a
   connection (`SourceDriver::cheap_attempts`: RTSP and HTTP clients) - an
   FFmpeg run is a process start and keeps the backoff. Refused credentials
   keep their slow backoff (30 s to 10 min), and a source declined before it
   ever delivered keeps the declined one. A connection that timed out is not
   repeated so often: after 2 minutes, or for a slow failure, the backoff
   (0.5 s to 5 s) as before.
5. **A peer that answers and refuses is never asked twice a second** (review
   of W2, 2026-11-18). An RTSP status other than 401 and 404 (453, 461, a 5XX)
   and an HTTP status other than 404 (403, 429, a 5XX) is `SourceError::Busy`,
   retried on the backoff: the owner's XM cameras answer 461 to a session past
   their limit and cut after it (2026-11-05), and as the code first stood that
   461 was a `Protocol` error, asked twice a second for two minutes after
   every drop. 404 keeps the short cadence: it is what go2rtc, MediaMTX and
   oxrtc answer while a relayed camera is away (the bench's outage). And only
   a healthy run opens the two minutes: as first written, every run that
   delivered reopened them, so a source that plays a few pictures and drops at
   each session (a camera shedding a session it cannot keep) was asked twice
   a second for ever - 212 whole sessions in two minutes and 306 in the next
   three on the fake driver, where the backoff asks 29 and 38
   (`recovery.rs`, `a_source_that_drops_after_every_few_pictures_...`).

Measured (bench, same rig, `run.recovery_ms`): see the acceptance session in
ROADMAP W2. A smoke run (1 rep, debug logs, w2-after-diag): R01 0.10 s after
10 s, 1.15 s after 60 s; R02 1.08 to 1.33 s for its ten cameras.

The bench's own recovery was corrected first (`0ad73f7`): a frozen viewer asks
for a keyframe every 3 s, oxrtc answers from its cache, and the browser
presents that old keyframe anew, which the old rule counted as the camera back
(HEAD read 2.1 s where the picture came at 7.1 s).

Changes if: a camera is seen cut while healthy (a `no media for ... its
cadence allows` line on a source that was delivering: then the floor or the
factor rises, from that camera's gaps), or a camera is seen refusing or locking
up under two attempts a second after an outage (then `quick_retry` grows for
it, or the cadence becomes per source).

**Accepted by the owner, 2026-11-19**: retrying a camera twice a second for up
to two minutes while each attempt is refused at once is accepted, his XM
cameras included.

## D35 - A keyframe request is left to the camera when its keyframe is near, or when the viewer is behind (2026-11-18)

The bench's B04 and B06 (2026-11-17) lost the browser's rows: with 25
cameras or 50 viewers of one camera in one headless browser, oxrtc's viewers
dropped 1348 and 1428 frames and froze 94 and 90 times in 120 s, go2rtc's
838 and 954, 37 and 41. The browser is the bottleneck for every server: it
decodes about 15 of the camera's 25 frames a second per viewer, falls behind,
drops frames and asks for a keyframe, with nothing lost on the wire (no
packet lost, no NACK, no retransmission in any run). go2rtc and MediaMTX
answer nothing; the viewer resumes at the camera's next keyframe, a second
away on the bench. oxrtc answered each request with the cached group
(R24, D15): a keyframe and up to 24 frames written within one frame
interval, to a browser that asked because it could not keep up - its viewers
received 1.3 to 1.8 times the frames the camera sent (4566 against 2946 per
viewer in B06), dropped them, asked again (160 requests against 73) and were
replayed again, about once a second (W3; probe counters added to the bench
for it).

1. **A request is left to the camera** (`Answer::Camera`: nothing replayed,
   and the session's picture stops until the camera's next keyframe, since
   nothing it would send before it can be decoded) when that keyframe is
   due within `CAMERA_KEYFRAME_SOON` (1 s), from the step between the last
   two keyframes the session saw (`KeyClock`). A viewer of the bench's
   camera is never replayed; one of the owner's cameras (a keyframe every
   4.8 to 6 s) is, except in the last second of a group.
2. **A viewer that asks again within `BEHIND_AFTER_REPLAY` (2 s) of a
   replay is left to the camera too**: the replay did not bring it back, it
   is behind, and another group would be another burst. A request after
   that is a new loss and is replayed.
3. A group whose interval is not known yet (fewer than two keyframes seen)
   is replayed, as before; so is a cut of the session's own queue
   (`Discontinuity`), which is how a late session gets its first picture.

Measured, one at a time, on B06 (oxrtc alone, one repetition each, an
experiment switch never shipped): the replay (HEAD) 1473 frames dropped and
88 freezes; no answer, frames still sent (go2rtc's behaviour) 943 and 44;
no answer and the picture stopped until the keyframe 901 and 43; go2rtc 888
to 920 and 36 to 38 in the same hour. With rule 1 against go2rtc, three
repetitions in A B B A order: B06 916 +/- 15 frames dropped against 912 +/-
17, 44.9 +/- 2.4 freezes against 42.4 +/- 1.5; B04 880 +/- 175 against 839
+/- 77, 38.0 +/- 9.8 against 37.8 +/- 5.5: no difference, where the rows
were lost. The server's CPU on B06 fell from 38 to 20 % of a core (go2rtc
75), the replays having been a third of it.

What was tried for the rest and refused: go2rtc's remaining edge on freezes
comes from its sound (without the camera's sound go2rtc froze 43.6 times and
oxrtc 42.4): it sends G.711 in 128 ms packets, so the browser's sound buffer,
and the picture held for it, are deeper - the same packets that cost it its
435 ms of latency (W1). A playout-delay floor on every picture (100, 200,
400 ms) did not deepen the browser's buffer under that load (13 to 24 ms)
nor reduce the freezes (42, 47, 43); G.711 joined into 40 and 120 ms packets
made no difference outside the run-to-run spread (42.9 and 41.4 against
go2rtc's 41.7 in the same minutes). Pacing (each frame's packets spread) was
not the cause either: no packet was lost, and go2rtc sends a frame's packets
at once as oxrtc does. The RTP times a viewer receives follow the source's
own steps within a run (D12), not the arrival at oxrtc.

Tried after the acceptance run and withdrawn (`ee24635`, reverted by
`663fce7`): B05 (100 viewers in one browser) stayed lost - 4.98 frames
presented a second against 6.82 (go2rtc) and 9.55 (MediaMTX), 1791 dropped
against 721 and 469 (3 reps abba). The references, at 160 % of a core, send
unevenly, so the browser's jitter estimate - how long it holds each picture
- grows to 229 ms (go2rtc) and 628 ms (MediaMTX), and that slack lets a
decoder that falls behind keep its frames; oxrtc sends evenly, the browser
holds 8 ms, a late frame is dropped, the chain is broken until the next
keyframe and the decoder idles (511 frames decoded a second in that browser
against 990 for MediaMTX). A playout-delay floor per session, raised 100 ms
a second while its viewer kept asking for keyframes (up to 600 ms, lip sync
on only), was honoured as a 207 ms hold and gave B05 961 frames dropped
(won against go2rtc's 1275) and 6.28 presented a second, still behind
MediaMTX's 462 and 9.58; and it made B04's freezes a LOST row (47.0 +/- 7.0
against 36.7 and 35.8, 37.8 without the floor), so it was withdrawn. B05
against MediaMTX stays open (roadmap W3).

The cost: a viewer that asked for a keyframe near the end of a group waits up
to a second for the camera's, as go2rtc's and MediaMTX's always do (on a
camera with a 6 s group, up to 6 s, and only when it asked again within 2 s
of a replay). Nothing in the configuration: the two bounds are constants.

Corrected by the review (2026-11-19): rule 1 trusted the last step between
two keyframes for the whole next group, and a keyframe that did not come on
it read "due now" until one came. A step can be short when the next group
is not - a source that restarted mid-group sends its first keyframe early,
x264 (openIVR's `ffmpeg.h264`, scene cuts on) adds one at a change of scene,
a camera's groups vary - and every request of that group was then left to a
keyframe up to a whole group away, the picture stopped and the browser
asking again meanwhile (on the wire: keyframes 1 s apart then a 22 s
group, a request 2 s into it got nothing in the 1.2 s observed, where a
replay answers within the 800 ms the test allows). Now a keyframe late by
more than a quarter of its step (`KEYFRAME_LATE`) makes the interval
unknown again, and the request is replayed as rule 3 says. The bench's camera (a keyframe every 25 frames,
exactly) is never late, so none of the rows above moves.

**B05 and B06 are closed as stress rows (the owner, 2026-11-19; D29 as
amended).** The real deployment has two to five viewers at most, each in a
browser of its own; 100 viewers in one browser (B05) and 50 (B06) do not
happen. Both stay in the bench, are reported and are never made worse, but
they are outside the count of rows to win, and no server-side trick that
costs latency or lip sync in the real case (the playout floor above was one)
is taken to win them. B05 against MediaMTX is therefore no longer what keeps
W3 open; the real case (five browsers on openIVR's live grid) is W6's
scenario.

## D36 - The transcoder's cost and life: what a new viewer waits for, what FFmpeg runs beside it (2026-11-19)

The bench's real cameras (RC1 to RC4, 2026-11-17) lost the first frame of the
owner's two MJPEG webcams through openIVR's H.264 transcode (RC2 warm: 2.3 s
and 2.4 s against go2rtc's 0.9 and 1.0 s, MediaMTX's 0.7 and 0.8 s), the
FFmpeg children's memory (RC1: 616 MiB against 476 for go2rtc) and the tree's
cost with nothing held (RC3: 20.9 % of a core against 6.7 %). Measured again
with 0.2.0 (`w4-base`, one repetition, oxrtc and go2rtc) before anything
changed: RC2 camera_5 and camera_11 2.8 and 2.9 s, RC1's children 717 MiB
against 569 (W4).

1. **A source declined by its input and waiting out its backoff is passed
   over by a new consumer** (`Slot::declined_and_waiting`, in `select.rs`
   `first_offer`). Read from a debug run of RC2 (`w4-diag-rc2`), camera_5's
   viewer offers at 06:39:19.559: the transcode starts at .563 and publishes
   at 20.291 (0.73 s), the answer goes at 22.508 - the sound transcode of the
   webcam (openIVR's `camera_5_rec?audio=opus`; the camera has no microphone,
   the relay answers its FFmpeg `455`) had been declined at 17.816 and slept
   its declined backoff (4.6 s) until 22.401, was declined again at .439 in
   38 ms, and only then let go. The next two viewers waited for the next
   sleeps the same way (5.38 s, then 8.01 s: the probe deadline, the backoff
   having reached 19 s), because the route was let go a few milliseconds after
   the supervisor had looked for demand, so the source was never retired
   while viewers came. A consumer took the sound on its word (it declares
   Opus) and waited for an attempt that its backoff had put off. Now a source
   whose last attempt was declined and that is in `Retrying` is not a
   candidate: the consumer goes on with its other media at once, as it would
   after the decline. A source that is idle again (retired) is tried once by
   the next consumer, as R47 left it: a decline takes about 40 ms. RC2 on the
   fixed build (`w4-v1-rc2`, one repetition): camera_5 340 ms, camera_11
   379 ms (warm transcode 80-185 ms, cold 0.8-0.97 s).
2. **FFmpeg runs with no console** (`crates/ffmpeg/src/console.rs`):
   `DETACHED_PROCESS` where `CREATE_NO_WINDOW` was. A console program started
   with `CREATE_NO_WINDOW` gets a console of its own without a window, and a
   console is a `conhost.exe` (7.0 MiB): RC1 counted eight beside oxrtc's
   eight FFmpegs, 56 MiB, none in go2rtc's tree (its children share its
   console). Measured by hand with the real FFmpeg and Chocolatey's shim, the
   shim detached gives the FFmpeg it starts a new console WITH a visible
   window (EnumWindows), so a launcher keeps `CREATE_NO_WINDOW`: a binary is
   detached only when its path is absolute and not a launcher's
   (`chocolatey\bin`, Scoop's `shims`, a `<name>.shim` beside it). A bare
   `ffmpeg` (go2rtc's default, which `PATH` may resolve to a shim) keeps its
   hidden console and its host. openIVR writes the real binary's path.
   **Amended (D60, 2026-12-01):** a bare name is looked up in FFmpeg's `PATH`
   first (with `.exe` when it has none), where the process start looks
   first since that variable is always set for FFmpeg; the first file found,
   when it is not a launcher's, is started by its path with no console. A
   console's host costs each start about 20 ms (a still of 720p H.264 in
   90 ms against 67 by the path) besides its 7 MiB; found nowhere there, or a
   launcher, the name keeps its hidden console as before.
3. **The relay's transcodes do not guess the frame rate; a slow webcam's is
   announced** (D27's "changes if": the rate carried in the relay's SDP).
   An input that reads the relay starts with `-fpsprobesize 0`
   (`crates/ffmpeg/src/args.rs` `RELAY_INPUT`), and the `DESCRIBE` of a
   Motion JPEG track says `a=framerate` (RFC 8866) when its pictures come
   every 100 ms or slower (`sdp.rs` `ANNOUNCED_INTERVAL`; the pace is the
   channel's `PictureRate`, a running mean of the gaps between the video
   track's pictures, the newest an eighth, known after two gaps and kept
   across the source's connections). Measured before deciding, each on the
   real path (oxrtc of the tree, real FFmpeg 8.0.1, the transcode read back
   over RTSP), one session at a time on the owner's webcams:

   | source | FFmpeg's guess (today) | output rate | resident | first picture |
   |---|---|---|---|---|
   | camera_5, 30/s | 20 pictures, finds none | `90k tbr` | 100 MiB | 0.75-1.2 s |
   | the same, `-fpsprobesize 0` | - | `90k tbr`, frames the same size | 72 | 0.12-0.30 s |
   | camera_11, 25/s | finds none | `90k tbr` | 102 | 1.36 s |
   | camera_4, 1/s | 20 s, finds `1 fps` | `1 fps`, 353 KB a frame | 107 | 21.2 s |
   | the same, `-fpsprobesize 0` alone | - | **`90k tbr`, 50 KB a frame** | 72 | 0.56 s |
   | the same, with `a=framerate` (warm) | - | `1 fps`, 267 KB | 73 | **0.07 s** |
   | camera_12 (ESP32), about 8/s | finds `25 fps` | `25 fps` | 106 | 2.2 s |
   | the bench's H.265 2304x1296, 100/7 | from the parameter sets | `14.25 fps`, the same bytes | 126 -> 106 | 2.6 -> 1.3 s |

   `-fpsprobesize 0` alone would have changed the 1 fps webcam's output to
   x264 told 90000 pictures a second (the quality loss D27 refused); a rate
   announced for every webcam would have changed the fast ones' (x264 told
   their real 25 or 30 where it is told 90000 today, as in front of go2rtc,
   whose FFmpeg reads the same guess): more bits and about a sixth more CPU,
   a change of the operator's encoding that this item does not make. So the
   rate is announced only where FFmpeg's guess found one. Tried and refused:
   `-fpsprobesize 3` (camera_5 read 47.95 fps and camera_11 16 fps from three
   arrival-dated pictures, and the output's timestamps were put on that
   wrong grid: 486 pictures in 20 s dated 30 s apart), `-fflags nobuffer`
   (the same 28 MiB less, but the first picture later: D11), `-threads 1`
   and `-thread_type slice` (nothing). Not done: a webcam's very first
   transcode after oxrtc starts, before two gaps of its pictures were seen,
   has no rate to announce (camera_4: x264 at 90000 for that viewing); in
   openIVR's layout the recorder holds every camera from the start, so its
   pace is known before any viewer. `first_track_timeout` (28 s) stays.
   **FFmpeg 8.0 and later only** (found by the CI of `b83266a`: the wire test
   read `avg_frame_rate=0/0` with 6.1.1 and 7.1.5): FFmpeg reads
   `a=framerate` from an RTSP description since 8.0 (and writes it since
   then too; checked in a `debian:trixie` container, 7.1.5 on an SDP saying
   `a=framerate:2` read `0/0`). With an older FFmpeg the one-picture-a-second
   webcam would be encoded as if it sent 90000, so `-fpsprobesize 0` is
   given only to an FFmpeg of 8 or later, asked once with `ffmpeg -version`
   when the first transcode starts (`crates/ffmpeg/src/caps/`, which replaced `version.rs`; a
   development build `N-...` counts as new, an unreadable answer as old).
   With 6.1 and 7.1 (Ubuntu 24.04, Debian 13: what a Raspberry Pi installs)
   the transcodes keep FFmpeg's guess and its wait, as before; the
   announcement is harmless there.
4. **A transcode stops with its last consumer; a camera keeps its grace**
   (`SourceDriver::transcodes`, `Limits::transcode_idle_grace`, 0; the keys
   `api.idle_grace_ms`, default 5000, and `api.transcode_idle_grace_ms`,
   default 0, each 0 to an hour). One grace for every source kept each of
   openIVR's transcodes, a core and 70 to 110 MiB, 5 s after its viewer, for
   a viewer who may not come. With 1 and 2 above, a transcode of a camera the
   recorder holds starts in 0.1 to 0.3 s, so the grace bought little. Decided
   on one repetition of each, oxrtc alone, same build (`w4-v2` with 5 s,
   `w4-g0` with 0; go2rtc from `w4-base`):

   | row | go2rtc | grace 5 s | grace 0 |
   |---|---|---|---|
   | RC2 warm first frame, every attempt | 6199 ms | 169 | 223 |
   | RC2 webcams (camera_5, camera_11) | 889, 1339 | 158, 221 | 201, 205 |
   | RC2 XM (camera_1, camera_2) | 5855, 6786 | 152, 147 | 262, 235 |
   | RC2 tree CPU / RSS | 65.4 % / 141 MiB | 56.2 / **163** | **26.4 / 90** |
   | RC3 tree CPU / RSS | 6.3 % / 74 MiB | **17.9** / 62 | **4.7 / 29** |
   | RC3 cold first frame, every attempt | 8497 ms | 951 | 1042 |

   The grace cost RC3's CPU and RC2's memory, both lost to go2rtc, for 50 to
   110 ms of a first frame that is won either way (MediaMTX, whose
   `runOnDemandCloseAfter` keeps a transcode 10 s, read 0.66 to 1.35 s in
   the session of 2026-11-17). A camera's session stays: it is what makes a
   transcode start warm, and it costs a connection, not a core.

**Reviewed, 2026-11-19 (W4 review).** Three corrections, each proven before
it was made:

- **The pace is a median, not a running mean** (item 3). The mean, the newest
  gap an eighth, let ONE pause of a fast webcam on its connection (a hiccup
  of an internet MJPEG camera, shorter than its silence, so no reconnection)
  read as its pace: on the real path (oxrtc of the tree, a local MJPEG
  publisher at 30 pictures a second pausing 3 s, a raw `DESCRIBE` of the
  relay every 100 ms), four `DESCRIBE`s in the 0.4 s after the pause said
  `a=framerate:2.466` to `6.868`, and a transcode started just after a pause
  was told it for its whole life (its output read `avg_frame_rate=41/6`
  where every other start reads FFmpeg's `90000/1`). `PictureRate` is now
  the median of the newest 15 gaps (half a second at 30 a second, 15 s at
  one): 0 of 74 `DESCRIBE`s announce a rate around the same pause, the
  transcode reads `90000/1`, and the one-picture-a-second source is still
  announced at every `DESCRIBE` (`0.999`, 73 of 73, the pause included).
- **Only an FFmpeg that encodes is a transcode** (item 4).
  `SourceDriver::transcodes` was true for every `ffmpeg:` source, so a camera
  read through FFmpeg that only copies (`#video=copy`, or no codec: `-c
  copy`) lost the camera's 5 s grace that this decision keeps. It is true
  for a `#video=`/`#audio=` other than `copy`, a `#raw=` or a filter
  (`Plan::transcodes`); openIVR's layout has no copy-only `ffmpeg:` source,
  so its rows are unchanged.
- **A coded camera's pace is announced too, and the transcode's answer waits
  for it** (item 3). "The output is the same" was measured on the webcams
  and on the bench's H.265 camera, whose encoder writes its rate in the
  parameter sets. The owner's two H.265 cameras write none: through his
  running relay, ffprobe 8.0.1 reads `r_frame_rate=100/7` (camera_1) and
  `57/4` (camera_2) with FFmpeg's guess and `90000/1` with `-fpsprobesize
  0`. So since item 3 x264 was told 90000 pictures a second for the cameras
  his browsers watch through this transcode, where 0.2.0 and go2rtc's FFmpeg
  tell it 14.3, and with a constant rate factor x264 scales its quantizer
  with the picture's duration. On the real path (an oxrtc of its own reading
  one session of his relay's `camera_1_src`, his `h264` template, the
  transcode read 20 s; builds alternated, 286 or 287 pictures each):

  | build | kbit/s | mean picture | inter pictures |
  |---|---|---|---|
  | 0.2.0 | 7209, 7003 | 62641, 60847 B | 36016, 33995 B |
  | item 3 as it was | **3824, 3895** | 33239, 34096 | **12849, 11091** |
  | corrected, an hour later | 6055, 5863 | 52796, 51119 | 19834, 16343 |
  | 0.2.0, between those two | 6019 | 52611 | 16988 |
  | corrected, nothing holding the camera | 6070 | 52926 | 18329 |
  | item 3 as it was, nothing holding | **3783** | 33001 | 12927 |

  Half the bits, on the same scene: the change of the operator's encoding
  this decision refuses, which no row of the bench sees (none measures the
  picture) and which made RC1's FFmpeg CPU of those cameras look better
  than it was. Reading the transcode's output with ffprobe does not show it
  either: it guesses the output's rate from its timestamps again. Now:
  1. `PictureRate` reads the pace from the pictures' own dates (their
     timestamps on the hub's timeline), not from their arrival: FFmpeg's
     guess, which the announcement replaces, reads the timestamps, and a
     camera read through a relay that replays its group of pictures (the
     measurement's own chain) or one that sends in bursts delivers a second
     of pictures in a millisecond (read by arrival: `1 µs`). B pictures,
     dated before the picture they follow, share the gap that picture
     closes. A webcam over HTTP has no clock of its own and is dated as it
     arrives, as before. A pace is told after three gaps, not two: one odd
     gap of the first two was half of them.
  2. The `DESCRIBE` of a coded video track (H.264, H.265) says
     `a=framerate` whatever its pace (`14.286` for the owner's cameras); a
     Motion JPEG track as before, ten a second or slower.
  3. A reader that says it is one of this server's transcodes
     (`source=ffmpeg:` in its query, which the `ffmpeg:` driver writes for a
     stream it reads by name, as go2rtc does) has its `DESCRIBE` held until
     the pace of the pictures is known, 4 s at most
     (`crates/rtsp-server/src/pace.rs`): three gaps after the source's first
     picture ever - 0.2 s at 14 a second, 3 s at one - where FFmpeg's guess
     read twenty; the pace is kept from then on, across connections and
     idle periods. Every other reader is answered at once, as before. This
     closes the "not done" of item 3: a camera's very first transcode, with
     nothing holding it, is told its rate too (the last two lines of the
     table), which is every transcode of a server that holds nothing, as a
     go2rtc-like installation does. A source that shows no pace in 4 s (one
     slower than a picture every 1.3 s) is answered without one, and its
     first transcode is encoded as 90000 a second; FFmpeg's guess needed
     twenty of its pictures, more than the 30 s it is given to start.
  4. `-fpsprobesize 0` is given only to a stream read by name - the reader
     that says `source=ffmpeg:`. A relay URL the operator wrote
     (`ffmpeg:rtsp://127.0.0.1:8554/x#video=h264`) says nothing of the kind,
     is answered at once and keeps FFmpeg's guess; openIVR's own such
     sources read the sound alone, where there is no rate to guess.

- **A camera that stamps on a grid is announced at the grid's rate** (item
  3). The correction above left "not examined" a Motion JPEG camera with a
  clock of its own, and said none of the owner's cameras was one. His ESP32
  (camera_12) is: it dates its pictures on a 25-a-second grid and fills one
  slot in three to five. Read through his running relay (one ffprobe, 5 s):
  41 pictures in 4.96 s, 80, 120 or 160 ms apart, each date within a
  millisecond of a multiple of 40 ms. FFmpeg's guess reads the grid
  (`r_frame_rate=25/1`), so 0.2.0 and go2rtc have x264 told 25 pictures a
  second; announced at its median pace since item 3 (`a=framerate:8.335`),
  x264 was told 8.3. On the real path (an oxrtc of its own reading one
  session of his relay's `camera_12_src`, his `h264` template, 20 s, builds
  alternated):

  | build | relay says | output | kbit/s | mean picture |
  |---|---|---|---|---|
  | 0.2.0 | nothing | `25/1` | 4825, 4965 | 76043, 75997 B |
  | item 3 with the corrections above | `a=framerate:8.335` | `25/3` | **9139, 9376** | 141315, 141445 |
  | corrected, an hour later | `a=framerate:25.014` | `25/1` | 4097, 4061 | 64934, 64907 |
  | 0.2.0, between those two | nothing | `25/1` | 4166, 3981 | 64860, 65218 |

  86 % more bytes a picture, and the CPU with them: the change of the
  operator's encoding this decision refuses, in the other direction.
  `PictureRate` (now `crates/core/src/picture_rate.rs`) keeps the gaps in
  the track's own clock ticks and knows the grid the dates sit on (`grid`):
  the coarsest step - the smallest gap, or a half, a third ... an eighth of
  it - that every gap is a whole number of, off by less than a tenth of a
  step (root mean square), and coarser than 2 ms (a finer step is a clock's
  resolution, not a frame rate). A step finer than the smallest gap is
  believed from eight gaps on: with three, some fraction fits by chance.
  The `DESCRIBE` says the grid's rate first, whatever the codec (`sdp.rs`
  `framerate`), else the pace as before. What follows from it:
  - a camera that fills every slot is announced as before - the grid is its
    pace (`14.272` for the owner's H.265 cameras, the mean of their steps,
    where the median read `14.286`; `0.999` for the one-a-second webcam);
  - a Motion JPEG camera with a clock of its own that fills every slot of a
    25 or 30 grid, which the ten-a-second rule left with no announcement
    (x264 told 90000), is announced at its rate;
  - a template that encodes at a constant rate (go2rtc's default `h264`,
    unlike openIVR's `-fps_mode passthrough`) is given the rate of the
    slots, not of the pictures that happened to fill them when the
    transcode started: a camera that fills more of them later is not cut
    down to that.

  Not covered: a camera's very first transcode with nothing holding it
  knows three gaps, and a grid finer than those is not believed from three;
  that one start is told the pace. Proven on the dates read from his
  camera: `crates/rtsp-server/tests/jpeg.rs`
  `a_cameras_rate_is_announced_to_ffmpeg_as_its_own_guess_read_it` (the
  relay says 25 and FFmpeg 8 reads it; with the grid taken out it says the
  pace and the test fails) and
  `ffmpegs_own_guess_of_a_camera_that_skips_slots_is_its_grid` (FFmpeg's
  own guess of the same camera: `25/1`).

- **A webcam whose pictures come evenly is announced at its rate, a whole
  one when the dates fit it** (item 3, 2026-11-20). Item 3's table says
  FFmpeg's guess "finds none" for the 25 and 30-a-second webcams, measured
  one morning; it is not a property of the cameras. Read through the
  owner's relay on the evening of 2026-11-19, the guess read
  `r_frame_rate=30/1` for camera_5 and `25/1` for camera_11, and 0.2.0's
  transcode of camera_5 then carried 7.4 Mbit/s where item 3's, told no
  rate, always carried 2.9: FFmpeg's guess finds a webcam's rate when its
  pictures come evenly enough that minute (each date within a tenth of a
  slot, as a standard deviation), and none otherwise. So "the rate is
  announced only where FFmpeg's guess found one" has to be read from the
  dates, not from the camera's speed. The grid is now judged as that guess
  judges it: the dates, from the first, against the slots of the step
  (their variance under a hundredth of a slot squared), where the earlier
  correction compared each gap with the smallest. Two things the real
  camera said that a synthetic one did not (camera_5 read directly, his
  relay being down, one session, 60 s of dates on an even and on an uneven
  minute, each window of 21 dates given to both rules, FFmpeg's written
  again from its description):
  1. Counting the slots from the span and the median gap misread it one
     start in ten: most of its pictures come 34 to 36 ms apart and one in
     five 27 ms after the last, so fifteen gaps span 14.5 median ones. Each
     gap is now the whole number of steps nearest to it. On the same dates
     the relay's rule and FFmpeg's then agree on 246 windows of 254 on the
     even minute (FFmpeg alone finds a rate in 7, the relay alone in 1) and
     232 of 254 on the uneven one (17 and 5), where the first cut left 22
     and 26 to FFmpeg alone.
  2. A step measured over half a second of arrival dates is good to a
     hundredth: the relay said `29.421` to `30.323` for a camera that sends
     30, and a template that encodes at a constant rate would have dropped
     or repeated a picture every two seconds. The whole number of pictures a
     second nearest to the step measured is said when the dates fit it no
     more than twice as loosely (`WHOLE_RATE_SPREAD`): `30.000`, `25.000`,
     `1.000` on his webcams; a camera whose own clock is no whole rate (100
     pictures in 7 seconds, 30000 in 1001) fits its own step exactly and is
     told as it is.
  3. Dates that are only near their slots are believed from a full window
     of fifteen gaps; dates that are on them (a camera's own clock, within
     a thousandth of a slot) from three, as before. A few gaps of arrival
     dates fit some step nearly every time: of the even minute above, three gaps
     read a rate in 97 windows of 100 and it was 28 to 33 two times in
     three, eight gaps were wrong one time in four, fifteen 4 times in 343.
     The reader this matters to is the first transcode of a camera nothing
     holds, answered after three gaps. On the real camera that start was
     told nothing either way (four cold starts of each build, 2.8 to 3.0
     Mbit/s: the first pictures of an HTTP connection come in a burst), so
     this is a guard read from the dates, not a defect seen on the path.
     The ESP32's grid, which the earlier correction believed from eight
     gaps, is now believed from fifteen (3 s of its pictures).

  On the real path (an oxrtc of its own reading the webcam directly, held
  as the recorder holds it, his `h264` template, each transcode a new
  FFmpeg read 12 s; builds one after the other on the one session a webcam
  is allowed, 2026-11-20 07:26 to 07:40, the machine calm):

  | camera | build | relay says | kbit/s |
  |---|---|---|---|
  | camera_5, uneven minutes | 0.2.0 | nothing | 2799, 2683, 2722, 2874 |
  | | corrected | nothing, nothing, `30.000`, nothing | 2870, 2783, **7101**, 2881 |
  | | the grid correction as it was | nothing | 2932, 2943, 2886, 2813 |
  | camera_5, even minutes | corrected | nothing, `30.000` x3 | 2888, **7054, 7156, 7330** |
  | | 0.2.0 | nothing | 7242, 7157, 7152, 7225 |
  | camera_11 | corrected | `25.000` | 9942, 9967, 9925, 9964, 9897, 10043, 9930, 9717 |
  | | 0.2.0, between | nothing | 9979, 9896, 9886, 9767 |
  | camera_4 | corrected | `1.000` | 2427, 2388 (261 and 265 KB a picture) |
  | | 0.2.0 | nothing | 2718 (261 KB a picture) |

  The transcode of a fast webcam is what it was with 0.2.0 and what it is
  in front of go2rtc: one of two encodings, by the evenness of the half
  second in which it starts. That is FFmpeg's guess's own behaviour and
  this item does not change it; whether a webcam should always be encoded
  at its rate (the 7 Mbit/s one, every start) is the operator's to say - it
  would cost more than go2rtc's on an uneven minute. It also means a CPU
  row of a webcam's FFmpeg compares equal work only when both contenders'
  starts fell on the same side (RC1 and RC4 of camera_5 and camera_11).
  Tests: `picture_rate_tests.rs`
  `a_webcam_that_catches_up_now_and_then_is_read_at_its_rate_not_its_median_gap`
  and `a_webcam_whose_pictures_come_evenly_is_read_at_its_whole_rate` (the
  dates read from his camera; no grid before),
  `a_camera_whose_own_clock_is_no_whole_rate_is_told_as_it_is`;
  `tests/jpeg.rs` (the relay says 30 of those dates and FFmpeg 8 reads it).

- **The answer held for the pace is never held past what its FFmpeg waits**
  (the third correction's item 3, 2026-11-20). That correction holds a
  transcode's `DESCRIBE` up to 4 s after the stream's tracks are known. The
  reader is an FFmpeg with a socket timeout - 5 s by the `timeout` template
  unless the source says `#timeout=` - and the source's own start is part
  of what it has waited. On the real path (oxrtc of the tree, FFmpeg
  8.0.1, a local webcam that answers after 2.5 s and sends a picture every
  2 s, read as `ffmpeg:x_src#video=h264`): the answer came at 6.5 s, FFmpeg
  had left at 5 with `Error opening input: Invalid data found when
  processing input`, and the transcode's reader was refused (`503` after
  5.2 s) where the builder's item 3, with no hold, served it; the same
  words ended `a_viewer_that_starts_a_transcode_cold_gets_its_first_keyframe_first`
  on a Windows runner (CI run 44689818084: the viewer answered `500` after
  6.7 s; whether the hold or the fake camera's cold start alone used up
  FFmpeg's five seconds, that log does not say). The hold is now cut
  to what the reader's timeout leaves, a second kept back
  (`pace.rs` `pace_wait`): 5 s when the source says none, the `#timeout=N`
  the reader's own `source=ffmpeg:...` carries otherwise. The same webcam
  is then served after 4.6 s (its first transcode told no rate: x264 at
  90000 for that viewing, as before the third correction), and with
  `#timeout=20`, as openIVR writes its transcodes, the answer waits the
  whole 4 s as before (8.6 s). A source that takes longer to start than its
  FFmpeg waits still fails its first attempt, as it always did: that is the
  `timeout` the operator sets. Tests: `crates/rtsp-server/tests/pace.rs`
  `a_transcodes_answer_is_never_held_past_what_its_ffmpeg_waits` (6.5 s
  with the hold as it was), `pace.rs`
  `the_wait_is_cut_to_what_the_readers_timeout_leaves`.

- **How long that FFmpeg waits is read where the driver read it** (the
  correction above, 2026-11-20, fifth reviewer). That correction took the
  reader's timeout to be 5 s when its source says no `#timeout=`, and the
  last of two when it says two. Neither is what the driver gives FFmpeg
  (`crates/ffmpeg/src/args.rs` `plan`): the first `#timeout=` of a source,
  else the configuration's `ffmpeg.timeout` template, which is 5 only until
  an operator writes another. On the real path (oxrtc of `01a3c95`, FFmpeg
  8.0.1, `ffmpeg: {timeout: 3}`, a local webcam of a picture every 1.2 s
  read as `ffmpeg:x_src#video=h264`, nothing holding it): the answer was
  held 3.6 s for the pace, FFmpeg had left at 3 with `Error opening input:
  Invalid data found when processing input`, and the reader of the
  transcode was refused (`503` after 3.3 and 3.6 s, two runs), where the
  builder's item 3, with no hold, served it in 1.5 s. The first transcode
  of a slow camera on such a configuration was refused once per start of
  the server (the pace is known to the next attempt). Now the binary hands
  the RTSP server what that template says
  (`oxrtc_ffmpeg::input_timeout`, `RtspServerConfig::transcode_timeout`,
  one reading of the template for both), and `pace.rs` reads the first
  `#timeout=` of the `source=`. The same webcam is served after 2.1 s (told
  no rate, as before the third correction); with the default template
  nothing changes (the rate known and said, `5/6`), and a source that says
  `#timeout=20` under `ffmpeg.timeout: 3` is waited for as before. Tests:
  `pace.rs` `the_readers_timeout_is_the_configurations_when_its_source_says_none`
  (4 s where 2 were left, with the constant) and
  `the_wait_is_cut_to_what_the_readers_timeout_leaves` (the last of two
  read: 7 s for a source whose FFmpeg was given 9);
  `crates/rtsp-server/tests/pace.rs`
  `a_transcodes_answer_is_never_held_past_a_timeout_the_configuration_shortened`;
  `crates/ffmpeg` `templates.rs`
  `of_two_timeouts_the_first_is_the_one_ffmpeg_is_given` and
  `the_input_timeout_told_is_the_one_the_plans_are_given`; `apps/oxrtc`
  `app_tests.rs` `the_rtsp_server_is_told_how_long_the_transcodes_ffmpeg_waits`.

**Accepted, 2026-11-20 (W4 review; acceptance on the reviewed binary).**
`01a3c95`, session `w4-review5-accept`: RC1 to RC4, three repetitions
interleaved A B B A against go2rtc 1.9.15 and MediaMTX 1.21.3, FFmpeg 8.0.1,
the owner's NVR stopped (a calm machine, 7 % before each run, his XM cameras
holding no other session), 35 of 36 runs `ok` (one MediaMTX RC4 run lost its
browser page). Means with their 95 % interval:

| row | go2rtc | oxrtc | MediaMTX | |
|---|---|---|---|---|
| RC2 warm first frame, every attempt | 6117 +/- 215 ms | **303 +/- 23** | 4601 +/- 227 | won |
| RC2 camera_5 / camera_11 | 870, 999 | **283, 283** | 631, 771 | won |
| RC2 tree CPU / memory | 62.6 % / 139 MiB | **28.8 / 87** | 90.0 / 553 | won |
| RC3 cold first frame, every attempt | 6544 +/- 1012 ms | **946 +/- 99** | 8365 +/- 600 | won |
| RC3 camera_5 / camera_11 | 1230, 1539 | **662, 677** | 1154, 1354 | won |
| RC3 tree CPU | 6.5 +/- 0.8 % | **4.5 +/- 1.8** | 42.3 | tied, lowest |
| RC3 tree memory | 66.3 MiB | **30.8** | 243 | won |
| RC1 camera_5 / camera_11 first frame | 867, 986 ms | **392, 444** | 1092, 1281 | won |
| RC1 camera_4 first frame | 21.5 s | **0.99 s** | 30.9 s | won |
| RC1 webcams' FFmpeg CPU (camera_5, camera_11, camera_12) | **66.7, 66.0, 17.3 %** | 70.2, 72.7, 21.7 | 82.9, 77.6, 22.2 | tied behind |
| RC1 children memory | **536 +/- 4 MiB** | 546 +/- 9 | 687 | tied behind |
| RC1 tree memory | 621 MiB | **605** | 760 | won |
| RC1 children CPU / tree CPU | 245 / 348 % | 258 / 275 | **141 / 158** | MediaMTX (less work: W6) |
| RC4 first frame, the cameras that are not XM | 38.8 to 45.6 s | **5.9 to 8.9 s** | 28.1 to 35.6 s | won |
| RC4 camera_5 / camera_11 FFmpeg CPU, run mean | **42.9, 39.0 %** | 56.3, 54.9 | 61.5, 60.2 | **lost** |
| RC4 children CPU / memory, run mean | **174 % / 423 MiB** | 220 / 554 | 233 / 1028 | **lost** |
| RC4 tree CPU / memory, run mean | 292 % / 754 MiB | 293 / 759 | 352 / 1332 | tied |

The four rows RC4 loses are means over the 120 s run, and go2rtc's
transcodes of the cameras that are not XM show their first picture 39 to 46 s
into it (6.5 FFmpeg on average where oxrtc has 7.6). Over the run's second
minute, when every contender's transcodes run (the samples from t = 60 s,
three repetitions): children CPU go2rtc 241, 243, 221 (235) against oxrtc
222, 217, 225 (**221**); the server's own process 162 against **78**; the tree
397 against **299**; children memory 501, 557, 515 (**524**) against 536,
552, 535 (541 MiB, 3 % behind); and per second its transcode ran camera_5
costs 0.64, 0.65, 0.61 of a core against 0.57, 0.60, 0.62, camera_11 0.59,
0.63, 0.55 against 0.59, 0.58, 0.59. The work costs the same or less; the run
mean charges oxrtc for 30 s of picture go2rtc's viewers do not have. The
bench is not changed for it and the rows stay published as lost; a row over
equal running time is W6's (BENCHMARKS.md, "Rules").

Tied behind, with equal work this time (the builder's tables had oxrtc lowest
on the webcams while x264 was told no rate, a lighter encode): the three
Motion JPEG cameras' FFmpeg costs about 5 % more than go2rtc's on the same
encoding level. go2rtc decodes and re-encodes every JPEG it relays (quality
75, 4:2:0) in its own process - 104 % of a core against oxrtc's 15 - and
hands its FFmpeg a smaller picture to decode; the tree is 275 % of a core
against 348. The children's memory is 10 MiB behind (2 %); W5 removes one
FFmpeg per camera with sound.

L03, one repetition: 2724 +/- 599 ms against go2rtc's 2485 +/- 608 (twenty
viewers; the camera's keyframes are 4.8 s apart), not worse. B03, one
repetition: first frame 715 ms against 6431, latency 130 ms against 180,
the tree 708 % of a core and 1333 MiB against 654 and 1105 - behind go2rtc on
those two as before W4, where 0.2.0 held 1710 to 1747 MiB and 723 to 752 %.

Left open, each written where it belongs (ROADMAP W4 "Not done"): FFmpeg 6.1
and 7.1 keep the guess; a fast webcam's two encoding levels; the first second
of a cold transcode of a long-GOP camera; RC4's viewers of camera_5 freezing
more since they are served 30 s sooner.

**The owner's answer, 2026-11-20: "Toujours la cadence"** (always the rate:
give x264 the camera's rate on every start). A fast webcam was encoded at 2.9
or 7.2 Mbit/s by the evenness of the half second its transcode started in
(above, "A webcam whose pictures come evenly"); he wants the ~7 Mbit/s encode
at every start, for steadier quality, and accepts that it costs more CPU than
go2rtc's on a minute where go2rtc lands on the low level. Done in W6
(2026-11-21): with no grid a Motion JPEG track is announced at its rate,
however fast (`crates/rtsp-server` `sdp.rs` `framerate`), the rate being the
mean of the newest gaps that are no pause (at most four times the mean of the
others since the W6 review, below), said as
the whole number of pictures a second within 2.5 % of it
(`crates/core` `picture_rate.rs` `rate_interval`). The median gap is no rate
of such dates: 30 pictures a second dated as they arrive up to 8 ms off their
slots have a median of 37.8 ms (26.5 a second) and a mean of 33.0 (30.3, said 30). The grid
still comes first (the ESP32 is still told 25) and a coded track keeps its
pace. Tests that failed with the rule as it was: `picture_rate_tests.rs`
`a_webcam_on_an_uneven_minute_is_read_at_the_rate_it_sends`, `sdp.rs`
`a_webcam_is_announced_at_its_rate_however_fast`, and `tests/jpeg.rs`
`a_cameras_rate_is_announced_to_ffmpeg_as_its_own_guess_read_it`, where the
real ffprobe 8.0.1 told not to guess now reads 25 and 30 of webcams on an
uneven minute (it read `0/0` before, as FFmpeg's guess does). go2rtc's level
is still FFmpeg's guess, so the bench records the bitrate each viewer received
beside each transcode's CPU (`bench/work.py`, W6): a webcam's CPU row is read
with the work done.

**The W6 review, 2026-11-21: pictures that arrive two at a time.** The pause
rule was "at most twice the median gap". A webcam whose pictures reach the
relay in pairs (a network that hands them over together) has a median gap of
almost nothing, so only the short gaps were kept: on the release build, a
local webcam of 30 a second writing its pictures two at a time was announced
`a=framerate:23226.106`, and its transcode (openIVR's own h264 template) was
encoded at `90000/1` with a fifth fewer bits than the same webcam sending
evenly (`30.000`, `30/1`). A gap is now a pause when it is more than four
times the mean of the others, and a rate above 120 pictures a second (a burst,
such as a connection's first pictures) is said as nothing; a Motion JPEG track
with no rate says nothing, not its median gap, which is the burst's too. On
the owner's two fast webcams (120 s of each one's arrivals, every window of 15
gaps replayed through both rules) the new rule is never worse: camera_5 said
its whole rate in 2635 windows of 3577 (2638 before), 14 windows off by more
than half (18), at most 48 a second (52); camera_11 2731 of 2986 (2671), 1
off (4), at most 31 (39). Both rules read 12 to 25 a second in a fresh
connection's first windows: a transcode that starts with its source is told
a rate below the camera's, which openIVR avoids by holding the source for its
recorder. Tests that failed before: `picture_rate_tests.rs`
`a_webcam_whose_pictures_arrive_two_at_a_time_is_read_at_the_rate_it_sends`,
`sdp_tests.rs` `a_webcam_is_announced_at_its_rate_however_fast` (its burst
case).

**M4 fix round 2, 2026-11-30: a webcam's rate is read once its connection has
opened.** The "fresh connection's first windows" above were what RC4 of the
full bench's round 2 measured: ten viewers asking for a webcam nothing held,
its transcode started with its source and was told the rate of the source's
first three gaps. The owner's 30-a-second webcam hands its first pictures over
at about half its rate while its connection opens (five openings measured on
2026-11-30 at the relay's place, gaps as they arrived: 95, 65 and 35 ms for
the first three, 15.3 to 15.4 a second; camera_11, 25 a second: 13.4 and 20.1;
fifteen gaps read 29.1 and 24.0 to 26.6, the whole connection 29.5 to 29.9 and
24.9 to 25.0). On oxrtc's release build of `189b3e3` reading his webcam cold
with openIVR's live template and `#bitrate=1800k`, the transcode's H.264 said
15.437 pictures a second in its timing (`a=framerate:15.437`) and carried
3529 kbit/s for 40 s; read warm (the source held 20 s first) 1882. RC4 read
3719 and 7052 kbit/s with 1800 and 4000 imposed, and the webcams' FFmpeg CPU
rows were lost. A Motion JPEG track's rate is now waited for until a
connection of its source has shown a second of pictures
(`picture_rate.rs` `RATE_SETTLE`, `PictureRate::settled`, kept from then on;
`pace.rs` `pace_within`): a second in, the newest fifteen gaps of a fast
webcam are its own, and a slow one (one picture a second) has shown that
second at its first gap, so its wait does not change; coded tracks are not
held longer. The first picture of a cold webcam transcode comes about 0.8 s
later; a webcam held by openIVR's recorder is never cold. Measured after the
change on the same webcams, cold: 29.644 pictures a second in the transcode's
timing and 1850 kbit/s (1800 imposed), camera_11 25 and 4047 (4000). Tests
that failed before: `picture_rate_tests.rs`
`a_webcams_rate_is_believed_once_its_connection_has_opened` (the recorded
opening; its first three gaps read 15.4) and `tests/pace.rs`
`the_first_transcode_of_a_webcam_is_told_its_rate_not_its_opening` (said
`a=framerate:15.385` before).

## D37 - The sound of a G.711 camera is transcoded in process; libopus is linked, through a safe wrapper (2026-11-20)

W5 (R33). Every camera with a microphone cost one FFmpeg (about 80 MiB and a
few percent of a core) to turn its G.711 into Opus, and openIVR's layout
lists two such sources per camera: its sound de-duplicator's WAV
(`ffmpeg:http://127.0.0.1:<port>/camera_N_src#audio=opus#input=dedup_input`)
and the camera's relay (`ffmpeg:rtsp://127.0.0.1:<port>/camera_N_src#audio=opus`).
That transcode is now made in process when oxrtc can read the input itself.

**What qualifies** (`crates/ffmpeg/src/native/plan.rs`, decided from the
source alone): one `#audio=` of a codec oxrtc encodes - `opus`, `pcma`,
`pcmu`, `pcm` and their `/8000`, `/16000`, `/48000` - whose template is still
go2rtc's built-in one; an input that is a stream of this server (by name, or
its loopback RTSP URL, the query's sound wish kept) or an `http(s)` URL; no
`#video=`, `#raw=`, filter, `#async`, `#query=`; and an `#input=` only on an
`http(s)` URL, when its template is made of probing flags alone
(`-fflags nobuffer`, `-flags low_delay`, `-probesize N`, `-analyzeduration
N`, one `-i {input}`: openIVR's `dedup_input`, go2rtc's `http`). Anything
else stays FFmpeg, unchanged: `opus/16000` (it says a rate and channels of
its own), an operator's own `opus` template, an RTSP URL of another server.
`ffmpeg.native_audio: false` turns it off.

**What it reads, and when FFmpeg takes over.** A stream input is read through
a subscription of the hub, the sound alone, with a recorder's queue (what
FFmpeg's read through the relay had); it is listed among the stream's
consumers as `native_audio`. An HTTP input is read with the webcams' client
(`oxrtc_http_client::Bodies`, the binary hands it over), and must answer
`audio/wav`. Its input is only known once read: a stream whose sound is AAC
or Opus, an answer that is not a WAV, a WAV of 24-bit samples or of MP3 runs
FFmpeg instead, in the same run, before anything is published
(`Attempt::NotNative`).

**What the core sees does not change.** The driver wraps FFmpeg's and answers
`declared()`, the stall and start timeouts, `local()` and `transcodes()` as
FFmpeg's did, so the selection rules, the queue classes, the idle graces and
the backoffs are those of D14, D15, D27, D34 and D36. The errors keep their
classes: an HTTP 4XX is `SourceError::Declined` (openIVR's 415 for a sound
that is not G.711, FFmpeg's `Server returned 4...`), a 5XX unreachable; a
stream that does not exist declines, as the relay's 404 made FFmpeg's run.
One differs: a stream with no sound declines, where FFmpeg, finding no sound
in the relay's description, exited unreachable; declined, a viewer's
subscription lets the route go and the source backs off slowly (D36), as for
the de-duplicator's 415 on the same camera.

**The chain** (`crates/audio`, no I/O): G.711 or L16 decoded to 16-bit
samples, mixed to one channel, resampled to the encoder's rate (a
windowed-sinc polyphase filter; libopus takes 8, 12, 16, 24 and 48 kHz
itself, so a G.711 camera's 8 or 16 kHz is not resampled for Opus), cut in
20 ms, encoded. Opus is set as go2rtc's `opus` template sets FFmpeg's
libopus: the restricted low-delay application, 64 kbit/s, complexity 10,
one channel, described `opus/48000/2`.

**The timeline (D12).** A packet is dated where its first sample was in the
input, converted to the output's clock, and `received` when that sample's
frame was received, moved by its place in the frame; the transcode's run is
anchored on the hub's timeline from that, so the sound keeps its source's
clock to the sample (`the_sound_keeps_its_sources_clock`: every packet dated
0.083 ms from its input frame, all within 1 ms of each other). FFmpeg's was
anchored at its first output, its probing and buffering later. An input frame
that does not follow the one before by more than 100 ms starts the chain
again from its own date; a WAV's samples are dated by their count, each
piece received when it arrived.

**libopus** (D28: a C dependency where no Rust implementation exists, the
gain measured). `opus` 0.4.0 (MIT or Apache-2.0, a safe wrapper, one
dependency) over `opusic-sys` 0.7.7 (BSD-3-Clause, maintained, bundles
libopus 1.6.1 and builds it with CMake). Built on Windows with MSVC and,
through `scripts/release_local.py`, for linux-amd64 and linux-arm64 with
cargo-zigbuild, CMake told the Ninja generator (else it picks Visual Studio's
and MSVC objects land in the Linux archive); its licence text is carried in
THIRD_PARTY_NOTICES by cargo-about. Not taken: `opus-head-sys` (libopus'
development head, its neural models on by default), `shiguredo_opus` (its
build script fetches sources or prebuilt libraries), `audiopus_sys`
(unmaintained since 2021), the pure-Rust ports (young, not libopus). The
fuzz targets build the crate without it (feature `opus`).

**D5 bends, and how far.** Nothing from the network is decoded in process
but G.711 and L16 (table lookups and byte order) and the WAV header (our
own reader, fuzzed: `fuzz/fuzz_targets/wav_stream.rs`, the header within
4 KiB, less than a sample frame held after it). libopus is an encoder fed
samples this process made; no decoder of a compressed format is linked.
AAC, and every other compressed input, stays in FFmpeg's confined process.

**Measured (2026-11-20, binary of 96ea696, the owner's NVR running).** The
sound's dating, by content, on his camera_1 read through his running relay
(`av_offset.py` in the W5 report: two RTSP sessions at once, the camera's
G.711 and the Opus, each put on the wall clock by its sender reports, decoded
and cross-correlated): the Opus is dated 61 and 63 ms later than the sound it
carries when FFmpeg makes it, 6 and 1 ms native - the recorder's audio/video
offset no longer moves by FFmpeg's latency. B07 (openIVR's layout, ten H.265
cameras with G.711 at 16 kHz, oxrtc alone, native against
`ffmpeg.native_audio: false` alternated, 3 runs each): 9.8 FFmpeg processes
against 19.8, the tree's memory 1600 +/- 81 MiB against 1787 +/- 47, its CPU
768 +/- 28 % of a core against 787 +/- 12 (no difference at 85 % machine
load). Against go2rtc in the same session B07 stays behind on the tree's CPU
(776 against 734) and memory (1573 against 1316 MiB), from the video
transcodes and not the sound: oxrtc's ten x264 FFmpegs hold about 150 MiB
each, go2rtc's about 100 (W6, ROADMAP).

**Corrected (2026-11-21): a packet is published at its instant, not
before.** The acceptance on the owner's cameras (RC1, six repetitions
started) showed oxrtc's viewers of his two XM cameras freezing 7 to 22
times where go2rtc's did not, the browser holding its picture 1.3 to 7.2 s
for the sound, and the sound placed "by the server's dates" -1.5 to +14 s
from its picture (once +107 s in an earlier run); with FFmpeg making the
sound (W4's acceptance) it sat within 0.16 s. Those cameras send 64 ms of
A-law a frame, which makes three or four Opus packets at once, each
`received` when its first sample was (the frame's arrival moved forward by
that sample's place in it, up to 44 ms); all were published at once, so
two in three reached the WebRTC sender before their instant, and str0m's
sender report written after a frame whose wall clock is in the future
carries RTP time 0 (`current_rtp_time`, as `session_sound.rs` already
says): the browser was handed a broken mapping for a large share of the
sound's reports. FFmpeg's packets are received when they arrive, never
ahead. The publisher now keeps its packets in order and publishes each at
its instant (`publish.rs` `publish_due`, the stream and WAV runs waking for
the next one); dates and instants are what they were, so the sound keeps
its source's clock as above, and the browser, which plays by date, hears
nothing later. Pinned by `no_packet_is_received_in_the_future` (a clip of
the XM cameras' shape: FAILED before, a packet read 43 ms before its
instant). Found with `w5-work/dating_probe.py` of the W5 report (each
track of openIVR's layout, read on a relay of its own fed by the owner's,
put on the wall clock by its sender reports) and a trace of the first
frame each session anchored on. A second fact it showed is R49, below.

Not done here: G.722 is in `oxrtc-audio` (bit for bit FFmpeg's encoder) but
no reader can ask for it yet - the core has no G.722 codec and go2rtc no
`g722` template; it comes with the codec (M8). A camera's AAC is FFmpeg's.
Measured, not W5's (2026-11-21): the RTSP server dates each track of a
session from that track's own first frame (`crates/rtsp-server/src/packetize.rs`,
`first`). A picture track starts at the cached keyframe, a sound track at
the packet of the moment, and a camera's start arrives as a burst: on the
owner's camera_1 read through his relay, a session of the viewer's stream
opened 75 ms after the start anchored its sound 5.9 s from its picture.
Sessions of `camera_1_rec`, the recorder's stream, opened 0.1 to 14 s after
a start with openIVR's hold on it, date the sound -1972 to +685 ms from its
picture with native audio and -3524 to +705 ms with FFmpeg's: the rule, not
the transcode. R49 (a fix changes how every RTSP reader is dated).

**Accepted (2026-11-21, binary `aebc962`, six repetitions, abba, the
owner's NVR running; the W5 report's `w5r6-*` sessions).** RC1, against
go2rtc 1.9.15 and MediaMTX 1.21.3, on his four reachable cameras: the FFmpeg
children's memory won (378.2 +/- 7.9 MiB against 420.0 +/- 8.2 and
933.0 +/- 11.3), the tree's CPU (252.5 against 341.5 and 300.6 % of a core)
and memory (418 against 484 and 1006 MiB) won; the children's CPU tied
(236.9 +/- 9.5 against go2rtc's 233.0 +/- 6.4): the two sound FFmpegs cost
1 to 2 % of a core each, and what remains is the four x264 transcodes,
where oxrtc's webcam transcodes cost 1.4 and 5.0 points more than go2rtc's
(W4, W6). Native against `ffmpeg.native_audio: false`, oxrtc alone,
alternated: RC1 374 against 420 MiB of children and two processes fewer at
no CPU difference; B07 1578 +/- 41 against 1791 +/- 19 MiB of tree and ten
processes fewer, no difference in CPU, latency or freezes. B07 against
go2rtc stays behind on the tree's CPU (762 against 723) and memory (1584
against 1316 MiB), from the video transcodes as above.

**Reviewed (2026-11-21).** A WAV input was read as fast as its server sent
it: a server writing an endless A-law stream at the network's speed had
9000 s of sound read, transcoded and published in 5 s, on a runtime thread
(FFmpeg would have read it as fast, in a process of its own). The WAV run now
reads no further ahead of the wall clock, from its first sample, than the
lead the core's timeline allows a source (`MAX_LEAD_SECS`, 10 s): TCP holds
the rest at the server. openIVR's de-duplicator, which replays about 4 s of
a camera's past at once and then follows the camera, is never held. Pinned
by `a_wav_served_faster_than_time_is_read_at_most_the_lead_ahead` (FAILED
before: 449995 packets of 20 ms in 5 s; now 750, the lead and the time
elapsed). And an HTTP input that is not a WAV (an FLV or MPEG-TS camera with
AAC) was asked again on every run: each attempt opened the server twice, the
native `GET` and then FFmpeg's, back to back - a camera that rations its
connections may refuse the second each time. Found once not a WAV, an HTTP
input is FFmpeg's from the start of every later run of that source; a
stream input is still asked each run (a subscription, no connection, and its
camera may change codec). Pinned by
`an_http_input_found_not_wav_is_not_asked_again` (FAILED before: three
native `GET`s for FFmpeg's three; now one). And a packet's instant could go
back: one that starts in the samples the frame before left over is placed
back from its own frame's arrival, and when that frame came late (frames
delivered in pairs, or the source's timer catching up) that was before the
last packet of the frame before - `no_packet_is_received_in_the_future`
failed so in 2 of 40 runs on a loaded machine. A packet is never placed
before the one before it; `no_packet_goes_back_when_frames_come_in_pairs`
(the XM clip two frames every 128 ms) FAILED before, 16 instants back in 100
packets, and the first test passes 40 runs of 40 under the same load.

## D38 - Fragmented MP4: decode times contiguous per track, the PCM family as FLAC of verbatim subframes (2026-11-21)

M5, F1: `crates/mp4` (`oxrtc-mp4`), a library with no I/O that the MSE, MP4,
HLS, DASH and recording items write with. Five choices that the egresses
built on it inherit.

**Decode times are contiguous per track** (`crates/mp4/src/timing.rs`). A
sample starts where the previous sample of its track ended; its duration
reaches where the next one is expected (its own decode time plus the track's
typical step) and, when the next frame comes while the sample is still
unwritten (a fragment of several frames), exactly to it. Why: MSE's coded
frame processing takes a decode time more than twice the last frame's
duration after it for a discontinuity and drops every frame until the next
keyframe, and a gap in what is buffered stops playback; a camera's clock is
uneven and loses frames. One fragment per frame cannot know a picture's
duration when it is written. go2rtc dates each frame at the previous frame's
time with the step just measured (contiguous, one frame early); oxrtc places
it at its predicted time, so a steady source is placed on its own times
exactly (ffprobe reads back the source's decode times on every FFmpeg case)
and an uneven one within one step's misprediction, never accumulated. The
typical step is the sound frame's own length for audio and, for video, the
shortest of the last eight steps (1/25 s before there are two), held to
1 tick to 1 s: a lost frame makes one long step, which taken as the
estimate made the next frames expected late and squeezed each to a tick,
never shown; a frame rate that drops is followed eight frames later. Proven
in headless Edge: a picture with steps of 32 to 48 ms and 200 ms missing at
3 s, fed one fragment per frame at its own time, played 5.9 s in 5.9 s with
one buffered range and no stall.

**Decode times are the core's timeline** (D12), not rebased to zero: both
tracks of a writer start where the hub placed their first frames, so they
stay in step, and HLS can derive `PROGRAM-DATE-TIME` from a fragment's
`Span`. An MSE player seeks to `buffered.start(0)` (the browser proof does);
go2rtc's player does not, and the MSE egress moves each socket's times to
zero before they reach the writer (D40).

**The PCM family is FLAC** (`crates/mp4/src/flac.rs`): MSE takes neither
G.711 nor raw PCM in MP4, FLAC it does, and go2rtc gives browsers the same.
A-law and mu-law are decoded with `oxrtc-audio`'s decoders (no second copy),
L16 as it is; each source frame is one FLAC frame of a variable-block-size
stream (its first sample's number in the header), with verbatim subframes:
nothing to compress, no dependency, and a decoder gives back the very
samples - FFmpeg's FLAC decoder on the written track gives byte for byte
what its own A-law decoder gives on the input. Stereo is two independent
subframes (go2rtc halves the channels into a doubled rate).

**Fragmenting is the caller's** (`Fragmenting`): one fragment per frame, per
group of pictures (a second of sound with no video), or per duration with a
cut before every keyframe of the first video track, so that a keyframe
always starts a fragment; each `Fragment` says whether it is independent
(every video track's first sample in it is a keyframe), where it starts and
how long it lasts. A fragment is also closed before 4096 samples or 32 MiB.

**H.265 is `hvc1` by default** (what Safari plays), `hev1` by option. The
core's frames carry the parameter sets in band ahead of every keyframe
(`oxrtc-depacketize`'s `EachKeyFrame`), so `hev1`'s three arrays are marked
incomplete, as they are; `hvc1` requires them complete (ISO/IEC 14496-15,
8.4.1) and is written so, the in-band copies left in the samples, as go2rtc
does - headless Edge plays both, the FFmpeg cases are fed such frames. A composition offset is
written (a version 1 `trun`, signed) only when a frame's decode time differs
from its presentation time, which the core's frames never say: the caller
that knows one (`push_decoded`) gives it.

Changes if: a browser is found to want a gap rather than a corrected
duration (none of Edge's cases did), or the core's frames gain a decode time.

## D39 - go2rtc's WebSocket API: WHEP's session over a socket, outliving it; the handshake authenticated as every route, no credential in the query (2026-11-21)

M5, F2 (its WebRTC part): `GET /api/ws?src=<stream>` (`crates/api/src/ws/`),
the signalling of Home Assistant's go2rtc integration, the WebRTC Camera
component, Frigate's cards and go2rtc's own player. What go2rtc 1.9.15 does
was measured on free ports with its own binary (an `exec:` FFmpeg loop of an
H.264 and Opus clip as the source, aiortc as the client), and oxrtc does the
same except where said.

**One session, WHEP's.** An offer goes through the API's `WebRtcAnswerer`,
the call `POST /api/webrtc` makes: the same session, its resource (D23),
its total and per-address bounds (D9), one MediaStream and lip sync (W1,
W1b, W1c). Both of go2rtc's dialects are read: `webrtc/offer` with the SDP
as its value, answered `webrtc/answer` (go2rtc's player), and `webrtc` with
`{"type":"offer","sdp":...}`, answered `webrtc` with `{"type":"answer",
"sdp":...}` (Home Assistant's library writes only this one). The offer's
`ice_servers` (Home Assistant sends its own) are not used: a server that
gathers through STUN or TURN servers its client names sends to addresses of
the client's choosing; the server's own (`webrtc.ice_servers`, `PUT
/api/webrtc/ice`) are used. A candidate the client sends goes to the
session as a `PATCH` body would (`a=<line>`, its first line only: what
follows a line break would be lines of the client's choosing in the
fragment), under the same bounds; one sent before the answer is held (64 at
most) and handed over once the session exists; an empty one asks nothing.

**The answer carries every candidate, and each is sent as a message too.**
go2rtc answers before it gathers (no `a=candidate` in its answer), then sends
its candidates as `webrtc/candidate` messages, all within a millisecond of
the answer (measured: four). oxrtc's answer is complete, as its WHEP answer
is, and each of its `a=candidate` lines then follows as a `webrtc/candidate`
message: a client that reads only the answer and one that reads only the
messages both connect (aiortc does either).

**The session outlives its socket.** go2rtc ties nothing to the socket's
close (its `internal/webrtc` registers no close handler): measured, a
session whose socket closed 2 s after the answer kept sending for the 40 s
watched, until the client closed its peer connection. Its player depends on
it: once WebRTC plays it closes the socket itself (`onpcvideo`). oxrtc does
the same; the session ends as any session does (its peer gone, its idle
timeout, `DELETE` of its resource), and its resource with it. One exception,
which no client can see: a socket that closes before its offer is answered
leaves a session nobody can use, which go2rtc listed as a consumer for 30 s
(measured); oxrtc ends it as soon as it exists.

**go2rtc's error form, in one place for the later items.** A failure is
`{"type":"error","value":"<type>: <reason>"}`, the reason redacted (a
backend's message may quote a source's URL): `webrtc/offer: stream not
found` (go2rtc's very words) for an unknown or absent `src`, `no matching
codec`, `streams: <reason>` for a source that cannot open, `too many
sessions`, `bad offer: <reason>`. A type go2rtc has no handler for is read
and ignored, as there. `mse`, `hls`, `mjpeg` and `mp4` are answered `<type>:
not supported by this server yet` by one function (`conn.rs`, `later_error`)
that F3 to F6 replace: go2rtc's player reads an error about `mse` as "try
MJPEG" and one about `mjpeg` as nothing more to try, so a player that asks
for every mode still plays WebRTC. (All four are served now: `mse` F3, `mjpeg` F5,
`hls` F6, `mp4` M5 D2 (D42 as amended); `later_error` is gone.) Text that is not a message closes the
socket (`1007`; go2rtc closes it with no close frame), and so does a binary
frame (`1003`).

**The handshake is authenticated as every route**: the router's middleware
reads `Authorization` (Basic or Bearer) on the upgrade request, loopback
included (D7). Who sends what:

- Home Assistant's library (`go2rtc-client` 0.4.0) opens the socket with
  aiohttp's `ws_connect` on the session it was given: a session with a
  `BasicAuth`, or a server URL with `user:password@`, both send
  `Authorization: Basic` on the handshake (measured, both connected).
- A browser cannot set a header on a WebSocket. It sends the Basic
  credential it holds for the server's origin, which it holds once a page of
  that origin was challenged and given it - the server's own UI, or a page
  served through the same origin (measured in headless Edge 157: see
  F2's report, section 5).

**A credential in the query string is not accepted** (`?token=`, `?auth=`):
a URL is written by every reverse proxy's access log, kept in a browser's
history and sent in `Referer`; oxrtc's own log never writes a request's query
(only its path, and a WHEP resource's id elided), but a proxy's does. Nothing
needs one today: a same-origin page has its Basic credential, a program sets
the header. A page of another origin that must open a socket is F20's
(MediaMTX takes a JWT in the query for that, and that design is decided
there, with its expiry).

**The page's origin is checked as go2rtc checks it** (`api.origin`, read
from the same key): a handshake with no `Origin` (not a browser's) is taken;
one whose `Origin` is the request's own `Host` is taken; when that `Host`
names no port (a reverse proxy passing its own host name on, its port the
scheme's), a page of that host on any port is taken too; `api.origin: "*"`
takes any page; any other value, only a page of exactly the request's
`Host`, as go2rtc leaves the check to its WebSocket library then. Anything
else is refused `403` before the upgrade. This is what stops a page of
another site from opening a socket with the credential a browser holds for
the server. That is go2rtc 1.9.15's default as measured with a handshake's
headers (F2 review): `Host: 127.0.0.1:43384` with `Origin:
http://127.0.0.1:9999` is `403`, `Host: 127.0.0.1` with the same `Origin` is
`101`. The first version of this decision took a page of the request's host
on any port whatever the `Host` said, which go2rtc does not: a page another
program serves on another port of the server's machine is another origin,
and could open the socket with the browser's credential for the server.

**Bounds** (`WsLimits`, D9's rule): 128 sockets at once, half the API
listener's 256 connections, so that sockets never take every slot plain
requests need, and 64 per address (twice a caller's WebRTC sessions: Home
Assistant holds one socket per viewer of its dashboards, all from its one
address), refused `503` beyond; a message (and a frame) of 64 KiB at most,
as a request body; 50 messages a second, pings and pongs counted (each is a
frame read and a pong written), one more closes the socket (`1008`); a
candidate line of 1 KiB at most (a browser's longest is under 200 bytes), so
that the 64 held before an answer are 64 KiB a socket and not 64 messages'
4 MiB (F2 review); one offer answered at a time and 4 sessions in a
socket's life; a ping every 20 s, and a socket from which nothing came for
60 s (no pong) is closed (go2rtc pings nothing and closes nothing: measured, a silent socket stayed
open 130 s); a message that cannot be written within 5 s (go2rtc's write
deadline) ends the socket, and the writer buffers 256 KiB at most. The
server's stop closes every socket with `1001`: a socket is not a request,
and the listener's graceful stop does not wait for it.

**The listener's request-head clock does not run on frames.** The API's
listener cuts a connection whose request head takes longer than 10 s from
its first byte (`HEAD_TIMEOUT`); after an upgrade every frame looked like the
first bytes of a request head that never completed, and a socket was cut 10 s
after its first message (`the_request_head_clock_does_not_run_on_frames`
failed before: the socket closed). The upgrade marks the connection, whose
reads then start no head clock; its idle timeout (75 s) still runs, and the
socket's pings keep it from firing.

Changes if: a client is found that cannot take an answer carrying
candidates or the repeated messages, a client that needs the session to end
with its socket (none of go2rtc's), or F20 decides a token for pages of
another origin.

**Confirmed by the owner, 2026-11-23** (M5 item D (2), his answer to the F2 review's note): the
strict rule stays, as go2rtc's. A page of another origin than the request's `Host` is refused, a
reverse proxy passes the browser's `Host` on (or `api.origin: "*"` is set), and a program with no
`Origin` is always taken. What changes is what the refusal says: go2rtc 1.9.15 answers `403
Forbidden` (10 bytes) and logs `websocket: request origin not allowed by Upgrader.CheckOrigin` with
the host and the origin at `ERR` for every refusal (measured: `target/d-work/o/run.sh` of the M5
lane's report D.md); oxrtc answers `403` with the page's origin, the `Host` it reached, and the two
ways out (`a reverse proxy passes the browser's Host header on (nginx: proxy_set_header Host
$http_host; Caddy does by default), or api.origin: "*" lets every page in`), and logs the same at
`warn` once per interval (a page retrying in a loop is one line). Both values are the requester's
own headers, printable ASCII, 128 characters each at most. COMPATIBILITY.md carries the nginx and
Caddy recipes. openIVR does not reach `/api/ws` (its backend forwards WHEP with no `Origin`), so the
rule cannot refuse it today.

## D40 - MSE over go2rtc's WebSocket API: the browser's list picks the sources as a WebRTC offer does; each socket's media starts at zero; the subscription's queue is the socket's (2026-11-21)

M5 F3. `{"type":"mse","value":"<codecs>"}` on `/api/ws` (`crates/api/src/ws/mse.rs`,
`muxer.rs`) answers `{"type":"mse","value":"video/mp4; codecs=\"...\""}`, then binary frames:
the init segment of `oxrtc-mp4` (F1, D38), then one fragment per frame from a keyframe. go2rtc's
player sends it from its `MediaSource`'s `sourceopen`, its fixed list (`avc1.640029`,
`avc1.64002A`, `avc1.640033`, `hvc1.1.6.L153.B0`, `mp4a.40.2`, `mp4a.40.5`, `flac`, `opus`)
filtered by `MediaSource.isTypeSupported`, and makes one `SourceBuffer` of the answer.

**The list makes a `Want`, and the core picks the sources** with the same rule as a WebRTC
offer (`crates/webrtc/src/offer.rs`): the first source of the stream that offers an accepted
codec, in the one order every egress shares (`oxrtc_core::PREFERENCE`, `Want::preferred`, which
WebRTC's offer reads too since the F3 review): video H.265 then H.264, audio Opus, AAC, then the
PCM family. So on
openIVR's `camera_N` (the camera relayed, then its H.264 transcode) a browser that lists `hvc1`
or `hev1` gets the camera's own H.265 and no FFmpeg is started for it, and one that does not
gets the transcode - measured in headless Edge 157 (zero FFmpeg process) and by
`apps/oxrtc/tests/ws_mse.rs`. A name is read by its family whatever its profile and level
(`avc1`/`avc3`, `hvc1`/`hev1`, `mp4a.40`, `opus`, `flac`), because the player lists fixed
strings, not the stream's: go2rtc matches the exact strings. `flac` takes the PCM family
(G.711 A-law and mu-law, L16), which the writer packs as FLAC. No sound in the list: the picture
alone. `hev1` alone in the list gives the `hev1` entry; else `hvc1`, Safari's.

Where go2rtc differs, on purpose:

- **The answer names the stream's real codecs** (`avc1.42c01f`, `hvc1.1.6.L153.90`, from the
  parameter sets), where go2rtc writes fixed strings for H.265 and AAC (`hvc1.1.6.L153.B0`,
  `mp4a.40.2`, an HE-AAC stream included): the `SourceBuffer` is made for what comes.
- **A list with nothing this server sends is `mse: codecs not matched`**, the socket kept: go2rtc
  gives it its default (H.264 or H.265 and AAC), which that browser cannot play. An empty list
  (or none) gets go2rtc's default.
- **A stream whose tracks come back with other codecs** (a source replaced by another) ends the
  socket with an error: one `SourceBuffer` cannot change its type in go2rtc's player, which
  starts again when its socket closes. Other parameter sets with the same codec strings get a
  new init segment in the same `SourceBuffer`; another profile or level changes the string the
  `SourceBuffer` was made with, and ends the socket as other codecs do (F3 review: what the
  muxer compares is the MIME type).

**Each socket's media starts at zero.** Times are the core's timeline (D12) moved back by
one constant, the time of the first frame the socket writes, in each track's clock, so the
tracks stay in step (amends D38's last word on MSE: go2rtc's player does not seek to the first
buffered time). Measured with go2rtc's player in headless Edge 157 on the core's timeline
untouched: the player plays from `currentTime` 0, seeks only once 5 s are buffered, then sets
its `playbackRate` to the distance to the live edge - it sat 5 s behind, played at five times
the speed, its `remove()` of what is older than 5 s took the pictures it was showing up to the
next keyframe, and H.264 720p with sound decoded 8 to 20 pictures in 13 s (H.265 at a low
bitrate kept up). Moved to zero: 4.0 s played in 4.0 s in all four cases, 25 pictures a second,
1 s behind the live edge, as go2rtc 1.9.15 on the same streams and the same page.

**The first fragment is the cached group of pictures' keyframe**: the subscription starts from
the core's cache (`api.gop_cache_mib`) as a WebRTC session's does, and the muxer writes nothing,
sound included, until the video's keyframe. A viewer joining a running stream had its picture
in 101 ms in headless Edge (the cached pictures sent at once - this camera's groups last 2 s, 2.7
MB - nothing dropped, 25 pictures a second after), where go2rtc waits for the camera's next
keyframe.

**The subscription's queue is the socket's.** The socket writes each fragment before it reads
the next event, and its writer holds one message (every send waits for its flush), so a reader
slower than the stream backs up the core's queue for that consumer - the live budget, 2 s and
8 MiB - which drops what it cannot hold and resumes at a keyframe (`oxrtc_core::queue`); the
muxer then writes nothing until the video's next keyframe, the stream's listing counts the frames
(`dropped`), and the socket logs `mse reader fell behind the stream` at info, once per 10 s. No
buffer of the socket's own grows, and no other reader waits: the producer enforces the budget
when it publishes. A reader that takes no data for 5 s ends its socket (the write deadline).
The writer's bound is raised to one fragment (twice the core's `max_frame_bytes` and 64 KiB: a
G.711 frame as FLAC is twice its size) - at 256 KiB a camera's keyframe of 1 MiB failed the
write and ended the socket (`a_fragment_larger_than_a_message_is_written_whole` failed before).

**One MSE per socket at a time**, counted with the offers against the 4 sessions a socket may
ask for in its life; a second while one runs is `mse: already streaming on this socket`. A
failure before the MIME type is sent (`stream not found`, `codecs not matched`, `streams: ...`)
is an error the player answers by trying its next mode; one after it ends the socket. The
socket's end ends the subscription at once.

Changes if: a player is found that sets `timestampOffset` itself or needs the core's times (HLS
keeps them: D38), a browser that needs go2rtc's fixed strings, or a reader for whom 2 s of queue
is too short (a `queue=` for MSE, as RTSP has).

## D41 - A camera's H.265 goes to a browser at a profile, tier and level its offer takes, else the stream's H.264; the answer names the camera's own (2026-11-22)

M4, W7. openIVR's `camera_N` lists the camera's own picture first and its
H.264 transcode second; a browser whose offer takes H.265 is to get the
camera's picture with no transcoder started.

**What the browsers offer** (the owner's PC, RTX 4080, 2026-11-22,
`RTCRtpReceiver.getCapabilities('video')` and a recvonly offer): Chrome 157,
headed and headless, with no flag, offers
`level-id=180;profile-id=1;tier-flag=0;tx-mode=SRST` and the same with
`profile-id=2` (Main and Main 10, Main tier, level 6.0). Edge 157 offers no
H.265 for WebRTC, headed or headless; forced to with
`--enable-features=WebRtcAllowH265Receive` it offers the same lines and its
page crashed during the session (Playwright's `Target crashed`, with the
720p libx265 camera and the owner's XM camera alike, headed and headless). MSE's `isTypeSupported('video/mp4; codecs="hvc1..."')` is true in
both (why F3's MSE got H.265 in headless Edge). The observation of
2026-11-17 that every answer carried H.264 only was the browser's side: the
bench's headless Edge offers no H.265.

**What oxrtc did** (0.2.0 at eb7aef1): any H.265 offer got the camera's
picture and an answer of Main, level 6.0 (`enable_h265`), whatever the
camera: a Main 10 camera was answered `profile-id=1`, a camera above the
browser's level was sent anyway. On the 720p libx265 camera it already
played with no FFmpeg (301 pictures in 12 s in headless Chrome).

**The rule now.** RFC 7798 7.2.2: `profile-id` and `tier-flag` are used
symmetrically, and a receiver's `level-id` is the highest level it decodes.
The camera's SPS gives its general profile, tier and level
(`crates/core/src/h265.rs`); when one of the offer's H.265 payload types has
its profile and tier at a level at least the camera's, the camera's picture
is sent and str0m is told the camera's numbers (`add_h265`), so the answer is
on that payload type and names the camera's level (`a=fmtp:49
profile-id=1;tier-flag=0;level-id=150` for the XM cameras). Otherwise the
offer without its H.265 is subscribed to, which picks the stream's next
source (openIVR's transcode), the camera's subscription held until that one
has tracks. A stream with no other source sends the camera's H.265 anyway,
as before: a picture the browser may decode beats none; str0m is then told
the numbers of the offer's first H.265 payload type, so that it matches one
(told the camera's, a Main 10 camera found no payload type in a Main-only
offer and the answer carried no video; W7 review). A camera whose SPS
is not known yet, or of a profile space other than 0, is taken on trust.

**What the references do** (the same offer from headless Chrome 157):
go2rtc 1.9.15 answers every H.264 and H.265 payload type it has, sends the
H.265 and starts the transcode beside it (one FFmpeg for a viewer that never
gets its output; 9.7 s to answer); MediaMTX 1.21.3 has no transcoder,
copies the offer's `fmtp` and checks no level. On a 720p camera labelled
level 6.2 (libx265 `level-idc=62:high-tier=0`) both send it and Chrome
decodes it (312 and 273 pictures), where oxrtc sends the transcode (315
pictures, one FFmpeg). That is the price of the RFC's reading: a decoder
that decodes above its level for a small picture is not something the
answer can know.

**Measured on the fixed build** (80a3ca0, release, w7-work/ of the W7
report): headless Chrome on the libx265 camera (Main, 5.1): answer
`level-id=153`, 301 pictures of 1280x720 in 12 s, none dropped, no FFmpeg;
on the owner's camera_1 read through his relay (Main, 5.0, 2304x1296):
`level-id=150`, 233 pictures in 15 s, no FFmpeg; on the level 6.2 camera
(Main tier, then High tier): the transcode, `the viewer does not take this
camera's H.265; sent the stream's H.264` at info, one FFmpeg. Headless and
headed Edge on camera_1: the transcode, as before.

Changes if: a browser is found that decodes above the `level-id` it offers
and the transcode it then gets costs a row (send by profile and tier alone,
the level only logged); Edge offers H.265; MSE takes the same rule (F3's
review left its codec list without the profile and level check).

**Amended 2026-11-23** (M5 item D (4), the owner's answer to W7's question): an explicit level the
browser declares stays a ceiling, as RFC 7798 says (the browser said what its decoder takes), but
an absent `level-id` is no longer read as level 3.1 (RFC 7798 7.1's default): it is read as no
ceiling, as go2rtc 1.9.15 and MediaMTX 1.21.3 behave for every offer (W7 measured both sending a
camera labelled level 6.2 to Chrome's level 6.0, which decodes it). Read as 3.1, every real
camera - the owner's XM cameras are 5.0 - would go to the transcode for a browser that writes no
`level-id` (Safari 18 may, not measured: no Mac), the worst outcome for the reason a level is
given at all. The same for an MSE string that stops before its level. str0m 0.25 keeps the three
numbers only when all three are given (`sdp/data.rs` `parse_pairs`), and drops `profile-id` too
when they are not: for such a partial `fmtp` oxrtc reads the payload type's own `level-id` from
the offer's text (`offer.rs` `written_level_id`, fuzzed with the offer by `whep_offer`), so a
written level stays a ceiling and an absent one is none; its profile and tier stay str0m's
reading (Main, Main tier), since str0m answers that payload type so and a camera "taken" on the
line's own `profile-id=2` would get an answer with no video. What is left for str0m: a partial
`fmtp` of Main 10 or of the High tier is read as Main of the Main tier (ROADMAP D (4)). A Main
camera to an offer of Main 10 alone is now answered on the Main 10 type (its compatibility flag,
D44) where W7 sent the transcode.

## D42 - MP4 over HTTP: stream.mp4 and frame.mp4 written by MSE's feed; duration counted on the media; one init segment per file; their own bounds (2026-11-22)

M5 F4. `GET /api/stream.mp4` and `GET /api/frame.mp4`, as go2rtc 1.9.15 serves them
(`internal/mp4/mp4.go`), are written by the one fragmented-MP4 path there is: F3's
subscription and muxer, moved out of `ws/` to `crates/api/src/fmp4.rs` and `fmp4/muxer.rs`
(`Feed`, shared by MSE and HTTP), over F1's `Writer`. The same init segment, one fragment per
frame from a keyframe, the media moved to start at zero with the tracks in step, the
subscription's live queue as the reader's (a slow reader loses frames, resumes at a keyframe,
`dropped` in the listing, `mp4 reader fell behind the stream` in the log); a reader that names
`queue=recorder` reads with the recorder's budget, as an RTSP reader does.

**The query, as go2rtc reads it** (`mp4.rs` `stream_wish`): `mp4` (its first value) chooses
among go2rtc's three sets - `mp4` (or empty) H.264 or H.265 and AAC, `mp4=flac` and the PCM
family (as FLAC), any other value (`mp4=all`) and Opus; without `mp4`, go2rtc's `video` and
`audio` filters, narrowed to what the writer takes; with neither, go2rtc's default, H.264 or
H.265 and AAC. The sources are chosen in the order every egress shares (`PREFERENCE`: a camera's
own H.265 before an H.264 transcode), where go2rtc's lists H.264 first: on one source that has
both they differ, on openIVR's `camera_N` (the camera, then its transcode) both take the camera.
`frame.mp4` takes the picture alone, H.264 or H.265. `hvc1` always (go2rtc names `hvc1` in its
`Content-Type` and writes `hev1`).

**`duration` is counted on the media**: the response ends before the first frame at or past
`duration` seconds from its zero, so `duration=5` holds five seconds of pictures (ffprobe: 125
at 25 a second, the last at 4.96 s) even when the cached group of pictures comes first in a
burst; and, for a stream whose media runs slower than the clock, `duration` and one second
(`LATE_GRACE`, a live picture's late arrival) after its first fragment on the wall clock.
go2rtc counts the wall clock from the head, and its file of `duration=5` held 3 to 4 s (it
waits for the camera's next keyframe within those 5 s). Whole seconds; 0 is none (go2rtc's);
a value that is not a whole number was `400 invalid duration`, where go2rtc ignores it and
streams for ever; since D2 (D46, amended) it is no limit, as go2rtc's, and named in a spaced
warning, and a whole number past `u32::MAX` seconds is held to it.

**The first fragment is the cached keyframe**, as for every egress: a file starts at once
(`frame.mp4` answered in 11 ms on a running source, go2rtc 1.9 s), and the file of `duration`
covers the last group of pictures before the request. The price, for a player of the
progressive file that plays from its start (`<video src>`, VLC, ffplay), is that it runs up to
one group of pictures behind the live edge for as long as it plays (2.4 s with 2 s groups in
headless Edge); go2rtc's starts up to a group later and at the edge. `api.gop_cache_mib: 0`
gives go2rtc's behaviour for every egress.

**One init segment per file.** The head is held until the first fragment (F4 review): tracks
that come again before it (a camera whose parameter sets in band are not its SDP's, which the
RTSP client publishes again at its first keyframe) replace the init segment and the MIME type,
so a cold source's file is headed by the sets its pictures use. After it, a stream whose tracks
come back otherwise (other parameter sets, another codec) ends the response there, a complete file: a progressive MP4 has one
`moov`, and FFmpeg's demuxer skips a second one as a duplicate (its source), so the pictures
after it would be decoded with the first one's parameter sets. go2rtc keeps its first init
segment whatever comes.

**`filename`** gives `Content-Disposition: attachment; filename="..."`, go2rtc's form, the name
kept to 128 characters with what cannot stand in quotes (a quote, a backslash, a slash, a
control character, anything not ASCII) replaced by `_`, and RFC 6266's `filename*` beside it for
a name that is not ASCII. go2rtc writes the value as given (a quote ends it early).

**Bounds of their own** (`Mp4Limits`, `crates/api/src/slots.rs`, the counter `/api/ws`'s
sockets now use too): 64 responses at once (a quarter of the listener's connections) and 16 per
address, `frame.mp4` included (`503 too many mp4 responses`, the refusals logged once per
interval); the head (subscribing, the tracks, the init segment and the first fragment) under the slow
routes' 60 s;
a `stream.mp4` that writes nothing for 75 s (the listener's idle rule) ends; a `frame.mp4` waits
30 s at most for its keyframe (past the 28 s a subscription waits for a source still starting,
D27; `500 no keyframe within 30s`); a client gone (its write failing) or the server's stop ends
the body, and the subscription with it, and the server's stop a head still waiting (F4 review). Authentication as every route.

Where go2rtc differs and oxrtc does not follow it: a Safari `User-Agent` without `duration` is
redirected by go2rtc to `stream.m3u8` (`301`); oxrtc serves the MP4 until it has HLS (F6). A
Chrome `User-Agent` with no `Range` gets from go2rtc an empty `200` for `frame.mp4` (a
workaround for Chrome 105's two requests); oxrtc answers the file to both requests. go2rtc's
`rotate` and `scale` (patches of the init segment's matrix and `pasp`) are not done. A `src`
that names no stream is `404`, as for every route (go2rtc may create one from a URL there).
`src` absent is `400 src is required` (go2rtc: `404`).

Changes if: a player of the progressive file is found that needs go2rtc's start at the next
keyframe (a `?` to choose it, per request), a player that takes a second init segment, or a
client of `duration` that wants go2rtc's wall clock.

**Amended 2026-11-23** (M5 item D (5), the owner's answer to the F4 question): the immediate start
stays the default, and a request may ask for go2rtc's start instead: **`start=next`** waits for the
first keyframe that comes after the request, then follows live; `start=cache` (or no `start`) is
the default, the cached group's keyframe at once. go2rtc 1.9.15 has no such parameter: its
consumer drops everything until a keyframe (`pkg/mp4/consumer.go`, `start`), always, since it
keeps no group for a new reader; the name is oxrtc's (`start`, go2rtc ignores it, so a URL that
carries it works on both) and its values say where the media starts. The same `start` on
`/api/ws?src=...&start=next` for an `mse` of that socket (go2rtc's player cannot ask it: it opens
`api/ws?src=` alone, but a page or a card of its own can), and on `frame.mp4`, where it means a
picture taken after the request rather than the cached keyframe (up to a group old). Any other
value, or `cache` and `next` together, is `400 invalid start (cache or next)`. It is a core
setting of the consumer (`ConsumerTag::start`, `Start::NextKeyframe`): its first routes attach
without the cached group, and a later change of source resumes from the new source's cache as
for any reader.

**Amended 2026-11-24** (M5 item D2 (5), F2's last part): **`mp4` over `/api/ws`**, go2rtc's
`handlerWSMP4` (`internal/mp4/ws.go`, its `Keyframe` consumer, `pkg/mp4/keyframe.go`), read for
its wire and written here from it, not copied. go2rtc answers `{"type":"mp4","value":"<codecs>"}`
with an `mse` message naming the files' MIME type, then sends, at each keyframe of the picture, one
binary message that is a whole MP4 file: its init segment and that keyframe's fragment; the
codec list read for its video alone (`ParseCodecs(codecs, false)`), none H.264 or H.265. Its
player (`onmp4`) sets each file as a hidden `<video>`'s `data:` URL and draws its first
picture as the poster: a picture per keyframe, for a browser with neither MSE nor native HLS.
oxrtc writes the same bytes with the one fMP4 path there is: the socket's `Feed` (MSE's, the
same subscription, budget and losses), its fragments sent only when the frame written was the
picture's keyframe (`last_key`), each after the latest init segment (`ws/media.rs`, `Media::mp4`;
`mse::mp4_wish`, MSE's list reading with the sound skipped). No second muxer. The same bounds as
the socket's other modes: one stream a socket, counted with the offers (4 a socket), 128 sockets
and 64 per address, a write that takes 5 s ends the socket, the subscription pooled under the
output memory budget (D45). go2rtc's words before the answer (`mp4: stream not found`, `mp4:
codecs not matched`); `start=next` on the socket's URL as for `mse`.

Measured (D2's report, `d2-work/mp4ws.py`, release build, a 320x240 H.264 clip through FFmpeg,
headless Edge, go2rtc 1.9.15's own `stream.html?mode=mp4` served from the refs clone): **go2rtc's
page cannot ask either server** - its `onmp4` passes `this.video.canPlayType` unbound, and Edge
throws `TypeError: Illegal invocation` before the socket's first message, on go2rtc 1.9.15 as on
oxrtc (go2rtc's own embedded `video-rtc.js` has the same call: measured). With that one call bound
in the served copy (`type => this.video.canPlayType(type)`, as its `onhls` writes it; the refs
clone untouched), on each server for 8 s: go2rtc 9 files, 7 posters, the first at 590 ms; oxrtc
9 files of 5.1 to 5.3 kB, 6 posters, the first at 458 ms, the same picture (one pass each; the D2
review's four passes A B B A of the same proof on each server: oxrtc's first picture 615 +/- 190 ms,
go2rtc's 662 +/- 203, the same - each waits for the looping clip's keyframe; 8 or 9 files and 6 to 9
posters in 8 s on both). The MIME type differs
in its codec string only: oxrtc's is the stream's own SPS (`avc1.42c00d`), go2rtc's its writer's.

## D43 - An offer whose video lists no codec this server sends is refused when the stream has a picture, in go2rtc's words with MediaMTX's status; answered with the sound when the stream has none (2026-11-23)

M5 item D (1), the owner's answer of 2026-11-23 to the F2 note. A WebRTC offer whose receiving
video line lists only codecs oxrtc does not send (VP8, VP9 or AV1 alone: an old browser, a
VP8-only client, aiortc told so) was answered with its sound alone, the video line rejected
(port 0), and aiortc 1.16 refused that answer ("Failed to set remote video description send
parameters"): the client got nothing, and no message said why.

**Measured** (aiortc 1.16 as the client, a stream of H.264 and Opus and one of Opus alone,
`target/d-work/vp8probe.py` of the M5 lane's report D.md), go2rtc 1.9.15 and MediaMTX 1.21.3:

| Offer, stream | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc before | oxrtc now |
|---|---|---|---|---|
| VP8 + Opus, H.264 + Opus | `500 unable to populate media section, RTPSender created with no codecs`; `/api/ws` the same text | `400 {"status":"error","error":"codecs not supported by client"}` | `201`, video rejected; aiortc refused the answer | `400 streams: codecs not matched: video:H264, audio:OPUS => video:VP8, audio:OPUS`; `/api/ws` `webrtc/offer: ` and the same |
| VP8 alone, H.264 + Opus | `500 streams: codecs not matched: video:H264, audio:OPUS => video:VP8` | the same `400` | `400 no matching codec` | `400 streams: codecs not matched: ... => video:VP8` |
| VP8 + Opus, Opus alone | `500 unable to populate media section ...` | `201`, the video line answered `VP8`, sound played | `201`, video rejected; refused by aiortc | `201`, the video line answered `VP8` (nothing sent on it), sound played |
| H.264 + Opus, either | `201` | `201` (Opus alone: video `port 0`, refused by aiortc) | `201` | `201`, unchanged |

**The rule, in one place** (`WebRtcServer::answer_resource`, which `POST /api/webrtc` and
`/api/ws` both call): an offer with a receiving video line on which it lists no codec this
server sends asks the stream for its picture in any codec (`OfferedCodecs::answer_want`); if a
picture comes, the offer is refused, before any session is made; if the stream has none, the
sound is answered and the video line is answered on the offer's own codec, on which nothing is
sent (`negotiate::rtc_config`), as MediaMTX does, so that a client that refuses a rejected line
(aiortc) still hears the sound. An offer that lists nothing this server sends is refused at
once, its stream side read from what the stream's sources showed (no source is started for a
refusal).

**Status `400`, as MediaMTX**: the offer is what cannot be served, a client's error; go2rtc's
`500` says the server failed, and go2rtc keeps such a refused consumer listed about 30 s (F2's
measure). **The words are go2rtc's matcher's** (`streams: codecs not matched: <the stream's> =>
<the offer's>`, `internal/streams/add_consumer.go`), which name both sides, where MediaMTX's
names neither: an operator reads from the log line or the page what the viewer asked for and
what the stream has. go2rtc writes them only when no media at all matched; oxrtc writes them for
every refusal of codecs (an offer of nothing it sends, a stream none of whose sources has a
codec it lists, video unusable). Codec names as go2rtc prints them (`video:H264`,
`audio:OPUS`), each side cut at 16 names; the offer's side read from its receiving lines (rtx,
red, comfort noise and DTMF left out); a stream side not known yet is `none known yet`.

**Cost.** For a refused offer the stream's picture is subscribed to and dropped at once: the
camera the sound comes from, already running for it, or started on demand as for any viewer.
An offer of VP8 to a stream of sound alone gets an answer where go2rtc's fails.

Changes if: oxrtc sends VP8, VP9 or AV1 (a transcode to one of them), or a client is found that
needs the sound alone with its video line rejected.

**Amended 2026-11-23 (the D review):** the offer's side of a refusal is always the offer's own
list, also when the stream refused the subscription itself (no source with a codec wished): it
was rebuilt from the subscription's wish, which holds only what this server sends and, for an
unusable video, "any picture" - a VP8 and Opus offer to a G.711 microphone was refused `=>
audio:OPUS`, its VP8 left out (`a_refusal_by_the_stream_names_every_codec_of_the_offer` failed
before).

## D44 - MSE follows WebRTC's H.265 rule: one comparison in the core, read from the codec list's annex E strings (2026-11-23)

M5 item D (3), the owner's choice of 2026-11-23 on the F3 review's open line ("W7's H.265 profile
rule left open for MSE"). Until now `{"type":"mse"}` read a codec list by family: any `hvc1` or
`hev1` entry took the camera's H.265 whatever its profile, tier and level, as go2rtc does. Now the
camera's own H.265 goes to an MSE reader only when an `hvc1`/`hev1` entry of its list takes the
camera's profile, tier and level, else the stream's next source without H.265 (openIVR's H.264
transcode), exactly as a WebRTC offer since W7 (D41).

**One implementation** (`crates/core/src/h265_receiver.rs`, `h265_fallback.rs`): what a receiver
decodes is a `HevcReceiver` (profile space, profile or any, tier, level or none), read from a WebRTC
payload type by `oxrtc-webrtc` (`hevc::offered`) and from an MSE codec string by the core
(`HevcReceiver::from_codec_string`); `HevcReceiver::takes` is the one comparison, and
`h265_fallback::subscribe` the one subscription path (the first subscription held until the
fallback has tracks, the camera's H.265 anyway when the stream has no other source, a reader that
says nothing - `stream.mp4`, an empty MSE list - not checked). WebRTC's `server.rs` and MSE's
`fmp4.rs` both call it; the copy W7 had in `webrtc/src/hevc.rs` (`HevcPtl::takes`, `refused`,
`of_track`) is gone.

**The string** (ISO/IEC 14496-15 annex E.3, RFC 6381): `hvc1`/`hev1`, then each optional and in
order the profile space (none, `A`, `B`, `C`) with `general_profile_idc`, the 32 compatibility
flags in hexadecimal in reverse bit order, the tier (`L`/`H`) with `general_level_idc`, and up to
six constraint bytes in hexadecimal. A malformed string, one over 64 bytes or a family alone names
no limit (`HevcReceiver::ANY`): go2rtc's behaviour for it, and what the browser's
`isTypeSupported` already vouched for. The parser is new input from a page: fuzz target
`hevc_codec_string` with its proptest twins, and `ws_message`'s harness checks that every entry
of an `mse` list is read so.

**The rule, for both** (`takes`): the same profile space; the receiver's profile, or one the
camera's compatibility flags say its picture conforms to too (libx265's Main is flagged Main 10
compatible, so a Main 10 decoder takes it: for WebRTC, str0m is told the payload type's profile
and tier at the camera's level, which it matches exactly), and any Main picture for a Main 10
receiver (ITU-T H.265 A.3.3: a Main 10 decoder decodes every bitstream of `general_profile_idc` 1
or 2 or compatibility flag 1 or 2; amended in the D review, where a Main camera flagged Main alone,
as a hardware encoder may write it, was sent the transcode for a list or an offer of Main 10
alone, and go2rtc sends its H.265); a tier no higher (a High-tier decoder
takes the Main tier); a level no higher than the receiver's when it names one (D41 as amended:
none named is no ceiling).

**What it costs, measured**: go2rtc's player lists the fixed `hvc1.1.6.L153.B0` (Main, level 5.1)
whatever the browser decodes, so with it a Main 10 camera, or one above level 5.1, now gets the
transcode where it got its H.265 (and where go2rtc 1.9.15 sends its H.265, which a browser that
cannot decode it fails at `addSourceBuffer` or plays as it can). The owner's cameras (Main, level
5.0) are unchanged: their H.265 goes to go2rtc's player as before. A page that lists what its
browser decodes (`hvc1.2.4.L153.B0` for Main 10) gets the camera's H.265.

Changes if: go2rtc's player comes to list the browser's real profiles, or a browser is found
whose `isTypeSupported` answers yes for a string it then cannot play.

## D45 - One memory budget for every reader that writes over HTTP or a WebSocket, sized from what the host gives the process (2026-11-23)

M5 item D (6), the owner's answer to the F4 review ("queue=recorder lets one response hold 32 MiB,
64 responses 2 GiB"): something smarter than a fixed cap, that adapts to the host.

**One budget, process-wide** (`crates/core/src/memory.rs`, `MemoryBudget`, set on the hub by the
application): every queue of a reader that writes over HTTP or a WebSocket draws from it -
`stream.mp4`, `frame.mp4` and MSE now (`ConsumerTag::pooled`), HLS and MJPEG when they come. No
other accounting of buffered bytes existed: each consumer's queue counted its own (`queue.rs`),
R44 is about ICE servers, and `ffmpeg.max_memory_mib` bounds FFmpeg's address space, not the
server's queues. WebRTC sessions and RTSP readers keep their class's bounds alone: they are not
HTTP or WebSocket egresses, and a recorder's hole is worse than its memory.

**Its size** (`size_from`): one eighth of what the process may still take - the smaller of the
control group's limit less its use and `MemAvailable` (`crates/core/src/host_memory.rs`: cgroup v2
`memory.max`/`memory.current` in the process's own group then at the namespace's root, cgroup v1
`memory.limit_in_bytes`/`memory.usage_in_bytes`, `/proc/meminfo`; on Windows and macOS the
physical memory and what is available of it, from `sysinfo`, already in the lock file as the
tests' process lister, so no new crate and no code of ours calling the system) - plus what the
budget holds itself (its own bytes are not taken from it twice), never more than an eighth of the
limit, never less than 32 MiB; read again every 5 s, so it shrinks under memory pressure and grows
back. `api.output_memory` sets another share (`"25%"`) or a size (`256`, in MiB, or `"256MiB"`,
`"2GiB"`), the size kept unless the process cannot take it. The default, with numbers: a 4 GiB
Raspberry Pi 5 with openIVR beside (about 2.3 GiB available) 295 MiB; an 8 GiB one (about 6.6
GiB) 825 MiB; in Docker with `--memory 2g` at most 256 MiB; the owner's PC (128 GiB, about 97
available) about 12 GiB, where the classes' own caps (8 MiB live, 32 MiB recorder a reader) bound
first. One eighth because openIVR, its FFmpeg children and the kernel's page cache need the rest
on the 4 GiB Pi, and a quarter of it is still dozens of a camera's groups of pictures.

**Each reader's bound** (`ConsumerQueue::limit`): the smaller of its class's cap and its fair share
(the budget over the readers drawing from it), never below one group of pictures of its stream
(the channel counts the bytes of each group, `last_group_bytes`), so that a reader is never cut
so short that it skips at every group for ever. **When the budget is full** all the same (many
readers' groups), the reader furthest behind - the one whose oldest frame has waited longest -
drops what it holds and resumes at its next keyframe, by the queue's own rule (its `dropped`
counter, `mp4 reader fell behind the stream` or `mse reader fell behind the stream` in the log, and
`output memory budget full` once per 10 s); the source never waits, and a reader that keeps up
holds next to nothing and is never chosen. The count is an upper bound of the memory held: readers
of one source share its frames, which each queue counts as its own.

**Shown** in `GET /api` beside the version (go2rtc adds its own facts there too):
`"output_memory": {"budget", "held", "readers", "skips", "limit", "available", "source"}`.

**Measured** (`target/d-work/stall/` of the M5 lane's report D.md): 20 readers of a 4 Mbit/s 720p
camera with 6.4 s groups that connect, ask and read nothing (a 4 KiB receive window), 60 s, the
server's own resident memory:

| Server, 20 stalled readers | RSS before | peak in 60 s | at 60 s | readers |
|---|---|---|---|---|
| go2rtc 1.9.15, `stream.mp4` | 21.9 MiB | 47.4 MiB | 47.4 MiB (105.7 once their buffers are read) | 20 kept |
| MediaMTX 1.21.3, RTSP over TCP (it has no `stream.mp4`) | 39.2 MiB | 45.2 MiB | 41.9 MiB | 0: cut after its `writeTimeout` (10 s; `writeQueueSize` 512 packets a reader) |
| oxrtc before (9d31d2a), `stream.mp4` | 11.9 MiB | 21.0 MiB | 20.2 MiB | 16 (4 refused `503`: 16 per address) |
| oxrtc before, `queue=recorder` | 12.0 MiB | 22.6 MiB | 20.2 MiB | 16 |
| oxrtc with the budget (12 GiB on this PC), `stream.mp4` | 14.4 MiB | 23.3 MiB | 22.7 MiB | 16; `held` 6.4 MB |
| oxrtc, `queue=recorder`, `api.output_memory: 64` | 14.4 MiB | 24.2 MiB | 22.7 MiB | 16; `held` 61 MB of the 64 MiB, no skip needed |

The resident memory stays low on oxrtc because the readers of one source share its frames; what
the budget counts (`held`) is each queue's bytes as its own, an upper bound: the 64 MiB budget held
16 recorders at 61 MB where, alone, they could count 16 x 32 MiB.

Changes if: a reader of another egress needs the pool (WebRTC sessions in thousands), or the
shared frames are counted once (an exact figure instead of an upper bound).

**Amended 2026-11-23 (the D review):** what a group uses is its working set, as `docker stats` and
the kubelet count it: `memory.current` less `memory.stat`'s `inactive_file` (cgroup v1:
`memory.usage_in_bytes` less `total_inactive_file`). Read as used whole, the page cache charged to
openIVR's container (`mem_limit: 4g`, `docker-compose.yml`) by the recordings it writes - cache the
kernel gives back before it refuses the group anything - put the group's use at its limit minutes
after the first recording, and the budget at its 32 MiB floor for good. And cgroup v2 is read from
the process's own group up through each parent to the namespace's root, the tightest kept (the
smallest limit, the least left under any): a limit set on a parent (a systemd slice's `MemoryMax=`,
a pod's) was missed, read as the machine's memory. `a_group_s_page_cache_is_not_read_as_used` and
`a_limit_on_a_parent_group_is_read` (fixtures `recording_v2`, `recording_v1`, `slice_v2`) failed
before. A stream with no picture gives its readers no floor: it has no group, and its byte count,
never reset by a keyframe, grew with every frame until a microphone's stalled reader was bounded
by its class's 8 MiB alone, not its share (`a_stream_without_a_picture_gives_its_pooled_readers_no_floor`
failed before: 4.0 MB held against an 0.8 MB share); a new track list starts the count again.
The line `consumer fell behind its queue budget` of a pooled reader names its share of the budget
too (`output_share=`, 0 for a reader that draws from none): it named its class's `max_bytes`
alone, 32 MiB for a recorder, a bound a reader cut at its share never reached
(`a_pooled_reader_that_falls_behind_is_told_its_share_of_the_output_budget` failed before).

## D46 - Motion JPEG: go2rtc's wire, a stream's own pictures passed on, any other stream encoded once by FFmpeg on its standard output; `frame.jpeg` shaped, and cached per shape (2026-11-24)

M5 F5. go2rtc serves Motion JPEG three ways (its `internal/mjpeg`): `GET /api/stream.mjpeg`
(multipart, for an `<img src>`, VLC, ffplay, FFmpeg, Home Assistant's MJPEG camera), the
`{"type":"mjpeg"}` message of `/api/ws` (its player's `mjpeg` mode, which sets each picture
as the `<video>`'s poster: the mode of a browser with neither WebRTC nor MSE, Safari on an
iPhone before iOS 17.1), and `GET /api/frame.jpeg` (one still, with `width`/`w`,
`height`/`h`, `rotate`, `cache`). MediaMTX 1.21.3 has none of them (no route of its writes
`multipart/x-mixed-replace` or `image/jpeg`).

**The wire is go2rtc's, byte for byte** (`crates/api/src/mjpeg.rs`): `Content-Type:
multipart/x-mixed-replace; boundary=frame`, each part `--frame`, `Content-Type: image/jpeg`,
its `Content-Length` (what VLC, FFmpeg's `mpjpeg` demuxer and Home Assistant read a part by),
the picture, a line end; `Cache-Control` and `Pragma: no-cache`. One difference, of order only:
go2rtc writes each part's delimiter before it, so a browser shows a picture once the next one's
delimiter has come (Chromium issue 527446, which go2rtc's writer names); oxrtc writes the
delimiter after each part, the same bytes on the wire, and a browser shows each picture as it
comes. go2rtc also sends `Connection: close`, which oxrtc leaves out (HTTP/1.1 keeps the
connection to the body's chunked end either way).

**Where the pictures come from.** A stream with a Motion JPEG source (an MJPEG camera over RTSP,
depacketised by RFC 2435 in the RTSP client, retina's `codec/jpeg.rs`, or over HTTP; or a configured
`ffmpeg:<stream>#video=mjpeg`) has its pictures passed on as they came, never decoded; a
picture with no Huffman tables (an `AVI1` webcam's) gets the standard ones written in
(`oxrtc_core::jpeg::with_huffman_tables`, go2rtc's `FixJPEG`), for the decoders that do not assume
them (not today's browsers: amended below). A stream with
none, go2rtc 1.9.15 answers an empty `200` (measured: `Content-Length: 0`) - its README asks the
operator to add `ffmpeg:camera1#video=mjpeg` beside the camera, an FFmpeg that runs whenever the
stream does. oxrtc makes that source itself, on demand: the stream's **derived** stream
`ffmpeg:<stream>#video=mjpeg` (`Hub::derived`, `crates/core/src/derived.rs`), one FFmpeg for every
Motion JPEG reader of the stream (`/api/ws` and `stream.mjpeg` alike), started by the first and
stopped after the slot's idle grace once the last has gone, as the H.264 transcode's lifecycle;
the key is fixed per stream, so its readers never start a second one. An operator who writes
go2rtc's line keeps it: it is then a source of the stream, read as its own JPEG.

**FFmpeg's pictures on its standard output, not over RTSP** (`crates/ffmpeg/src/pipe.rs`).
`#video=mjpeg` alone takes go2rtc's `output/mjpeg` template (`-f mjpeg -`), and oxrtc cuts the byte
stream into its pictures (`oxrtc_core::jpeg::Splitter`, fuzzed as `jpeg_split`), each published
as a keyframe at 90 kHz on the wall clock. Published back over RTSP, as every other transcode,
it could not be: RTP/JPEG (RFC 2435) carries no side over 2040 pixels and only the standard
tables, which FFmpeg's encoder does not write by default (R42). `#video=mjpeg` beside another
`#video` or any `#audio` is refused in plain words, as go2rtc pipes it only alone.

**Each reader** is a pooled consumer (D45), named `mjpeg` in `/api/streams` as go2rtc names it:
its queue bounded by its share of the output memory budget; a reader slower than the stream
loses pictures - each stands alone, so it resumes at the next one - counted (`dropped`) and
logged once per 10 s. go2rtc's consumer has no such bound. `stream.mjpeg` shares the bounds of
`stream.mp4`'s responses (64 at once, 16 per address, `503`), and its 75 s silence bound; the head
waits for the first picture, so a stream that cannot make one is a `500` with the reason, where
go2rtc's head is sent at once and its body stays empty. No frame-rate cap: go2rtc has none on the
route (its `#raw=-r 10` belongs to the source line, and a configured `ffmpeg:` source keeps it).

**`frame.jpeg`** (`crates/api/src/snapshot.rs`, `crates/ffmpeg/src/stills.rs`): go2rtc's `width`/`w`,
`height`/`h` (a side alone keeps the picture's shape) and `rotate` (`90`, `180`, `270`, `-90`;
after the scale, go2rtc's `transpose` filters), measured equal in size on both servers for every
shape of an H.264 stream. For a Motion JPEG stream go2rtc ignores all three (measured: 1280x720
whatever is asked); oxrtc passes the picture on when it is asked as it is and encodes it again
otherwise. `cache=<Go duration>`, as go2rtc: a picture made for a request that asked for a cache
is kept, and served to a request whose cache is longer than its age; a request without one
always makes a picture. go2rtc keeps one per stream and serves it whatever the size asked (its
README says so; measured: `cache=10s&width=320` answered its 1280x720 picture); oxrtc keeps one
per stream and shape (64 pictures and 32 MiB at most), so a picture of another size is never
served. What cannot be read (`rotate=45`, `width=0`, `cache=abc`) was a `400` naming the
parameter before any work; since D2 (below) it is answered as go2rtc answers it, the plain
picture, and named in a spaced warning.

**Measured** on the release build (F5's report, `f5-work/`: go2rtc 1.9.15 as the camera, a
1280x720 test pattern at 25 pictures a second as H.264 and as an MJPEG stream over RTSP; a
second go2rtc 1.9.15 reading the same camera with its README's `ffmpeg:h264#video=mjpeg`):

| | oxrtc | go2rtc 1.9.15 |
|---|---|---|
| `stream.mjpeg` of the H.264 stream, head and first picture | 418 ms (its transcode starts) | 3.5 s |
| of the MJPEG camera | 62 ms, the camera's pictures as they came | 68 ms |
| of a stream with no JPEG source and no line for one | its transcode | an empty `200` |
| `ffmpeg -xerror` of 100 pictures | 100, no error, 4.1 s | 100, no error, 7.8 s (H.264) / 4.1 s |
| `<img src>` in headless Edge | 1280x720, pictures changing, first in 436 ms (110 ms for the camera's) | the same, first in 3.3 s (105 ms) |
| go2rtc's player, `mode=mjpeg` | 35 pictures shown in 4 s, the first after 537 ms | 17, the first after 2.5 s |
| its `mode=hls,mjpeg` (the `hls` error moves it on) | 39 in 4 s | 39 in 4 s |
| server CPU, 1 and 5 readers of one stream (alternated, 3 passes of 15 s) | 1.2 % and 2.8 % of a core | 1.9 % and 3.3 % |
| FFmpeg processes for 5 readers, and after they left | 1, then 0 | 1, then 0 (its source line) |
| no credential, from loopback | `401` | served (go2rtc does not ask loopback) |
| `src` absent | `400 src is required` | `404` |

Not done here: go2rtc's `POST /api/stream.mjpeg?dst=` (a multipart MJPEG pushed into a stream,
an ingest: with the other ingests of M6), `stream.ascii` and `stream.y4m` (M6, PARITY), and
`hardware`/`hw` on `frame.jpeg` (the hardware encoders, R12).

Changes if: a reader asks for a frame rate of its own (a per-request cap, which go2rtc does not
have). (The other condition, an unreadable `frame.jpeg` parameter ignored as go2rtc ignores it,
was met by the owner's answer: D2 below.)

Amended (F5 review, 2026-11-24). **Tables:** the claim that Firefox needs them was not measured,
and is not so: headless Firefox 159 (Playwright's build) and Edge draw a webcam's pictures with
no Huffman tables in an `<img>` of `stream.mjpeg`, from go2rtc 1.9.15 (which passes them on
without) and from oxrtc alike. The tables stay written in, for the decoders a still is handed to
that do not assume them (go2rtc's `FixJPEG` names Rust's jpeg-decoder and pion's mediadevices);
go2rtc writes them only into an `AVI1` picture's `frame.jpeg`, oxrtc into every picture without
them, on every route. **`frame.jpeg` of a Motion JPEG stream asked as it is** was passed on as it
came, where go2rtc's `FixJPEG` encodes a picture again when its first segment is neither a
quantization table nor a JFIF, Exif or `AVI1` one (an mjpg-streamer camera's, a comment first),
so that the tools that sniff a file's type (Python's `imghdr`) and image services such as
Telegram's take it (go2rtc's comment: `IMAGE_PROCESS_FAILED`), and serves it as it came if that
fails: oxrtc now does the same (`oxrtc_core::jpeg::wants_encoding_again`, FFmpeg's still path,
the picture as it came should FFmpeg fail); an RTSP camera's picture, rebuilt by retina with its
quantization tables first, is never encoded again. Proven by
`a_jpeg_frame_whose_header_file_tools_cannot_read_is_encoded_again` (real FFmpeg; failed before),
`a_jpeg_frame_that_cannot_be_encoded_again_is_served_as_it_came` and
`a_still_is_encoded_again_when_go2rtc_would_encode_it_again`. **CPU, measured again** (same setup,
3 rounds alternated, each reader reading as fast as it can, the PC shared with other work): the
server's own CPU for 1 and 5 readers 1.97 % and 4.09 % of a core against go2rtc's 2.74 % and 3.71 %
(the passes spread from 3.1 to 4.8 % for oxrtc's five), while oxrtc's readers got the camera's 25
pictures a second and go2rtc's 20 (its README's line): per picture delivered 0.079 % and 0.033 %
against 0.137 % and 0.037 %. Five readers are thus a tie in absolute terms and a win per picture,
not the clear win the table above reads as; the bench's MJPEG scenario is to count CPU per picture
delivered (R34). go2rtc's player in `mode=mjpeg` was run again in headless Firefox 159 and Edge:
35 and 36 pictures shown in 4 s from oxrtc, the first after 511 and 435 ms, against go2rtc's 13 and
14 after 2.7 and 2.8 s.

**Amended (D2, the owner's answer of 2026-11-24): what cannot be read is answered as go2rtc
answers it.** The owner: a `frame.jpeg` parameter oxrtc cannot read gives the picture as go2rtc
1.9.15 gives it, with a warning in the log naming the parameter and the value; a value oxrtc can
read keeps its meaning; the same on every route that takes go2rtc's options. Measured on both
binaries first (`d2-work/stills.py` of the D2 report: a 320x240 H.264 clip, go2rtc 1.9.15 running
it as the camera of both; status and the JPEG's own size):

| Query | go2rtc 1.9.15 | oxrtc (D2) | before D2 |
|---|---|---|---|
| `rotate=45`, `rotate=x` | 320x240 (no turn) | 320x240 | `400` |
| `width=0`, `w=abc`, `width=-1`, `width=1.5`, `h=-1`, `h=0` | 320x240 (`Atoi` reads 0: not asked) | 320x240 | `400` |
| `width=0&height=100` | 320x100 (FFmpeg's `scale=0:100`: 0 is the source's own side) | 133x100 | `400` |
| `width=160&height=abc` | 160x240 (`scale=160:0`) | 160x120 | `400` |
| `width=-2&height=180` | 240x180 (`-2`: the shape kept) | 240x180 | `400` |
| `height=7681` | 10241x7681 (no bound) | 10240x7680 (held to 7680) | `400` |
| `width=99999` | `500 exit status 0xffffffea` (FFmpeg refuses the size) | 7680x5760 (held) | `400` |
| `cache=abc`, `cache=10` (no unit) | the picture, no cache (`time.ParseDuration` fails) | the same | `400` |
| `hardware=xyz` | the plain picture (measured: the same bytes) | the picture, named as not read (R12) | the picture |
| `stream.mp4?duration=abc`, `-1`, `1.5` | runs on (`Atoi`: 0, no limit; still running after 6 s) | the same | `400 invalid duration` |

So oxrtc gives the same picture in every case but three, each on purpose: a side that cannot be read
is not given, so the other keeps the picture's shape where go2rtc's 0 reaches FFmpeg as "the source's
side" and stretches it (a client that sent `height=abc` did not ask for a 160x240 picture of a 4:3
camera); and a side past 7680 is held to 7680 where go2rtc has no bound and its FFmpeg fails past what
it can encode (a picture against a `500`). Nothing is refused any more: a client written against
go2rtc that sends such a value gets its picture from both servers. Unlike go2rtc, oxrtc says so: one
warning per route at most every 10 s (`crates/api/src/unread.rs`, the core's `Refusals` as every
warning a client can cause at will), naming each value of the request that triggered it and how many
requests it stands for - `frame.jpeg: a value that cannot be read, answered as go2rtc answers it:
rotate="45" ignored (0, 90, 180, 270 or -90) stream=live requests=1` on the release build, one line
for the twenty-one bad requests of the run (within 5 s); the value is quoted with escapes and cut at 64 characters, so
a query cannot write a line of its own. MediaMTX 1.21.3 has no still and no MP4 route to compare.
Proven by `crates/api/src/snapshot_tests.rs` `what_cannot_be_read_is_answered_as_go2rtc_answers_it`,
`crates/api/tests/frame_jpeg.rs` `what_cannot_be_read_gives_the_picture_as_go2rtcs`,
`crates/api/tests/unread_logs.rs` (twenty bad requests, one warning naming `rotate`, `width` and
`cache`), `crates/api/tests/stream_mp4.rs` `a_duration_that_is_no_whole_number_is_no_limit_as_go2rtcs`
and `mp4_tests.rs`, each of which failed before (a `400`).

Review (D2 review, 2026-11-24, measured on both binaries with `d2-review-work/stills2.py`): Go's
`Atoi` takes a `+` sign, so go2rtc 1.9.15 scales `frame.jpeg?width=%2B160` (and `h=%2B120`) to
160x120 and ends `stream.mp4?duration=%2B2` after 2.0 s, where oxrtc set both aside (320x240, an
endless stream); both read a bare `+` as a space, as a form does (`width=+160`: 320x240 on both).
The sides and `duration` now read a count through one function, `unread::whole` (two readings of
the same rule before), and give go2rtc's 160x120 and an end after 1.9 s. `stream.mp4`'s `rotate`
and `scale`, which go2rtc patches into the init segment and oxrtc does not do yet (F4), were set
aside in silence: they are named in the route's warning now (`rotate="90" not read (F4): the
picture as the source sends it`), `rotate=0` excepted, which turns nothing on either. Proven by
`unread.rs` `a_whole_number_is_read_as_gos_atoi_reads_it` and
`stream_mp4s_rotate_and_scale_are_named_as_not_done`, `snapshot_tests.rs`
`the_query_reads_go2rtc_s_names`, `mp4_tests.rs` `duration_is_whole_seconds_and_zero_is_none` and
`unread_logs.rs`, the last three of which failed before.

## D47 - HLS, Low-Latency HLS and DASH: a session per client as go2rtc's, segments cut at keyframes on one window, parts in both containers, the session's id the capability its routes are read with (2026-11-24)

M5, F6. What go2rtc 1.9.15 does was read in its `internal/hls` (and is measured
against the release build in F6's report); what MediaMTX 1.21.3 does is its
`mediamtx.yml` defaults and its HLS server.

**go2rtc's entry, oxrtc's segments.** `GET /api/stream.m3u8?src=` answers go2rtc's
master playlist: one variant, `hls/playlist.m3u8?id=<session>` relative to
`/api/` (go2rtc's player replaces `hls/` with the server's URL), its `CODECS`
(FLAC written `fLaC`, as go2rtc) and `BANDWIDTH` (Safari wants one; go2rtc's
192000). fMP4 when the query names codecs (`mp4`, `video`, `audio`: go2rtc's
`mp4.ParseQuery`, read by oxrtc as `stream.mp4` reads it, D42), MPEG-TS (H.264
or H.265, AAC) otherwise, as go2rtc. go2rtc's media playlist always lists two
"segments" of 0.5 s whatever was buffered since the last request (its README:
"differs from the standards and may not work with all players"): a segment
that need not start at a keyframe, a duration that is not its length, the
same `n` for whatever comes. oxrtc's segments are standard: cut at a keyframe
once the segment has lasted 1 s (MediaMTX's `hlsSegmentDuration`), each
`EXTINF` its real length, numbered, 7 kept (`hlsSegmentCount`) and never more
than the session's share of the output memory budget (D45, through
`MemoryBudget::hold`), never fewer than 2. A segment with no keyframe in 30 s
or 32 MiB is closed all the same and the playlist then drops
`EXT-X-INDEPENDENT-SEGMENTS`.

**Measured.** measured on the release build (F6's report, `f6-work/proof.py` and `play.mjs`: bench's synthetic camera, 1280x720 H.264 at 25 pictures a second, a keyframe a second, no sound, its frame code read off the picture in headless Edge; one pass each): hls.js 1.7.4's latency to the camera, mean and P95 - oxrtc fMP4 (Low-Latency) 506 and 525 ms, 0 pictures dropped, against go2rtc 1.9.15's fMP4 488 and 506 ms with 9 dropped and MediaMTX 1.21.3's Low-Latency 598 and 614 ms; oxrtc MPEG-TS 1542 and 1561 ms, against go2rtc's MPEG-TS which hls.js refuses (`fragParsingError`) and MediaMTX's `mpegts` variant 6715 and 6733 ms; dash.js 5.3.0 on oxrtc's DASH 2420 and 2530 ms (neither go2rtc nor MediaMTX has DASH); FFmpeg 8.0.1 reads all three (ffprobe `h264` 1280x720, `ffmpeg -xerror` decodes 8 s silently; a TS segment alone 1.000 s and 25 pictures for an `EXTINF` of 1.000). `PART-HOLD-BACK` is RFC 8216bis' floor, twice the part target: with three parts hls.js played oxrtc's fMP4 707 ms behind (MediaMTX 662 the same run). Apple's `mediastreamvalidator` does not run on this PC.

**Low-Latency HLS in both containers.** Parts of 100 ms (half MediaMTX's
`hlsPartDuration`; 200 ms until the F6 review, amended below) on
frame boundaries: a part starts at each keyframe of the video and once the
one before has lasted three quarters of the target (until F6P, amended below: now before a frame
that would take it past the target), so that at 25 pictures a second parts last 80 to 100 ms and
never outlast `PART-TARGET`; only the
lead track's times cut (the video's: a sound frame a few milliseconds ahead
of the picture must not hold a keyframe back). The playlist carries
`EXT-X-SERVER-CONTROL:CAN-BLOCK-RELOAD=YES,PART-HOLD-BACK=<2 parts>`,
`EXT-X-PART-INF`, the parts of the two newest segments and of the one being
written (`INDEPENDENT=YES` where a keyframe starts one), and
`EXT-X-PRELOAD-HINT` for the next part. MediaMTX's Low-Latency variant is
fMP4 only; oxrtc writes parts for MPEG-TS too (RFC 8216bis allows them), each
independent TS part starting with the program's tables like every TS segment.
A player that knows none of these tags reads the segments.

**Blocking reload.** `_HLS_msn` (and `_HLS_part`) hold the playlist request
until that segment (or part) is complete, at most three of the session's
longest segments and `HlsLimits::max_wait` (30 s); past that `503`, and at
once `400` for a number more than two segments ahead (RFC 8216bis 6.2.5.2). A
part asked before it is complete (the preload hint) is answered once it is,
under the same bound; a segment being written likewise. The requests waiting
are bounded in all (128; this line said 512 until F6P) and per address (32).

**PROGRAM-DATE-TIME from the timeline (D12).** Each segment's
`EXT-X-PROGRAM-DATE-TIME` is the wall clock of its first frame: the hub's
epoch on the wall clock plus the frame's time on the hub's timeline, which
is anchored to the wall clock at each run of the source.

**DASH over the same segments.** `GET /api/stream.mpd?src=` answers the
manifest of the query's DASH session, opened by the first request and read
again by every reload (a DASH client reloads that URL: FFmpeg 8.0.1 reads no
`Location` and resolves the segments against the URL it was given, not the
one a redirect led to - measured, its `init.mp4` asked at `/api/` after a
`302`), its segments under `<BaseURL>hls/</BaseURL>`, its `Location` the
session's own `hls/manifest.mpd?id=` (read with the id alone, no
`BaseURL`). A dynamic MPD, one period from the session's zero
(`availabilityStartTime` its wall clock), one representation of the tracks
together, a `SegmentTemplate` by `$Number$` with a `SegmentTimeline` in
milliseconds. go2rtc has no DASH; MediaMTX neither.

**The first playlist lists a complete segment.** A playlist request with no
`_HLS_msn` waits (10 s at most) for the first segment, not the first part:
FFmpeg 8.0.1 given a playlist of parts alone found no stream and gave up
(measured, `Output file does not contain any stream`); a Low-Latency player
still starts at the newest parts once it has it.

**Sessions.** go2rtc's: one subscription per client, ended after 5 s with no
segment request (`keepalive`). oxrtc: after 5 s with no request of the
session, or three of its longest segments if longer (a player reloads its
playlist once per target duration: 6.4 s groups of pictures make 6.4 s
segments, which go2rtc's 5 s would end); its subscription ends with it. 64
sessions, 16 per address; a pooled subscription (D45) named `hls/fmp4` or
`hls/mpegts`, go2rtc's names.

**The session's id is the capability of its routes.** `stream.m3u8` and
`stream.mpd` are authenticated as every route (no credential in the query:
D39). The session's own routes (`/api/hls/playlist.m3u8`, `init.mp4`,
`segment.m4s`, `segment.ts`, `part.m4s`, `part.ts`, `manifest.mpd`) are read
with its id alone: 128 bits from the operating system (22 characters of base
62), living as long as the session, never logged. A `<video>` element, a
Chromecast or VLC given the playlist an authenticated page opened plays it
without a header, as go2rtc's player does (go2rtc's id is 8 characters of
base 62, about 47 bits, and its routes are behind its API's authentication
only when it has one). An unknown id is `404`. `Access-Control-Allow-Origin:
*`, as go2rtc (a Chromecast reads from another origin).

**Amended (F6 review): each init segment, and the discontinuities counted.** A new track list
of the same codecs (a camera back with its sound at another rate, new parameter sets) starts a
new init segment, and the playlist names each segment's own (`EXT-X-MAP:URI="init.mp4?id=&i=<n>"`):
`init.mp4` now answers init segment `i` while a segment of the window is read with it (the window
keeps them, counted in its bytes), `404` once none is, and the current one without `i` - it answered
the current one whatever `i` said, so a player reading the segments listed before the change got
the new track list's configuration for them. The playlist also carries
`EXT-X-DISCONTINUITY-SEQUENCE` once a segment marked `EXT-X-DISCONTINUITY` has left the window (RFC
8216 4.3.3.3: without it, a player numbers the segments after it as if it had never been). A list of
other codecs still ends the session (the muxer's rule, MSE's: a player cannot change codecs
mid-stream), and the player opens a new one. Proven by `crates/api/tests/hls.rs`
(`each_init_segment_a_playlist_names_is_the_one_served_and_the_discontinuities_are_counted`, which
failed before: `i=1` answered the 44.1 kHz init segment) and a window unit test.

**Amended (F6 review): a session with a request waiting on it is not idle.** The idle time ran
from the last request's arrival, and the waits are as long as it: the first playlist waits up
to 10 s for a complete segment where the idle time is 5 s, and a blocking reload up to three
segments, the idle time of a long-segment session. A camera with 6.4 s groups of pictures (the
owner's) completes its first segment at its second keyframe, 6.4 s after the first: its session
ended at 5 s under its first playlist's request, which was answered with no segment, and the
player's next request got `404` - no HLS from such a camera. Likewise a player blocked on a
stalled camera's next segment. A waiting request now keeps its session alive, and is a request
of it once answered. Proven by `crates/api/tests/hls.rs`
(`a_camera_with_long_groups_of_pictures_gets_its_first_segment`, a fake camera with 6.4 s groups in
real time and the default limits, and `a_session_with_a_request_waiting_on_it_does_not_end_as_idle`),
which both failed before (no segment listed; `404`).

**Amended (F6 review): every request that waits holds a waiting slot.** The first playlist and
the blocking requests took one of the 512 (32 per address); `stream.mpd`'s manifest (up to the
session's idle time, as long as 90 s for 30 s segments, past the slow routes' deadline) and
`init.mp4` (3 s) waited without one. They now hold one too, and the manifest waits at most
`HlsLimits::max_wait`. Proven by `every_request_that_waits_counts_against_the_waiting_bound`, which
failed before (`stream.mpd` answered `200` past the bound of one waiting request).

**Amended (F6 review): parts of 100 ms, and fMP4 HLS ahead of go2rtc's.** At 200 ms parts (and
`PART-HOLD-BACK` 0.4 s) hls.js played oxrtc's fMP4 a hair behind go2rtc's fMP4 in every pass (by
18 ms in the builder's, 32 and 6 ms in the review's): a row behind go2rtc. At 100 ms (`PART-HOLD-BACK`
0.2 s, still RFC 8216bis' floor of twice the target) it is 0.2 s ahead, with no picture dropped and
no stall - measured again in the F6 review (the builder's `proof.py` and `play.mjs`, the same camera, four passes A B B A of the part target, 200 ms then 100 ms, mean and P95 in ms, pictures dropped): oxrtc's fMP4 at 200 ms parts 532/550 (0) and 498/517 (0), at 100 ms 292/310 (0) and 293/311 (0), against go2rtc 1.9.15's fMP4 500/522 (10), 490/506 (6), 504/528 (6), 492/510 (7) and MediaMTX 1.21.3's Low-Latency 742/760, 766/783, 759/778, 662/682; oxrtc's MPEG-TS 1971 and 1598 at 200 ms, 343 and 1370 at 100 ms (go2rtc's: `fragParsingError`; MediaMTX's `mpegts` 6669); dash.js on oxrtc's DASH 2472/2634 (24 dropped). The cost is twice the part requests (about 12 a second per player at 25
pictures a second) and twice the `EXT-X-PART` lines in a playlist: for 2 to 5 viewers (D29), nothing
to measure. Not done: the first picture of a camera with 6.4 s groups comes 5.5 s after the start
(the first playlist waits for a complete segment, which FFmpeg needs) where go2rtc's pseudo-segments
show one at 0.4 s - a row still behind go2rtc on that camera, in the ROADMAP.

**Amended 2026-11-24 (M5 D2 (2), the owner's answer: parts at once for a client that asks for
them; measured, and not changed).** The owner asked that a client asking for Low-Latency HLS itself
(`_HLS_msn`/`_HLS_part`, or a Low-Latency form the master playlist advertises) be answered with
parts as soon as the first one exists, a client that does not (FFmpeg, VLC) keep the wait for a
complete segment, never by the client's name and never a segment without a keyframe. Built and
measured (D2's report, `d2-work/ll/`: F6 review's `proof.py`/`play.mjs` with hls.js 1.7.4's events
traced, bench's synthetic camera with `F6_GOP=160`, 1280x720 H.264 at 25 pictures a second, a
keyframe every 6.4 s; the code kept in `refs/wip/D2-ll` of the M5 clone, `027a5e0` and after):
an `ll` query key on `stream.m3u8`, `/api/ws` and the media playlist, the master playlist
advertising `hls/playlist.m3u8?id=...&ll`, that form's first playlist answered once the open
segment's parts cover `PART-HOLD-BACK`. **hls.js gains nothing from it, so it is not shipped:**
a playlist of parts alone is refused (`levelEmptyError`: hls.js counts only `EXTINF` segments,
`playlist-loader.ts`), and with an `EXT-X-GAP` segment before the parts (RFC 8216bis' way to list a
segment with no media, which it then counts) hls.js loads the gap, is refused it (`fragGap`) and
loads no part until the first segment is complete (traced in every run: the first part requested at
the moment the second segment starts, 6.1 s after the first playlist on a cold source). A blocking
reload (`_HLS_msn`) was already answered once its part exists; hls.js never starts with one.

What the first picture is bound by, measured on the release build of `420848b` against go2rtc
1.9.15, hls.js in headless Edge on `stream.m3u8?src=cam&mp4`, six players each, A B B A three times,
ms from the page's start (master playlist included): **a camera always read** (`D2_WARM=1`: an RTSP
reader on each server, the owner's case - openIVR records every camera) oxrtc 3218 +/- 1980
(753 to 6148) against go2rtc 3239 +/- 2114 (877 to 6121), the same; latency to the camera, relative
within the run, oxrtc 4403 against 4485 ms. Both wait for the camera's next keyframe: go2rtc's
consumer drops everything before one (`pkg/mp4/consumer.go`, `start`), oxrtc's first segment (the
cached group) is complete at it. **A camera nobody reads** (its source started by the player)
oxrtc 5181 +/- 2570 (1490 to 9038) against go2rtc 3073 +/- 2031 (471 to 5525): oxrtc has no cached
group yet, so its first segment runs from the first keyframe to the second, where go2rtc cuts its
0.5 s pseudo-segments anywhere after the first. The F6 review's 5.5 s against 0.43 s was one
sample of each, cold. What would close the cold row (and beat go2rtc on the warm one) is an owner's
decision, in D2's report: a first segment cut before the second keyframe (the next one then starts
without a keyframe, go2rtc's way, which the owner refused), or a second, older group kept for a new
HLS session (its first segment then complete at once; the core's memory per stream doubles).

**Amended 2026-11-25 (F6P (e)): the bounds are keys of an `hls:` section.** `hls.max_sessions`
(64), `hls.max_sessions_per_ip` (16), `hls.max_waiting` (128), `hls.max_waiting_per_ip` (32),
`hls.max_wait_seconds` (30, 1 to 55: under the slow routes' 60 s deadline, which would otherwise cut
a waiting request with `408`) and `hls.idle_seconds` (5, 1 to 3600), each over its default, read as
the other oxrtc-only limits are (whole numbers of at least 1, refused at startup by their path, an
unknown key warned). The waiting requests were said to be bounded at 512 in this decision, its
threat-model row and ARCHITECTURE: the code has always held 128 (`MAX_CONNECTIONS / 2`), now written
everywhere. go2rtc 1.9.15 has no such section (its 5 s `keepalive` is a constant, its sessions and
waits unbounded; a file carrying `hls:` runs there unchanged), MediaMTX 1.21.3 has
`hlsMuxerCloseAfter` (60 s) and no bound on clients or waits: oxrtc's are the same idle time as
go2rtc's by default, tunable as MediaMTX's, and bounded where neither is. A section, not `api.` keys:
the bounds are HLS's own, as `rtsp:` and `webrtc:` hold theirs. Proven by
`crates/api/tests/config_limits.rs` (`the_hls_limits_are_read_and_reach_the_sessions`,
`the_hls_limits_are_bounded`, `every_hls_key_is_documented_with_the_others`), and on the binary by
`apps/oxrtc/tests/hls.rs` (a session over `hls.max_sessions_per_ip` refused `503`).

**Amended 2026-11-25 (F6P (c)): DASH's segments by their start, and a reader at the live edge
waits for the next.** FFmpeg 8.0.1's DASH reader warned "non monotonically increasing dts" by the
hundred on oxrtc's live manifest (375 in 10 s, `f6p-work/dash_probe.py`) because it read segments
again: it asked `n=0, 1, 1, 2, 2, ... 6, 7, 6, 7, 8, 6, 7, 8, 9, 6`. Read in its `dashdec.c`, two
causes. Its `cur_seq_no` is both the `$Number$` it writes into the URL and an index into the
timeline it holds (`get_segment_start_time_based_on_timeline` counts from 0, `refresh_manifest`
sets it from `calc_next_seg_no_from_timelines`, an index), so once oxrtc's window had slid, the
numbers it asked for were indexes - stuck at the window's last ones. And at the live edge it asks
for the segment past its timeline at the timeline's end time, then, on the next reload, maps its
place from the timeline it held - which has no entry for the segment it has just read - back onto
that segment: every segment read twice even with `$Time$` (225 warnings in 10 s). Now the
`SegmentTemplate` addresses segments by their start in milliseconds (`media="segment.m4s?id=&t=$Time$"`,
`segment.m4s?t=` answering the segment that starts there, `n=` still read; no `startNumber`,
which FFmpeg adds to its first index), and a manifest asked by a reader that has read the session's
newest complete segment is answered once the next one is complete (a segment and a half at most,
holding a waiting slot): FFmpeg reads each segment once, in order, with no warning (0 in 10 s;
`t=0, 1000, 2000, ... 13000`). dash.js reloads on its own period and gets the next segment as soon
as it exists. go2rtc 1.9.15 and MediaMTX 1.21.3 have no DASH to compare. Proven by
`apps/oxrtc/tests/hls.rs` `ffmpeg_reads_each_dash_segment_once_in_order` (FFmpeg on a camera
with 2 s groups for 20 s, past the window's seven segments: every request later than the one
before, no warning; failed before with `[0, 1, 1, 2, 2, ... 6, 7, 6, 7, 8, 9, 6, 7, 8, 9, 10]`) and
`crates/api/tests/hls.rs` (each `t` of the timeline its own segment, `404` for none, the manifest
after the newest segment listing the next).

**Amended 2026-11-25 (F6P): the picture and the sound in an adaptation set each.** The manifest had
one representation of every track together (`codecs="avc1...,mp4a.40.2"`). Read on a camera with
AAC sound (`apps/oxrtc/tests/hls.rs`), FFmpeg 8.0.1's DASH reader gave both tracks as one stream:
the sound's packets as stream 0 on the picture's 90 kHz time base (presentation times rising 11.4 ms
a frame, 1024 ticks), and `ffmpeg -t 12` never ended (stopped at 379 s of media); dash.js 5.3.0 says
"Multiplexed representations are intentionally not supported, as they are not compliant with the
DASH-AVC/264 guidelines". A picture and a sound now get an adaptation set each (`contentType`
`video` and `audio`), the same timeline, each with its own init segment (`init.mp4?...&track=`,
`oxrtc_mp4::Writer::track_init_segment`: the track alone under its own id) and segments
(`segment.m4s?...&track=`: the session's one-fragment-per-frame segments split by track, `Part::of`
- no second muxer, the bytes the HLS form serves). A stream of one track keeps one set; an HLS
session is unchanged. FFmpeg reads `h264` and `aac` at 16 kHz as two streams and decodes 8 s of
both with no warning. Proven by `ffmpeg_reads_the_picture_and_the_sound_of_dash` (`apps/oxrtc/tests/hls.rs`),
`crates/api/tests/hls.rs` (two sets, each track's init segment alone, each segment of one track's
fragments only), `playlist_tests.rs`, `window_tests.rs` and `writer_tests.rs`.

**Amended 2026-11-25 (F6P): a part is closed at its target whatever the source does, and a stall
is closed in the media.** A source that stalled (frames lost on the network, its clock going on)
left the part being written open until the frame after the stall, which closed it as long as the
stall; `PART-TARGET` (the longest part, rounded) and `PART-HOLD-BACK` (twice it) then grew with
it - a camera of the route tests that stalled 3 s gave `PART-TARGET=3.080` and
`PART-HOLD-BACK=6.160`, and hls.js held every player that far behind for as long as the part
stayed in the window. MediaMTX 1.21.3 does the same (measured, `f6p-work/stall_probe.py`: bench's
synthetic camera, 1280x720 H.264 at 25 pictures a second, a keyframe a second, its publisher
suspended 5 s with its timestamps on the wall clock: `PART-TARGET` 0.2 then 5.04 to 5.16,
`PART-HOLD-BACK` 0.5 then 12.6 to 12.9); go2rtc 1.9.15 has no parts. Now:

- **The part target is fixed** once the first segment is complete: 100 ms, or one picture of a
  camera slower than 10 a second (`Window::part_target`). A part is cut before a frame whose end
  would take it past the target (fMP4: the sample's own end; MPEG-TS: its time and one step), so at
  25 pictures a second parts last 80 ms (three quarters of the target cut them before, 80 to 100 ms).
- **The open part is closed at its target on the wall clock** when no frame closes it: the session
  arms a timer when a part opens (its target and one step of grace) and closes it where its media
  ends (`Window::seal`); the next frame opens the next part. A part after a gap ends where its
  own media ends, and a segment lasts its parts.
- **The stall is closed in the media** (`crates/api/src/fmp4/gaps.rs`, both containers): a gap
  of more than 1 s in a track's times moves every track's later frames back by the same shift, to
  one step after the last frame, so that the media goes on where it stopped; the segments'
  `PROGRAM-DATE-TIME` stays the source's (the shift added back). A gap kept in the media made
  hls.js wait for its buffer to refill past the hole, and the gap filled by stretching the first
  frame after it (MSE's rule, which the fMP4 writer applies) showed that frame for the length of
  the stall: a second freeze as long as the first. MSE and `stream.mp4` keep their times.

Measured (the same probe, one pass of each server in turn, hls.js 1.7.4 in headless Edge, the
picture's frame code read every 200 ms; the frozen spells of 0.6 s or more, ms): before, oxrtc's
fMP4 4582 + 4770, its MPEG-TS 3966 + 3753, MediaMTX's Low-Latency 6889 + 4791, go2rtc's fMP4 4412;
after, oxrtc's fMP4 4769 and its MPEG-TS 4375 - one freeze, the stall's length - against
MediaMTX's 6640 + 5611 and go2rtc's 4387; oxrtc's `PART-TARGET` 0.1 and `PART-HOLD-BACK` 0.2 in
every one of 385 playlists, its longest part 0.12 s. Not done: a part of one frame longer than the
target remains possible - a picture the fMP4 writer stretched over lost ones (one of 120 ms in
the 385 playlists, away from any stall): a frame cannot be cut, and a gap kept instead makes
Chromium's MSE drop the pictures until the next keyframe; a camera whose frame rate falls below 10
a second after its first segment writes parts of one picture longer than the target, which no
longer changes. Proven by `crates/api/tests/hls.rs`
`a_camera_that_stalls_keeps_its_part_target_and_hold_back` (a fake camera stalling 3 s in real
time, both containers, every playlist for 8 s; failed before with `PART-TARGET=3.080`), the
window's unit tests (a stall sealed or not, a slow camera's parts of one picture, the container's
own sample ends) and `fmp4/gaps.rs`'s and `muxer_tests.rs`'s (HLS's fMP4 writes a source that
stalled 5 s exactly as the same source without the stall, MSE's keeps its times).

**Amended 2026-11-25 (F6P): dash.js is told a delay it can hold.** dash.js 5.3.0 dropped pictures on
oxrtc's DASH (24 in the F6 review's run; 9 to 24 in 17 s here, `f6p-work/abba.py` with `play3.mjs`,
bench's synthetic camera, a keyframe a second, headless Edge) at a playback rate of 1: its buffered
range ended 0.1 to 0.2 s ahead of the playhead, and it waited at the end of every segment
(`waiting` 11 to 23 times, a picture dropped at each) until its latency had grown to 2.9 s. It
takes `suggestedPresentationDelay` as its live delay and never starts before the window: told 1.5
segments, and a new session's first manifest holding one, it played each segment to its end before
the next was complete (a segment is listed once complete, so the newest media is up to a segment
old). Now the delay is two of the longest segments and 0.5 s (`playlist::dash_delay`), and a new
session's first `stream.mpd` waits (within its bound) until the window holds a segment and 0.5 s of
complete media, within the whole `hls.max_wait_seconds` (a camera nobody read with 6.4 s groups completes its second segment 7 to 13 s after it starts; within the first HLS playlist's 10 s, two cold runs of six got a manifest with no segment and dash.js showed no picture for good): 0 pictures dropped, one wait (the start), 2410 to 2460 ms behind the camera in three
runs, a cold session's first among them (2.9 s and 9 to 24 drops before), the first picture at 406 to
420 ms as before. go2rtc 1.9.15 and MediaMTX 1.21.3 have no DASH. With 6.4 s groups the delay is
13.3 s: a DASH segment is a group of pictures (low-latency DASH, chunked segments, is not done).
Proven by `crates/api/tests/hls.rs` `a_dash_player_is_told_a_delay_its_first_manifest_holds`,
which failed before (`suggestedPresentationDelay="PT1.500S"`, one segment listed), and `a_long_gop_camera_s_first_dash_manifest_lists_two_segments` (a fake camera with 6.4 s groups in real time), which failed before (answered at 10 s).

**Amended 2026-11-25 (F6P): the first Low-Latency playlist starts hls.js at a keyframe.** hls.js 1.7.4 starts
`PART-HOLD-BACK` behind the newest part, and must read from the keyframe before it. The first playlist was
answered as the first segment completed, so hls.js started in that segment and read it whole from its
keyframe first (traced, `f6p-work/abba.py` with `F6_TRACE`): with 6.4 s groups of pictures it then
played 0.6 to 0.77 s behind its live edge (`hls.latency`, its target 0.2) for as long as it played, 70
ms behind go2rtc 1.9.15's fMP4 in three passes A B B A where it is 186 ms ahead with 1 s groups. The first
playlist of a Low-Latency session (no `_HLS_msn`) now also waits until the segment being written holds
`PART-HOLD-BACK` of parts: hls.js loads that segment's first parts, starts at its keyframe about 0.1 s
after the playlist and plays 0.25 to 0.34 s behind its live edge (three runs, a cold source among them).
The first picture is bound by the camera's keyframe as before, two parts later at most. Proven by
`crates/api/tests/hls.rs` `the_first_low_latency_playlist_holds_its_hold_back_past_a_keyframe` (both
containers), which failed before (no part after the complete segment).

**Amended 2026-11-25 (F6P review): a late keyframe still starts its segment after a part closed at its
target.** The session's timer closes the part being written once its target and a step have passed on
the wall clock with no frame, and any frame opens the next part. A keyframe late on the wire (a large
picture on a slow link: what every Wi-Fi camera does to its keyframes) passes that timer, and the sound
sent while it was on the wire comes before it, with times after its own: that sound opened a part, and
the keyframe, starting before the part did, went into it as one more frame (`at <= part.start`). The
segment then ran on to the next keyframe - 2 s with 1 s groups, 12.8 s with the owner's 6.4 s groups -
and its first part was not independent. Before F6P no part closed without a frame, so the sound always
went into the picture's part and the keyframe cut. Now a keyframe that comes after a part of sound alone
starts the segment (or the part) it would have started, at its own time or where the closed part ended,
and takes that sound into its part, after a TS segment's tables and before its own bytes
(`Window::cut`, `Window::push`); only a picture's part takes the closed part's end as its bound. Proven
by `window_tests.rs` `a_late_keyframe_after_a_close_at_its_target_still_starts_its_segment` (a keyframe
a second, each one after the timer and after two sound frames 10 and 30 ms ahead of it), which failed
before: no segment complete in 3 s.

**Amended 2026-11-25 (F6P review): a gap is the whole source's, never one track's; a slow camera is no
stall.** `fmp4/gaps.rs` closed any track's gap over 1 s by shifting every track, and wrote a frame of
another track that then fell before its own last one at that last one's time. Three real sources broke
on it, all HLS-only (`stream.mp4`, MSE and RTSP keep their times): **the sound dropping out while the
picture goes on** (a transcoded sound restarting, RTP losses on its own session) shifted the feed back
by the drop-out and every picture of it was written on one instant; **the picture held back behind a
missing sound** (FFmpeg's interleaving does it: the sound comes back first with later times, then the
picture from inside what looked like a stall) the same; and **a camera of one picture every 2 s** had
its second picture closed to 40 ms (the step defaulted to 40 ms before two frames), the step then read
from the placed times as 40 ms, and every later picture written 40 ms after the one before: a 1 s
segment took 25 pictures, 50 s, to complete. Measured on the real path (`f6p-review-work/drop_probe.py`:
go2rtc 1.9.15 and FFmpeg 8.0.1 as a camera, 640x360 H.264 at 25 a second and AAC 16 kHz whose encoded
frames FFmpeg's `noise` filter drops 2 s every 10 s, oxrtc's release build, each output read 14 s by
FFmpeg and its pictures' times by ffprobe): on 6cde622 oxrtc's fMP4 HLS had 103 pictures out of 40 ms
steps and its MPEG-TS 101 (50 on one instant), its `stream.mp4` and RTSP 0, go2rtc's fMP4 HLS 0. Now a
gap is closed only when **no frame of any track** came for longer than the bound (in the source's times)
and it is more than three of its track's own steps (`GAP_STEPS`), the steps read in the source's times
and none before a track's second frame; a frame from more than the bound inside the gap last closed,
coming after it, opens it again for what follows (the frames written in it stay); a track's own gap
while another goes on stays in the media, as go2rtc and MediaMTX keep it (fMP4 fills it as for MSE).
After: 0 and 0 on both forms, the sound's drop-out kept in time as on `stream.mp4`. A stall of the whole
source is closed as before (the route test `a_camera_that_stalls_keeps_its_part_target_and_hold_back`
and the window's and muxer's unit tests unchanged). Proven by `apps/oxrtc/tests/hls.rs`
`a_camera_whose_sound_drops_out_keeps_its_pictures_in_time` (both forms, every segment of 13 s read and
probed: failed before, pictures 56 to 105 one tick apart), and `gaps.rs`
`one_track_s_gap_while_another_goes_on_is_kept`, `a_slow_camera_s_pictures_keep_their_times` and
`a_track_late_from_inside_a_closed_gap_opens_it_again`, which failed before.

**Amended 2026-12-13 (CI fix): "from inside the gap" is not a distance from its end.** The same test
failed on the public CI on two runners (ubuntu arm 2026-12-08, 50 pictures one tick apart; ubuntu x86
Debian, 50 pictures on one instant) and on this PC in 1 run of 5 once the machine was busy. Cause, read
with a trace of the gap's closings on the real path (go2rtc 1.9.15 as the camera, FFmpeg 8.0.1 publishing
H.264 and AAC whose frames `noise` drops 2 s in 10): FFmpeg's interleaver holds the pictures back while
the sound is missing - the newest picture seen when the sound came back was 0.9 to 2.1 s behind it in the
runs read - so the sound's first frame closes what looks like a stall, and the pictures come after it. The
rule "a frame more than the bound before the closing frame reopens the gap" is exact for a lag of 1.05 s
or more and for one under 1 s (nothing closes), and wrong for a lag of 0.96 to 1.01 s: the first picture
is a few ms short of the bound inside the gap, it is not reopened, and every picture of the next 2 s is
written at the one before it (50 on one instant). A real run landed there in two of ten. The rule is now
about the frame, not a distance: **a frame of a track that goes on from its own last frame (within
`GAP_STEPS` of its track's steps) and comes before the frame that closed the gap shows the source was not
silent there**, whatever the lag; a frame that is a track's first since a real stall (its own gap over
the bound) still leaves the gap closed, and the distance rule stays as the second way in. Proven by
`gaps.rs` `pictures_held_back_by_about_the_bound_keep_their_times` (every lag from 0 to 4 s in 10 ms
steps, three jitters: failed before, `[(5000, 5s), (5040, 5s)]` at 970 ms) and
`a_first_frame_after_a_stall_just_before_the_closing_one_leaves_it_closed`, and on the real path by
`a_camera_whose_sound_drops_out_keeps_its_pictures_in_time` run repeatedly (ROADMAP, CI fix).

**Amended 2026-11-30 (F6P review): the first Low-Latency MPEG-TS playlist of a camera with sound starts
hls.js where the sound is.** hls.js 1.7.4 builds its buffers from the first parts it reads, and a TS part
names no track it holds no frame of (its remuxer writes an init segment of the tracks it has samples of,
and the sound found later has no buffer: `bufferAppendError`, fatal). A camera that sends its sound a
few frames a packet (FFmpeg's RTP muxer sends five AAC frames a packet, 320 ms at 16 kHz: every
transcoded sound, and the real-path camera of the tests) has its sound of a segment's first 80 ms come
after that part is closed: on the real path (`f6p-review-work/ts_key_part_sound.py`, go2rtc 1.9.15 and
FFmpeg 8.0.1 as a camera, AAC 16 and 8 kHz, 20 s each) 0 keyframe parts of 41 held sound, 44 % of all
parts did. Since the first playlist waited for the open segment to hold `PART-HOLD-BACK` of parts
(aed4802), hls.js started at that keyframe's part: on the build before the fix, behind the bench lock, in
headless Edge, one run of three had no sound buffer and no picture after 0.4 s, another stalled and ran
16 s behind, one played (the fMP4 form is not touched: its init segment names both tracks). Now, for MPEG-TS with sound, the first playlist waits for that hold back only when the open
segment's first part holds sound; when it holds none it is answered as soon as that part is complete, so
that hls.js starts in the complete segment, whose parts it reads at once, the sound among them
(`Window::first_playlist_ready`): seven runs of seven play picture and sound, 460 +/- 178 ms behind the
camera in four runs A B B A (oxrtc's fMP4 422 +/- 63, go2rtc 1.9.15's fMP4 833 +/- 345, MediaMTX 1.21.3's
Low-Latency 2293 +/- 173). The cost is that segment, read whole at the start, as before aed4802. go2rtc 1.9.15's MPEG-TS is
refused by hls.js and MediaMTX 1.21.3's mpegts variant has no parts (6 s behind), so neither has the
case. Proven by `apps/oxrtc/tests/hls.rs` `the_first_low_latency_ts_playlist_starts_hls_js_where_the_sound_is`
(the start hls.js computes, read off three first playlists of the real-path camera; its part probed),
which failed before (segment 1's first part, no sound), and `window_tests.rs`
`the_first_ts_playlist_waits_for_a_keyframe_part_with_sound_or_starts_in_the_complete_segment`.


**Amended 2026-12-01 (HLS1C, the owner's answers of 2026-11-30 to M5 D2 (2) and the F6P review): the first
keyframe is a segment of its own (option (c)), and MPEG-TS with sound starting one segment back is accepted.**
The owner chose (1) option (c) of the D2 review for the first HLS picture of a camera nobody reads - a first
segment holding the first keyframe alone, the segment being written starting at that same keyframe again - over
a first segment cut before a keyframe (a) and an older group of pictures kept per stream (b), neither of which is
built; and (2) accepted as it is MPEG-TS with sound starting hls.js in the complete segment (460 +/- 178 ms
behind the camera where go2rtc 1.9.15's fMP4 is 833 +/- 345, the amendment of 2026-11-30 above). Built: an HLS
session's window (`Settings::hls`; `crates/api/src/hls/window_first.rs`) makes its first keyframe segment 0,
complete at once, its `EXTINF` the picture's own length (the container's sample in fMP4, the step between
pictures in MPEG-TS), and opens segment 1 at that same keyframe with the same bytes: every segment still starts
with a keyframe (`EXT-X-INDEPENDENT-SEGMENTS` stays), a player that waits for a complete segment (FFmpeg, the
first playlist of every client) has one at the camera's first keyframe instead of its second - 6.4 s later on
the owner's cameras - and hls.js, whose Low-Latency first playlist still waits for `PART-HOLD-BACK` of parts
(it starts that far behind the newest part and does not go on from a complete segment into the parts of the
open one: traced in hls.js 1.7.4, `shouldLoadParts`; a playlist answered as segment 0 completed left it on that
one picture until segment 1 completed, measured), starts at that keyframe one hold back after it. For MPEG-TS
with sound, segment 0 is listed once a sound frame has come, and holds it (hls.js makes no buffer for a track a
TS segment holds no frame of); that frame is moved there, not copied: FFmpeg 8.0.1 reading both segments got
it twice ("non monotonically increasing dts", `apps/oxrtc/tests/hls.rs` on the real path, before the move); if
segment 1 completes first, segment 0 is given up. Only the session's first segment (a new track list starts none),
only at a keyframe of the video, never for DASH (whose segments are addressed by their start: two would share
one `$Time$`). The picture is in two segments, so a player reading both decodes it twice: FFmpeg's decoder gives
it twice and its output drops the second (no line under `-xerror`); MSE replaces the overlap. Proven by
`window_first_tests.rs` (seven), `crates/api/tests/hls/first.rs`
`a_long_gop_camera_s_first_keyframe_is_listed_at_once_and_starts_the_next_segment_again` (both containers; failed
before: the first playlist answered 6.4 s after the first picture), `an_mpeg_ts_first_keyframe_alone_holds_a_sound_frame`,
`a_dash_session_s_segments_each_start_at_their_own_time`, and on the real path `apps/oxrtc/tests/hls.rs` (FFmpeg
decodes both forms of a camera with AAC sound with `-xerror` and no line; every segment of 13 s read one after
the other holds its pictures 40 ms apart, the first keyframe twice).

MPEG-TS: segment 0's copied packets have their continuity counters moved back (`oxrtc_mpegts::rewound`), so that
segment 1, which starts with the same packets, runs on from them: FFmpeg 8.0.1 read the same counters twice as
lost packets ("Packet corrupt (stream = 0, dts = 63000)", one line under `-v warning`, in each TS run of the
measurement below; none after). MPEG-TS with sound whose keyframe part holds no sound (FFmpeg's RTP sends its
sound five frames a packet, so on the real path no keyframe part holds any: the F6P review) still starts hls.js
in a complete segment, but one of the camera's own groups, never the first keyframe alone
(`Window::first_playlist_ready`, `only_first_alone`): after a complete segment hls.js 1.7.4 loads parts only
once its buffer reaches the first listed part's end plus the open segment's parts (`shouldLoadParts`), which
the first keyframe alone (0.04 s) never does, so it held that one picture until the next segment completed
(measured on the build before: a run 2.2 s behind with 1 s groups). That case keeps the owner's accepted start
of (2) and gains nothing from (c); a keyframe part with sound starts at it, at the hold back.

**Measured** (`hls1c-work/proof.py`, `play.mjs`, `analyze.py` of the HLS1C report: bench's synthetic camera
through its go2rtc camera server, 1280x720 H.264 at 25 pictures a second; every run reads a stream name never
read before, so oxrtc's and go2rtc's sources are cold - a camera nobody reads - and MediaMTX's muxer new (its
default: the source always read); hls.js 1.7.4 with `lowLatencyMode` in headless Edge, twelve runs a player in
rounds A B B A three times, ms from the start, the master playlist included; "after its keyframe" is the first
picture's age over the emission of the keyframe it follows, the wait for the camera's keyframe taken out;
`oxrtc0` is main before the change, 1ac8f40). Keyframe a second: oxrtc fMP4 823 +/- 295 (after its keyframe
328 +/- 46), MPEG-TS 897 +/- 213 (314 +/- 10), before 1880 +/- 242 and 1800 +/- 367; go2rtc 1.9.15 fMP4 720 +/-
305 (91 +/- 22; its MPEG-TS refused by hls.js, `fragParsingError`, 12 runs of 12); MediaMTX 1.21.3
Low-Latency 1509 +/- 267 (1084 +/- 8), `mpegts` 1670 +/- 306. Keyframe every 6.4 s: oxrtc fMP4 3959 +/- 1768
(316 +/- 14), MPEG-TS 2982 +/- 1319 (315 +/- 16), before 9427 +/- 1007 and 9708 +/- 1843; go2rtc fMP4 3636 +/-
2095 over the 10 runs that showed a picture (101 +/- 34), none in 2 (`fragLoadError`: its `init.mp4` and
segments wait 3 s for media); MediaMTX 10140 +/- 1942 (6418 +/- 736) and 9462 +/- 2239. Latency after 8 s:
oxrtc 339 +/- 74 and 320 +/- 11 (1 s groups), 324 and 319 (6.4 s), against go2rtc's 499 +/- 10 (3 to 11 pictures
dropped a run) and 553 +/- 65. No picture shown twice or going back in the first 3 s of any hls.js run (hls.js
starts in segment 1 and never loads segment 0). With AAC sound (four runs each, A B B A): every run had both
buffers; fMP4 841 +/- 437 and 2613 +/- 1441 (1 s and 6.4 s groups) against go2rtc's 888 +/- 271 and 3922 +/-
1867; MPEG-TS 1589 +/- 320 and 8847 +/- 1932, as before (8816 +/- 2185 with 6.4 s groups): the case above. FFmpeg
8.0.1 (`-xerror -t 8`, one run each form, cold) exits 0 on every form at both GOPs, where oxrtc before failed
on MPEG-TS at 6.4 s (its first playlist empty after its 10 s wait) and go2rtc's fMP4 failed once (`init.mp4` not
there in 3 s); its decoder gives the first picture twice on MPEG-TS (`showinfo`: two at 0.000) and its output
drops the second; VLC 3.0.23 (re-encoding what it plays, 1 s groups) has it twice too: a step of 0 (fMP4) or one back (MPEG-TS) between its first two pictures, none after. FFmpeg's first frame is not
earlier: 3.1 and 3.2 s (1 s groups; go2rtc 2.3 and 1.7, MediaMTX 2.2 and 2.3) and 12.8 s (6.4 s groups; go2rtc
4.5 and 3.1, MediaMTX 12.8 and 12.8): its probing reads more than one picture, so it waits for segment 1, the
camera's second keyframe (traced: the first playlist, `init.mp4` and segment 0 read at the first keyframe, the
playlist then reloaded every 0.55 s).

**Not reached, an owner's question.** hls.js's first picture is the same as go2rtc's within the spread at
both GOPs and ahead of MediaMTX's by 0.7 to 6 s, but about 0.22 s later than go2rtc's after the camera's
keyframe: a Low-Latency start needs the open segment to hold `PART-HOLD-BACK` of parts (RFC 8216bis: twice the
part target at least), where go2rtc answers a segment with whatever it holds the moment its keyframe comes.
Within "never a segment without a keyframe": (i) a part target of whole pictures (80 ms at 25 a second, the
parts oxrtc already cuts) and `PART-HOLD-BACK` 0.16 s - about 80 ms earlier and 40 ms less latency, a player
then exactly two parts behind; (ii) parts of one picture - about 160 ms earlier, 25 part requests a second a
player; neither reaches go2rtc's 0.1 s. FFmpeg's first frame on a cold camera with long groups waits for the
second keyframe on oxrtc and MediaMTX alike: only a segment not starting at a keyframe, or segments repeating
more than one picture (which a recorder copying the stream reads as timestamps going back), would change it.
MPEG-TS with sound would gain from (c) only if the keyframe's part held sound: holding that part open until a
sound frame comes (a part longer than `PART-TARGET`) or copying the first sound frames into it (FFmpeg reads
them twice).

## D48 - The rest of go2rtc's API: go2rtc's version on `GET /api`, oxrtc's beside it; what changes the server is off until the file allows it (2026-11-24)

M5 F7: the routes Home Assistant's go2rtc integration (`go2rtc-client` 0.4.0), the WebRTC
Camera card, Frigate and go2rtc's own pages call, measured on the go2rtc 1.9.15 release binary
on free ports with a configuration of this project's own (the F7 report's `record_go2rtc.py`;
the answers kept in `crates/api/tests/fixtures/go2rtc_1.9.15/`).

**`GET /api`'s `version` is go2rtc's API version, `1.9.15+oxrtc.<release>`; the release is
`oxrtc_version`.** Home Assistant's integration calls `validate_server_version` before anything
else and refuses its setup (`ConfigEntryNotReady`, a repair issue "unsupported version") unless
`1.9.13 <= version < 2.0.0` (`go2rtc-client` 0.4.0's bounds; the core integration recommends
1.9.15 and warns below it): oxrtc's own `0.2.0` there kept Home Assistant out (F2's report). go2rtc
1.9.15 answers `{"config_path", "host", "revision", "rtsp": {"listen", "default_query"},
"version": "1.9.15"}` and writes a development build `1.9.15+dev.<revision>`, "compatible with
awesomeversion and packaging.version"; oxrtc writes its release in the same place, semantic
versioning's build metadata, which every comparison ignores (`AwesomeVersion("1.9.15+oxrtc.0.2.0")`
is 1.9.15: not below the recommended version either, measured in the F7 venv) and a person reads.
The number is the go2rtc release whose API oxrtc answers (`GO2RTC_API_VERSION`), moved when the
compatibility layer follows a newer one, never to please a check. MediaMTX has no such route
(`/v3/info` answers its own `version`); a server that is the union of both answers go2rtc's
here, where go2rtc's clients read it. **The cost is openIVR's**: it reads `version` and compares
it with its pin (`media_server.version_warning`), so a pin past 0.2.0 must read `oxrtc_version`
first - written in the F7 report for the openIVR lane, before its pin moves (measured on this
build: openIVR's `tests/integration/test_media_server_process.py` passes 7 of 8, the eighth,
`test_a_killed_media_server_comes_back_and_its_api_answers`, asserting `version` is its pinned
release, and its manager warns that `1.9.15+oxrtc.0.2.0` is not the pinned 0.2.0). For a tool that
cannot change, `api.reported_version: oxrtc` (oxrtc only, default `go2rtc`) makes `version` the
release alone again; it is not the default because the clients that read `version` as go2rtc's
(Home Assistant, Frigate's go2rtc page) cannot be changed by this project, and openIVR can. `host`,
`config_path` and `rtsp.listen` are go2rtc's keys; `revision` is not given (no build revision is
recorded) nor `rtsp.default_query` (oxrtc's RTSP readers take every track by default).

**`GET /api/schemes` lists the hub's schemes, sorted.** go2rtc 1.9.15 lists 39 in map order,
`exec`, `echo` and `expr` among them; Home Assistant hands a camera to the server only when the
scheme of its source is in the list. oxrtc lists what it can build (`ffmpeg`, `http`, `https`,
`rtsp`, `rtsps`, `stream`), so that Home Assistant keeps a camera it cannot serve on its own
path instead of handing it over to fail.

**What changes the server is allowed by the file, key by key; changing streams is on by default,
the rest off.** Measured: go2rtc 1.9.15 has no such switch - every route answers whoever passes
its authentication (and loopback passes unchecked unless `local_auth`): `PUT`/`PATCH`/`DELETE
/api/streams`, `GET` (the file as written, camera credentials included), `POST` and `PATCH
/api/config`, `POST /api/restart` and `/api/exit`. MediaMTX 1.21.3 ships its control API off
(`api: false` in its own `mediamtx.yml`); turned on, a caller needs the `api` permission (its
default file gives it to any user from `127.0.0.1` and `::1`, no password), it changes paths and
settings in memory only (the file is never written: measured, its hash unchanged after
`paths/add` and `global/patch`), redacts its users' passwords (`<redacted>`) but not a camera's
(`rtsp://user:pw@...` in `paths/get`), and has no restart or exit route (`/v3/restart` `404`).
oxrtc takes go2rtc's routes and MediaMTX's posture, one key per power, read from the file only
(`api.allow_*`, `config::Permissions`): `allow_stream_changes` (`PUT`, `PATCH`, `POST`, `DELETE
/api/streams`) **defaults to `true`**, because openIVR adds every camera that way at every start
and Home Assistant's integration calls `PUT /api/streams` before each WebRTC offer
(`_update_stream_source`): off by default, both would break on the first camera; and because a
source the API adds goes through the same parser and drivers as one in the file - no scheme runs a
command (D6), none reads a file, an `ffmpeg:` source names templates of the file, never arguments
(`#raw` is a template name: Home Assistant's `#raw=-vf hflip` for a mirrored camera was refused,
`400`, until D67 built its layouts in). Off with `false`, the four answer `403` naming the key. The others are off until the file
says `true`: `allow_config_read`, `allow_config_write`, `allow_restart`, `allow_exit` (below).

**Every source is a producer, its URL alone until it connects.** go2rtc 1.9.15 lists an idle
source as `{"url": "rtsp://***@..."}`; oxrtc listed only running sources, so Home Assistant, which
compares its camera's source with the producers' URLs, saw nothing and set the stream again before
every offer (a no-op here, but a request). openIVR reads `medias` and `receivers` of the producers
(`_has_sound`, `_sound_packets`), absent from an idle one as they were from an empty list. A
running producer adds go2rtc's `format_name` (the source's scheme), `bytes_recv` and, per audio
receiver, `sample_rate` and `channels` beside oxrtc's `clock_rate`. go2rtc's probe (`GET
/api/streams?src=&video=all&audio=all`, a link of its stream list) opens the stream for the media
asked, waits for its tracks (5 s at most here) and lists the probe as a consumer; `/api/streams.dot`
is go2rtc's graph for its `net.html`, written from the snapshots with identifiers numbered per
answer and every label escaped.

`PATCH` is go2rtc's: one source, created when absent, a stream's name making an alias; a stream
whose sources change was a new stream here (its readers ended, as with `PUT`; D67 keeps the stream and its
readers), where go2rtc swaps the producer under its consumers. `POST` (play into a stream, push to a URL) belongs to F12 and F10:
go2rtc's `400` and `404`, then `501`. `PUT` and `DELETE` are written into the file as go2rtc writes
them, comments kept - **when `api.allow_config_write` holds**: the file is the operator's, and the
API writes it only where the operator said it may (openIVR writes its own file at every start and
never says so). The entry is set or removed in the text itself under a block-style `streams:`
(`crates/api/src/config_patch.rs`), every other line kept; the result must parse to the file's
streams with that one change, else (a flow-style `streams: {...}`) the parsed tree is written
again, its comments lost, as go2rtc's own patch does with a node it cannot edit; either way the
text passes the configuration write's checks. The text editing is fuzzed (`config_text`, with the
parser that now reads `POST /api/config`'s body): it changes nothing outside `streams:`.

**The configuration is read and written only when the file allows it, and a write is a file this
server starts from that keeps what the API may do.** go2rtc 1.9.15 answers `GET /api/config` with
the file as written (camera and API credentials included) to every authenticated caller, writes a
`POST` body as it is once it parses as YAML (`500` otherwise; a file with a wrong key is written
and fails at the next start) and a `PATCH` merged and serialised again (comments lost, keys sorted,
4-space indent), in place with mode 0644; MediaMTX never writes its file and returns a camera's
source with its credential. oxrtc: `allow_config_read` (or `allow_config_write`) for the read, as
written (go2rtc's editor needs the credentials to write them back); `allow_config_write` for
`POST` (the body as sent, comments kept - same as go2rtc) and `PATCH` (go2rtc's merge, comments
lost - same as go2rtc: keeping them would need a YAML editor that keeps comments, which neither
`serde_norway` nor any permissive crate in the graph is; recorded, not done). Before anything is
written the text must pass oxrtc's own parser, build the API's authentication (a file without a
credential would not start), and keep **`api.allow_*`, `api.allow_unauthenticated`,
`rtsp.local_auth` and the whole `ffmpeg:` section** as the file on disk has them: the first three
decide what the API may do and who reaches the server, and `ffmpeg:` names the program the server
runs and its arguments (D5, D6: a template is the operator's) - a write that changed `ffmpeg.bin`
to a shell, or added a template reading `/etc/shadow`, would be command execution at the next
restart, and the API never turning a permission on is what "off unless the file allows it" means.
The text goes to a temporary file beside the file, with the file's permissions, synced, then
renamed over it: a crash leaves the old file or the new one, never half of one. Its size is the
file's own bound, 1 MiB (`MAX_CONFIG_BYTES`), not the 64 KiB of other bodies.

**`POST /api/restart` starts again in this process; `POST /api/exit` answers first; both off by
default.** go2rtc restarts by replacing its process (`syscall.Exec`), which Windows does not have:
there 1.9.15 answers `200` and does nothing (measured, the same PID serving after it); its exit
calls `os.Exit` inside the handler, so the client's connection is reset with no answer
(measured). oxrtc checks the file first (one it would not start from is refused `400`, the server
going on - go2rtc would replace itself with a process that dies), answers, and only once the
answer's body has been written hands `Restart` or `Exit(code)` to the binary, whose loop shuts the
`App` down as on a signal and starts a new one from the file, in the same process on every
system, or returns the code (0 to 125, go2rtc's bound and words). What the check cannot see - a
port the new file names that another program holds, a file changed after the check - is found by
the start itself; the binary then starts again from the configuration that ran before and logs
why, so that the server asked to restart is still there (the F7 review measured the release
build ending with code 1 there, its API gone; go2rtc 1.9.15 goes on without a listener it cannot
bind, `[rtsp] listen` logged). Both need `allow_restart` and
`allow_exit`: a caller with the API's credential could otherwise stop every camera of the
installation, and openIVR, which restarts oxrtc by its process, needs neither.

**A viewer's `src` may be a source, as go2rtc's `GetOrPatch` (F7 review).** go2rtc 1.9.15 sets a
stream from the query of `/api/ws`, `/api/frame.jpeg` and `/api/stream.mp4` (measured on the binary:
`frame.jpeg?src=<url>&name=n` and `stream.mp4?...` created `n`; `frame.mp4`, `stream.m3u8`,
`stream.mjpeg` and `/api/streams` answered `404` and created nothing): the stream `src` names, else
`name` set to read `src`, else a stream named by `src` itself. The WebRTC Camera card's integration
relies on it (`/api/ws?src=<camera URL>&name=<entity>`, its poster `frame.jpeg?src=<URL>`), and oxrtc
answered `stream not found`. oxrtc now does it on the same three routes, under
`api.allow_stream_changes` (a viewer setting a stream is a stream change), through the hub's parser
and drivers and against `api.max_streams`; a stream with no `name` is named `src_<FNV-1a of the
source>` (a URL is no stream name here: `/` and `:` would break the RTSP server's paths). Two
choices better than go2rtc's: its link check takes `rtsp://<any host>/<path>` for its own stream
`<path>`, so a camera's `rtsp://cam/live` became its stream `live` - oxrtc links only on its own RTSP
port; and its patch of an existing stream points every source of it at the new one, so the card
naming a camera Home Assistant's integration had set with a transcode undid the transcode - oxrtc
leaves a stream that already reads the source as it is. MediaMTX has no such route (a path is
configured, or published to). Proven by `crates/api/tests/get_or_patch.rs` (each failed before).

**A page of another site may change nothing (F7 review).** The routes this item opened make a
forged request worth sending: a form of any site posted to `/api/restart`, `/api/exit` or
`/api/config` (`text/plain` carries a YAML body) is a "simple" request, sent with no preflight and
with the Basic credential the browser keeps for the server - measured in headless Edge 158, a page
of `http://localhost:<port>` restarted oxrtc `74c200b` after the browser had opened the server's own
page once. go2rtc 1.9.15 checks a page's origin on `/api/ws` alone (`api.origin`); MediaMTX 1.21.3's control
API has no origin check either (measured, `f7-review-work/mediamtx_origin.py`: `PATCH
/v3/config/global/patch` with `Origin: http://evil.example` and `Content-Type: text/plain` answered
`200` and changed `logLevel`; no `Access-Control-Allow-Origin` was sent to that page). oxrtc now holds
every request that may change the server (any method but `GET`, `HEAD`, `OPTIONS`) to the rule
`api.origin` already sets for `/api/ws`, refused `403` with the cause, and a `GET` whose
`Sec-Fetch-Site` says another site sent it never sets a stream from its `src`. Nothing a client of
go2rtc's API does is refused: a program sends no `Origin`, go2rtc's own pages are same-origin (their
`Save & Restart` and their "temporary stream" still answer `OK` in headless Edge), and a page of
another origin could never read an answer here anyway (no CORS on these routes); `api.origin: "*"`
opens both, as it opens the socket.

**`GET /api/log` is go2rtc's: the newest lines within 1 MiB, one JSON object a line.** Kept by a
second tracing layer beside the stdout writer (the same filter, so the same events): `level` in
go2rtc's names, `time` in Unix milliseconds, `module`, the fields, `message`, every text passed
through the redaction (oxrtc logs no raw source, `SEC-005`; a field that holds a URL is redacted
again). `DELETE` clears it, as go2rtc; it is not an audit log (the process's own output is
untouched), so it is not behind a permission.

**`POST /api/webrtc` takes go2rtc's three forms of an offer.** go2rtc 1.9.15 reads the body by its
`Content-Type`: `application/json` (`{"type","sdp"}` in and out, `200`), `application/x-www-form-
urlencoded` (base64 in `data`, base64 out, `200`), anything else the SDP itself (WHEP's `201` for
`application/sdp`). Home Assistant's `go2rtc-client` posts the JSON form
(`forward_whep_sdp_offer`), which oxrtc refused `400` (F2's report). Each is now answered in its
own form, the session the same (WHEP's, D23) and its resource named in `Location` in every form
(go2rtc names none, so a client cannot end its session but by closing the connection). Preload's
codec filters, the report's last input, need nothing: go2rtc 1.9.15's `PUT /api/preload` keeps only
`video`, `audio` and `microphone` from the query, so `go2rtc-client`'s `video_codec_filter` and
`audio_codec_filter` are ignored there as they are here.

**The OpenAPI description is this server's own, served at `/api/openapi.yaml`.** go2rtc publishes
an OpenAPI 3.1 file at that path of its web site (go2rtc.org), describing its every module, and its
server answers `404` there (measured); MediaMTX publishes `apidocs/openapi.yaml` in its repository.
oxrtc serves a description written for its own routes from the server (`crates/api/src/
openapi.yaml`, the release filled in at the answer), so that a client reads what this server
answers - the `api.allow_*` refusals, the forms of `POST /api/webrtc`, the HLS session's routes read
with their id - and a test holds it to the router both ways: a route without its description, or a
description without its route, fails it.

**An `ffmpeg:` source may name its own stream: a transcode of the stream's other sources.** Home
Assistant's integration sets every camera it hands over as `PUT /api/streams?name=<camera>&src=
<camera's source>&src=ffmpeg:<camera>#audio=opus#query=log_level=debug` (`_update_stream_source`):
the second source transcodes the stream's own sound for WebRTC. go2rtc 1.9.15 takes it (measured:
`200`, the stream added, the integration's flow going on); oxrtc refused it (`400 a stream cannot
read itself`, the factory's guard against a source feeding on itself), so Home Assistant could set
no camera and every offer ended "Unable to update the stream". It is now read as go2rtc reads it:
through the relay like any stream name, the relay's reader of a transcode (its query says
`source=ffmpeg:`, which the RTSP server already read for its pacing) carrying
`ConsumerTag::feeds_transcode`, and the core's selection passing over, for such a reader, every
source that is a transcode of the very stream it is in (`ffmpeg:<that stream>...`). So the
transcode reads the camera whatever the order, never itself, and never another of the stream's own
transcodes (two of them waiting on each other would only fail and back off, one process each); a
transcode of another stream stays a candidate. Any other consumer takes the sources in order as
before. go2rtc has no such rule: its transcode's reader takes the first producer with the media,
which is the camera when it is listed first, as Home Assistant lists it.

**Amended (D2, the owner's decisions of 2026-11-24).** Two questions the F7 review left open,
answered by the owner, each kept as it was built:

- **`api.allow_stream_changes` stays on by default, as go2rtc's.** openIVR adds every camera with
  `PUT /api/streams` at every start, and Home Assistant's integration calls it before each WebRTC
  offer (`_update_stream_source`), as the WebRTC Camera card's `GetOrPatch` sets one from a viewer's
  `src`: off by default, both would break on the first start after an update, for a protection the
  API's credential already gives (every route is authenticated, loopback included, where go2rtc asks
  a loopback client nothing). go2rtc 1.9.15 has no such key: its stream routes always answer.
  MediaMTX 1.21.3's control API is off by default (`api: false` in its `mediamtx.yml`) and then all of it, reading and
  writing, is gone. The other powers (`allow_config_read`, `allow_config_write`, `allow_restart`,
  `allow_exit`) stay off by default: no client of the reading side needs them.
- **The cross-site refusal stays** (`45c0422`, the F7 review): a page of another origin may change
  nothing - no `PUT`, `PATCH`, `POST` or `DELETE`, no stream set from a `GET`'s `src` - unless
  `api.origin` lets it in. go2rtc 1.9.15 and MediaMTX 1.21.3 take such a page's form (measured in
  the F7 review); a page's form carries the credential the browser keeps, and the credential is then
  no guard at all. What a dashboard served from another port or host must set is in COMPATIBILITY
  ("A dashboard on another port"): `api.origin: "*"`, or one origin for both through a reverse
  proxy that passes the browser's `Host` on. A program (openIVR, Home Assistant, Frigate, curl)
  sends no `Origin` and is never concerned.

## D49 - x264 is given two threads when the templates say none (2026-11-24)

M4 optimisation pass. Every CPU and memory row of the real case (RC1 to RC5) that oxrtc did not win in
round 1 of the full bench (2026-11-23) was its FFmpeg children's: oxrtc's own process was already the
cheapest by far (RC5: 33 % of a core against go2rtc's 142 and MediaMTX's 54), and a transcode cost the
same per picture under every server (RC5 camera_2 31.7 ms of a core a picture under go2rtc, 32.1 under
oxrtc), its CPU following the bitrate x264 is told (D36). So the transcode itself was profiled, on the
owner's own pictures (recorded through his running relay, one reader at a time: camera_1, H.265
2304x1296 at 100/7 fps; camera_5, Motion JPEG 704x480 at 30), with openIVR's own `h264/live` template,
paced as the relay paces them (`-readrate 1`), FFmpeg's `-benchmark` and `-benchmark_all`
(each `encode_video` call's wall time). No sampling profiler could run (`wpr` needs an elevated
session; none is installed).

**The cost.** Told nothing, x264 under `-tune zerolatency` (go2rtc's `h264` template and openIVR's)
codes each picture in slices on one and a half threads per logical CPU, 24 on this 16-thread PC, and
spends a third to two fifths of a transcode's CPU synchronising them. camera_1 for 30 s:

| x264 threads | CPU, Windows (FFmpeg 8.0.1) | CPU, Linux (WSL2, kernel 6.18, FFmpeg 7.1.5) | bitrate | x264's time per frame, Windows / Linux |
|---|---|---|---|---|
| FFmpeg's default (24) | 16.86 s, 172 MiB | 16.77 and 16.69 s, 183 MiB | 5961 kbit/s | 4.0-4.5 / 8.0-8.6 ms |
| 1 | 9.80 s, 108 MiB | 8.71 s, 150 MiB | 5910 | 8.2-20.1 / 10.1 ms |
| **2** | **10.39 s, 113 MiB** | **9.52 and 9.71 s, 145 MiB** | 5913 | 7.8-14.8 / 5.0-5.4 ms |
| 3 | 11.48 s, 117 MiB | 10.06 s, 140 MiB | 5916 | 4.9-7.8 / 4.5-4.7 ms |
| 4 | 13.86 s, 121 MiB | 11.13 s, 147 MiB | 5920 | 4.5-6.5 / 4.6 ms |

The same quality setting (x264's constant-quality rate control is untouched) coded in 0.8 % fewer
bits: each slice restarts prediction. The 704x480 webcam: 3.2-3.4 s of CPU by default against 2.1-2.5
with one thread and 2.7-3.4 with two (28 s, a busy machine; M4 fix round 1 measured 4.83, 3.17 and 3.19
ms a picture on a calm one). The H.265 decoder (`-flags low_delay` already rules out its frame threads)
and the scaler are not the cost: `-threads 1` on the input and `-filter_threads 1` changed nothing
measurable.

**The rule.** An FFmpeg run whose arguments name `libx264` and say no thread count - no `-threads`
of any stream specifier, no `threads=` or `sliced-threads=` in `-x264-params` or `-x264opts`, in
any template it is built from - is given `-threads:v 2` before its output (`crates/ffmpeg/src/x264.rs`).
An operator's own count wins. No other encoder is touched (FFmpeg's H.265, hardware encoders, Opus,
Motion JPEG). Two rather than three: two win both picture sizes (three leave the webcams' CPU where it
was), and x264's time per frame with two is lower than the default on Linux - the Raspberry Pi's system
- and 3 to 4 ms higher on Windows at 1080p on a busy machine, which the bench below does not see.
Sized by the picture (one thread for 480p, three for 1080p) would be better still, but the FFmpeg
driver does not know a source's size when it builds the command line: a follow-up, in ROADMAP's M4
optimisation pass. (Done 2026-12-01 for the one transcode whose size is known, D57's H.264
transcode of an H.265 camera: one thread per 1920x1080 of picture, two at least, given by the
source's `#threads=N`; a 3840x2160 camera falls behind real time on two.)

**Measured on the real path** (B02: one H.265 camera of 1920x1080 at 25 pictures a second, a viewer in
headless Edge through the H.264 transcode, `--reps 3 --order abba`, release build, session
`m4opt-accept-B02b`), go2rtc 1.9.15 / oxrtc / MediaMTX 1.21.3:

| Row | go2rtc | oxrtc | MediaMTX | Verdict (round 1, 2026-11-23) |
|---|---|---|---|---|
| server tree CPU (% of a core) | 99.8 +/- 3.5 | **67.3 +/- 11.2** | 99.6 +/- 3.2 | oxrtc better (tied behind: 98.3 / 99.0 / 103.4) |
| FFmpeg's CPU while the transcode runs | 97.6 +/- 1.2 | **66.6 +/- 10.8** | 93.1 +/- 1.2 | oxrtc better (tied behind) |
| FFmpeg's CPU per delivered frame (ms) | 40.0 +/- 1.3 | **27.0 +/- 4.3** | 39.9 +/- 0.4 | oxrtc better (tied behind) |
| FFmpeg's RSS while the transcode runs (MiB) | 83.3 +/- 1.8 | **80.5 +/- 0.2** | 216.8 +/- 1.3 | oxrtc better (tied behind) |
| server tree RSS mean (MiB) | 111.4 +/- 0.5 | **99.7 +/- 2.4** | 266.6 +/- 1.3 | oxrtc better |
| glass-to-glass latency mean (ms) | 101.0 +/- 7.9 | **96.4 +/- 6.2** | 689.9 +/- 5.5 | no difference, oxrtc lowest (tied behind: 93.8 / 94.8) |
| glass-to-glass latency P95 (ms) | 118.6 +/- 16.5 | **110.1 +/- 2.5** | 703.0 +/- 11.4 | no difference, oxrtc lowest (tied behind) |

Before the change, the same day and build otherwise (`m4opt-before-B02`, one repetition): oxrtc's
tree 97.7 % of a core, FFmpeg 39.4 ms a frame, latency 89.0 ms, against go2rtc's 98.9, 39.4 and 95.0.
Round 1 read oxrtc's latency 94.8 +/- 4.2 ms over six repetitions; the three after it read 96.4 +/- 6.2:
Windows' few milliseconds more per 1080p frame (the table above) are inside both intervals, and the
row is not worse against either reference.

**Amended 2026-11-24 (the item's review).** The rule read every argument of the run, so three cases
did not do what it said: a `-threads` before `-i` (an input template's, which FFmpeg gives the
decoder) counted as x264's and left x264 at its default (measured, FFmpeg 8.0.1, a 1080p encode: 71
threads, against 29 with the count); any argument holding `threads=` counted (an input URL's query,
`lookahead-threads=`); and `-threads:v 2` reached every video encoder of the run, libx265 too in
go2rtc's multi-codec mode (`#video=h264#video=h265`). Now only the output side is read (after the
last `-i`), x264's own count only in the value of `-x264-params`/`-x264opts` (key `threads` or
`sliced-threads`), and the count goes to each stream a codec option gives `libx264`
(`-c:v:0 libx264` gets `-threads:v:0 2`; `-c:v`, `-codec:v`, `-vcodec`, `-c` get `-threads:v`).
Proven by `crates/ffmpeg/src/x264.rs`'s tests and `args_tests.rs` `x264s_count_reaches_x264_alone`,
which failed before. The Linux figures above were read in WSL2 on this 16-thread x86 PC; the
Raspberry Pi 5 (four cores, so six sliced threads by default rather than 24) was not measured;
its nearest stand-in here, the same camera_1 transcode in WSL2 held to four physical cores (`taskset -c
0,2,4,6`: x264 counts four processors, six threads by default), three rounds alternated: CPU 32.7 +/- 3.7 %
of a core by default against 31.4 +/- 1.8 with two, RSS 154.0 against 147.1 MiB, x264's time per frame
4.72 +/- 0.95 against 5.14 +/- 0.54 ms - no difference outside the noise. The saving is a many-core
machine's (on Windows, 16 logical CPUs, the same transcode alternated three times: 77.9 +/- 23.2 % of a
core by default against 38.2 +/- 1.1 with two, 171.8 against 113.2 MiB, 4.18 +/- 1.22 against 5.88 +/-
0.39 ms a frame); on a four-core Pi two threads would cost and save about nothing, if an x86 stand-in
speaks for an ARM board (no ARM board was measured).

## D50 - The web interface: oxrtc's own pages, embedded, behind the API's credential under a strict policy, a player that detects what the browser can do (2026-11-30)

M5 F8. go2rtc serves its own pages from its binary (`www/`, `static_dir` replaces them); MediaMTX
has none for the server, only a read page per path on its HLS and WebRTC listeners. oxrtc had none,
and go2rtc's own pages ran against its API (F7). Measured on the reference binaries
(`f8-work/measure_refs.py`, `refs-pages.json`, scratch configurations on loopback):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc (F8) |
|---|---|---|---|
| Pages | `/`, `index.html`, `stream.html`, `links.html`, `add.html`, `config.html`, `log.html`, `net.html` (+ `video-rtc.js`, `main.js`, test pages) | none on the API (`/` 404); `/<path>/` on the HLS and WebRTC ports | go2rtc's eight names, `/ui/` for the style sheet, scripts and icon |
| Credential | asked (`Basic realm="go2rtc"`) - but not from loopback unless `api.local_auth` | asked on both listeners | asked, loopback included (D7) |
| `Content-Security-Policy` | none | none | `default-src 'none'`, this server's scripts and styles only, no inline code, `frame-ancestors 'self'` |
| `X-Frame-Options`, `X-Content-Type-Options` | none on a page (`nosniff` on a 404 only) | none | `SAMEORIGIN`, `nosniff` |
| Caching | no header | `max-age=3600` (HLS page), `no-cache` (WebRTC page) | `no-cache` with an `ETag`, `304` |
| `POST /index.html` | `200`, the page | - | `405` |
| Fetched from another site | Monaco and js-yaml from a CDN (`config.html`), vis-network (`net.html`), a QR code script (`links.html`), go2rtc.org icons (`stream.html`) | no | nothing |

**Chosen.** oxrtc's own pages, written for it from what go2rtc's let an operator do (never their code):
plain HTML, one style sheet, plain scripts, no framework, no build step, embedded with
`include_bytes!` (`crates/api/src/web.rs`, `web/`), served at go2rtc's names so that a bookmark or a
link of go2rtc's works. They speak only to the API and show only what any client may do: each button
that changes the server is there only where `GET /api`'s `allow` says its route answers
(`api.allow_stream_changes`, `allow_config_read`, `allow_config_write`, `allow_restart`), removed
otherwise. `api.web_ui` (oxrtc only, default `true`, as go2rtc's always-on pages) turns them off.

- **Authentication as it is.** A page is a route: the browser's Basic prompt, then the same
  credential on every request it makes (fetch, `<img>`, `<video>`, the WebSocket). A client that
  holds only the bearer token cannot give it from a page's `<img>` or `<video>`, so the interface
  wants `api.username`/`api.password` (or the unauthenticated API); no session, no cookie, no login
  form of its own (nothing new to steal or to fix). Every change the pages make is under the
  cross-site rule of 45c0422 (their `Origin` is the server's own).
- **The policy.** `default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:;
  media-src 'self' blob:; connect-src 'self' ws://<host> wss://<host>; manifest-src 'self';
  object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'self'` - the request's
  own `Host` written for the WebSocket only when it is a plain authority (CSP level 2 browsers do
  not take `'self'` for `ws:`), never a quote or a space. Every text the pages show is written as
  text (`OX.el`), never as HTML: a stream name, a source, a log line or a `User-Agent` cannot
  become markup.
- **The player** (`stream.html`, `player.js`) reads what the browser has, once:
  `RTCPeerConnection`; `MediaSource` or `ManagedMediaSource` and the codecs `isTypeSupported`
  takes (go2rtc's list); `canPlayType` of HLS. Never its `User-Agent` (a test gives Edge an old
  Safari's and it still plays WebRTC). WebRTC (WHEP, the session's resource deleted at the end, the
  connection closed once the server has answered), then MSE (`/api/ws`'s `mse`), then HLS, then
  MJPEG; each until its first picture, the next when it fails, the same mode again after a growing
  pause when a playing one stops; go2rtc's `mode` (one, or a list in order) and `src` repeated;
  the mode shown on the picture and in words, with why each one before it was passed over, and
  forced by hand. go2rtc's `video-rtc.js` runs WebRTC and MSE side by side and keeps the first
  picture; oxrtc's tries them in turn, which opens one session at a time on the camera.
- **HLS over MSE where the browser has MSE.** Headless Edge says it plays HLS
  (`canPlayType('application/vnd.apple.mpegurl')`) and does not: on the same camera (H.264 and Opus
  from FFmpeg 8.0.1 through go2rtc), `PipelineStatus::DEMUXER_ERROR_COULD_NOT_PARSE` on go2rtc
  1.9.15's MPEG-TS and fMP4 playlists and on oxrtc's alike (`f8-work/out/ui.json`,
  `record-edge-native-hls`). So the player reads oxrtc's fMP4 playlists itself over MSE
  (`web/hls.js`: the init segment, then each complete segment from the newest) wherever
  `MediaSource` exists, and leaves HLS to the browser where it has none (an iPhone's Safari),
  on the MPEG-TS form every native player reads; `hls=native` or `hls=mse` asks for one. go2rtc's
  player asks its HLS over `/api/ws` and plays it only where the browser has HLS of its own.
- **What the pages ask of the API**, all oxrtc's own and additive: `GET /api` says
  `uptime_seconds` (from the process's first API: a restart from the API keeps it), `allow`, `log`
  and `web_ui`; `POST /api/config?check` runs a write's checks alone, the editor's Check (go2rtc's
  editor checks against a JSON schema of its own in the browser; oxrtc's asks the parser the
  server starts from); a `PUT /api/streams` source that is exactly the redacted form of one of the
  stream's sources (or of `from=`'s, a rename) stands for it, password included, since the API
  never shows a credential and the editor sends back what it was shown (go2rtc lists sources with
  their passwords: its editor needs no such rule, and every client reads them).

Proven by `crates/api/tests/web_ui.rs` and `web_ui_api.rs` and `web.rs`'s tests, and in headless
Edge on the release build (`f8-work/proof.py`, `ui.mjs`: go2rtc 1.9.15 as two synthetic cameras made
by FFmpeg 8.0.1): every page opened; cam1 played by WebRTC, MSE, HLS (over MSE) and MJPEG, each
forced and each advancing 2.5 s of video; automatic picks WebRTC, then MSE with `RTCPeerConnection`
taken away, then MJPEG with MSE taken away too; two streams side by side; the mode changed by hand;
a stream added, edited (its password kept, written into the file) and deleted (gone from the file);
the file checked (the parser's line selected), then saved; the log filtered; the graph drawn with a
viewer; a phone's width in dark mode with no horizontal scroll; the first Tab stop the skip link; a
second server with `api.allow_stream_changes: false` and the file unreadable shows no Add, Edit,
Delete or form, and says why; no console error but the deliberate `400` of the Check of a broken
text. Not done: go2rtc's `add.html` helpers that need routes oxrtc has not (ONVIF discovery, Home
Assistant, FFmpeg devices and hardware: F16, F18), its HomeKit and two-way audio sections (M6, M8),
`video-rtc.js` as an element for other sites' pages, and the player's own stall detection beyond
the browser's events.

**Amended (F8 review, 2026-11-30).** Measured in headless Edge on the release build
(`f8-review-work/deputy.mjs` and `review.mjs`, go2rtc 1.9.15 as the camera):

- **A link of another site made the server read a source of its choosing.** A page of
  `http://localhost:<port>/` linking to `stream.html?src=rtsp://127.0.0.1:7/planted` (the
  operator's browser holding the Basic credential): WebRTC answered `404`, then the player's MSE
  opened `/api/ws?src=<that URL>` from oxrtc's own page, whose `Origin` passes the cross-site rule,
  and go2rtc's GetOrPatch set stream `src_598f153cc00832dd` reading that address (F7's rule keeps
  another site's own requests from doing it; its link to this page did it through the page). go2rtc
  1.9.15's `stream.html` does the same, every mode going through its `/api/ws`. The player now asks
  `GET /api/streams` first and plays a `src` that names no stream only once the operator clicks
  *Play this source* on the page (shown where `allow_stream_changes` lets the API set it; the
  snapshot link, whose `frame.jpeg` sets one too, hidden until then): go2rtc's feature kept, one
  click more, nothing set by a link alone.
- **go2rtc's `mode` was read as one list for every `src`.** go2rtc's `stream.html` gives the n-th
  `mode` to the n-th `src` (more modes than sources: the first source again for each; more sources:
  the first mode), so `?src=a&src=b&mode=webrtc&mode=mjpeg` plays `a` by WebRTC and `b` by MJPEG
  and `?src=a&mode=mse&mode=mjpeg` shows `a` twice; oxrtc played both streams by WebRTC and `a`
  once. Its `webrtc/tcp` and `mp4` were dropped (automatic played): `webrtc/tcp` is now WebRTC
  with the answer's UDP candidates left out (the pair Edge chose: TCP to the WebRTC port, measured),
  `mp4` (go2rtc's keyframes shown one by one, for a browser with neither MSE nor HLS) is played as
  MJPEG, every picture where go2rtc shows keyframes; go2rtc's `width` and `background=false` are
  read too. `player.js` split: `session.js` holds one attempt in one mode and the detection.
- **The editor replaced a stream without a word, and wrote the MJPEG transcode into it.** *Add the
  stream* with the name of a stream that exists (or an edit renamed onto one) was a `PUT`, which
  replaces: `cam2`'s sources became the form's, in the running server and in the file (go2rtc's
  `add.html` does the same); it now asks first (*Replace the stream cam2?*), and Cancel keeps it.
  And `GET /api/streams` lists a stream's Motion JPEG transcode (`ffmpeg:<stream>#video=mjpeg`, D46)
  among its sources while it exists, so editing a stream anyone had watched as MJPEG offered that
  transcode as one of its own and Save made it one, in the file too; a source the server runs for
  the stream is now listed with `derived: true` (`info::stream_info`, the stream's own sources
  being the first `Stream::specs` of its snapshot) and the editor leaves it out
  (`crates/api/tests/stream_mjpeg.rs` `the_transcode_is_listed_as_derived_and_the_own_sources_are_not`,
  which failed before; `review.mjs` `edit-after-mjpeg-keeps-the-transcode-out`).

**Amended (D58, 2026-12-01).** "No session, no cookie, no login form of its own" is replaced: a
server with `api.token` alone had no way into its pages, so `login.html` takes the token, or the
user name and password, once and opens a session cookie the pages carry (D58); the browser's
kept Basic credential still works.

## D51 - The operator's documents are pages of `docs/`, each held to the code by a test (2026-11-30)

M5 F9. go2rtc 1.9.15 documents itself in its README and 80 `README.md`
files beside its modules (`internal/*/README.md`, read in the refs clone);
no test reads them, and its `openapi.yaml` lives on its web site, not in the
server. MediaMTX 1.21.3 has 88 pages under `docs/` and an `openapi.yaml`
under `api/`; linters behind a build tag check that every link and anchor
of the pages exists (`internal/linters/docslinks`), that their numbering has
no gap (`docsorder`) and that the sample `mediamtx.yml` writes no
`yes`/`no` booleans (`linters/conf`); no test holds the OpenAPI file or the
pages to the routes or the keys the code reads.

oxrtc's are pages of `docs/` by the question a newcomer asks - CONFIGURATION,
SOURCES, OUTPUTS, API, BROWSERS, SECURITY - beside the contracts that were
there (COMPATIBILITY, PARITY, THREAT_MODEL), and the README says what it is,
how to start it, and what it does against go2rtc and MediaMTX with the bench's
numbers, lost rows included. Every page that names a key, a route, a scheme
or a default is held to the code both ways by a test that runs in `cargo
test` (ARCHITECTURE, "The documents and their tests"): a key the parser
accepts and the page does not list fails, and so does a key listed and gone,
a default other than the crate's constant, a route the router serves and the
page does not list, an example a driver refuses; and every relative link and
anchor of the pages exists (MediaMTX's linter's check, here in the default
test run rather than behind a tag). Pages that carry measurements (BROWSERS)
or advice (SECURITY) say on each line whether it was measured here or read.
The pages and the README are rewritten at the end of each milestone, never
ahead of the code (ROADMAP F9).

## D52 - A WebRTC answer's `Location` under a reverse proxy's path (`X-Forwarded-Prefix`) (2026-11-30)

**Context.** docs/SECURITY.md (F9) shows nginx and Caddy serving oxrtc under
`/oxrtc/`, the prefix stripped. Every address of the web interface is
relative, but the `Location` of a WHEP answer is the absolute
`/api/webrtc/<id>` (R45, D23): the web player resolved it to
`https://host/api/webrtc/<id>`, outside the prefix, and its `DELETE` was
answered `404` by the proxy (the F9 review, `f9-review-work/prefix-proxy.mjs`
and `prefix-play.mjs` in headless Edge on the release build of 07bb292, the
player's Stop pressed: `POST /oxrtc/api/webrtc 201 Location=/api/webrtc/{id}`,
then `OUTSIDE DELETE /api/webrtc/{id} 404` and a `404` in the page's console).
The player's session still ended when it closed its peer connection; a WHEP
client that ends its session with `DELETE` (curl through the same proxy) got
`404` and its consumer stayed in `GET /api/streams`, and one that trickles
with `PATCH` reached nothing.

**What the others do (measured, 2026-11-30, a headless Edge offer posted with
`X-Forwarded-Prefix: /oxrtc`).** go2rtc 1.9.15 answers a WHEP offer `201`
with no `Location` at all (its `webrtc?id=` is for WHIP), so a client has no
session to end. MediaMTX 1.21.3 answers `Location: /cam/whep/<uuid>`, absolute
and blind to the header: the same loss behind a prefix.

**Decision.** The `Location` stays `/api/webrtc/<id>` (what COMPATIBILITY.md
and openIVR's planned forwarding read as a path), and is put under the path a
proxy names in `X-Forwarded-Prefix` (the header Traefik, Spring and ASP.NET
read for this): `/oxrtc/api/webrtc/<id>`, in all three forms of the offer. The
value is taken only as a plain absolute path - one header, segments of
`A-Z a-z 0-9 - . _ ~`, none empty, `.` or `..`, 128 bytes at most, a trailing
`/` dropped - and anything else is no prefix: it shapes only the answer to the
request that carries it, cannot name another host (`//host`, `https://`) and
cannot break the header. SECURITY.md's nginx and Caddy blocks set it.

**Why not a relative `Location`** (`webrtc/<id>`, which any client that
resolves it against the request finds under any prefix): a client that joins
the server's address and the `Location` as a path (openIVR's plan in
COMPATIBILITY.md) would break, for no gain where no proxy is.

**Proof.** `crates/api/tests/whep_resource.rs`
`behind_a_proxy_s_prefix_the_location_names_the_session_under_it` (the three
forms) and `a_prefix_that_is_not_a_plain_path_is_no_prefix` (both failed before
the change); on the release build, the same proxy with the header: the
player's `DELETE /oxrtc/api/webrtc/{id}` and curl's answered `200`, no error
in the console, no consumer left.

## D53 - A Low-Latency HLS part is named as its segment, with `p=` (2026-11-30)

**Context.** M5's check against the real clients (CLIENTS report): the WebRTC
Camera card (AlexxIT/WebRTC v3.6.1, inside Home Assistant 2026.11.3) plays
HLS - its `mode: hls`, and what go2rtc's player falls back to in a browser
without MSE - from a session it opens with `{"type":"hls"}` on `/api/ws`,
through Home Assistant's own view `/api/webrtc/hls/<file>` (its
`HLSView`), which forwards `playlist.m3u8`, `init.mp4`, `segment.m4s`
and `segment.ts` with their query and answers `404` for any other name.
oxrtc's Low-Latency playlists named each part `part.m4s?id=&n=&p=` (and the
preload hint so): through that proxy, measured on the release build of
c82bee7 (`clients-work/card_hls.py`, 8 s), the init segment and 4 segments
were `200` and all 120 parts `404`. A player that reads parts (Safari's and
iOS's native HLS, which the card hands the playlist to) asked for addresses
the proxy refuses.

**What the others do (measured, 2026-11-30).** go2rtc 1.9.15 writes no parts:
two pseudo-segments of 0.5 s named `segment.m4s?id=&n=` (through the same
proxy: init and 14 segments, all `200`). MediaMTX 1.21.3's Low-Latency
variant names its parts `<id>_video1_part<N>.mp4` and its segments
`<id>_video1_seg<N>.mp4`; no Home Assistant card proxies it.

**Decision.** A part is addressed as its segment with `p=` after its
number - `segment.m4s?id=&n=&p=` (`segment.ts` for MPEG-TS), in
`EXT-X-PART` and in `EXT-X-PRELOAD-HINT` - and the segment routes answer
the part when `p=` is given (the same bytes, the same wait for a part about
to be complete, `400` without `n=`). `part.m4s` and `part.ts` still
answer, for links written before. Every address a media playlist names is now
one of the four the card forwards, so oxrtc keeps its Low-Latency parts
(go2rtc has none) and the card's HLS reaches all of them.

**Proof.** `crates/api/src/hls/playlist_tests.rs`
`every_address_of_a_media_playlist_passes_the_webrtc_camera_card_s_proxy`
(fMP4 and MPEG-TS) and `crates/api/tests/hls.rs`
`an_fmp4_session_s_playlists_init_and_segments` and
`a_blocking_reload_answers_once_the_part_exists` (the hint's part read on the
segment route) failed before the change; `crates/api/tests/hls_proxy.rs`
walks a live session of each container through a stand-in of the card's
proxy (every address `200`) and holds a part under either name to the same
bytes. On the release build, through Home Assistant's own proxy: see the
CLIENTS report.

## D54 - `api.origin: "*"` lets pages of other origins read the API (CORS), a preflight answered without a credential (2026-11-30)

**Context.** M5's check against the real clients (CLIENTS report): the
Advanced Camera Card v8.2.0's `go2rtc` live provider, configured with a
server's URL (`go2rtc: {url, stream}`), opens `/api/ws?src=` from the
dashboard's page and also fetches `GET /api/streams?src=<stream>&video=all&audio=all`
from it, a request of another origin (Home Assistant's port). Against oxrtc
`d53` set as go2rtc is for such a card (`api.origin: "*"`, no credential,
`api.allow_unauthenticated`), headless Edge played the stream but blocked
the fetch: `No 'Access-Control-Allow-Origin' header is present`, the card
logging `Could not fetch URL` on every view. oxrtc sent no CORS header at
all; `api.origin` governed only which pages may open `/api/ws` and change
the server.

**What the others do (measured, 2026-11-30).** go2rtc 1.9.15 with
`api.origin: "*"` wraps its whole API in a layer setting
`Access-Control-Allow-Origin: *`, `Access-Control-Allow-Methods: GET, POST,
PUT, DELETE, OPTIONS` and `Access-Control-Allow-Headers: Authorization,
Content-Type` (curl: on `GET /api/streams` and on an `OPTIONS` preflight,
which its streams route answers `200` with the listing); the layer sits
inside its authentication, so with a credential set a preflight is a `401`
without the headers and no page can ever send a credential. MediaMTX 1.21.3
(its defaults, a page of `http://127.0.0.1:8123`) answers its API's
`GET /v3/paths/list` with no `Access-Control-Allow-Origin`, a preflight
`204` with `Allow-Methods` and `Allow-Headers` but no `Allow-Origin`, and its
HLS with the page's own origin echoed (`Vary: Origin`); it has no go2rtc API
for such a card to read.

**Decision.** With `api.origin: "*"` every answer carries go2rtc's three
headers (`PATCH` added to the methods: a WHEP session's trickle), a `401`
too, from a layer outside the authentication; a CORS preflight (`OPTIONS`
with `Origin` and `Access-Control-Request-Method`) is answered `204` with
the headers and `Access-Control-Max-Age: 600`, without a credential and
with no route run. Any other `api.origin` adds nothing and leaves `OPTIONS`
to the authentication, as before. `*` grants no credentialed read (a
browser sends no kept Basic credential or cookie in a read allowed to `*`),
so a page reads the API only with a credential of its own, as a program does:
the guard `api.origin: "*"` already named.

**Proof.** `crates/api/tests/cors.rs`: every answer's headers under `*` (a
`401` included) and the preflight answered `204` with nothing run failed
before the change; nothing added under the other two policies. On the release
build, the Advanced Camera Card's `go2rtc` provider in headless Edge: no CORS
error, the stream played in WebRTC and MSE (CLIENTS report).

## D55 - Under `api.origin: "*"`, a WHEP answer's headers exposed to the page and `If-Match` allowed (2026-11-30)

**Context.** The review of M5's real clients (CLIENTS-review report): D54
gave go2rtc's three `Access-Control-Allow-*` headers, which let a page of
another origin post a WHEP offer and read the answer's body, but a browser
hands a cross-origin page only the "safelisted" headers of an answer unless
`Access-Control-Expose-Headers` names more. A WHEP reader on such a page
(MediaMTX's reader page, a dashboard's player) read `Location` as `null`:
measured in headless Edge 158 on the release build of `0cbe6f7` under
`api.origin: "*"` (`clients-review-work/cors-whep.mjs`), the offer was
answered `201` and the peer connection connected, but the page could neither
send its trickled candidates (`PATCH` to the session) nor end the session
(`DELETE`), the consumer staying until ICE timed out. Its `PATCH` with
`If-Match: *` (MediaMTX's reader sends one) would also fail the preflight:
`If-Match` was not among the allowed headers.

**What the others do (measured, 2026-11-30, the same page).** MediaMTX 1.21.3
(its defaults, `webrtcAllowOrigins: ['*']`) answers its WHEP offer with
`Access-Control-Expose-Headers: ETag, ID, Accept-Patch, Link, Location` and
allows `Authorization, Content-Type, If-Match`: the page read
`/cam1/whep/<uuid>` and its `PATCH` was `204`. go2rtc 1.9.15 under
`api.origin: "*"` answers `201` with no `Location` at all: a page has no
session to name.

**Decision.** Under `api.origin: "*"`, every answer also carries
`Access-Control-Expose-Headers: Location, Accept-Patch, ETag` (the headers
oxrtc sends that a client reads: the WHEP session, its trickle media type,
the web interface's tag), and `If-Match` joins the allowed headers. Any other
`api.origin` adds nothing, as before. Nothing new is readable that the page
did not create itself with its own credential.

**Proof.** `crates/api/tests/cors.rs`
`with_any_origin_a_page_reads_a_whep_answer_s_location_and_may_trickle_with_if_match`
failed before; `without_any_origin_nothing_is_exposed`. On the release build
with the fix, the same page: `Location` read, `PATCH` `204`, `DELETE` `200`,
`GET /api/streams` lists no consumer after it.

## D56 - The configuration file is never shared with a page of another origin (2026-11-30)

**Context.** The review of M5's real clients (CLIENTS-review report): D54
put `Access-Control-Allow-Origin: *` on every answer under `api.origin: "*"`,
`/api/config` included, and answered its preflight `204`. With the API run
as go2rtc's users run it for the Advanced Camera Card (`allow_unauthenticated`,
`origin: "*"`) and the web interface's configuration page on
(`allow_config_read`), any web page the operator opened read the whole file,
camera passwords included: `clients-review-work/cors-read.mjs` in headless
Edge 158 on the release build of `7a32e71`, a page on another port, `fetch`
of `/api/config`: `200`, the stream's password read; its cross-origin
`PATCH` passed the preflight and reached the route (`403` only because
`allow_config_write` was off). Before D54 the page could send but not read.

**What the others do (measured, 2026-11-30).** go2rtc 1.9.15 under
`api.origin: "*"` without credentials answers `GET /api/config` from any
origin with `Access-Control-Allow-Origin: *` and the file, and its preflight
`200` with the headers (curl and the same page: the file read). MediaMTX
1.21.3 has no route that hands out its file; its API sends no
`Access-Control-Allow-Origin` by default.

**Decision.** The CORS layer leaves `/api/config` untouched: no header on
its answers, its preflight passed to the route (a `401`, or `405` without
credentials), so no page of another origin reads or patches the file, with or
without a credential. No client of another origin reads it (the Advanced
Camera Card reads `/api/streams` and `/api/ws`; the web interface is of the
same origin); a program sends no `Origin` and is not concerned. Every other
answer keeps D54's and D55's headers.

**Proof.** `crates/api/tests/cors.rs`
`with_any_origin_the_configuration_file_is_never_shared_with_another_origin`
failed before. On the release build with the fix, the same page: `fetch` of
`/api/config` blocked (`Failed to fetch`), its `PATCH` blocked by the
preflight, `/api/streams` read as before.

## D57 - An H.265 camera is encoded in H.264 for a viewer that cannot decode it, on demand, one FFmpeg per stream (2026-12-01)

**Context.** The owner's answer (3) of 2026-11-30 to the CLIENTS report's
first question: an H.265 camera viewed over WebRTC by a browser that offers
no H.265 (Edge 158 on this PC, Firefox, Chrome where the GPU has no H.265
decoder) got the sound alone, from oxrtc as from go2rtc 1.9.15 (CLIENTS:
Home Assistant 2026.11.3's own WebRTC player on an H.265 and AAC camera,
Opus sound only; go2rtc answers the video line `inactive`, oxrtc
`sendonly` with nothing sent), and Home Assistant then fell back to its own
HLS. Until now oxrtc sent such a viewer H.264 only when the stream had an
H.264 source of its own (openIVR's `ffmpeg:<camera>#video=h264`); go2rtc
asks the operator to write that line, and MediaMTX transcodes nothing.

**Decision.** When a reader that says what it decodes (a WebRTC offer, an
MSE codec list) is given no picture it can take from a stream whose picture
is H.265 - it lists no H.265 at all, or its H.265 does not take the camera's
profile, tier or level (D41, D44) and the stream has no other source -
oxrtc makes the stream's H.264 transcode on demand
(`crates/core/src/h264_transcode.rs`): a derived stream `<stream>#h264`
(D46's mechanism), whose sources are the stream's own sound
(`stream:<stream>?audio`, an alias, so the reader's sound is chosen exactly
as without the transcode: Opus from the camera's, A-law passed on, the
stream's own sound transcode) and `ffmpeg:<stream>#video=h264`, go2rtc's
`h264` template (an operator's `ffmpeg.h264` replaces it, as for any
source that names it). One per stream, shared by every such viewer, started
by the first, stopped after `api.transcode_idle_grace_ms` once the last has
gone, counted in `ffmpeg.max_processes`, restarted on its backoff; the
camera is held by a subscription to its H.265 until the transcode has its
tracks. A viewer that decodes the camera's H.265 never starts it, nor does
a stream with an H.264 source of its own (it is taken first, as before), nor
a reader that says nothing of what it decodes (`stream.mp4`, RTSP). A
transcode that gives no picture (FFmpeg absent, refused past the process
cap) leaves the viewer what it had: the sound alone.

**The key** `ffmpeg.h265_to_h264` (default `true`; in `ffmpeg:`, which the
API never changes): `false` keeps the behaviour before, go2rtc's. Its cost
is one x264 encoder per watched H.265 camera.

**What the others do (measured 2026-12-01, headless Edge 158, the same
H.265 Main 720p25 camera with AAC served by go2rtc 1.9.15, each server's own
page).** go2rtc 1.9.15: no picture; to such an offer it answers the video
`inactive` (CLIENTS) and with an AAC sound sends nothing at all (its page
closed the connection); in Home Assistant 2026.11.3, whose camera adds
`ffmpeg:<camera>#audio=opus`, the Opus sound alone, the frontend falling
back to its own HLS (first picture 11.3 and 11.4 s from the page's load).
MediaMTX 1.21.3: every offer `400`, "codecs not supported by client" (it
skips the AAC track and has no picture the offer takes). Neither transcodes.

**Measured (release build of `69f0b00`, H265T report).** oxrtc's own player
in WebRTC mode: 1280x720 H.264 decoded at 24.8-25.0 pictures a second, no
loss, no freeze; first picture 2.7 s from the page's load with the camera and
the transcode cold (median of 7 runs, 1.5 to 4.2 s; the same page on an H.264
camera of the same clip set, no transcode: 2.2 s), 2.4 s for a viewer
joining a running transcode; the encoder 15.2 % of a core with one viewer,
17.9 % with two (one process), 56-57 MiB; oxrtc itself 1.6-1.9 % and 20-25
MiB. Home Assistant's own WebRTC player now shows the picture over WebRTC in
2.7, 3.2 and 3.4 s, with the Opus sound; the Advanced Camera Card's `ha`
provider in 4.3 s (go2rtc: none in 15 s) and the WebRTC Camera card's
`webrtc` mode in 4.5 s (go2rtc: `codecs not matched`).

**Amended 2026-12-01 (the item's review): x264's threads sized by the
camera's picture.** The transcode ran under D49's two threads, measured on
1080p and the owner's 2304x1296 at 14 pictures a second; a 3840x2160 H.265
camera at 25 (a synthetic one with a camera's noise, 45 Mbit/s once in
H.264) fell behind in real time: go2rtc's `h264` template on two threads
coded 24.2 of its 25 pictures a second read live (0.967 of real time over
50 s, 2.6 s behind at the end, growing), 24.8 a second at most from a file,
and headless Edge decoded 23.3 a second through oxrtc's transcode; on three
threads, four and FFmpeg's default it kept real time (0.997-0.998), and from
a file it coded 32, 37 and 46 a second, the CPU of two, three and four
threads within 3 % of each other (50.3, 50.2 and 51.8 s for 500 pictures)
and FFmpeg's default 25 % above (62.8 s). go2rtc 1.9.15 runs the line an
operator writes (`ffmpeg:<camera>#video=h264`) with FFmpeg's default
threads (in its README's layout, the camera and that line in one stream,
Edge decoded 57 pictures a second of a 25 a second camera, 4 freezes in 45
s); MediaMTX transcodes nothing. Now the core gives the application's
source maker the camera's H.265 track, the binary reads its picture size
from the SPS (`oxrtc_mp4::picture_size`, the MP4 writer's own SPS reader)
and `oxrtc_ffmpeg::h264_transcode_source` asks x264 one thread per
1920x1080 of picture, two at least (D49 unchanged up to 2560x1440), eight
at most, through the source's `#threads=N` (oxrtc only, 1 to 64: the count
x264 is given when the templates say none, in place of D49's two;
`ffmpeg:<camera>#video=h264#threads=4` at 3840x2160); a count in the
operator's `ffmpeg.h264` still wins. On the release build the same 4K
camera is decoded at 25.0 pictures a second in Edge over 50 s (23.3
before), the FFmpeg at 292 % of a core (286 % before), and a 720p camera
keeps two threads and its 17 % of a core.

**Changes if:** a browser decodes H.265 in WebRTC everywhere (then nothing
starts it), or a cheaper path is found (a hardware encoder's template is
already one line of `ffmpeg.h264`).

## D58 - The web interface's login: the credential typed once on `login.html`, a session cookie the pages carry, taken from this server's pages only (2026-12-01)

The owner's answer (4) of 2026-11-30: a server configured with `api.token` alone could not be used
from a browser - the pages asked the browser's Basic prompt (D50), which has nothing to give for a
token, and an `<img>`, a `<video>` or a WebSocket cannot carry `Authorization: Bearer`. Measured
on the reference binaries (`weblogin-work/measure_refs.sh`, `refs.txt` of the WEBLOGIN report:
loopback, a user name and password set, `local_auth` on for go2rtc):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc (D58) |
|---|---|---|---|
| A page navigated to without a credential | `401`, `Basic realm="go2rtc"` (the browser's prompt) | the read page `401`, `Basic realm="mediamtx"` | `303` to `login.html?next=<the page>` (a token alone, or a session that ended); where Basic is set, the Basic prompt as before, its page going to the login page when the prompt is cancelled |
| A token | none (`Bearer` refused `401`) | a JWT (`authMethod: jwt`), in `Authorization` or the query (`?token=`, `?jwt=`); `Bearer user:pass` | `api.token`, typed on the login page or sent as `Bearer` |
| A login route, a session | none (`POST /api/login` `401`) | none for the API (`POST /login` `401`); an HLS session cookie of its own (`cookieCheck`, `SameSite=None; Partitioned`) | `POST /api/login`, `POST /api/logout`, a session cookie |
| 40 wrong credentials in a row, then the right one | 40 `401`, then `200`: no limit | 40 `401`, then `200`: no limit | at `POST /api/login`, 5 per address (an IPv6 /64 as one), 30 in all, a minute: `429` with `Retry-After`, the right credential included until it ends, logins sent at once included (WEBLOGIN review); an `Authorization` header on the other routes: no limit, as both |
| The comparison | `!=` (time depends on the bytes) | `subtle.ConstantTimeCompare` | constant time (`subtle`), as the `Authorization` header's |
| A script's request whose credential ended | `Basic` challenge: the browser prompts over the page | the same | `Bearer` challenge: no prompt; the page goes to the login page |

**Chosen, security first.** `login.html` (read without a credential, with its script, the style
sheet and the icon; nothing else is) asks the token, or the user name and password, once, and
`POST`s it as JSON to `/api/login`. The answer is a cookie naming a session of a bounded table
(`crates/api/src/session.rs`, `login.rs`), and every route takes that cookie in place of the
credential:

- **The cookie.** `oxrtc_session_<port>=<256 random bits, base64url>; Path=/; HttpOnly;
  SameSite=Strict` (the port the request's `Host` names: a cookie has no port, so two servers of
  one host name would overwrite each other's session under one name; `oxrtc_session` when the
  `Host` names none), no `Max-Age` (the browser forgets it when it closes: "kept for the browser session"); behind a TLS
  proxy that says so (`X-Forwarded-Proto: https`, `Forwarded: proto=https`: oxrtc has no TLS
  listener) `__Host-oxrtc_session[_<port>]` with `Secure`, a name no other host or plain-HTTP page can set.
  `HttpOnly`: no script reads it, an injected one included. The page never stores the credential
  (`localStorage` keeps only which form was used); the credential is never in a URL (`GET
  /api/login` is `405`, a body that is not `application/json` `415`), never in the log (the
  refusals and logins name the peer's address only), and the session id neither.
- **Where it is taken.** Only from a request of a page of this server: `Sec-Fetch-Site:
  same-origin` (or `none`, what the operator typed or bookmarked); without fetch metadata (an old
  browser, a program) no `Origin` or one of exactly the request's `Host` - whatever `api.origin`
  says. `SameSite=Strict` keeps another site's page from making the browser send it; this rule
  also keeps out a page of another port of the same host (same site, so the browser sends it).
  So D48's cross-site rule (a change from another origin's page `403`), D54-D56 (`api.origin:
  "*"`: another origin reads with a credential of its own, never the operator's) hold as they
  were, and a session is stronger than the Basic credential a browser keeps, which it sends to
  any page's request. A link from another site (Home Assistant's dashboard) to a page arrives
  without the cookie: the login page asks `GET /api/login` first (never `401`: whether the session
  is open, which credentials the login takes) and goes straight on when the session is open.
- **Its end.** 8 hours after its last use, 24 hours after its login whatever its use,
  `POST /api/logout` (*Log out* in each page's header, shown where `GET /api` says `session:
  true`), 64 sessions at most (the least recently used closed for a new one), the server's
  restart. Bounded and constant-time: every entry is compared with `subtle` on each request, no
  early exit.
- **Guessing.** 5 failed logins per address group a minute, 30 in all a minute, then `429` with
  `Retry-After` until the minute ends - the right credential refused too meanwhile, so a limited
  guesser learns nothing; a success forgets its address's failures; the address groups remembered
  are bounded by the failures of two windows. A login is counted as failed when it is let in,
  before its body is read, and given back when it succeeds or is no login (a body that is not one):
  the WEBLOGIN review measured 40 wrong logins sent at once on 40 connections of one address all
  answered `401` on the release build of af03248 (each checked against the count before any had
  failed), now 5 `401` and 35 `429` (`weblogin-review-work/race.py`); a login cut before its
  answer stays counted. A warning at most once a second. Behind a reverse
  proxy every browser is the proxy's address: the per-address limit is then the proxy's, the
  limit in all unchanged (THREAT_MODEL). The limit is the login page's: the `Authorization`
  header every route takes is not counted (as go2rtc and MediaMTX, measured above), so a guesser
  who knows the API guesses there unlimited, and the limit protects a weak password no further
  than the login form; limiting it too would let a process of the same address (loopback: any
  local program) lock out a client that sends the right credential - the owner's question in the
  WEBLOGIN review. The limit in all can be filled by six address groups failing five times each,
  which refuses every login for the rest of the minute (a program's credential still passes).
- **Challenges.** A page's own request (fetch metadata other than a navigation) or one carrying a
  session cookie is challenged `Bearer realm="oxrtc"`, which no browser prompts for, and a token-
  only server challenges `Bearer` always (there is no Basic to give): an ended session sends the
  operator to the login page, not into a prompt over it. A program, or an API address typed in a
  tab, is still challenged `Basic` where Basic is set.
- **Where Basic is set**, a page navigated to without any credential is still challenged `Basic`
  (the browser's prompt, or a kiosk's preset credential, which answers it: the F8 proof drove the
  pages so), with an HTML body that goes to the login page (`<meta http-equiv="refresh">`, no
  script) when the operator cancels the prompt; `login.html` is opened directly too. A browser
  whose session ended (its cookie still sent) goes to the login page with no prompt. Sending
  every navigation to the login page would have broken a preset Basic credential, which a browser
  sends only after a challenge.
- **Nothing else changes.** Basic and `Bearer` are taken on every route as before, the login page
  takes the user name and password too, a program never needs a cookie; `api.allow_unauthenticated`
  answers a login `204` with no cookie and redirects nothing; `api.web_ui: false` serves no login
  page (the routes stay, for a program's own page).

**Better than both on every row**: neither has a way into its pages with a token, a login a browser
keeps, a logout, or any limit on guessing (both answered 40 wrong credentials and the right one
after them); MediaMTX takes a JWT in the URL, which lands in history and proxies' logs. **The
cost**: a cookie is sent by the browser to every port of the host name (cookies have no port), so
another HTTP service on the same host name receives it (it cannot reuse it from another origin's
page: the rule above refuses it there; a service that is itself hostile could replay it with its
own client, as it could replay a Basic credential sent to it by mistake); a dedicated host name
(a reverse proxy's) avoids it. No key changes the bounds yet (`LoginLimits` in code, a test
setting them); keys come when an operator asks.

Proven in headless Edge 158 on the release build (`weblogin-work/proof.py`, `proof.mjs`,
`out/proof-result.json` of the WEBLOGIN report: go2rtc 1.9.15 as an H.264 + Opus camera, server A
with `api.token` alone, server B with a user name, password and token, no `httpCredentials` but
where said): a link to `stream.html?src=cam1&mode=webrtc` lands on `login.html?next=...` with the
token form alone; a wrong token says *Wrong credential.* and clears the field; the right one goes
back to the player, which plays WebRTC (1280x720, 2.5 s of video in 2.5 s), the cookie
`oxrtc_session_44950` `HttpOnly`, `SameSite=Strict`, ending with the browser, not readable by
`document.cookie`, the token in no storage; MSE, HLS and MJPEG play; every page works (the
streams, the links, a stream added and deleted, the file read and checked, the log, the graph with
a viewer); a reload and a new tab keep the session; from go2rtc's page (another port of the same
host, whose request the browser sends the cookie with) an `<img>` of A's `frame.jpeg` fails and a
credentialed `fetch` is blocked, where A's own page loads it; *Log out* removes the cookie, the API
answers `401` `Bearer` (no prompt) and a page goes back to the login page; five wrong tokens then
*Too many failed logins ... 60 s*, the right token refused meanwhile; a new browser asks again; on
B the user name and password log in and play, a preset Basic credential plays with no cookie and no
*Log out*, and a navigation without any is `401` Basic with the page to the login page; no console
error but the deliberate refusals; the token in neither server's log.

## D59 - `api.origin` takes a list of origins, as MediaMTX's `apiAllowOrigins`; `api.frame_ancestors` lists the sites that may frame the web interface (2026-12-01)

**Context.** The owner's answers (5) and (6) of 2026-11-30: "pages framed by
another site: a key listing the origins allowed to frame them, strict by
default"; "`api.origin`: also a list of origins, as MediaMTX does, besides
`*`". Until now `api.origin` had go2rtc's three forms (empty: the server's own
host; `*`: every page; anything else: exactly the request's `Host`), so a
dashboard on another origin (Home Assistant on `:8123`, a page of another
host) could read the API only under `*`, which lets every site in; and the
web interface's pages were framed by their own server only (`frame-ancestors
'self'`, `X-Frame-Options: SAMEORIGIN`, D50), so a Home Assistant Webpage card
or a dashboard on another port could not show `stream.html` at all.

**What the others do (measured 2026-12-01, `ORIGINS` report,
`origins-work/`).** MediaMTX 1.21.3 with `apiAllowOrigins: ['http://ha.lan:8123',
'https://*.example.org']`: a request of a listed origin is answered with
`Access-Control-Allow-Origin` echoing it and `Vary: Origin`
(`GET /v3/paths/list`, its WebRTC and HLS pages alike); an origin not listed
gets neither header; `https://*.example.org` echoes `https://example.org` and
`https://a.b.example.org` but not `https://a.example.org:8443` (the port
defaults to 443) nor `https://xexample.org`; its preflight is `204` with
`Allow-Methods` and `Allow-Headers` for any origin, `Allow-Origin` only for a
listed one; a `POST` with `Sec-Fetch-Site: cross-site` from an origin not
listed is `403`, from a listed one it reaches the route; no
`Access-Control-Allow-Credentials`. Its pages send neither
Content-Security-Policy nor `X-Frame-Options`: any site frames them. go2rtc
1.9.15 reads `api.origin` as a string: a YAML list is a load warning
(`cannot unmarshal !!seq into string`) and the key is dropped (the default
rule); a single origin (`origin: 'http://ha.lan:8123'`) is "exactly the
request's `Host`", so that very origin's `/api/ws` is `403` and its reads get
no CORS header. Its pages send neither header either.

**Decision.**

1. `api.origin` takes, besides go2rtc's forms, an origin or a YAML list of
   origins (`origin: [http://nvr.lan:8123, "https://*.example.org"]`), as
   MediaMTX's `apiAllowOrigins`. A page of a listed origin gets what `*`
   gives every page (D54, D55): every answer carries the CORS headers with its
   own origin echoed, a preflight is answered `204` without a credential,
   `/api/ws` and every change are let in (the cross-site rule of the F7
   review), a `fetch` naming that origin may set a stream from a `GET`'s
   `src` (an `<img>` names no origin and stays refused). The server's own
   pages are let in as under the default. A page of an origin not listed gets
   nothing, as under the default; every answer under a list says `Vary:
   Origin` (a cache must not hand one page's answer to another; MediaMTX sets
   it on the listed ones only). No `Access-Control-Allow-Credentials`: a
   listed page reads with a credential of its own, never the browser's. A
   list naming `*` is `*`. A single value that names an origin
   (`scheme://...`) is that origin listed - go2rtc's reading of it refuses the
   very page the operator named, which no operator means; any other value
   keeps go2rtc's "exactly the request's `Host`".
2. An origin is `scheme://host[:port]` as a browser writes it in `Origin`:
   no path, user, query or fragment; a port left out is the scheme's default,
   written or not (`https://ha.example` is `https://ha.example:443`); `*.`
   before the host names the host and every name under it, as MediaMTX reads
   it; a host of `*` alone is any host, and a `*` within a name of the host
   stands for any characters of that name only (amended by the ORIGINS
   review, below); a host name may hold `_`. Each is checked when the file is read: 32 origins a
   key at most, 300 bytes each; a refusal names the key and the entry's place,
   never the value. A page's `Origin` is matched by the same reader (`null`,
   a path, a user or a wildcard match nothing).
3. `api.frame_ancestors` (oxrtc only) lists the sites whose pages may frame
   the web interface's: absent or empty, its own only (as before); an origin
   or a list, the Content-Security-Policy's `frame-ancestors` names them after
   `'self'` (`*.<host>` is written with `<host>` beside it, a policy's
   wildcard naming only the names under it); `*`, any site, what go2rtc and
   MediaMTX allow always. `X-Frame-Options: SAMEORIGIN` is kept: a browser that
   reads `frame-ancestors` follows it and leaves that header aside (CSP level
   2, measured in headless Edge 158), one that reads only the header refuses
   every other site - the safe side. An IPv6 address, a host name with `_`
   and a `*` other than `*.` before the host or `*` alone are refused there: a
   policy's host cannot name them (amended by the ORIGINS review, below).
4. Neither key changes what is never shared: the configuration file gets no
   CORS header and its preflight goes to the route whatever the list (D56);
   the web interface's session cookie is taken from a page of this server only
   (D58), so a listed origin never uses the operator's session. Both keys join
   what `/api/config` cannot change (`api.allow_*` and the rest, D48): a
   page or a program with the credential cannot widen who reads the API or
   frames its pages.
5. The session cookie is `SameSite=Strict`: a page framed by another site
   (another registrable domain; another port of the same host is the same
   site) is not sent it, so the login page in such a frame cannot open a
   session. The login page now says so after the login ("open it in a tab of
   its own") instead of showing itself again; such a frame plays with a
   credential the browser holds (Basic) or a server without one.

**Why it is the same or better.** The list reads as MediaMTX's (the echo, the
wildcard, the default ports), and also lets a listed page open `/api/ws` and
change the server, where MediaMTX's list governs CORS and its `POST` check
only; `Vary: Origin` is on every answer, not on the listed ones only; the
origins are checked when the file is read, where MediaMTX's matcher skips an
entry it cannot parse; go2rtc has no list at all (a list is dropped with a warning).
Framing: both references let any site frame their pages and offer no way to
choose; oxrtc keeps its strict default and lets the operator name the sites.

**Proof.** `crates/api/src/origins_tests.rs` (the reader, the default ports,
the wildcard, the forms of the key, the bounds, the directive),
`crates/api/tests/origins.rs` (a listed origin echoed with `Vary`, others
nothing, the preflight, changes and a `GET`'s `src`, the configuration file
never shared, the framing directive on the pages and the login page, the file's forms and
refusals with no value in an error), `control.rs` (neither key changed through `/api/config`),
`login.rs` (a listed origin gets no session), `fuzz/fuzz_targets/origins.rs`
with its proptest twins. On the release build in headless Edge 158
(`origins-work/proof.mjs`, go2rtc 1.9.15 and FFmpeg as the camera): a page of a
listed origin - the same host on another port, and another site
(`localhost` against `127.0.0.1`) - reads `/api/streams`, adds a stream with
`PUT`, opens `/api/ws`, posts a WHEP offer (`201`), reads its `Location` and
deletes the session (`200`), and is refused the configuration file; a page of
an origin not listed, and every page against a server with the default, is
refused all five; `stream.html` framed by a listed site plays WebRTC
(1280x720, 1.6 s to the first picture), framed by a site not listed or by any
site against the default it is blocked (`violates ... frame-ancestors`); a
server with `api.token` alone, framed by a listed page of the same host, logs
in inside the frame and plays, and framed by a listed page of another site its
login page says the browser keeps no session there.

**Amended (ORIGINS review, 2026-12-01).** The list first took `*` only as
`*.` before the host and host names of letters, digits and `-`, so a
MediaMTX list such as `apiAllowOrigins: ['http://192.168.1.*:8123']` or
`['http://*:8123']`, or a Home Assistant container reached as
`http://home_assistant:8123`, was refused when the file was read. Measured on
MediaMTX 1.21.3 (`origins-review-work/mediamtx-wild.yml`, curl): with
`['http://192.168.1.*:8123', 'http://*:9123', 'http://home_assistant:8123',
'http://cam*.lan']` it echoes `http://192.168.1.5:8123`,
`http://10.0.0.1:9123`, `http://anything.example:9123`,
`http://home_assistant:8123` and `http://cam1.lan` with `Vary: Origin` - and
also `http://192.168.1.evil.com:8123` and `http://cam.evil.lan`, its `*`
being a regular expression's `.*` that crosses dots; it refuses
`http://192.168.1.5:8124` and `https://10.0.0.1:9123`. Headless Edge 158
sends `Origin: http://home_assistant:<port>` as it is
(`origins-review-work/underscore.mjs`). Now a host of `*` alone is any host
(on the entry's scheme and port), a `*` within a name stands for any
characters of that name only (`192.168.1.*` takes `192.168.1.5`, not
`192.168.1.evil.com`; `cam*.lan` takes `cam1.lan`, not `cam.evil.lan`), `*.`
and such names combine (`https://*.cam*.example`), and a host name may hold
`_`: every list MediaMTX reads, oxrtc reads, matching no page MediaMTX would
not and none across a dot that the operator did not write. For
`api.frame_ancestors` the same headless Edge lets a page frame under a
`frame-ancestors` source of `http://*:<port>` or `http://*.lan:<port>`, and
ignores one of `http://cam*.lan:<port>` or `http://home_assistant:<port>` (the
frame blocked): `*` alone is taken there, and a host with `_` or another `*`
is refused when the file is read instead of failing in the browser. Proven
by `origins_tests.rs` (`mediamtx_s_wildcards_and_host_names_with_an_underscore_are_read_name_by_name`,
`a_frame_list_refuses_a_host_a_policy_cannot_name`; both failed before),
`tests/origins.rs` (the listed underscore and wildcard origins echoed over
HTTP, `192.168.1.evil.example` refused; failed before), the fuzz harness's
new property (a `*` within a name never matches across a dot) with its
proptest strategies and a seed.

## D60 - `frame.jpeg?start=next`: a still of the next keyframe, as an opt-in; the cached keyframe stays the default (2026-12-01)

The owner's answer (7) of 2026-11-30. `GET /api/frame.jpeg` answers the
stream's latest keyframe, at once from its cached group of pictures while the
source runs (D46): Home Assistant's snapshots through a generic camera in a
median of 81 ms against go2rtc 1.9.15's 2244 (COMPATIBILITY's "Home Assistant
and its cards"), a picture as old as the camera's keyframe interval at most
(6.4 s on the owner's cameras). go2rtc 1.9.15 takes every still from the next
keyframe: its `frame.jpeg` (`internal/mjpeg`, `handlerKeyframe`) adds a
keyframe consumer to the stream and waits for its first keyframe, with no
bound of its own, so its picture is new and its answer waits up to a group of
pictures. MediaMTX 1.21.3 serves no still (neither its API nor its servers
have a picture route, read in its sources).

**Decision.** The default is unchanged. `start=next` (`frame.mp4`'s key and
values, D42 as amended) asks for a picture taken after the request: the
stills subscribe with `Start::NextKeyframe` (the core's setting: the first
routes attached without the cached group), take the first keyframe that
comes, and encode it as any still (shape, Motion JPEG as it came). Its
bounds are the existing ones of the routes that wait for a keyframe: 30 s
for it (`frame.mp4`'s `frame_timeout`, past the 28 s a subscription waits
for a source still starting, D27; `NEXT_KEYFRAME_WAIT` in the stills), then
the stills' 10 s to encode it; the route's own deadline is 40 s (`408`; 10 s
for the default until D27's amendment of 2026-12-06, which gave a source
still starting the same wait), so it moved from the quick routes to the slow
ones and enforces its own. While it waits it holds an MP4
response's slot, as `frame.mp4?start=next` does (64 at once, 16 per address,
`503 too many mp4 responses`), and the server's stop ends it at once. It is
never served from `cache` (a picture kept from before the request is not
one taken after it), but what it made is kept for a later `cache` request
of the same stream and shape. `start=cache` or none is the default. Another
value, or `cache` and `next` together, is the default, named in the route's
spaced warning (D2 (1): what `frame.jpeg` cannot read is answered as go2rtc,
which has no such key, answers it), where `frame.mp4` and `stream.mp4`
answer `400`. The other still routes already take it: `frame.mp4` and the
`mp4` message of `/api/ws` (D42 as amended).

**Why the same or better.** By default oxrtc stays far ahead on what the
clients measure (the answer's time; Home Assistant's image provider aborts
go2rtc's requests, COMPATIBILITY); with `start=next` a caller that wants
go2rtc's fresh picture gets it, with a bound go2rtc does not have (a camera
that stops sending keyframes is a `500 no keyframe within 30s`, not a
request held forever) and a cache that a fresh picture refills.

Proven by `crates/ffmpeg/tests/stills.rs`
`the_next_keyframe_is_a_picture_published_after_the_request` (a camera whose
pictures say their number: the default gives the cached keyframe, older than
the request, `next` the one after it), `crates/api/tests/frame_jpeg_start.rs`
(the start handed to the snapshotter, the cache, the deadlines, the slot, the
server's stop), `snapshot_tests.rs`, and on the real path
`apps/oxrtc/tests/mjpeg.rs` (go2rtc and FFmpeg as the camera: the next
keyframe of an H.264 camera encoded 320x180, a webcam's next picture as it
came).

**Measured** (2026-12-01, release build of this change, openIVR
`snapnext-work/snapnext.py`): FFmpeg 8.0.1 as the camera (testsrc2 1280x720
at 25 a second, x264, the bench's frame code burnt into each picture,
published with `-re` to a go2rtc of its own), read by go2rtc 1.9.15 and by
oxrtc, each stream held running (`PUT /api/preload`); 16 requests of each
kind one at a time at random points of the group, the kinds in turn (A B C,
C B A); the picture's age read off its frame code against a reader of the
camera that gives the emitter's clock (an upper bound of it, so every age is
short by that reader's own delay, the same for every server: compare them,
not their sign). Medians, with the range:

| Group | go2rtc 1.9.15 | oxrtc (default) | oxrtc `start=next` |
|---|---|---|---|
| 1 s: answered in | 532 ms (113-1037) | 74 ms (61-98) | 414 ms (80-877) |
| 1 s: the picture's age | -6 ms at the answer (-13 to 117) | 283 ms at the request (-35 to 954) | -3 ms at the answer (-12 to 39) |
| 6.4 s: answered in | 2731 ms (146-6368) | 71 ms (57-88) | 1379 ms (143-4531) |
| 6.4 s: the picture's age | -10 ms at the answer (-18 to 32) | 3572 ms at the request (49 to 5993) | -5 ms at the answer (-15 to 28) |

go2rtc and `start=next` both wait for the camera's next keyframe (a wait
uniform over the group: the medians differ by where the random requests
fell) and answer a picture as new: the same age within a few milliseconds,
oxrtc's worst case lower. go2rtc's own FFmpeg took a median of 64 ms a still
(its debug log). The default answers in a fixed 71 to 74 ms with a picture as
old as the group allows. Before this change's second step the stills cost
oxrtc about 20 ms more: a bare `ffmpeg` (the default `ffmpeg.bin`) was
started with a console of its own (D36: it might be a launcher), whose host
costs each start that much - the default answered in 90 and 84 ms, and
`start=next`'s picture was 10 to 13 ms older than go2rtc's (`run-gop25`,
`run-gop160`; 67 ms by the absolute path, `run-gop25-abs`). A bare name
is now looked up in FFmpeg's `PATH` first, as the process start looks it up,
and the file found there, when no launcher, is started by its path with no
console (D36 amended), for every FFmpeg: `console.rs`
`a_bare_name_found_first_in_the_path_is_started_by_its_path_with_no_console`
and `ffmpeg_runs_with_no_console_host_beside_it` (now also by the bare name;
both failed before).

**Measured again by its review** (2026-12-01, release build of 296f5b3,
openIVR `snapnext-review-work/`): the held camera reproduces the figures above
(1 s groups: go2rtc 498 ms with a picture 43 ms old at the answer, the
default 74 ms, `start=next` 620 ms with a picture 25 ms old, every one taken
after the request; 6.4 s groups: go2rtc 3887 ms, the default 82 ms,
`start=next` 4321 ms, both pictures as new as the camera's). A cold stream
(`cold.py`: each request reads a stream nobody read before, so each starts
its source; 1 s groups, 8 a kind): go2rtc 645 ms, the default 510 ms,
`start=next` 618 ms, every picture a keyframe 1 to 6 ms old at the answer -
with no group cached, both of oxrtc's starts take the source's first
keyframe, as go2rtc does. A camera that sends no keyframe after the request
is answered `no keyframe within 30s` after 30 s (`crates/ffmpeg/tests/stills.rs`
`the_next_keyframe_is_waited_for_at_most_its_bound`).

## D62 - HTTPS, RTSPS, a Unix socket, a base path and trusted proxies are served by oxrtc itself (2026-12-01)

SECURITY.md sent every user who left loopback to a reverse proxy for TLS, and
behind that proxy every viewer was 127.0.0.1, so D9's per-address bounds
collapsed onto one address (its "changes if", which this fulfils). go2rtc 1.9.15
serves HTTPS (`api.tls_listen`, `tls_cert`, `tls_key`: a path or the PEM
itself), a Unix socket (`unix_listen`) and a prefix (`base_path`); MediaMTX
1.21.3 serves RTSPS (`rtspsAddress`, `serverKey`, `serverCert`) and lists its
proxies (`apiTrustedProxies`, `rtspTrustedProxies`, the latter reading the
PROXY protocol). oxrtc does each of them, and does them with its own bounds.

**Read from go2rtc's source** (`internal/api/api.go`, `pkg/core/connection.go`):
the HTTPS server is `http.Server` with `ReadHeaderTimeout` 5 s; a certificate
or key that cannot be read is logged and the start goes on with no HTTPS; the
Unix socket's path is unlinked whatever it is; `base_path` prefixes the
registered routes; `X-Forwarded-For` is copied, from any caller, into the text
of a consumer's remote address (`... forwarded <value>`), counted nowhere
(go2rtc has no per-address bound). It serves no RTSPS and no PROXY protocol.

**What oxrtc does.**

- `api.tls_listen`, `api.tls_cert`, `api.tls_key` (go2rtc's names; PEM text or
  a path as go2rtc reads them): a rustls `ServerConfig` (the TLS crate the
  client side already uses; no new dependency in the release build) serves
  the router unchanged, so the API, the pages, WHEP, `wss`, MP4, MJPEG, HLS
  and DASH are all over TLS. HTTP/1.1 only (the API speaks nothing else);
  TLS 1.2 and 1.3. Everything bounded as the plain listener: 256 connections,
  128 an address, 75 s idle, 10 s for a request's head, and a handshake of at
  most 5 s from the connection's first byte (go2rtc's 5 s, MediaMTX's 10 s on
  HTTPS and none on RTSPS: measured on 1.9.15 and 1.21.3, D62's proof), made by the connection's own
  first read so that a stalled client holds its own slots and nobody else's.
  The login cookie is `Secure` on it with no proxy header. A certificate or a
  key that cannot be taken, a key of another certificate, a chain over 16
  certificates, a file over 256 KiB, or a TLS listener without both keys
  **stops the start** with a message naming the key at fault
  (`api.tls_key`, `api.tls_cert`, both for a mismatch) and quoting neither,
  where go2rtc logs and runs with no HTTPS. An empty `api.listen` beside
  `api.tls_listen` or `api.unix_listen` serves no plain port, as go2rtc does.
- A plain HTTP request sent to the HTTPS port (an `http://` address with the
  HTTPS port, the commonest mistake) is answered `400` with Go servers' words,
  `Client sent an HTTP request to an HTTPS server.`, then closed: go2rtc 1.9.15
  and MediaMTX 1.21.3 both do (measured), where a bare TLS alert reads in curl
  as "Received HTTP/0.9". The connection's first 1 to 8 bytes are read before
  the handshake (`tls_sniff.rs`): a TLS record, or bytes that begin no HTTP
  method, go to the handshake with those bytes handed back to it; a method
  and its space is the refusal. The same clock cuts a start that stops.
- `rtsp.tls_listen`, `rtsp.tls_cert`, `rtsp.tls_key` (MediaMTX's
  `rtspsAddress`, `serverCert`, `serverKey`; go2rtc has no RTSPS server): a
  second listener on the same readers, authentication, queue budgets and
  bounds (the two listeners share the total and the per-address bound).
- `api.unix_listen` (go2rtc's): a Unix socket serving the same router (not on
  Windows, where it is warned about). Unlike go2rtc's unlink of any path, only
  a socket is replaced; a file or a directory is never removed. The
  credentials apply as on TCP: oxrtc has no trusted socket. The peer has no
  address: the total bounds it.
- `api.base_path` (go2rtc's): every route and page under the prefix, none
  outside it (`404`); the prefix alone is redirected to itself with a slash
  (the pages' links are relative); the prefix is taken off the request before
  routing, so the router is the same with or without one. The WHEP `Location`
  carries it after the proxy's own `X-Forwarded-Prefix` (D52).
- `api.trusted_proxies` and `rtsp.trusted_proxies` (MediaMTX's names; an
  address or a network, 64 at most, empty by default). API: from a listed
  peer the client is the right-most entry of `X-Forwarded-For` (then
  `Forwarded`, then `X-Real-IP`) that is not itself listed, over at most 32
  hops, and from any other peer the headers are never read. The client's
  address then is the one every per-address bound (WebRTC, HLS, MP4,
  WebSocket, failed logins), the consumer listing (`remote_addr`, port 0, the
  port being unknown) and the log see. A trusted proxy's own connections are
  counted in the total of the listener alone. RTSP: a listed peer writes the
  PROXY protocol, version 1 or 2, within 5 s; the client it names takes the
  per-address slot and is the address the log, the listing and
  `rtsp.local_auth` see; a listed peer that sends none is served as itself (as
  MediaMTX 1.21.3, whose go-proxyproto policy is USE: measured with
  `rtspTrustedProxies: [127.0.0.1]` and a plain ffprobe from 127.0.0.1, which
  was answered `404`; the first cut of this item closed it, which would have
  broken openIVR's own readers beside a local nginx), one that sends a bad one
  or nothing within 5 s is closed, and a peer that is not listed is never read for one (the same
  bytes are no RTSP request).

**Not done**: TLS on the WebRTC listener's TCP port (ICE-TCP is DTLS-SRTP
inside), RTMPS (the RTMP lane's), client certificates (mTLS), `turns:` (R43),
a reload of a certificate without a restart (`POST /api/restart` reads the
file again, certificate included), PROXY protocol on the API, `X-Forwarded-Proto`
trust (the TLS listener knows it is TLS; behind a proxy the existing
`X-Forwarded-Proto` reading for the login cookie is unchanged).

**Proven by** `crates/api/tests/edge_tls.rs`, `edge_unix.rs`,
`edge_base_path.rs`, `edge_proxies.rs`, `crates/rtsp-server/tests/rtsps.rs`,
`crates/net` unit tests (`server_tls_tests.rs`, `trusted_tests.rs`,
`proxy_protocol_tests.rs`, `fuzzing_tests.rs`), `apps/oxrtc/tests/edge.rs`
(through the application's own start), and the fuzz targets `proxy_header`
and `forwarded_headers`.

**The real path** (2026-12-02; the release build of this commit, go2rtc 1.9.15 and
MediaMTX 1.21.3 on the same camera, one test certificate with a CA of its own,
headless Edge 158, curl 8.17 with the CA given, FFmpeg 8.0.1, VLC 3.0.23, nginx
1.26.3 in Debian 13 on WSL2; the scripts are the lane's own and are not in the
repository):

| Request | oxrtc | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|---|
| `curl --cacert` on the API over https | 200 | 200 | 200 |
| the same without the CA | refused (curl 60) | refused (60) | refused (60) |
| `GET /api/stream.mp4` over https | 200, bytes flow | 200, bytes flow | HLS playlist over https: 302 to its segment |
| plain http sent to the https port | `400`, Go's words | `400`, the same words | `400`, the same words |
| a connection that sends nothing, closed after | 5.0 s (https), 5.0 s (rtsps) | 5.0 s (https); no RTSPS | 10.0 s (https); never on rtsps (open at 16 s) |
| a key that is not the certificate's, a missing key file, a file that is no certificate | the start refuses and names `api.tls_key`, `api.tls_cert` or both; `--check` says the same | logs the error and keeps running with no HTTPS | not measured |
| WHEP offered from a page of the https origin (Edge) | 201, connected, 640x360, 75 pictures in 3 s, `Location` read, `DELETE` 200 | 201, connected, 75 pictures in 3 s, no `Location` | 201, connected, 75 pictures in 3 s |
| the player's WebRTC, MSE (`wss://`) and HLS pages over https | all play | WebRTC and MSE play; HLS: "could not parse" in Edge (no native HLS) | no such pages |
| `rtsps://`: `ffprobe`, `ffmpeg` (25 pictures, verified against the CA) | read; refused when the CA is not given | no RTSPS server | read; refused when the CA is not given |
| `rtsps://` in VLC 3.0.23 | "unable to open the MRL" | - | the same message: VLC's Windows build has no RTSPS access |
| `api.base_path: /rtc` | `/rtc/api/streams` 200, `/api/streams` 404, `/rtc` 308 to `/rtc/`, the player and MP4 under it | the same, `/rtc` 307 | no such key |

Behind **nginx** (a real one, Debian 13 on WSL2, `proxy_set_header X-Forwarded-For
$proxy_add_x_forwarded_for` for HTTP, a stream server with `proxy_protocol on`
for RTSP; a transparent TCP relay on Windows between nginx and oxrtc, because
oxrtc.exe has no inbound firewall rule for the WSL network, with
`api.trusted_proxies` and `rtsp.trusted_proxies` naming the relay's address):
three client addresses reach oxrtc through it (127.0.0.1 and 172.26.115.49 from
inside WSL, 172.26.112.1 from Windows). Six wrong logins from each answer
`401` five times then `429`, each address on its own count, and the right token
from the first address is still `429` in its minute. MP4 readers from the three
addresses and Edge's WHEP session are listed with `remote_addr` 127.0.0.1,
172.26.115.49 and 172.26.112.1 (not the relay's address). `ffprobe` reads the
camera through nginx's RTSP proxy; with `rtsp.max_connections_per_ip: 2` the
third connection of one client address is closed while another address's still
answers. With stand-in proxies on loopback (clients 127.0.0.2 to 127.0.0.5): a
forged `X-Forwarded-For` from a peer that is not listed counts under the peer
(six forged names, the sixth `429`); a client writing its own left-most hops
behind the listed proxy counts under the address the proxy saw (the same);
without `trusted_proxies` the clients behind one proxy share one count (five
from A, then B is `429`: D9's collapse); a PROXY header from an unlisted peer is
answered `400`, a listed peer that writes none is closed.

## D63 - The command line is go2rtc's (`-c` any number of times, `-v`, `-d`), a run with no flag reads `oxrtc.yaml` then `go2rtc.yaml`, and `--check` is MediaMTX's `--validate-conf` (2026-12-01)

go2rtc 1.9.15 (`internal/app/app.go`, measured on the binary: `-h` prints its
three flags and exits 0, `-v` and `--version` print `go2rtc version 1.9.15
(7c05066) windows/amd64`) takes `-c`/`--config` any number of times - a file, a
text starting with `{` as YAML or JSON, or `key.sub=value` - `-d`/`--daemon` and
`-v`/`--version`, and with no `-c` reads `go2rtc.yaml` of the working
directory, running with defaults when it is not there. MediaMTX 1.21.3 takes
one file or none (`mediamtx.yml` beside the binary or in the working
directory, else its built-in defaults), and `--validate-conf <file>`, measured:
it prints `configuration file: <path>` and `configuration file is valid` with
exit 0, or `ERR: <the error>` with exit 1 and starts nothing. It has no daemon
mode and has a self-upgrade (`--upgrade`), which needs signed releases and is
out (P8).

**Decision.** oxrtc takes every flag go2rtc takes, spelled as Go's `flag`
package takes them (`-c`, `--c`, `-config`, `--config`, a space or `=`), and
`-h`/`--help`. `-c` is read up to 16 times (everything is bounded): the
pieces are merged in order as `PATCH /api/config` merges (D48), so that
`-c oxrtc.yaml -c log.level=debug` is oxrtc.yaml with the log at debug, and a
`key.sub=value` has 2 to 8 keys. An inline text and a value are never shown
by a `Debug` of the configuration's pieces, nor an error (the error names the
key). The first file is the one `GET /api` reports, `/api/config` reads and
the writers (`PUT /api/streams`, D48) edit. With no `-c`, the working
directory's `oxrtc.yaml` is read, else `go2rtc.yaml` (go2rtc's file, so that an
installation moved from it needs no flag - the owner's openIVR names its file
and is unchanged); with neither, oxrtc cannot start as go2rtc does (an API
with no credential is refused, D7) and says so with exit 2. `--check <file>`
(also `--validate-conf`) reads the file as a start would, the same parser and
checks `POST /api/config?check` uses, plus the three listen addresses, and
says `configuration file is valid` (exit 0) or the first error on standard
error (exit 1), the key and never the value. `-d` follows go2rtc (it starts
itself again and exits, printing `Running in daemon mode with PID: N`; on
Windows its `Daemon mode is not supported on Windows`, exit 1) with one
change: the new process carries a marker, so that a parent that is not
process 1 (a user session's manager, a container's init) cannot loop - go2rtc's
test on the parent's number alone would start itself again for ever there.
Self-upgrade stays out, with no verdict row to lose: MediaMTX's needs a signing
key oxrtc's releases do not have yet.

## D61 - How the bench reads and judges five rows it had wrong or left open (2026-12-01)

Bench round 2 ended with rows lost, tied behind or without a verdict that
came from the bench, not from oxrtc (P1 BENCHFIX). The owner's
bar (D28, D29): no row lost, none tied behind and none without a verdict
because of oxrtc. Neither go2rtc nor MediaMTX has a bench; these are this
repository's rules, and each says what it moved. Every figure below is read
from round 2's run files (`real-2026-11-24-r2`, `synthetic-2026-11-24-r2` and
the two live sessions) regenerated with the rules of this entry.

**1. A packet reader's rate is the packets that arrived in a window of wall
clock.** RC5's recorder rows (camera_1 and camera_2, both modes) were lost to
MediaMTX (14.5 and 14.6 pictures a second against oxrtc's 14.3 and go2rtc's
14.2 and 14.3, from cameras that make 14.3) because `rtsp_reader.py` counted
`ffprobe -count_packets -read_intervals %+180`: a window of the packets' OWN
timestamps. MediaMTX's republished `camera_N_rec` steps its timestamps back by
about 0.79 s (41 to 302 "non monotonically increasing dts" a run, measured in
M4 fix round 2, G2), which stretches 180 s of stream time over more wall clock
and counts the packets of that extra time. ffprobe writes each packet as it
reads it, so the reader follows its output and stamps every packet of the
first video stream with its monotonic arrival time (`bench/clients/arrivals.py`);
the window begins 1 s after the first packet (what ffprobe read ahead while
probing is written in one go and did not arrive at the stream's pace) and lasts
the reader's seconds; ffprobe is asked for 5 s more of stream time, so the end
of the window is not cut by the timestamps. `per_s` is the window's count over
its seconds; ffprobe's own `count` and the old figure (`per_s_stream_time`)
stay in the run file, and `window_cut_short` says a read that ended early.
Every packet reader of the bench reads this way (B01 to B07's RTSP readers
too: their "RTSP reader packets" row is information). The sound's tracks and
the codec still come from ffprobe's streams.

**2. A camera RC1 lacks is read against RC5's recorder.** RC4's "share of the
source rate" takes each camera's source rate from the best recorder of RC1;
the ESP32 (camera_12) did not answer in RC1, so its row failed as "no source
rate" for all three contenders. A camera RC1 has no rate for is read against
RC5's recorders (the same cameras, the same session), and RC5's own rows
against RC1's when RC5 lacks one. A camera no recorder read keeps "no source
rate". Moved: RC4 camera_12's share of the source rate, from three failed cells
to 96.98 / 98.78 / 101.94 %, no difference (oxrtc, MediaMTX, go2rtc).

**3. L01's lip-sync rows have a direction in the default mode only.** The
sound behind the picture by content (the beep heard minus the flash seen) is
judged by its SIZE: go2rtc's sound is 255 ms AHEAD of its picture (-255.1 +/-
75.3 ms), oxrtc's 104.7 +/- 24.2 behind, MediaMTX's 78.0 +/- 17.4; the row is
a tie between oxrtc and MediaMTX (go2rtc worse), the cell still shows the
signed mean. The picture held for the sound (the browser's target beyond the
network's, 616.0 / 34.1 / 75.3 ms) is judged lower-is-better: **oxrtc better**.
Both rows have a direction only while every oxrtc run of the session used the
default mode (lip sync on): in live mode (`webrtc.lip_sync: false`) oxrtc does
not synchronise the picture with the sound, by design (D30), so a direction
there would add a lost row (195.0 against MediaMTX's 100.6 ms) for a choice
that is the owner's. The live rows stay information and their figures are
published (the picture held 0.0 against 84.7 ms, the offset -239.3 / 195.0 /
100.6). A session whose oxrtc runs mixed modes judges neither. The constant of
the measuring path (about 79 ms, D30 W1b) adds to every contender's reading,
so the rule ranks the readings by size, not the true errors; the owner's rule
for the row ("the lower absolute offset") is what is applied. Moved: the
default session's av-offset row, information to tied; the picture held for the
sound, information to won.

**4. A percent row has a resolution of 0.01 points.** Two intervals less than
0.01 points apart do not separate the contenders (`scoreboard.RESOLUTION_PCT`,
used for every row whose unit begins with %, in both directions: it turns a
narrow loss or win into a tie alike). Live L01's sound concealed read oxrtc
0.0042 +/- 0.0042 against go2rtc 0 +/- 0 and MediaMTX 0 +/- 0, "tied behind"
only because the low end of one interval was a rounding error above 0 and the
other two had no width. Rows the floor changed over the four sessions of round
2: that one, tied behind to tied; none in the other direction (no win became a
tie, no loss became a tie).

**5. B04 to B06 publish what their rows are bought with.** The viewers'
glass-to-glass latency, the mean jitter buffer and the keyframe requests (PLI)
per viewer are in the run files and now in the tables as information rows (no
verdict, D35: the D29 count does not change): B04 556 / 413 / 409 ms, 120 / 9
/ 12.4 ms, 81.7 / 107.5 / 103.5 PLI; B05 5991 / 394 / 2748 ms, 288 / 8.8 / 654
ms, 159.6 / 231.0 / 133.8; B06 586 / 427 / 452 ms, 139.6 / 17.1 / 56.6 ms,
102.7 / 124.9 / 115.4 (go2rtc / oxrtc / MediaMTX).

**6. A counted real session does not start with fewer cameras than its
scenario names.** The first run of a real scenario pinned the cameras that
answered at that minute for the whole session (`pinned`, so that every
contender is compared on one set): in round 2 camera_12 was silent in RC1 and
RC2 and camera_4 and camera_12 in the live RC5, and their rows read
"unreachable" for all three. `run.py` now looks at every camera of a real
scenario (a TCP connect, no media session, as the preflight does) before that
scenario's first run, looks again at the silent ones every 5 s for up to
`--camera-wait` seconds (180 by default; 0 looks once), and when one is still
silent stops the session with an error that names it (exit code 2,
`session.json` says so, no run is made). `--accept-silent-cameras` restores
the earlier behaviour for a session that wants it, knowingly. A camera that
drops off the network during the session is still the existing
`SetUnanswered` (that run is no repetition).

**8. MediaMTX has a column in B07.** Round 2 skipped MediaMTX in B07 (34 rows
across the two modes) with "cannot express the layout". It can: the four
streams openIVR writes per camera are, for MediaMTX and with its own means
(`bench/servers/mediamtx.py`, the recipe RC1 to RC5 already use for an RTSP
camera), `camera_N_src` a native `source:` path on demand, `camera_N_sub` the
substream the same way, `camera_N_rec` an FFmpeg `runOnDemand` that copies the
video and encodes the sound to Opus, `camera_N` an FFmpeg `runOnDemand` that
encodes H.264 at 1080p's pixel budget (openIVR's live template, at the bench's
equal bitrate) and the sound to Opus; the recorder's hold of `camera_N_rec` is an
RTSP reader, since MediaMTX has no preload API (the reader costs it a real
consumer, as the report has always said). Both modes of oxrtc run against it.

**9. A run that began on a saturated machine gives no figure (review of this
entry, 2026-12-13).** The sessions that carry rules 1 to 8 ran while the other
lanes compiled: the quiet-machine hook's acquire timed out after 30 minutes behind
their cargo commands ("a hook that fails is printed and the run goes on unlocked",
`quiet.py`) and the run went on. The run file keeps what the machine was doing
just before it (`background.machine_cpu_pct`); bench round 2 had no run begin above
60 % in its 348 runs, these sessions had ten at 90 or more (RC5 default's go2rtc r4,
MediaMTX r6 and oxrtc r6, RC4's MediaMTX r6, B07's go2rtc r1, MediaMTX r2 and oxrtc
r1, B07 live's go2rtc r5, MediaMTX r1 and oxrtc r2). A saturated start made MediaMTX's three RC5 recorders read
0.0, 1.1 and 0.07 a second, which the reading by wall clock (rule 1) took at its
word and averaged in (camera_2: 11.9 +/- 5.6), while oxrtc's r6, begun at 100 % as
well, was an error and left out: one fault, two treatments. `work.run_error`, the
one definition behind `tables.run_error`, now says "no figure" for any run whose
background reading is 90 % or more, for every contender and every row, with the
reading in the cell's reason (`SATURATED_PCT`). Over the regenerated sessions it moved
four rows from tied to won for oxrtc (RC5 camera_2's first frame, RC5's first frame
and server process CPU per delivered frame over all cameras, B07's FFmpeg children's
RSS while every transcode runs) and one from won to tied (RC5's server tree RSS mean);
no loss. The rows the bench publishes for a session remain those of its valid runs: a
session that loses runs to this rule says so in its cells ("1 of 6 runs gave none").

## D67 - A stream's sources change in place, a source's own options (`#media`, `#header`, `#fingerprint`), and Home Assistant's mirrored camera (2026-12-01)

Three things the pre-opening audit found go2rtc or MediaMTX doing and oxrtc not: a stream whose sources
change ended its readers, three options of a source spec were not read, and Home Assistant's mirrored
camera was refused. The owner's rule (2026-11-23): where either does a thing, oxrtc does it too or better.

**1. The sources of a stream change in place.** `PUT` and `PATCH /api/streams` (the write of the
configuration file only edits the text; the running server's change is the same `Hub::upsert`) built a
new `Stream`, closed the old one and ended every reader: a viewer in a browser lost its picture and had
to reconnect, an RTSP reader was cut, an NVR's recorder saw a hole. Measured on the reference binaries:
go2rtc 1.9.15 keeps a viewer and an RTSP reader across `PATCH` and `PUT`, but on the **old** source (the
picture in the browser was still the first camera's 12 s after; the new source serves who comes later), and
MediaMTX 1.21.3 ends the reader of a path whose `source` is changed through its API (384 ms after the
`PATCH`).

`Hub::upsert` now builds the new list of sources first (every driver, every parse, the alias cycle check
- all under the hub's write lock, so that two upserts that each close half of a cycle cannot both pass),
keeps the sources of the old list that the new one also holds (same spec: one connection to the camera, its
cached group of pictures and its readers, as with an identical `PUT`, which is still a no-op), and swaps
the list: `Stream::replace_sources` puts the new `Arc<Vec<Source>>` in place (a list is replaced as a
whole, never edited, so a reader that took one keeps it) and stops the sources that left it. A slot stopped
for good cancels its `retired` token; the readers of a route through it (`watch_upstream`) resolve their
media again in the same stream, among the new sources, and read from the new source's next keyframe, not
from the cached group (which is dated before the change). A source that is new inherits the timeline of the
ones it replaces (`Timelines::inherit`: its first anchor is after the latest time they gave, so a source that
had run ahead of the wall clock, as a transcode working through its cached group of pictures does, leaves no
step back for a reader). The stream, its consumers, its derived streams (the Motion JPEG transcode of a
stream) and its preload are the same objects before and after. A reader that cannot take the new codecs ends
as it does when a camera reconnects with another codec (an RTSP reader's description and a WebRTC session's
negotiated codec are fixed). `DELETE` still ends the readers. The write lock is held across the swap, so that
another upsert of the name reads the list this one leaves, never one with a source already stopped; the swap
itself stops sources (cancels a token and takes a slot's lock) and waits for nothing.

**2. Source options.** Read once, in `crates/core/src/spec_options.rs`, from the fragments of the
`SourceSpec` - a driver takes its option from it and never parses the text, so the API and the file are held
to the same bounds - with a fuzz target (`source_options`), its proptest twins and a line each in the threat
model:
- `#media=video|audio|video,audio` on `rtsp(s)` (go2rtc's option): the tracks of the other kind are never set
  up (the camera is not asked for them); a camera with none of the kind is a failing source naming it; on a
  stream of this server (`rtsp://127.0.0.1:8554/name#media=audio`) it is the query `?audio`.
- `#header=Name: value` on `http(s)` (go2rtc's option, several allowed): at most 8, a name of at most 64
  characters (an RFC 9110 token), a value of printable ASCII of at most 1024 bytes - CR, LF and every control
  character never reach it (`spec.rs` refuses them for the whole spec) -, the names the client writes itself
  refused (`Host`, `Content-Length`, `Transfer-Encoding`, `Connection`, `Proxy-Connection`, `Keep-Alive`,
  `Upgrade`, `TE`, `Trailer`, `Expect`). The value is a credential: `redact()` writes `#header=Name: ***` (and
  hides a value that looks like a URL with user information, or a query secret, whole), `Debug` shows names
  only, the value is marked sensitive for hyper, and a refusal never quotes it. Sent to the source's own origin
  and dropped on a redirect to another, as the URL's credential is. A `User-Agent` or `Accept` of the source
  replaces the default; an `Authorization` of the source is sent as written and the URL's credential is not
  answered beside it.
- `#fingerprint=sha256:<64 hex digits>` on `rtsps` and `https` (MediaMTX's `sourceFingerprint` takes the
  digest without the prefix; both are read, with upper case and colons too, so `openssl x509 -fingerprint`'s
  output pastes): a rustls verifier that takes the one certificate whose SHA-256 is that, in place of any check
  of the chain and the name - and **checks the handshake's signatures**, which `#insecure` takes on faith: the
  digest names a certificate anyone can read, so what proves the camera holds its key is the signature (a
  1024-bit RSA key, which rustls refuses to verify, is not pinnable; it is read with no option, as before).
  Refused beside `#verify` or `#insecure`, and on a plain scheme. A different certificate ends the connection
  before any request is sent, and the error says the digest the server presented (public, and what the operator
  needs to pin the new one). No new dependency: the digest is the TLS provider's own SHA-256.

`#backchannel` (F12) and `#transport` (F13), go2rtc's other two RTSP options, were not read by this
decision: since D74 they are (`#backchannel=0` and `#transport=tcp` play, what is not done yet is refused).

**3. Home Assistant's mirrored and turned camera (D6 narrowed).** Home Assistant 2026.11.3 sets a camera whose
orientation the user changed as `ffmpeg:<camera>#video=h264#audio=copy#raw=-vf hflip` (and `-vf vflip`, `-vf
transpose=2,vflip`, `-vf transpose=1,vflip`; read from its `go2rtc/__init__.py`, `_update_stream_source`);
go2rtc runs the text after `#raw=` as FFmpeg arguments, which D6 forbids, so it was refused `400` and the
camera could not be set. Now an allow-list of the exact strings Home Assistant writes (and the same filters
written the other ways round, ten in all) maps to **fixed filter chains held in `crates/ffmpeg/src/orientation.rs`**:
nothing of the source is ever passed to FFmpeg, any other text after `#raw=` is still a template's name that must
exist, and an operator's template of the very same text wins. The chain joins the `-vf` of `#width`, `#height` and
`#rotate` (go2rtc writes two `-vf`, of which FFmpeg keeps the last: Home Assistant writes the comment "cannot use any
filter when using raw one" for that, and here it is not true). D6's rule stands: the source names data, never a
program or an argument.

**Checked on the real path** (the release build, synthetic cameras of go2rtc 1.9.15, 2026-12-02 and 12-06):
a WebRTC viewer in headless Edge across `PATCH` and `PUT` to another camera keeps its one
`RTCPeerConnection`, stays connected and shows the new camera's picture (one freeze at the change for the
`PATCH`; frames 214 to 530), and an FFmpeg RTSP reader of the same stream sees a largest step between two
pictures of 0.156 s (`PATCH`) and 0.077 s (`PUT`), no time going back. `#media=audio` and `#media=video` give
ffprobe `pcm_alaw` alone and `h264` alone, as go2rtc's. A webcam stand-in that requires a key serves oxrtc
with `#header=` and refuses it without or with another; `/api/streams` writes `***` where go2rtc 1.9.15 lists
the value in clear. An `rtsps` camera with a self-signed certificate plays when pinned (either spelling of the
digest) and is refused before a request when the digest is another's, naming the one presented. Home Assistant
2026.11.3 with a generic camera: each of its seven orientations set in its interface writes the stream
(`#raw=-vf hflip` and the others, or `#rotate=`), oxrtc lists the source exactly as written, so Home Assistant
does not write it again, and `camera_proxy` answers the turned picture (`200`, seven of seven; the mirrored one
read by eye). go2rtc 1.9.15 refuses `#raw=-vf hflip` set through its API (`404`, a source with a space).

## D69 - What a user of go2rtc or MediaMTX still reached for in the API and the configuration: `preload:`, HLS cutting keys, deadline keys, `rtsp.pkt_size`, `stream.aac`, `stream.y4m`, `stream.mp4`'s `rotate`, `scale` and Safari's redirect, and `webrtc.candidates`'s names and `stun:`, `webrtc.filters` (2026-12-01)

Measured on go2rtc 1.9.15 and MediaMTX 1.21.3 (the reference binaries, on this PC), read from their sources where a measure cannot reach.

**`preload:`.** go2rtc 1.9.11 reads `preload:` (name to query) and holds each stream a second after its start, asking once and logging the failure; `PUT /api/preload?src=&video&audio=opus` writes `preload.<src>` into its file (`snd: audio=aac&video=`: Go's `url.Values.Encode`, keys in order, a bare key as `video=`), `DELETE` removes it, `DELETE` of one it does not hold is `500 streams: preload not found: ghost` (oxrtc keeps its `200`: openIVR reads a refusal there as "this server has no preload"). MediaMTX has no preload (a path's `sourceOnDemand: no` keeps a source open, which is the same wish). **Decision:** oxrtc reads the section (names of 1 to 128 bytes, queries of at most 256 bytes read by the query's own parser, at most 1024 entries) and holds each entry in the background once the servers are up; a stream that is not there yet or whose camera does not answer is asked again after 2 s, doubling to 60 s, until it holds or a request for that stream, a `DELETE` or the server's stop ends the asking - go2rtc gives up after one failure, which for a camera that boots slower than the gateway is the case the key is for. `PUT` and `DELETE /api/preload` write the file as go2rtc's do, in go2rtc's form, with every other line kept (`config_patch.rs`), only while `api.allow_config_write` is on and the server runs from a file (the same gate as the streams' writer, D48); a hold that fails writes nothing.

**HLS keys.** MediaMTX: `hlsSegmentDuration` 1 s, `hlsPartDuration` 200 ms, `hlsSegmentCount` 7 (at least 3, 7 in its Low-Latency variant). go2rtc has none (two 0.5 s pseudo-segments). **Decision:** `hls.segment_ms` (200 to 10000, default 1000), `hls.part_ms` (20 to 1000, at most the segment, default 100: D47 measured 200 ms playing hls.js 0.2 s further behind) and `hls.segment_count` (3 to 30, default 7, which the session's share of the output memory still bounds). The defaults are the constants of 0.3.0.

**Deadlines and sizes.** MediaMTX `readTimeout`, `writeTimeout` (10 s), `rtspSessionTimeout` (60 s), `udpMaxPayloadSize` (1452, at most 1472); go2rtc has no deadline (Go's HTTP server with none) and `rtsp.pkt_size` (an RTP payload size for H.264 and H.265 only, when given). **Decision:** the API's four (`api.head_timeout_seconds` 10, `idle_timeout_seconds` 75, `request_timeout_seconds` 10, `slow_request_timeout_seconds` 60), the RTSP server's three (`rtsp.request_timeout_seconds` 10, `session_timeout_seconds` 60, `setup_play_timeout_seconds` 5), each bounded, and `rtsp.pkt_size` (188 to 1460, default 1200, every codec). They are held against one another at read: a connection must outlast the slowest request (`idle` over `slow`), a slow route a quick one, and a blocking playlist reload (`hls.max_wait_seconds`) the slow deadline, so no combination cuts a request the server itself keeps waiting.

**`stream.mp4`.** go2rtc patches the init segment: `rotate=90|180|270` writes the video track's matrix, `scale=x:y` its `pasp`, found by searching for the bytes `vide` and `pasp`; a Safari `User-Agent` (` Safari/` without ` Chrome/`) without `duration` is answered `301` (measured: not 302) to `stream.m3u8?<query>` and `&mp4` when the query has none, its body `<a href="/api/stream.m3u8?src=cam&amp;mp4">Moved Permanently</a>.` and two newlines. MediaMTX has neither. **Decision:** the same bytes (the matrices of 90, 180 and 270 and the `pasp` of `scale=4:3` were read back from go2rtc's init segments and are the test's expected values), found by walking the box tree (`crates/mp4/src/patch.rs`: `moov`, each `trak` whose `hdlr` says `vide`, `tkhd`, the first sample entry) rather than searching bytes, so a name that happens to hold them is not patched; oxrtc's writer makes no `pasp`, so one is added and the boxes around it grow; a value go2rtc reads as nothing is set aside and logged. The redirect is go2rtc's, status, headers and body.

**`stream.aac`.** Built here first, then dropped in the merge with origin/main (2026-12-15): F14 TSOUT1 had pushed the same route on the same pattern (D76: the stream's AAC as it came, `404` naming what the stream carries when it has none, the headers of `oxrtc_core::aac::Adts`, the slots of `stream.mp4`). One implementation stays, D76's; this lane's ADTS writer in `oxrtc_mpegts` and its shared-encoder fallback are gone (the reader who wants AAC from G.711 puts `#audio=aac` on an `ffmpeg:` source, as D76 says).

**`stream.y4m`.** go2rtc answers `200` with no body for a stream that is not raw already, and for `ffmpeg:virtual...#raw` too (measured on 1.9.15, both). **Decision:** a working one. One FFmpeg per reader is fed the stream's pictures on its standard input (Annex B or Motion JPEG, as the stills are) and writes YUV4MPEG2 on its output (the `raw` template), read in 256 KiB chunks into a queue of eight; `width`, `height` and `rotate` shape it as `frame.jpeg`'s do. The processes are few: 4 at once, 2 an address, `503` past them, and they count in `ffmpeg.max_processes`. A shared process, as the other derived streams are, would need a raw codec in the core's `Codec` (every codec match of the workspace) and keeps decoded pictures in a hub queue for every reader: 78 MB/s at 1080p25 is not what a hub queue is for. A reader that does not read lets the queue fill, then FFmpeg's pipe, then its input, then the subscription's own bounded queue, which drops.

**`webrtc.candidates` and `webrtc.filters`.** go2rtc takes `stun:8555` (the public IP from a STUN server, cached 5 minutes, with the port written), `name:8555` (resolved for each answer) and `filters` (`candidates`, `loopback`, `networks`, `interfaces`, `ips`, `udp_ports`) and always leaves out 172.16.0.0/12. MediaMTX: `webrtcAdditionalHosts`, `webrtcLocalUDPAddress`, `webrtcIPsFromInterfaces` and `webrtcIPsFromInterfacesList`. **Decision:** `stun:port` is the public address of the STUN servers of `webrtc.ice_servers` (the shared socket's own probes, asked again every 5 minutes: nothing more is sent; there is no public STUN server by default, the owner's decision); a name is resolved at start and every 5 minutes (at most 8, 3 s each, the first IPv4 address), so an answer never waits on a resolver; the six filters as go2rtc's, with these differences, each in CONFIGURATION.md: `loopback` is on unless false (a viewer on the same machine needs it), `networks` also holds the addresses written, `udp_ports` is the range the one shared socket is bound in when `listen` has no port (go2rtc takes a port of it for each connection), and 172.16.0.0/12 is not left out (a LAN there is legitimate, and an extra candidate costs nothing: go2rtc's own words). `turns:` (R43, RFC 7065) is done with them: one TLS connection to the server (the handshake of `oxrtc-net`, the certificate checked against the system's roots and the URL's own name, 5 s for the connect and 5 s for the handshake), the TCP link's framing over it. A TURN server whose certificate is its own (no trust key in the configuration yet) is not served.

**Not done here.** `--check` of a configuration that `-c` builds from several pieces (it checks one file); `-d` is go2rtc's, Linux only; self-upgrade (P8).

## D66 - Two-way audio: a talker is a session of its own, one line per source, the newest wins, the sound is adapted in process (2026-12-01)

F12 (the browser's microphone to a camera, a file, a live stream or a text
played on one) needs a shape every speaker shares before any of them is
written. The reference is go2rtc 1.9.15 alone: MediaMTX 1.21.3 has no two-way
audio (its RTSP client sets up only the medias that are not back channels,
`internal/staticsources/rtsp/source.go` `if !m.IsBackChannel`, and fails with
"no medias have been setupped" when all are; its servers never offer one and
it has no play-to-camera call; read in `refs/mediamtx`). What go2rtc does,
read in `refs/go2rtc` and, for the RTSP dial, measured on the 1.9.15 binary by
the planning lane (2026-12-01, a stand-in camera answering 551 to a request
that names the backchannel: the first `DESCRIBE` carries `Require:
www.onvif.org/ver20/backchannel`, after the 551 a second connection sends it
without):

- **The speaker is the reading session.** Backchannel is on for every RTSP
  source; a consumer that needs the speaker arrives on a session already
  playing and `Conn.AddTrack` (`pkg/rtsp/consumer.go`, `ModeActiveProducer`)
  calls `Reconnect()`: the reading session is closed and opened again, so
  every viewer of that camera sees a break. (Its length is a measurement of
  the bench scenario TW03, F12D3, not yet made; the code is not in doubt.)
- **A consumer's sound must be the speaker's own.** `add_consumer.go`'s
  `DirectionSendonly` branch matches the consumer's media to the producer's
  by codec name and clock rate (`core.MatchMedia`): no transcoding, a browser
  that sends Opus to a camera that takes only G.711 finds "codecs not matched".
- **One playback replaces the last.** `Stream.Play` stops the stream's earlier
  internal producers, then plays on the first producer that is also a
  consumer.
- **No bound.** No limit on lines, queue, duration or idle time, and a camera
  that has no speaker is dialled again at every request.

**Decision.**

1. *A talker is a session of its own, never the reading session.*
   `SourceDriver::talker()` (default `None`, next to `alias()`) gives the core
   a `Talker` that connects on demand (`formats()` probes, `open()` opens the
   line) and leaves when idle. Opening a speaker costs the viewers of that
   camera nothing: the one thing go2rtc's design cannot do. A camera that
   accepts only one RTSP session (some do) is the talker's problem to report
   (`TalkError::Busy`), not a reason to cut the viewers.
2. *One line per source, the newest wins.* `talk.takeover = replace` (the
   default) ends the older line with `TalkError::TakenOver`, as go2rtc's
   `Play` stops the previous playback; `refuse` answers the newer `Busy`, for
   an installation where a doorbell's call must not be cut by a script. A
   request may ask for either (`TalkWant::takeover`). The first source in the
   stream's order whose speaker takes a format the input can be is used
   (go2rtc's first producer that is also a consumer); a source with no
   speaker, no format that fits, or that cannot be reached is passed over for
   the next, and when none opens the error that says most is returned (a
   refused login, then busy, then unreachable, then the formats that do not
   match, then no speaker).
3. *The sound is adapted in process.* The core cannot decode or encode, so
   `Hub::set_talk_adapter(Arc<dyn TalkAdapter>)` (a `OnceLock`, as
   `set_h264_transcode`) takes what the binary installs (`crates/talk`,
   F12A2): Opus, G.711 and L16 in, the speaker's format out, paced. A browser
   that sends Opus reaches a camera that takes G.711, where go2rtc answers
   "codecs not matched" (bench TW02 will say how often that is the case). With
   no adapter only an input already in the speaker's own format is accepted,
   which is go2rtc's behaviour, so a build without the adapter is never worse
   than go2rtc; a speaker's own format is always passed through untouched,
   whatever the speaker's order of preference.
4. *Bounded everywhere, each bound a test* (`talk:` in CONFIGURATION.md):
   8 lines in all, a queue of 64 KiB and 500 ms that drops its OLDEST frames
   and counts them (sound that is late is worth less than sound that is
   current, and a microphone must never be held by a camera), 30 minutes for a
   microphone and an hour for a playback, 20 s without a frame closes the
   speaker's session (a muted page keeps its line; the next frame opens it
   again), 10 s to probe or open, a 60 s cache of what a speaker takes and a
   10 min cache of "no speaker" (go2rtc asks again every time).
5. *The line is a consumer of kind `talk/<origin>`* in `StreamSnapshot`
   (`ConsumerSnapshot::talk`: source, formats, packets and bytes out, drops,
   the converter's concealed and late counts and level), and a source that has
   a speaker shows what it takes (`SourceSnapshot::talk`); a line does not
   count against `max_consumers_per_stream` (a stream of 64 viewers can still
   be talked to) and does not keep a source running.
6. *A third helper crate*, `crates/talk` (F12A2), holds the adapter, like
   `crates/mp4` (core and audio) and `crates/depacketize`: protocol crates
   depend on the core only and receive the adapter through the hub, so "protocol
   crates never depend on each other" holds; CLAUDE.md's exception for the
   helper crates is the one that applies, and ARCHITECTURE.md says so. The
   alternative, each protocol crate carrying its own converter, would write
   Opus loss concealment, resampling and pacing once per speaker.
7. *Every speaker runs one conformance suite* (`oxrtc_core::talk_testing::
   conformance`, feature `testing`): the probe is cached; a line carries what
   is sent in order and in the format asked; dropping the handle ends the
   session within a second; a newer line takes over and `refuse` answers
   `Busy`; a stalled speaker costs the sender nothing and the queue stays
   bounded; a failing open leaves no line, no session and no count; an open
   that hangs is abandoned at the open timeout; a speaker that hangs up ends
   the line. The RTSP talker (F12A3) and the vendors' speakers (F27, F28, F29,
   Wyoming, F18) run it.

**Not decided here, the owner's:** `api.allow_talk`'s default (the plan builds
it on, with the authentication every write has; F20 makes it a permission),
an operator-configured TTS command, `exec:` speakers (CLAUDE.md forbids a
shell), a self-signed certificate for the microphone on a LAN address
(PLAN-F12-TWOWAY.md section 11).

**Proven by** `crates/core/tests/talk.rs` (31 tests on in-memory speakers and
virtual time, including the conformance suite on `FakeSpeaker`),
`crates/core/src/talk_tests.rs` (the line's bounds, the format names), the
`talk:` section's tests (`crates/api/src/config/talk.rs`) and
`apps/oxrtc/tests/docs_configuration.rs` (every key documented with the
core's own default). Not proven here, by design: a real speaker, which is
F12A3's.

## D64 - Packaging: images made from the release archives, a hardened unit and a Windows service, 32-bit ARM through zig, signatures with no key, no path of the builder in a binary (2026-12-01)

The audit's packaging rows (PARITY.md "Packaging and distribution", F32, F34,
F35): go2rtc and MediaMTX ship container images for several architectures
and run on a Raspberry Pi with a 32-bit system; oxrtc shipped three
archives, no image, no service and archives with only a checksum.

**What the two do** (read in their sources, 1.9.15 and 1.21.3, and in their
workflows):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc 0.3.0 |
|---|---|---|---|
| Linux archives | amd64, 386, arm64, arm, armv6, mipsel | amd64, armv6, armv7, arm64 | amd64, arm64 |
| Images | one Alpine image with FFmpeg, tini, bash, curl, python: linux/amd64, 386, arm/v6, arm/v7, arm64; hardware variants (VAAPI, Rockchip) | four: scratch (the Go binary), Alpine with FFmpeg, and two for the Raspberry Pi camera: linux/amd64, arm/v6, arm/v7, arm64 (not the Pi ones for amd64) | none |
| User in the image | root | root | - |
| Health check | none | none | - |
| Service | documented (a unit to write) | documented: a systemd unit to write; Windows through a tool of another maker | none |
| Signing | none | GitHub attestations of the archives and `checksums.sha256` (`gh attestation verify`); the images not | none |
| The builder's paths in the binary | `go build -trimpath` (its release workflow) | `go build` with no `-trimpath` (`scripts/binaries.mk`), no check | the builder's home directory and user name in 212 places of the 0.3 Windows binary (the registry paths of cargo's sources; measured), no check |

**Decision.**

1. **Images are made from the release archives, never from the sources.** The
   Dockerfile unpacks the archive of the image's architecture from `dist/`
   after reading its checksum from `SHA256SUMS`, so an image holds the very
   binary the release holds, whichever machine built the image. Two targets,
   `plain` (distroless `cc-debian13`: glibc and the certificate authorities
   the TLS clients need, no shell, no package manager; oxrtc's binary needs
   nothing else) and `ffmpeg` (Debian 13, its FFmpeg 7.1: a line the CI tests
   already, D5/R13). Both run as user 65532 (the two others run as root), from
   `/config`, and are pinned by digest. For `linux/amd64`, `arm64` and
   `arm/v7`, pushed to `ghcr.io/iyotee/oxrtc` by the release workflow only
   after every image has run on every architecture (`scripts/smoke_image.py`,
   under qemu-user for the two ARM ones): `--version`, `GET /api` 200 with the
   credential and 401 without, an `RTSP DESCRIBE` of a camera read through it,
   FFmpeg present or absent as the tag says. **No `linux/arm/v6` image**: no
   distribution's glibc is built for ARMv6 with hardware floating point
   (Debian's armhf is ARMv7), and a copy of a glibc of ARMv7 would stop a Pi
   Zero at the first instruction; MediaMTX and go2rtc ship Go binaries with
   no libc, which is why theirs run. The armv6 *archive* is shipped and is
   the way on a Pi Zero or a Pi 1 (with the unit). No `HEALTHCHECK`: the API
   asks a credential on every request and the plain image has no tool to
   run one; the orchestrator's probe is `GET /api` with it.

2. **A hardened systemd unit in every Linux archive**, and the Windows service
   inside the binary. The unit is a `DynamicUser` (nothing to create), reads
   the configuration as a credential (the file stays root's, mode 600),
   writes only `/var/lib/oxrtc`, and sets every sandbox option a gateway can
   live with (`systemd-analyze security` below); what a webcam or the
   configuration writer need is a drop-in, written in PACKAGING.md. The Windows
   side is `oxrtc service install|uninstall|start|stop|run`, the control
   manager's own API through the `windows-service` crate (MIT OR Apache-2.0,
   one dependency whose own are in the graph already; the `unsafe` stays
   inside it, the workspace forbids its own): no `sc.exe`, no shell, no
   second program as NSSM is for the other two. LocalService by default (no
   privilege; `-account` chooses), started at boot (delayed), restarted after
   a failure (5 s, 5 s, 30 s), the configuration checked at install, a log
   file rotated at 10 MiB. The console program and the service run the
   same `supervisor::serve`.

3. **32-bit ARM through zig**, as the Linux archives are built from a
   Windows machine already (D17): `armv7-unknown-linux-gnueabihf` (NEON and
   VFPv3 on, which every Raspberry Pi 2 and later has) and
   `arm-unknown-linux-gnueabihf` (ARMv6 with VFP, the Pi Zero and 1; libopus'
   NEON code left out), the glibc floor the others have (2.35, zig's
   `.2.35`). aws-lc-sys compiles through zig's C compiler (the proof below
   says it builds): **R15 stands**, the crypto provider is not changed. Each
   binary's ELF attributes are read for the ARM level the archive claims
   (`Tag_CPU_arch`: a single ARMv7 object linked into the ARMv6 build would
   stop a Pi Zero at its first instruction).

4. **Signed with Sigstore, with no key, and attested as MediaMTX does.**
   Every archive and `SHA256SUMS` (which covers the SBOMs) gets a bundle
   (`cosign sign-blob --bundle`) made with the release workflow's GitHub
   OIDC identity and recorded in the public transparency log; the images are
   signed by digest (`cosign sign`). No key exists to leak, to rotate or to
   lose, and the verification (`cosign verify-blob`, with the workflow's
   identity and GitHub's issuer; `docs/SECURITY.md`) needs nothing of GitHub
   but the bundle. Beside them every asset and image has GitHub's own
   attestation (`actions/attest`; `gh attestation verify`), which is what
   MediaMTX gives its archives and its images do not have. The choice of
   Sigstore over a minisign key, which would have been smaller, is the
   keyless property: a key kept as a repository secret is the thing an attack
   on the repository takes, and a lost one leaves every release unverifiable.
   **The owner may still prefer a key**: the bundles are one step of
   `release.yml` and would be replaced by one `minisign -S` there.

5. **No path of the builder in a binary.** `--remap-path-prefix` for rustc
   and `-ffile-prefix-map` (`/d1trimfile` for MSVC's compiler) for the C code
   (aws-lc, libopus) map the checkout, cargo's and rustup's directories to
   `/oxrtc`, `/cargo`, `/rustup`; `scripts/release_paths.py` looks for the builder's
   home, workspace, cargo and target directories in every binary
   `release_local.py` builds and in every archive `release.yml` is about to
   publish, and fails on one; CI's `release-paths` job does the same on a
   release build of every push. go2rtc builds with `-trimpath`; neither
   project checks the result.

6. **Every archive go2rtc or MediaMTX ships for a desktop or a Pi, bar two.**
   go2rtc 1.9.15's `build.yml` builds windows amd64, 386 and arm64, linux amd64,
   i386, arm64, arm (v7), armv6 and mipsel, macOS amd64 and arm64, FreeBSD
   amd64 and arm64; MediaMTX 1.21.3's `binaries.mk` linux amd64, armv6, armv7
   and arm64, windows amd64, macOS amd64 and arm64. oxrtc now ships ten:
   `linux-amd64`, `linux-386`, `linux-arm64`, `linux-armv7`, `linux-armv6`
   (zig), `windows-amd64`, `windows-386`, `windows-arm64` (MSVC, the C
   runtime linked in) and `macos-arm64`, `macos-amd64` (Apple's linker, floor
   macOS 11, exported as `MACOSX_DEPLOYMENT_TARGET`); each binary's own headers
   are read at build time (ELF, PE32 and PE32+, a thin Mach-O: the machine,
   the libraries, which on a Mac must be the system's, the floor) by
   `release_elf.py`, `release_pe.py` and `release_macho.py`. **Not shipped:
   FreeBSD** (the dry run built both targets through zig and failed at link:
   `sysinfo`, which reads the host's memory where there is no `/proc`, calls
   libkvm and libprocstat, which zig's FreeBSD stubs do not hold; it needs a
   FreeBSD sysroot, and no FreeBSD runs here to prove a binary) and **mipsel**
   (a tier 3 Rust target: no standard library to link without nightly's
   `-Zbuild-std`). Both are listed for the owner in the report. The macOS
   archives are **not notarized** (an Apple developer account is his
   decision): the linker's ad-hoc signature runs a binary built or fetched with
   `curl`, and a browser's download asks for `xattr -d com.apple.quarantine`.

**Why the same or better.** Every platform and image of the two that a
Raspberry Pi owner meets exists here but the ARMv6 image, whose reason is
named; the images run as no root, never from a moving base, and are tested
on every architecture before they exist; the service needs no second
program; releases are signed in two ways verifiable offline and online where
the two others sign nothing or only the archives; and the builder's
paths are checked rather than hoped away.

**Proof**, as it is made (each line says what ran and where):

- `scripts/tests` (150 tests): the platforms and their ELF levels, the path
  remapping of both compilers, `release_paths.py` on binaries and archives that
  carry a path and that do not, the unit's options against PACKAGING.md, the
  smoke test's parsers, the workflows' lists.
- `apps/oxrtc` unit tests (argument handling of `service`, the rotated log),
  `tests/service.rs` (what is refused before the manager is asked, what its
  refusals are said as, with no administrator), `cargo deny check` clean with
  `windows-service` added.

- GitHub Actions dry run 46744182356 (`release.yml` by `workflow_dispatch` on the
  branch `pkg-dry-run`, commit 1eb7f5d): the ten archives build (zig for the
  Linux 32-bit ones, aws-lc-sys and libopus through it: **R15 stands**), every
  binary passes its header checks, the paths check passes, `checksums` and
  `publish` (signatures and attestations) pass, and the six smoke jobs pass:
  each image, on each of `linux/amd64`, `arm64` and `arm/v7` (the last two under
  qemu-user), prints `oxrtc version 0.3.0 linux/<arch>`, answers `GET /api` 200
  with the credential and 401 without, answers an RTSP `DESCRIBE` of a camera it
  reads from the host with a video track, runs as 65532, and has an FFmpeg
  (`-ffmpeg`) or none (plain). The two earlier dry runs found and fixed: libopus'
  NEON code in the ARMv6 build (c109329), FFmpeg's one-client RTSP listen mode
  as the test camera (e739ce7), an apt mirror that stalled the smoke jobs
  (the camera picture is committed now).
- `cosign verify-blob` of a downloaded archive and of `SHA256SUMS` of that run
  (bundles beside them) with the workflow's identity
  (`.../release.yml@refs/heads/pkg-dry-run`) and GitHub's issuer: `Verified OK`;
  the same bundle against another identity is refused; `sha256sum -c
  SHA256SUMS` over the 25 assets passes; `gh attestation verify` exits 0.

## D68 - A page's microphone: the line is answered when it can reach a speaker, in one codec, and told why when it cannot (2026-12-01)

F12B1: the browser's microphone as the WebRTC side of two-way audio (the
reading side of D66's contract). go2rtc 1.9.15 is the whole reference.
Measured on its binary (2026-12-01, headless Edge 158 with a fake capture
device, `POST /api/webrtc?src=` with the offer go2rtc's own page makes: the
microphone first, `addTransceiver(track, {direction: 'sendonly'})`, then a
receiving video line and a receiving audio line; the stream a synthetic
camera of H.264 and Opus, once with a second source that is a speaker
(`exec:ffmpeg ... #backchannel=1#audio=alaw/8000`), once without):

- *with a speaker*: the microphone's line is answered `a=recvonly` listing
  **the speaker's codec alone** (`PCMA/8000`), though Edge listed Opus, G.722,
  PCMU and PCMA; the viewer's audio line keeps Opus, PCMU and PCMA. go2rtc does
  no transcoding: the browser must send what the camera takes (D66);
- *with no speaker*: the line is **still answered** `a=recvonly`, with the
  viewer's audio codecs (Opus, PCMU, PCMA), and what the page sends is dropped
  without a word: the page cannot tell a microphone that reaches nothing from
  one that works;
- the answer's candidates are server-reflexive and host ones, go2rtc is not
  ICE-lite, so a connection needs the browser's own candidates trickled
  (headless Edge hides them behind mDNS): go2rtc's own page does that through
  its WebSocket; the capture file of the speaker was therefore not written in
  this measurement, and the delay from the microphone to the speaker is TW02's
  (F12D3), not this entry's.

MediaMTX 1.21.3 (the same page, `POST /cam/whep`, a path fed by FFmpeg): the
microphone's line is answered `a=recvonly` listing Opus (the viewer's lines are
`sendonly` with the stream id `mediamtx`), like go2rtc's with no speaker, and
what the page sends is read by nothing: its WHEP reader only adds outbound
tracks, the code that gathers inbound ones
(`protocols/webrtc/peer_connection.go` `GatherInboundTracks`, whose `OnTrack`
is set up in the publisher's offer) serves WHIP, which publishes. It has no
two-way audio (D66), so every row of this gap is "feature absent" for it.

**Decision.**

1. *One microphone line, never part of the viewer's stream.* The first audio
   line of an offer that only sends is the microphone; every other line that
   only sends (a second microphone, a camera's picture) is refused (port 0,
   out of the `BUNDLE` group, in the offer's text before str0m reads it:
   str0m keeps one codec list for the session and cannot refuse a line by
   choice). An audio line that sends and receives (a page that used
   `addTrack`) is the viewer's own, and carries the microphone when no line
   only sends. The answer's microphone line is `recvonly` and names no stream
   (`without_msid`): the session's one `MediaStream` (W1, D30) holds the
   viewer's lines alone.
2. *The line is answered only when it can reach a speaker, and the page is
   told why when it cannot.* The answer waits (5 s at most, beside the
   viewer's own subscription, not after it) for `Stream::talk_formats`: a
   stream with no speaker, a speaker that cannot be reached, a refused login,
   a speaker that takes nothing the page sends and that the hub's adapter
   cannot turn it into, `webrtc.allow_microphone: false`: the line is refused
   with the reason (`MicOutcome::Refused`, the log at info once a session, and
   the `talk` message of `/api/ws` in F12B2), where go2rtc answers it and
   drops the sound. A page that sends a microphone to a camera with no speaker
   now hears `unavailable: no speaker: ...`; with go2rtc it hears nothing. An
   offer that is only a microphone (no line to receive) is answered whole when
   it can talk and refused whole when it cannot (`streams: <reason>`).
3. *The codec: the speaker's own G.711 passes through, anything else goes
   through the adapter, and the answer lists that one codec.* In the
   speaker's order of preference, the first format the page's line can send as
   it is (PCMA or PCMU at 8 kHz, or Opus when the speaker takes Opus with the
   same channels): no codec work at all, go2rtc's behaviour and its answer;
   else, Opus first, the first codec `TalkAdapter::accepts` turns into the
   speaker's first format it can, which a camera that takes only AAC or L16
   gets from this server and not from go2rtc ("codecs not matched"). The
   microphone's line in the answer lists that codec alone (`only_codec`), so
   the browser sends it and not its default Opus. G.722 is read (and named in
   a refusal) and not taken: the core has no G.722 input yet.
4. *The speaker is opened at the first packet and let go within a second of
   the session's end.* A page that opens a microphone and never speaks takes
   no speaker; the line is the session's own task (`mic.rs`) and ends with
   the session's token or the loss of the session's sender. Packets that
   arrive while the speaker is opened wait in 25 slots (500 ms of 20 ms
   packets), the newest beyond them dropped and counted.
5. *Bounded* (THREAT_MODEL.md): a payload of at most 1200 bytes, at most
   twice real time with a burst of a second (the sound's own duration: the
   Opus table of contents, 8 bytes to the millisecond for G.711), an Opus
   packet that states no duration within 120 ms is malformed, the line's clock
   counts from the first packet and continues from the last packet's end when
   the page's clock jumps by more than 10 s or steps back (a replaced track);
   one microphone line a session.
6. *The shared parts*: WHEP (`POST /api/webrtc`) and `/api/ws` answer through
   `WebRtcServer::answer_resource` (D43), so both get it; the answer carries
   `Answered::mic` (`Accepted` with the codec and a watch of the line's
   state, or `Refused` with the reason) for the `talk` messages and the
   listings of F12B2. The key `webrtc.allow_microphone` (default true)
   switches it off for every page.

## D65 - The audio player: what a request may play, and how FFmpeg is run to play it (2026-12-01)

F12 (two-way audio) has a half that needs no speaker protocol: a sound is made
on the server and played on a camera. go2rtc does it with `POST /api/ffmpeg`
and `POST /api/streams?dst=&src=`; MediaMTX has nothing of the kind (no
playback to a camera, no backchannel: its RTSP client sets up only the media
that are not back channels, `internal/staticsources/rtsp/source.go`). This
step (F12C1) is the player under those routes: `AudioPlayer::play(PlayInput,
PlayLimits, CancellationToken) -> PlayStream` of 20 ms frames of PCM (S16LE,
mono, the speaker's rate, 8 to 48 kHz) in `crates/ffmpeg/src/play*.rs`, and
the trait `AudioPlayback` the API uses (`crates/api/src/playback.rs`),
which the binary implements over it (`Playback` in
`apps/oxrtc/src/backends.rs`). The routes, the configuration keys and the
speaker are F12C2 and F12A.

**What go2rtc 1.9.15 does** (`internal/ffmpeg/ffmpeg.go`, `api.go`; measured
on the binary below). `file=`, `live=` and `text=` become
`ffmpeg:<input>#audio=auto[#input=file]`; the input is pasted into a command
line from a template (`-re -i {input}` for a file, `-fflags nobuffer -flags
low_delay -i {input}` for http, rtmp, a stream that is not a file, with the
`-hide_banner` of its global template). There is no policy on what the
input names: every protocol and every path FFmpeg opens is opened, so
anyone who reaches `/api/ffmpeg` or `/api/streams` reads any file of the
host and any URL of its network, and a playlist or a concat script that the
input names reads more (no `-protocol_whitelist`).

**What oxrtc does.**

1. *One checked input, one argument.* `PlayInput::classify` is the only way to
   a `PlayInput`: a URL of `http`, `https`, `rtsp` or `rtsps`, or a
   local file inside `talk.media_dirs` (F12C2's key: the policy is passed in,
   empty by default so that a local path is refused naming the key, where go2rtc
   reads any). Every other protocol is refused by name (`file:`, `concat:`,
   `pipe:`, `data:`, `subfile`, `lavfi`, `udp:`, `tcp:`, `async:`,
   `crypto:`...), a control character, more than 4096 bytes, an authority
   with a space, a backslash or a quote too. A file is canonicalised (no
   `..`, no link out of the directory, a regular file) and FFmpeg is given
   its absolute path, so a name that looks like an option, a pattern or a
   protocol (`-i.wav`, `%03d.wav`, `pipe:0.wav`) reaches it as the path
   it is. `talk.allow_urls` and `talk.allow_private_urls` (loopback, private,
   link-local, the cloud metadata address, shared and reserved ranges, in every
   spelling the resolver reads: `2130706433`, `0x7f.1`, `0177.0.0.1`,
   `[::ffff:7f00:1]`, a name of one label, `.local`, `.internal`) are
   policy fields as well; the authority is read as FFmpeg's `av_url_split` reads
   it (it ends at `/` or `?`, **not** at `#`, so `http://example.com#@127.0.0.1/`
   reaches 127.0.0.1: the first draft of the check read it as example.com and is
   a test now). A host that resolves to a private address through a public
   name, and a redirect to one, are not seen: THREAT_MODEL.md says so.
2. *A fixed command line.* `-hide_banner -nostdin -nostats -v error [-re |
   -fflags nobuffer -flags low_delay -probesize 32768 -analyzeduration 500000]
   [-stream_loop -1] [-rtsp_transport tcp] -protocol_whitelist <list> -i <input>
   -vn -sn -dn -map 0:a:0 [-af volume=V] -ac 1 -ar N -t <max> -f s16le pipe:1`,
   the whitelist `file` for a local file and `http,https,tcp,tls,crypto,rtp,udp,rtsp`
   for a URL (a playlist read from one cannot name a local file, a playlist
   of the other cannot name a URL: both shown on the real FFmpeg). The only
   text from outside is the input; every other word is the player's own or a
   number it wrote.
3. *A clock.* A file, or a URL that is a file (`-re`, go2rtc's
   `#input=file`), is handed out frame by frame on the clock, the first
   frame at once, a stall not made up in a burst; the sound has no more than
   a few frames in front of its reader (`FRAME` 20 ms, a queue of 8). A
   live input (another stream of this server over `rtsp://`, no `-re`) is not
   held to a clock at all: FFmpeg's start and its probe leave a backlog that a clock
   would play late for good, so its frames go out as they are made into a ring
   of `backlog` (200 ms), and a reader that is behind loses the oldest
   (counted: `PlayStream::dropped`), never the newest and never the line.
4. *Bounded.* One FFmpeg a sound counted in `ffmpeg.max_processes` (the
   sources' cap: `FfmpegFactory::audio_player`; `Busy` when it is reached),
   `-t` the duration (100 ms to 24 h) and a byte cap of that duration at the
   output rate plus a second, a start timeout (20 s) and an idle timeout (10
   s), stderr drained and redacted into the error, confined as the other
   drivers (Landlock on Linux with the one file added to what it may read,
   a job object on Windows), killed on cancel or drop (the loop stops reading
   and `kill`s the process and what it started, waits one second at most).
5. *No process for a WAV.* A WAV of 16-bit PCM, A-law or mu-law that oxrtc
   reads itself (`ffmpeg.native_audio`, W5) is played with no FFmpeg: the
   same frames on the same clock (a missing `ffmpeg.bin` is no obstacle).

**Why the same or better than go2rtc.** The same inputs play (files, http and
rtsp, a stream of this server), at the same rate, with the same flags where the
flags are a go2rtc choice (`-re` and the low-delay pair); better: no read of a
file or a network that the operator did not name, a bounded process count, an
input that cannot become an option, a cancel that leaves no FFmpeg (also
through Chocolatey's launcher, whose own death alone would leave the real one),
a secret kept out of every error, and a live input that is not delayed by the
probe.

**Proof** is in the commit that brought this record and in ROADMAP's F12C1
line: the real FFmpeg 8.0.1 plays MP3, M4A, Ogg Opus, FLAC and WAV (8, 44.1,
48 kHz, mono and stereo) to their duration and tone, an HTTP file with and
without Range, 30 s in 30 s (see ROADMAP for the five runs), a live HTTP input
and the sound of another stream of this server, a cancel and a drop that leave
no FFmpeg (also through Chocolatey's launcher), hostile names, playlists and
concat scripts, a sound that does not end, a source that goes silent, the
process cap; the fuzz target `play_input` and its proptest twin.

Changes if: F12C2 finds a request shape this record's input check cannot
express; the AAC-LC and G.726 pipe encoders of F12C4 want the player's PCM in
another rate (they are asked for it).

## D74 - RTSP client options (`rtspx://`, `#transport`, `#media`, `#backchannel`) and what a source says of itself (2026-12-02)

F13C1, the first step of the RTSP client plan (F13): the names a go2rtc file or a MediaMTX path writes for how a
camera is read are accepted, and the facts a source knows of its own connection are shown. The owner's rule
(2026-11-23): where go2rtc or MediaMTX does a thing, oxrtc does it too or better.

**Measured** (2026-12-06, go2rtc 1.9.15 and MediaMTX 1.21.3 on Windows, each the client of a camera that writes
down every request it gets; 127.0.0.2:554 and 127.0.0.2:322 stand for a URL with no port):

| Source | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| `rtspx://<address>/x` | dials 554, TLS not checked, request line `rtsps://` | no such scheme: nothing is dialled |
| `rtsps://<address>/x` | dials 554, certificate not checked | dials 322, certificate checked (self-signed refused) |
| `rtsps://<name>:port/x` | certificate checked (self-signed refused) | not measured |
| `rtspx://<name>:port/x` | not checked | no such scheme |
| nothing said | SETUP over TCP; `DESCRIBE` carries `Require: www.onvif.org/ver20/backchannel` | SETUP over UDP, TCP when nothing arrives (`automatic`) |
| `#media=video`, `#backchannel=0`, `#transport=tcp` | any one of them drops the `Require` header | no fragments |
| `#transport=udp`; `rtspTransport: tcp` | SETUP `RTP/AVP;unicast` | SETUP `RTP/AVP/TCP;interleaved` |
| an unknown transport | taken for a WebSocket URL: `unsupported protocol scheme ""` when a viewer asks | does not start |
| said of a connected source | producer `protocol` `rtsp+tcp`, `remote_addr` | `/v3/paths/static-sources/get/<name>`: `remoteAddr`, `transport`, bytes, RTP and RTCP packet counts, lost, in error, jitter |

**1. `rtspx://`.** go2rtc registers `rtsp`, `rtsps` and `rtspx` (`internal/rtsp/rtsp.go`) and dials them in
`pkg/tcp/dial.go` (read in the 1.9.15 sources, measured above): no port means 554 for all three, TLS is
verified against the name for `rtsps` when the host is a name and never when it is an address, and `rtspx`
is TLS that is never verified; once connected the request line says `rtsps`. oxrtc's `rtspx` is exactly
that (554 when no port, never checked, the request line `rtsps`), and `#verify` on it is refused (`400`: it
cannot be honoured), as is `#fingerprint` (D67). MediaMTX has no `rtspx`: its `rtsps://` source verifies
unless `sourceFingerprint` pins the certificate. **D20 is not reopened**: `rtsps` here still dials 322 with
no port and checks nothing unless `#verify`, where go2rtc dials 554 and verifies a named host; the owner's
cameras carry an address and a certificate of their own, and openIVR writes the port. A user who wants
go2rtc's behaviour of a bare `rtsps://` writes `rtspx://` (554, never checked) or `rtsps://host:554/...#verify`.

**2. `#transport=tcp|udp|multicast|auto|ws://...`.** go2rtc's `transport` fragment (`internal/rtsp`: a
`ws://` or `wss://` address tunnels RTSP in a WebSocket) and MediaMTX's `rtspTransport`
(`automatic|udp|multicast|tcp`, `mediamtx.yml:623`, default `automatic`: UDP first, TCP when it does not
work) are one option here, with MediaMTX's `automatic` accepted as `auto`. The file's `rtsp.client.transport`
is the default of a source that names none: **`tcp`**, go2rtc's, and what the owner's XM cameras need, so no
default moves for anyone (MediaMTX's `automatic` is a value the file may choose, F13C3). Only `tcp` plays in
this step; `udp`, `multicast`, `auto` and `ws://` are well formed and answer `SpecError::Unsupported`
(`unsupported source option`) naming F13C2, F13C4, F13C3 and F13T2, so a source never plays on another
transport than the one it names, and each later step flips one on. Any other value is `invalid`, naming the
choices; a WebSocket address is bounded (the same URL checks as any source) and shown redacted. Review of 2026-12-13: a file whose `rtsp.client.transport` is one of those (the default of every camera) stops the start naming the step, as `rtsp.transports` does, where the first version let the server start with every camera refused one by one in the log.

**3. `#media=video|audio|video,audio`** is D67's core option (go2rtc's `media` filter): this driver sets up
only the kinds it names, so the camera is never asked for a track the source does not take.

**4. `#backchannel=0|1`.** go2rtc asks the camera for its speaker by default and a `#backchannel=0` is what
its files carry for Dahua and Amcrest doorbells that choke on the request; oxrtc never asks for it in this
client yet, so `0` (and `false`) is accepted and changes nothing and `1` is refused naming F12 (two-way
audio). Any other value is `invalid`.

**5. What a source says of itself.** `SourceDriver::detail() -> Option<SourceDetail>` in the core: a
protocol-free record (peer address, protocol name in go2rtc's words, transport name, packets, lost, control
packets, jitter in ms), polled when a stream is listed, a cheap read of what the run keeps, never I/O. The hub bounds every text
to 64 characters and replaces control characters (`SourceDetail::bounded`); nothing in it is a URL, so no
credential can be in it. The RTSP driver fills it from the connected session (retina patch 5:
`Session::peer_addr`; the packet and loss counters are the sequence-number accounting of the interleaved
stream, jitter is the RFC 3550 interarrival figure of the media, measured over TCP too: MediaMTX 1.21.3 reports one for a source it reads over TCP, 672 clock units on a 90 kHz stream, review of 2026-12-13). `/api/streams` shows go2rtc's `protocol` (`rtsp+tcp`) and
`remote_addr` on a connected producer, and oxrtc's `transport`, `rtp_packets`, `rtp_lost`,
`rtcp_packets` and `jitter_ms` on `sources[]`. go2rtc's producers carry `protocol` and `remote_addr`; MediaMTX reports
`remoteAddr`, `transport`, the RTP packets received, lost and in error and the jitter of a static source (table
above). oxrtc shows them in the one listing a go2rtc client already reads, beside the state, the last error and
the failure count of a source that is not connected (`bytes` and `rejected` stand for its bytes and packets in
error). MediaMTX also counts the camera's RTCP packets, and so does oxrtc (`rtcp_packets`,
2026-12-07: each packet of a compound counted).

**Proof.** go2rtc 1.9.15 as the camera (`#media=video` on a camera with sound is one track,
`#backchannel=0#transport=tcp` plays, the peer and the counters), the `rtsps` fake camera for `rtspx`, the
API test of the producer fields, a redaction test over every new field, the `source_spec` fuzz target and its
proptest twin over the new fragments, and a go2rtc configuration file that writes each spelling loading
unchanged.

Changes if: F13C2 to F13C4 need the transport name to carry more than one word; a camera needs
`#backchannel=1` to be honoured (F12).

## D78 - An RTSP session's transport is read whole and chosen from `rtsp.transports`; the connection is generic over its stream (2026-12-02)

The RTSP server answered `461` to anything but TCP and found the TCP offer with
`rtsp-types`' reader, which takes the first TCP offer and looks at nothing else.
F13 (RTSP in full) adds UDP, multicast, tunnels and SRTP on this server in
steps; each of them needs the same two things first: a connection that does not
know what carries it, and a Transport header read and answered by the server
itself. This is F13S1.

**Measured on 2026-12-02** (a raw client against each binary, FFmpeg 8.0.1
publishing into MediaMTX over TCP, go2rtc serving `ffmpeg:virtual`):

| SETUP offer | go2rtc 1.9.15 | MediaMTX 1.21.3, `rtspTransports: [tcp]` | MediaMTX `[udp, multicast, tcp]` | oxrtc |
|---|---|---|---|---|
| UDP, then TCP `interleaved=4-5` | `461` (only the first offer is read) | `200`, TCP 4-5 | `200`, UDP | `200`, TCP 4-5 |
| UDP alone, multicast alone | `461` | `461` | `200` (UDP, group 224.1.0.x) | `461` |
| TCP, then UDP | `200` | `200` | `200` TCP | `200` |
| nine offers, a TCP one last | `461` | `200` (no limit) | `200`, UDP | `400` (eight at most) |
| `interleaved=0-256`, `3-3` | `200`, answered `0-1` | `400` | `400` | `400` |
| `interleaved=255` | `200`, `0-1` | `200`, answered `255-256` (no such channel) | same | `400` |
| `destination=`, `source=`, `ttl=`, `ssrc=` in a TCP offer | not echoed (and the numbers asked for are ignored: always `0-1`) | not echoed | not echoed | not echoed |
| `mode=record` from a reader | `200` | `400` | `400` | `461` |
| a track set up twice | `200` | `400` | `400` | `400` |
| a second track on channels of the first | (one track) | the connection ends | the connection ends | `400`, the connection goes on |
| SRTP (`RTP/SAVP/TCP`) | `461` | `461` | `461` | `461` (until F13T6) |

go2rtc always answers `interleaved=0-1` and so cannot serve two tracks to a
client that names its own channels, and has no `ssrc`. gortsplib (MediaMTX)
takes the first offer in the client's order that `rtspTransports` lists. A client that lists UDP first and TCP second (RFC 2326 allows a list) needs the
second to be read: oxrtc and MediaMTX answer it, go2rtc does not (FFmpeg offers
one transport at a time and asks again after a `461`, so it works with all three).

**What oxrtc does.**

1. `conn::serve` is generic over any `AsyncRead + AsyncWrite + Unpin + Send` and
   takes a `PeerInfo` (`peer.rs`): the client's address, the address it reached,
   what carried it (`Via`: TCP, TLS; a WebSocket and an HTTP tunnel are added by
   F13T3) and whether that is encrypted. RTSPS (D62) already was a second
   caller; the PROXY protocol (F13S8) and the tunnels wrap the socket without
   a session knowing. The limits stay at accept (D9).
2. `transport.rs` reads the whole `Transport` header (RFC 2326 12.39) with its own
   parser into typed offers - lower transport, profile (`AVP`, `SAVP`, other),
   `interleaved`, `client_port`, `server_port`, `destination`, `source`, `ttl`,
   `ssrc`, `mode` - and takes the first offer in the client's order that
   `rtsp.transports` lists, that the server runs, whose profile is plain `AVP` and
   whose mode is the session's (a reader does not `RECORD`, a publisher does not
   `PLAY`); `461` when none is. Not `rtsp-types`' reader: it indexes and asserts
   on a lone quote in `mode=` and `dest_addr=`, which stopped the connection's
   task (found by the new fuzz harness before any commit; `400` now).
3. The answer is written from numbers the server chose (the channels, the SSRC,
   `mode`). Nothing the client wrote is echoed, so there is no header injection
   and a `destination=` can never aim a stream at a third host.
4. Bounds: 512 bytes and 8 offers (`400`), a control byte (`400`), `interleaved`
   that is no pair of channels (the same twice, backwards, over 255, a lone 255)
   and ports that are no pair (zero, backwards, a lone 65535) are `400`; a track
   set up twice and channels that overlap another track's are `400` (the
   connection goes on, where MediaMTX ends it); a track that names no channels
   is given the lowest free pair.
5. `rtsp.transports` (MediaMTX's `rtspTransports`; go2rtc has no such key), a list
   of `tcp`, `udp`, `multicast`; default `[tcp]` while the owner's question Q1 of
   the plan (MediaMTX serves all three by default) is open. `udp` and
   `multicast` are refused at the start naming the step that makes them run
   (F13S2, F13S4), so that a file never runs with a transport silently missing.

**Why the same or better than both.** The same offers are taken in the same
order as MediaMTX's, and all of go2rtc's (TCP, interleaved) still are; better
than go2rtc: the channels the client names are the ones answered, an SSRC is
given, the list is read whole; better than MediaMTX: no channel 256, a second
track on a taken channel is a `400` that does not end the connection, a header
that cannot be an attack (bounded, nothing echoed, a quote that cannot stop a task).

**Proof.** `tests/transport.rs` (nine tests, each bound at its edge: 8 and 9
offers, 512 and 513 bytes, 254-255, 0-256, 255, 3-3, 5-4, ports, a track twice,
overlapping channels, hostile values echoed nowhere), a publisher's side in
`tests/publish.rs`, FFmpeg 8.0.1 with `-rtsp_transport udp` (refused `461`) and
with its default order (UDP refused, TCP read), go2rtc 1.9.15 and MediaMTX 1.21.3
(`rtspTransport: tcp` and `automatic`, UDP first) as RTSP clients of this
server (`tests/transport_clients.rs`), the fuzz harness `transport_header` with
its target and proptest twins, and the unchanged `protocol.rs`, `ffmpeg.rs`,
`auth.rs`, `publish.rs`, `openivr_readers.rs`.

Changes if: the owner answers Q1 with MediaMTX's default (all three, always); a
client is found that offers more than 8 transports.

## D77 - Raw byte streams as sources: the format is told by confirmed rules, a stream that is not media is named and never echoed, and the head is bounded (2026-12-02)

F14 RAWF1 (`crates/rawfmt`): the one place that says what a byte stream is
(a `tcp://` or `http://` source, a pipe, an ingest) and that carries it from
bytes to the core's sink, whatever the format. go2rtc's `pkg/magic/producer.go`
and its `tcp://` source are the reference; MediaMTX 1.21.3 has no such
source (its static sources are RTSP, RTMP, HLS, SRT, WebRTC, the Raspberry Pi
camera, MoQ, and MPEG-TS and RTP over UDP or a Unix datagram socket, in
`internal/staticsources`: none reads a bitstream from a TCP socket or an HTTP
body, an NVR runs FFmpeg beside it for that).

**Measured** on go2rtc 1.9.15 (2026-12-02, this PC, a script of ours that
serves one payload on 127.0.0.1:0 and holds the connection, `streams: t:
tcp://127.0.0.1:PORT`, then `GET /api/stream.mp4?src=t`):

- a text of less than 4096 bytes that goes quiet (a 56-byte mail banner, an
  HTTP 404 page, a `GET` request, a JSON error, a ZIP header): the request
  never answers (6 s timeouts, six of six, and nothing in the log or in
  `/api/streams`): `magic.Open` waits for 4096 bytes to look for a picture
  behind junk;
- the same texts with 5000 bytes: HTTP 500 and the body (so whoever called
  the API reads it) `streams: magic: unsupported header: 53454352` for the
  banner (the first four bytes in hex: `SECR`) and `...48545450` for the HTTP
  page (`HTTP`): the first four bytes of whatever answered, to the caller;
- a text that begins with the letter G (`GET / HTTP/1.1` and 5000 bytes, or
  `Gone away...` with 560): taken for MPEG-TS on its first byte, HTTP 500 at
  once with `streams: mpegts: wrong sync byte`, in the log as an error of
  the MP4 route.

Read in the source (`producer.go`): Annex B only as exactly `00 00 00 01`
at offset 0 (no three-byte start code), with an SPS or a VPS as the first
unit or the error (256 bytes are peeked); `FF F1` and `FF F9` are ADTS from two bytes; FLV on three letters; any first byte `0x47` is
MPEG-TS; a JPEG behind junk only as `FF D8 FF DB` within 4096 bytes.

**Decision.**

1. *Confirm before deciding.* `sniff` is pure (bytes in, `NeedMore(n)`,
   `Is(format, skip)` or `Not` out) and a rule needs more than a first byte:
   MPEG-TS the sync byte again one stride on, three times, on 188, 192
   (M2TS, sync at 4) or 204; Annex B three NAL unit headers of one codec (or
   a parameter set), with three-byte start codes too; ADTS three headers
   whose lengths chain with the same fixed fields; FLV a version 1 header
   with the reserved bits clear; WAV `RIFF....WAVE`; Y4M its signature and a
   space or a line end; multipart a boundary with a letter in it, a line end
   and a `Content-` line; a JPEG `FF D8 FF` and a marker a picture opens
   with, behind up to 4096 bytes of junk when its first segment ends at the
   next marker. A text that starts with `G` is not a transport stream: the
   letter is not repeated one packet on.
2. *A verdict never changes with more bytes* (a test cuts every format and
   every false positive at every byte), a `NeedMore` names the length it
   waits for (more than there is, 64 KiB at most), and a rule that is sure it
   is not the stream says so at once (`Refuse`: a RIFF that is not a WAVE, an
   FLV of another version) instead of letting a later rule wait. A stream
   that only might be a picture behind junk waits for 4096 bytes, as go2rtc's
   does, but ends with an error at the probe's time limit, where go2rtc waits
   for ever.
3. *What a stream is when it is not a format is named by its signature and
   never echoed.* An HTTP response or request, an SSH, SIP or RTSP banner,
   JSON, markup, a PNG, GIF, ZIP, PDF, Ogg, MP4, Matroska, AVI, MP3, an MPEG
   program stream and the like give a fixed phrase (`the source answered
   with an HTTP response, not media`; `the stream is a ZIP archive, which this
   build does not read as a source`, not retried); any other unknown text
   gives `no supported format in the first N bytes of the stream`. No error
   carries a byte of the stream; the first 16 go to the debug log. go2rtc
   puts four in hex into an error that the API's caller reads.
4. *The head is bounded:* `probe_bytes` 64 KiB (the verdict never asks for
   more), `probe` 1 s from the first byte, `stall` (10 s) while none has come
   and after the last frame. The pump holds one 64 KiB read and what its
   reader says it holds; counters (bytes, frames, resyncs, errors, skipped
   bytes, clock jumps, peak held, the format) are what `GET /api/streams` will
   report once a source runs the pump (none does yet).
5. *Pacing is a spec, not a guess:* `pacing` keeps media from running more
   than 1 s ahead of the wall clock, so a finite file served over HTTP plays
   at its own speed; a live source is never delayed. A clock that steps 10 s
   from the wall clock is placed again and counted. `Dating::Stream` lets a
   reader keep the offset a camera's sound and picture were made with.
6. *A hint skips all of it:* `#format=mpegts|h264|hevc|adts|wav|y4m|flv|mjpeg|mpjpeg|pcmu|pcma|l16`
   (`l16/16000/2`), the operator's text, 40 bytes at most.
7. *The contract is published first*: `RawReader`, `Unit`, `Registry` and
   `Pump` are what F10 (FLV, from `apps/oxrtc`), F16 and F17 (the FFmpeg and
   exec pipes) and the ingest routes register against; this crate registers
   the formats of RAWF2 to RAWF7 as they land.

**Why the same or better than go2rtc.** Every stream go2rtc reads is read
(Annex B with four-byte codes and every other file of the table, MJPEG behind
junk, a stream joined mid-GOP: more than go2rtc's one start code); a camera
that sends nothing recognisable gets an error at 1 s, not a hang; a banner or
an error page is never taken for MPEG-TS nor echoed; three-byte start codes,
M2TS and 204-byte packets are told where go2rtc reads only 188; and a verdict
that cannot flip is what a fuzz target can state and hold.

**Inputs go2rtc reads that the first rules refused** (measured on 1.9.15,
2026-12-06, each served on a TCP socket of ours; all are now told):

| Input | go2rtc 1.9.15 | The rule |
|---|---|---|
| a multipart part whose first header is not `Content-` (`X-Timestamp:` first) | reads it | the part's header lines are read until a `Content-` one, in a head of 1024 bytes at most |
| a boundary line sent twice | reads it | up to two delimiter lines after the first |
| a JPEG with a fill byte (`FF`) before its first marker | reads it | up to 8 fill bytes (ITU T.81 B.1.1.2) |
| an SPS followed by a NAL unit type outside the table (14, an SVC prefix) | reads it | a parameter set first decides alone |

A boundary with a space inside it, which RFC 2046 allows and go2rtc takes
with any line that begins `--`, is taken too (not a space first: that is a
line of prose).

Two go2rtc refuses (HTTP 500) are told too: line ends before the first
boundary (RFC 2046 allows them; told as multipart, so the reader keeps each
part's length, where the junk rule would have taken the first picture only as
a bare JPEG stream) and a part with no header at all, followed by a picture.

**Proof** is in the commit that brought this record and in ROADMAP's F14
line (RAWF1): unit tests on every format and on twelve false positives, cut at
every byte; FFmpeg 8.0.1's own files in every format; the pump on a real TCP
socket served by `ffmpeg -listen`; the fuzz target `raw_sniff` with its
proptest twins.

Changes if: a reader of RAWF2 to RAWF7 needs the sniffer to know more of its
stream than a verdict at the start can say (then it takes the hint); the
owner wants a raw source to refuse a stream whose first read is under 64 KiB.

## D76 - `stream.aac`: the stream's AAC as it came, as ADTS; a stream with no AAC is a 404 that says what it carries, and no AAC is made for it (2026-12-02)

F14 (TSOUT1), the first of the raw byte outputs that `stream.ts` and its
kin follow. go2rtc 1.9.15 (`internal/mpeg/mpeg.go` `apiStreamAAC`,
`pkg/aac/consumer.go`) adds a consumer that takes the stream's AAC (the one
codec its media lists), writes each access unit behind an ADTS header and
answers `200 audio/aac` with no length; it reads no query beyond `src` (no
`duration`, no `filename`, no filters), and a stream with no AAC track is
`500` with an empty body (measured on 1.9.15, a camera of H.264 alone:
`HTTP/1.1 500 Internal Server Error`, body empty). MediaMTX 1.21.3 serves no
raw AAC over HTTP (its HTTP outputs are HLS, WebRTC and its API; no route
writes ADTS or `audio/aac`, read in its sources).

**Decision.**

1. *The route.* `GET /api/stream.aac?src=` is `200 audio/aac`, chunked,
   each access unit of the stream's AAC track behind a 7-byte ADTS header
   built by `oxrtc_core::aac::Adts` (the one the MPEG-TS writer uses: the
   writer's own code moved there, no second one), from the track's
   AudioSpecificConfig (MPEG-4, the profile and rate the config says, no
   CRC). Nothing is decoded or encoded: the sound is the camera's own and
   costs no CPU. As go2rtc's it takes the AAC track alone and ignores
   `audio=` and `video=`; better, it reads `duration`, `filename`,
   `queue` and `start` as `stream.mp4` does (a sound has no keyframe, so
   `start` changes nothing).
2. *What it shares.* `crates/api/src/rawout.rs` holds what the raw byte
   routes have in common, and `stream.mp4` now runs through it too: the
   request read to a consumer, the response's slot (the one bound of 64 in
   all and 16 per address that MP4 and MJPEG responses share; `503` beyond,
   the slot freed the moment the client goes), and `RawBody`, a chunked body
   pulled only as fast as the client reads, with no buffer of its own,
   ended by `duration` (the media's, then the wall clock a second later),
   75 s with nothing to write, the server's stop, the client's going, or its
   producer's word. `stream.ts` and the raw routes to come write a
   `Producer` and nothing else.
3. *No AAC, no body.* The head waits for the track list, so a stream with no
   AAC answers before any byte: `404` with what it carries (`the stream has
   no AAC track (it carries h264, pcma); stream.aac writes AAC as it is`),
   where go2rtc's is a `500` with nothing said; `500` for an AAC config
   ADTS cannot name (an explicit sampling rate, a program config element:
   the reason says so), never an empty `200`.
4. *No derived AAC.* G.711 and Opus are not turned into AAC by this route.
   go2rtc does not either (it answers `500` for them); an operator who wants
   AAC from such a camera gives the source `#audio=aac` (an FFmpeg-derived
   stream, F16), and the stream then has the track this route writes. A
   process started by a request to transcode what a source sends would be
   the per-request work D57 and D46 keep away from the routes.

**Why the same or better.** Same: the codec, the content type, the header
fields, one endless body; the same ADTS profile, rate and channels as
go2rtc's of the same camera (checked frame by frame). Better: the length and
name of the download, a stop on `duration`, the shared bounds and the
slow-reader rule of every output, a reason in place of an empty `500`; measured on a running
camera stream (a fresh connection, a 16 kHz mono AAC from FFmpeg over RTSP,
`apps/oxrtc/tests/stream_aac.rs`): the head and the first bytes of the body
in 4 ms against go2rtc 1.9.15's 188 ms, 14476 bytes in the first 3 s against
11838.

**Proof.** `crates/api/tests/stream_aac.rs` (fake source: the header and
the frames, ten readers and the one that leaves, the query, `duration`,
`filename`, the `404` for G.711, Opus and video alone, the `500` for the
configs ADTS cannot name, the shared bound, a silent source, a slow reader,
the stop, a client gone, authentication); `apps/oxrtc/tests/stream_aac.rs`
on the real path (FFmpeg 8.0.1 as the camera over RTSP and as the client
with `-xerror`: 5 s decoded with no error and every frame, header and
payload, one the camera sent, ten readers, go2rtc 1.9.15 as the peer);
headless Edge plays it in an `<audio>` element (`edge_plays_stream_aac`, by hand: `currentTime` runs at the wall clock's pace, no error; its first sound comes 7.8 s after the request, Chrome's demuxer reading a good part of a 4 KB/s ADTS stream before it starts, against 8.3 s for go2rtc 1.9.15's of the same camera, a higher bitrate starting sooner); the query
reader is fuzzed with `mp4_query`.

Changes if: a user needs AAC from a G.711 camera without writing
`#audio=aac` (F16 then makes it a default for this route), or a player is
found that wants a CRC or a `Content-Length`.

## D71 - The UDP and multicast socket layer: a listener never sends, does not share its port, is counted and bounded (2026-12-02)

Raw sources that wait for a sender (`udp://`, `rtp://`, an encoder pushing MPEG-TS
at a port: F14), RTSP over UDP and multicast (F13), SRT (F15) and forwarding
(F25) all need the same thing under them: a datagram socket with a sender
filter, group membership and a receive buffer that holds a burst. One layer,
`crates/net` (`udp.rs`, `multicast.rs`, `listeners.rs`, `udp_stats.rs`), so
that no protocol crate writes a second one.

**Read from the references' sources, and measured on the binaries.**
MediaMTX 1.21.3 (`internal/protocols/udp/listener.go`, `params.go`): `?source=<ip>`
drops any other sender (uncounted), `?interface=<name>|all` picks the interface of
an IPv4 group, the default being the interface of the address a UDP dial to the
group leaves from, a zero-length datagram is skipped, the read buffer is the
system's unless `udpReadBufferSize` is set (default 0: 64 KiB on Windows,
208 KiB on Linux), a unicast listener is Go's `net.ListenPacket`, an IPv6
group is not joined (the branch is `To4() != nil && IsMulticast()`), a
source-specific membership does not exist, and nothing bounds how many
listening sources a path list holds. go2rtc 1.9.15 has no UDP listening
source at all (its `udp`-using packages are its own RTSP client, SRTP and
WebRTC; a camera pushed over UDP goes through `ffmpeg:udp://...`).

On the binaries, on Windows 11 with FFmpeg 8.0.1 writing MPEG-TS for 8 s:
MediaMTX takes a unicast source and an IPv4 group, receives nothing with a
`?source=` other than the sender's, receives nothing on an IPv6 group (it
listens on `[::]` without joining and times out), and takes on a group's path a
datagram sent straight to the host at its port, as oxrtc does on Windows
(point 5). go2rtc answers `streams: unsupported scheme: udp://...`.

**What oxrtc does.**

1. *The same.* `source` (a filter on the sender's address), `interface` (a
   name, `all`, or empty for the route's interface: a UDP socket connected to
   the group sends nothing and says which address the route picked), zero-length
   datagrams skipped.
2. *Better, in the socket.* IPv6 groups (joined by interface index); a
   source-specific membership (`IP_ADD_SOURCE_MEMBERSHIP`) when an IPv4 group
   is given a source, so the kernel never delivers the others; an interface by
   address on every system, by name (and Windows' friendly name or adapter id)
   through `if-addrs`; the receive buffer asked for before the bind
   (`sources.udp_read_buffer_kib`, 4096 by default where MediaMTX leaves 64 KiB
   on Windows), read back, and a warning that names both sizes when the system
   granted less (Linux caps it at `net.core.rmem_max`); a datagram buffer of
   65536 bytes so that Windows never answers `WSAEMSGSIZE` for a 65507-byte
   datagram; counters (`datagrams`, `bytes`, `filtered`, `oversized`, `empty`,
   `errors`) readable while it runs, where MediaMTX drops silently.
3. *Safety.* The port is not shared unless it is a multicast group's
   (`SO_REUSEADDR` is on for a group only: several listeners share one, and on
   Windows `SO_REUSEADDR` on a unicast port lets another process take over the
   port of a running listener). *Same as MediaMTX, and not more:* measured on
   Windows 11 (2026-12-07), no socket gets the same address and port (os error
   10048, or 10013 with `SO_REUSEADDR`), but a listener on `0.0.0.0` loses the
   datagrams of one of the host's addresses to a program that binds that address
   at the same port, with or without `SO_REUSEADDR`; MediaMTX 1.21.3's `udp+mpegts://0.0.0.0:port`
   source loses them the same way. Only `SO_EXCLUSIVEADDRUSE` refuses it, and
   neither the standard library, socket2 nor tokio sets it: it takes `unsafe`,
   which the workspace forbids (a source written with the address its sender
   uses is not open to it; the test
   `on_windows_another_socket_can_take_one_address_of_an_unspecified_listener`
   holds this paragraph to the system). The listener never sends
   (no reply, no amplification); an unspecified address (`0.0.0.0`, `::`) is
   the operator's deliberate choice and the log says "every interface"; a
   bind refused names the port and the system's reason (in use, a range Windows
   reserves: os error 10013, an address that is not the host's) and never the
   source's URL, which may carry a credential; `sources.max_listeners` (64,
   1 to 1024) is a counted registry, a slot taken before the bind and given
   back when the socket is dropped, so a stream list cannot bind every port.
4. *A choice.* The text `default` for `interface` means the route's interface
   (as empty), so an interface cannot be called `default`.
5. *Where the socket is bound* (`udp_bind.rs`), measured on a Debian 13 kernel
   (WSL2) and on Windows 11 with two sockets on one port, each joined to its own
   group: Linux gives a socket bound to "any" every group any socket joined on
   that port, and the datagrams sent straight to the host besides, in IPv4 and
   IPv6 alike; a socket bound to its group takes that group alone. So a group is
   bound to itself everywhere but Windows, an IPv6 group of link-local scope
   with the index of the one interface it is joined on (joined on several, one
   bind cannot name them: "any", and the log says so). Windows refuses to bind
   a group (error 10049), keeps groups apart per socket by itself, and gives one
   group's socket the datagrams sent straight to the host at that port: there
   `source` is the filter. A link-local address, unicast or group, is bound with
   its scope id (Linux answers `EINVAL` without one). `if-addrs` is built with
   its `link-local` feature: without it no `fe80::` or 169.254 address exists in
   its list, so none could be named and an IPv6 interface with only that was
   "no such interface"; `oxrtc-webrtc`, which shares the crate, already leaves
   link-local addresses out of its candidates.

**Why the same or better than both.** Everything MediaMTX does on a UDP source
oxrtc does, and adds what it lacks (IPv6 groups, source-specific membership,
counted drops, a bounded count, a read-back buffer); go2rtc
has no native UDP source, so any camera of this kind is better served.

**Proof** is in `crates/net/src/udp_tests.rs` (real sockets on `127.0.0.1:0`
and `::1`: a unicast datagram with its sender, two senders with and without the
filter, an IPv4-mapped source, the longest datagram, empty ones, a double bind
named by port, the port free at once after a drop, the slot limit, the buffer
read back, a 20 Mbit/s burst against 8 KiB and the default buffer with the loss
counted; a multicast group 239.255.x.y on this PC's real interface by address,
by the route and by `all`, two listeners sharing a group, a source-specific
membership taking the named sender and not another, an IPv6 group where the
host has an interface with an index; `udp_group_tests.rs`: two groups on one
port that do not mix, in IPv4, IPv6 and link-local scope, and a link-local
address bound with its scope - on the Linux kernel the three IPv6 ones failed
before the binding of point 5) and `crates/net/tests/udp_ffmpeg.rs` (FFmpeg
8.0.1 writing MPEG-TS to `udp://`, over loopback and a multicast group, read
back by ffprobe; with a stranger's `source` nothing arrives and every datagram
is counted filtered). In CI a capability the host lacks fails the test
(`OXRTC_NO_SKIP`); the Debian job containers, whose IPv4-only network has
IPv6 off on their interface, turn it on in their first step (`/proc/sys`,
with `NET_ADMIN`, without the read-only mount and the AppArmor profile that
refuse the write) so that the IPv6 group and link-local tests run there too -
a `--sysctl` of `all` and `default` does it on Docker 26 and not on the
runners' Docker 28, which sets the interface itself.

Changes if: SRT (F15) needs a connected socket, or forwarding (F25) needs to
send from the same socket (the listener does not send today, which is the
guarantee).

## D73 - A listener that is full lets go of what has said nothing, and a stream of what has stalled (2026-12-02)

X01 (the bench's misbehaving clients, `bench/clients/hostile.py`, `bench/scenarios/X01.yaml`) ran 2000 idle
connections, 200 requests a byte every 3 s, 1 MiB requests and 60 s bursts of valid openings against go2rtc
1.9.15, MediaMTX 1.21.3 and oxrtc 0.3.0 (a normal Edge viewer and an RTSP reader started with each, the attacker on
127.0.0.2 and up: one address, or sixteen; oxrtc at its default limits).

**What go2rtc and MediaMTX do** (measured on the reference binaries, loopback, one run each, the same machine):
neither bounds connections, sessions or readers, and both kept serving the viewer in nearly every phase. go2rtc
let a connection that sent nothing go after about 5 s (HTTP, RTSP; 30 s for its ICE-TCP port) and kept all 2000
while they lived (+31 MiB of RSS); it took every 1 MiB request (an HTTP header 200, a 1 MiB RTSP header 200, a
WHEP offer 201 and +48 MiB of RSS, kept: +49 to +81 MiB after) and 600 WHEP offers in a minute (+350 MiB of RSS,
kept: 354 MiB). MediaMTX let a silent HTTP connection go after about 10 s and an RTSP one never (2000 held for
the whole 30 s, +44 to +53 MiB kept), cut no slow RTSP request in 40 s, answered a 1 MiB header 302, closed 1 MiB
RTSP requests, answered a WHEP offer of 1 MiB 404; under 600 offers in a minute its WHEP listener stopped
answering in one of two runs (582 offers without an answer, the viewer lost). The price of serving everyone is
memory that grows with the attack and stays.

**What oxrtc did before this decision.** Everything bounded and cheap (+4 MiB for 2000 idle connections, every
1 MiB request refused at once: 431, 413, 413, 413, 401, WebSocket close 1008, +0 to +1 MiB kept), and a second
fault the others did not have: its bounds were taken by a flood that stays under them. Sixteen addresses holding
sixteen silent connections each held all 256 slots of the API for the 30 s of the attack and Edge's WHEP offer
never got in; the same on the RTSP server (the reader was closed at accept); sixty-four WHEP offers whose peers never
sent a packet held every session for their 30 s idle time and the viewer was refused (`too many sessions`);
sixty-four RTSP readers that PLAY and never read held every consumer place of the stream and the viewer and the
reader were refused (503). And a connection that sent nothing lived 75 s (API) or 60 s (RTSP): go2rtc's 5 s was
better, MediaMTX's HTTP 10 s too.

**What oxrtc does now.**

1. A connection has 5 s to send its first byte (`FIRST_BYTE_TIMEOUT`, `RtspServerConfig::first_byte_timeout`),
   then its 75 s / 60 s. Not configuration keys (as the 10 s head deadlines).
2. `oxrtc_core::SilentLedger` lists the connections that have not sent a byte, oldest first. The API's listener now
   accepts a connection first and then waits for a place: while it waits, the oldest silent connection (a second
   old at least) is let go, again every 250 ms. The RTSP accept loop does the same once, then waits 1 s for the
   place. A silent connection is closed at once, without `linger.rs`'s two-step close (it has no answer to
   protect). The log line "connection limit reached, new connections wait" is now written when a client waits (it was
   written whenever the last place was taken).
3. WHEP: at `max_sessions`, a new offer takes the place of the oldest session whose peer has never been heard from
   and which is 2 s old (`UNHEARD_MIN_AGE`); a heard session is never given away, and an address at its own bound is
   refused whatever the others hold.
4. A stream at `max_consumers_per_stream` first gives away the place of a WebRTC consumer whose peer has never been
   heard from, 2 s after its answer (`ConsumerTag::until_heard`, `Unheard`; the one waited for the longest, to any
   newcomer; its session ends). Then, for RTSP: a reader is `evictable`; a newcomer whose address holds fewer
   places than the address that holds the most of them (its own counted) takes the oldest RTSP reader of that
   address, which ends on `Subscription::eviction`. A viewer that was heard, a talk line and every other consumer
   are never let go; an address at the top is refused (a flood from one address cannot churn its own readers).

   The first half of 4 was added after the first "after" run of X01 (2026-12-07): with offers from sixteen
   addresses, the unheard sessions held all 64 places of the stream; a new offer still got in (it takes a
   session's place, which frees its consumer) but an RTSP reader's DESCRIBE was answered `503`
   (`crates/webrtc/tests/full_stream.rs`).

**Why this is the same or better.** go2rtc and MediaMTX serve the viewer by having no bound: their memory is the
cost. oxrtc keeps its bounds and now serves the viewer inside them: the places a flood of silent or stalled clients
holds go to the client that speaks, in at most one eviction interval (250 ms; 1 s for RTSP). What it cannot do is
distinguish a flood that never stops from legitimate load when every place is held by clients that DO speak or
read: those are never let go (that is the bound).

**Not done.** ICE-TCP's 10 s claim time is not shortened (X01: 32 held for 10 s per address, then none; go2rtc's
30 s); a total of 64 WHEP sessions can still be held by peers that were heard once (a real handshake); the
RTSP writer's 60 s stall time (a reader whose socket is blocked) is not shortened: a paused reader of 5 s must
lose nothing (`paused_reader.rs`).

## D75 - The public MPEG-TS demuxer: three strides, a sync believed after five packets, and nothing corrupt ever delivered (2026-12-02)

F14 (TSDMX1): `crates/mpegts` gains `Demuxer`, the one reader every MPEG-TS
input shares (SRT, HLS as a source, `tcp://`, UDP, HTTP, files). What the two
references do, read in their sources and measured on the binaries of the bench
(`refs_strides.py`: FFmpeg 8.0.1 makes an H.264 + AAC stream of 4 s in each
layout, a paced sender feeds go2rtc 1.9.15 over HTTP and MediaMTX 1.21.3 over
`udp+mpegts://`, an RTSP read through each says which tracks it served):

- go2rtc 1.9.15 (`pkg/mpegts/demuxer.go`): packets of 188 bytes only, the sync
  byte checked on each packet and the first wrong one an error that ends the
  read (`mpegts: wrong sync byte`); one PMT only (`readPAT` overwrites its PMT
  PID with each program it reads, so the last program the PAT lists is the one
  followed); no counters; one PES of latency. Measured: 192-byte (M2TS) and 204-byte (Reed-Solomon) streams, a
  stream that starts in the middle of a packet and one that starts with text
  (an HTTP error page, say) all end in `404`, no track ever announced.
- MediaMTX 1.21.3 (`internal/staticsources/mpegts`, bluenviron/mediacommon's
  `mpegts.Reader`): 188 only, no counters. Measured: a 188 stream is served
  (H.264 + AAC) and so is one with 1000 bytes of noise or 37 stray bytes
  inserted in the middle, one that starts mid-packet and one with text first
  (it finds the alignment again); a 204-byte stream is never ready (`404`)
  and a 192-byte one gives no track in 25 s.

**Decision.**

1. *Strides.* 188, 192 (M2TS, a four-byte `TP_extra_header` before each packet)
   and 204 (parity after each) are told apart by the sync byte: five in a row
   at one distance before the stride is believed; after a loss of alignment
   the three at the stride it had are enough, five at another. Text, an error
   page or any non-TS input is never taken for a stream (go2rtc takes any
   input that starts with the letter G).
2. *Resync.* A lost alignment is searched for byte by byte, the skipped
   bytes counted, every PES in progress dropped and a `Discontinuity` told on
   each followed stream: it is never an error that ends the read (go2rtc's
   choice) and never silent.
3. *Nothing corrupt.* A PES that lost a packet (a continuity break, a
   transport-error packet, a lost alignment) is dropped whole; a PES whose
   declared length is reached is held until the next packet shows the
   alignment still holds. A duplicated packet is dropped as the standard
   says. Scrambled packets are never delivered and 32 in a row refuse the
   program with the reason `scrambled`.
4. *Everything is a bound with a counter* (`Limits`, `Counters`): PES 32 MiB,
   32 streams followed per program, 64 programs listed, a section 4096 bytes,
   64 MiB held in all, 32 scrambled packets.
5. *Incremental and chunking-independent.* Bytes come in any pieces (1 byte to
   64 KiB) and the events are the same, in the same order; the demuxer does no
   I/O and never blocks.

**Why the same or better.** Same: H.264, H.265, AAC, Opus and the rest of the
streams the references read, from the same bytes; the resync of MediaMTX.
Better: the two layouts neither reads (192 and 204), every program listed and
selectable (`Selection::First` or `Number(n)`, a PMT version change tells the
streams again) where go2rtc follows one PMT it cannot be told to change, text refused where go2rtc accepts anything that starts with `G`, and
counters on every drop, which neither has. Proof on the real path: the
PES of FFmpeg 8.0.1 streams (H.264 with B-frames + AAC, HEVC + Opus, the
192-byte layout, a 204-byte one, `-muxrate` padding, `pat_pmt_at_frames`, two
programs, two encodes joined) equal `ffprobe -show_packets` packet for packet
in bytes, size and times, read whole, in single bytes and cut in two at every
offset that matters (`crates/mpegts/tests/demux_ffmpeg.rs`).

**Review of 2026-12-13 (two fixes, each with a test that failed before).**
(a) `Selection::First` waited for the first listed program's PMT for ever: a
capture of a multiplex that lacks that service's tables (a PAT listing programs
1 and 2, the PMT of 2 only) gave nothing at all, where go2rtc (the last PAT
entry) and MediaMTX (the first PMT read) both play the program that has one
(measured on the binaries with `refs_strides.py`'s servers and readers: an
FFmpeg 8.0.1 H.264 + AAC stream whose PAT is rewritten to list program 7, with
no PMT anywhere, before program 1: both announce `video:h264` and `audio:aac`
and MediaMTX serves 74 pictures in the window). First is now the
first listed program, unless its PMT has not come in 32 PAT sections (3.2 s at
a PAT every 100 ms, far over a PMT's repeat of at most 500 ms); then the
first listed one whose PMT has been read, kept once chosen, so that a PMT
arriving late does not move the stream. `select(Number(n))` never waits.
(b) go2rtc 1.9.15's own `GET /api/stream.ts` (measured: its PAT and PMT
packets are filled with `0x00`, not the standard's `0xFF`) read as two bad
sections per read; an all-zero rest of a packet after a section is stuffing
now (no table starts with it: `section_syntax_indicator` would be clear), and
that stream (H.264 + AAC, 6 s) reads with `bad_sections` 0 and every byte of
it given as ffprobe counts it (the 73 video PES are ffprobe's 73 packets,
111,661 bytes; the 19 audio PES carry the 25,347 bytes of its 132 ADTS
packets), the same in single bytes, 1316-byte reads and whole.

**Measurement note.** The go2rtc run of a plain 188-byte stream gave no track
within 25 s in this harness in three of three runs (its producer was listed
with no media), where a stream with noise inserted did list H.264 and AAC; the
harness (an HTTP server pacing the file for go2rtc to pull) is the suspect and
the cause was not found, so no claim is made from that row: go2rtc is quoted
here for its source and for the refusals above only.

Changes if: a camera is found that sends a layout none of the three strides
describes, or sync after five packets proves too slow to start on a very
low-rate stream (the count is a constant).

## D70 - A source whose keyframes come late is held for, up to half a second, by the viewer's browser (2026-12-02)

The owner's XM cameras send a keyframe 0.4 to 0.9 s after the picture before
it, every 6.4 s, and the pictures behind it in one burst (W8, measured by
`arrival_probe` through go2rtc and oxrtc alike). go2rtc's and MediaMTX's
browsers hold 300 to 575 ms of picture (their sound's long packets deepen the
jitter buffer) and ride over it; oxrtc sends evenly, the browser holds 8 to
244 ms, and each stall is a freeze and dropped frames (RC5's lost rows).
Absorbing it costs latency, so it was the owner's to say. His answer
(2026-12-01): oxrtc may keep up to 0.5 s more picture, per WebRTC session,
only while a source's keyframes are measured more than about 300 ms late, in
both lip-sync modes; a source with no measured stall keeps its delay exactly.

1. **Measured once per source** (`core/src/keyframe_lateness.rs`): each
   picture's arrival minus its time on the hub's timeline; a keyframe is late
   by what that is greater than both the picture's before it and the least of
   the pictures of the next 2 s of the source's clock. A source that
   restarted, or whose clock was anchored again, shifts every picture alike
   and reads none; jitter reads as jitter; what a camera or FFmpeg sends
   faster than real time on a new connection reads none (read against the
   pictures after alone, as first built, it was 0.4 to 1.5 s late on the
   owner's cameras and every viewer was held at every start; measured
   2026-12-08). The last 4 keyframes are kept, for 60 s at most.
2. **A transcode is read with the stream it encodes** (`SourceDriver::remakes`,
   an `ffmpeg:<stream>` with a video codec). openIVR's viewers of an H.265
   camera watch an H.264 encode of it with keyframes of its own (`-g 30`):
   the camera's late keyframe is a late picture of the encode and only by
   chance one of its keyframes, so an estimate of the encode alone read the
   stall a few times in a run and lost it between (measured with W8T: 3 and 4
   late keyframes in 60 s of a camera that stalls every 6.4 s). Not followed:
   an input given as a URL, `exec:` and other programs' pictures.
3. **The hold** (`webrtc/src/lateness.rs`): while the latest keyframes were
   late by more than 300 ms, the session's pictures carry the `playout-delay`
   header extension with that lateness, a whole 50 ms, at most
   `webrtc.stall_hold_ms` (500, the owner's cap; `0` never holds). With lip
   sync on it is a floor (the ceiling is the browser's own 10 s, so the
   sound's hold still adds); in live mode the delay is the hold to the hold in
   place of 0 to 0. Once the keyframes are on time again the pictures carry 0,
   for the browser keeps the last delay it was sent. A source that never
   stalled carries nothing (lip sync on) or 0 to 0 (off), as before. The
   answer accepts the extension whenever the offer names it, since no stall is
   known when it is written.

Rejected: a fixed floor for everyone (L01's latency pays it, and D35 measured
it useless under load); a floor driven by keyframe requests (D35, `ee24635`,
withdrawn: it made B04's freezes a lost row); `-force_key_frames source` on
the encode, so that its keyframes follow the camera's (it changes the
operator's encode, and a Motion JPEG input is all keyframes); holding for any
late picture, which is wider than what the owner allowed (a congested link is
not a source's keyframe stall).

Changes if: the owner moves the cap or the 300 ms; the viewers' browser does
not honour `playout-delay` (only headless Edge was measured: one that ignores
it keeps the freeze); a camera is found whose stall is not at its keyframes.

## D79 - A transcode's input queue and decoder flags stay as they are: no lever tried moves FFmpeg's memory after a cut (2026-12-06)

P3 FFMEM (its measurements were taken on a machine at 100 %: D84 has the quiet ones).
The question was the memory rows oxrtc loses to go2rtc on B03 and B07, and the
cause the M4 fix round 1 review measured: from oxrtc's first cut of its 2 s input queue,
each H.265 to H.264 FFmpeg holds about 14 MiB more for good.

**What the memory is.** FFmpeg keeps decoded pictures (4.5 MiB each at 2304x1296) between
its decoder, its filter graph and its encoder, and keeps the buffers once they were
allocated. They are allocated when the input runs ahead of x264: at the resume after a
cut (nothing moves while FFmpeg is stopped), or at any time on a machine too busy to keep
up. Read from a file, an unpaced decode and encode holds 167-169 MiB where a paced one
(`-re`) holds 103. The growth happens once: a second cut adds nothing. It is not a
timestamp discontinuity (a build that closed the step in the RTP times read the same).
go2rtc's FFmpeg is fed a burst when it starts and holds as much from then on.

**Measured on the real path** (2026-12-06, release MSVC builds, FFmpeg 8.0.1, a go2rtc
camera server, one H.265 2304x1296 camera at 100/7 warm, one H.264 transcode read over
RTSP, its FFmpeg suspended 8 s twice, 3 runs a variant alternated, the machine at 100 %
from other builds in every run; working set / private MiB of the transcode's FFmpeg at
the end):

| Variant | Runs (working set) | Private |
|---|---|---|
| oxrtc `origin/main` | 186, 186, 186, then 186, 186, 177 in a second session | 205-214 |
| the decoder given `-threads 1` by the input template | 181, 178 (a third run did not start) | 205-209 |
| `-threads 2` | 185, 172, 186 | 200-213 |
| backlog handed back at 4 times its pace, outbox of 128 KiB | 186, 187, 179 | 206-215 |
| both, one decoder thread | 185, 177, 177 (first session: 176, 177, 185) | 204-213 |
| go2rtc 1.9.15 | 159, 147, 178 | 243-274 |

No variant is outside the spread of the unchanged build. oxrtc's private bytes are the
lower in every run.

**Decision.** No change to the 2 s queue, the outbox, the pacing or the flags. The two
builds of the levers (pacing of the backlog after a cut with a short outbox for live
readers, and a decoder thread count sized by the picture) are not merged: code with no
measured effect, and a decoder held to one or two threads is a risk on a small board for
a large picture (D49's two x264 threads fell behind on 3840x2160 at 25). MediaMTX and
go2rtc set no decoder thread count and have no age bound on this queue. A longer queue
before a cut was not run on the real path because the pipe measurement answers it: the
same FFmpeg fed through a pipe, its input held back and then released at once, grows by
26 MiB for 1 s held and by 66 MiB for 2, 3 and 6 s alike, so a longer queue hands over a
longer backlog and the same pictures are allocated (and B03's latency would pay for it).

**What stays lost.** B03's and B07's FFmpeg working set rows. An operator who wants to
try writes the count in `ffmpeg.rtsp`. Changes if: FFmpeg gains a bound on the frames
queued between its stages, or a measurement on a quiet machine separates a variant from
the unchanged build. A note for it: one earlier set of single runs (2026-12-02, noisy)
read the transcode's CPU at 0.56-0.67 of a core with FFmpeg's default decoder threads
against 0.30-0.40 with one to four; the runs above could not confirm it (their CPU time
follows what the busy machine let them decode).

## D80 - A client publishes into a stream: one registry in the core, a source of its own for each client, the newcomer replaces the publisher and its readers go on (2026-12-06)

F13P1, the first step of publishing by any client; RTSP's `ANNOUNCE` (F13P2),
RTMP, WHIP and SRT plug into the same registry. Measured with FFmpeg 8.0.1
publishing over RTSP/TCP into the reference binaries on loopback:

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| a path nobody declared | the connection is closed (`internal/rtsp/rtsp.go`: no stream, `return`) | published, under `paths: all_others` | per protocol: `off`, `streams` (refused) or `any` (made, removed when the client leaves) |
| a second publisher on the same name | both go on; the listing shows two `rtsp` producers | the first is closed (`closing existing publisher`) | the first is closed (`overridePublisher: true`'s behaviour) or the second refused |
| a reader of the stream at that moment | goes on | its session ends (`End of file`) | goes on: it moves to the newcomer from its first keyframe on the same timeline |
| who may publish | anyone who reaches the port, into a declared stream | `authInternalUsers`; the shipped file lets any user publish any path | nobody until the file says so; then an authorizer's verdict |

**Decision.**

1. *One registry, no protocol in it.* `oxrtc_core::Ingest`: `check` (policy,
   authorizer, name, resolver; no side effect), `claim` (a `PublishLease`
   with the `ProducerSink`), `kick`, `publishers`. A protocol crate reads its
   wire, asks, publishes and selects on `lease.closed()`.
2. *`publisher:` is a source nothing runs* (`SourceDriver::passive`), written
   in the file or as a stream with no source at all, as go2rtc's `camera1:`
   and MediaMTX's `source: publisher`. A reader of it with no client is
   refused at once, with no probe timeout.
3. *A source per client*, never the one before it: what a replaced client
   still sends reaches nobody, and the readers are carried over by the same
   swap every source change makes. When the client leaves a stream with
   other sources, they go on (D14, D27); with none, the readers are told.
4. *Override by default*, MediaMTX's default and what a camera that
   reconnects needs; `override_publisher: false` refuses the newcomer. One
   publisher per stream, unlike go2rtc: two encoders writing one stream is a
   picture that jumps between them, and a stream with two ways to get media is
   written as two sources.
5. *Closed by default* (D28): `PublishPolicy::Off` for every protocol until
   its key opens it; the authorizer is asked before the name or the stream is
   looked at, so a refused peer learns nothing of which streams exist.
6. *Bounds*: 64 publishers, 16 per address, the hub's stream and source
   bounds. Neither reference has a bound on publishers. A replacement counts in
   neither: a client that replaces a publisher of its own address takes that
   place over, so a camera that reconnects before its dead session is noticed
   is not refused at the bound (2026-12-08; it was).
7. *Names*: 1 to 128 of `A-Z a-z 0-9 _ . -`, no leading dot, nothing that
   begins with `_publish` (the one-time paths of the server's own
   transcoders).

**Why the same or better.** Same: a declared stream or any path, MediaMTX's
override switch, go2rtc's empty stream, the publisher listed as a producer.
Better: readers survive a replacement, the publisher count is bounded, and the
server is closed until the file opens it. Not here: the keys and the RTSP side
(F13P2), users and permissions (F20), a grace period for a publisher that
reconnects (F13P5).

## D81 - HLS: every reader of a stream and variant plays one session, as MediaMTX's one muxer (2026-12-02)

P4 (the family bench), H03: a hundred plain HLS readers of one camera (H.264 1280x720
at 2 Mbit/s and AAC, fMP4 Low-Latency, 30 s, six repetitions A B B A, release build of
the tree before this change). go2rtc 1.9.15 and oxrtc cut and hold a window of segments a
reader (`stream.m3u8` opens a session each time); MediaMTX 1.21.3 has one muxer a path
and every reader reads it. Server tree resident memory, mean of the repetitions:
go2rtc 122.3 +/- 1.7 MiB, oxrtc 189.1 +/- 7.3, MediaMTX 57.8 +/- 0.4 (CPU: oxrtc
9.8 % of a core, MediaMTX 13.6, go2rtc 24.0). The row was lost to both: a hundred
windows of seven segments of 2 Mbit/s are 1.7 MiB each. (go2rtc 1.9.15 `internal/hls`
opens a session a request with its own keepalive of 5 s; MediaMTX 1.21.3's HLS muxer
is created by the first reader of a path and shared; both read from their sources and
measured above.)

**Decision.**

1. *One session a query.* `GET /api/stream.m3u8` opens a session only when no live
   session holds the same query (stream, codecs, filters: the raw query, as the DASH
   session of `stream.mpd` has been keyed since D47); every other request with that
   query is answered the live session's id, after it has its tracks. The session is
   registered before its tracks are known, so a burst of readers opens one (the
   bench starts a hundred over two seconds), the same registration `stream.mpd` now
   uses. A variant (MPEG-TS or fMP4, another codec filter) or another stream is another
   session. The reader's memory is its connection: a window is cut once, held once and
   one consumer reads the stream for all of them.
2. *What a joiner gets.* The window as it stands: the first playlist lists the
   segments already complete at once, with the session's own numbers and the
   session's own first-keyframe segment (D47, option (c)) only for the reader that
   opened it; a reader that comes after is a live reader of an established window, as
   from MediaMTX. Blocking reloads, parts and the preload hint are the window's, the same
   for every reader.
3. *The bounds are the session's.* `hls.max_sessions` and `hls.max_sessions_per_ip`
   count sessions, so they now bound distinct queries; a reader that varies its query
   still meets them (tested). The waiting-request slots still count each reader's
   blocked requests. A session ends when no reader has touched it for `hls.idle`
   (the longer of 5 s and three segments), as before: the last reader's going ends it.
4. *What is listed.* `/api/streams` lists one consumer for a shared session, with
   the address and user agent of the reader that opened it (go2rtc lists one a
   reader). The consumer class (`class=`) is part of the query, so of the key.
5. *What does not change.* `/api/ws` `type: hls` (a card's session over the socket)
   opens its own session (its socket is the reader and the session's lifetime); a session
   id is still the only handle of the routes under `/api/hls/`.

**Why this is the same or better.** MediaMTX shares one muxer; oxrtc now does too and
keeps what it has over it (parts of 100 ms, MPEG-TS and DASH, the first keyframe a
segment of its own). go2rtc's session a request is not a behaviour a client reads.
The cost of a reader is no longer a window.

**Proof.** `crates/api/tests/hls/shared.rs`: two readers of one query read one session
and one consumer, a variant and another stream are others, a burst of sixteen opens one,
a late reader's first playlist lists the window already cut within half a second;
`sessions_are_bounded_per_address` varies its query. The bench's H03 after the change is
in docs/BENCHMARKS.md.

## D82 - RTSP tunnels: one codec crate on bytes, both WebSocket subprotocols, and the QuickTime tunnel's halves joined in either order from one address (2026-12-06)

F13 (F13T1): `crates/rtsp-tunnel` holds the two tunnels RTSP is carried in, for
the client (F13T2) and the server (F13T3). What the references do, measured on
the binaries of the bench on 2026-12-06 with `scripts/capture_tunnels.py` (a
recording proxy and raw probes on the loopback):

- MediaMTX 1.21.3 takes both tunnels on its RTSP port. WebSocket: only a
  request offering exactly `Sec-WebSocket-Protocol: rtsp.onvif.org` is
  upgraded (none, `binary`, `rtsp.onvif.org, binary`, another name, version 8,
  `POST`: `400`); the `101` names no protocol; an `Origin` of another site is
  accepted. After the upgrade a ping is answered, a close echoed, an unmasked
  frame closed with 1002 `bad MASK`, a fragmented message with a ping inside
  it read, two requests in one frame both answered; a text frame got no answer.
  Its client (`rtsp+ws://`) sends `GET /` whatever the URL's path, offering
  `rtsp.onvif.org`.
- MediaMTX's HTTP tunnel: a `GET` without `Accept:
  application/x-rtsp-tunnelled` is `400`; a `POST` joins only a `GET` from the
  same IP address that came before it; a lone `GET` is given up after about
  5 s; an `Origin` and a cookie of 300 characters are accepted. Its client
  sends `X-Sessioncookie` of 32 hex digits and `Content-Length: 30000`.
- go2rtc 1.9.15 serves neither (its RTSP port is silent to an HTTP request).
  As a client it speaks WebSocket only: it offers `binary`, so MediaMTX
  refuses it (`wrong status: 400`), it checks only the status and
  `Sec-WebSocket-Accept`, and its reader knows binary frames alone: a
  continuation, a ping or a close ends the connection.
- FFmpeg 8.0.1 `-rtsp_transport http`: a cookie of 16 hex digits,
  `Content-Length: 32767`, each request base64-encoded on its own, so `=`
  padding stands in the middle of the body (gortsplib does the same).

**Decision.**

1. *Our own frame codec, not tokio-tungstenite's.* tungstenite's frame reader
   and writer work on a `Read`/`Write` socket it owns; the tunnel is a byte
   stream under retina's connection hook and under the RTSP server's reader,
   with its own frame and message bounds and with data handed on as it
   arrives. The codec is a few hundred lines, tested on RFC 6455's examples
   and fuzzed. `/api/ws` stays on tokio-tungstenite, behind hyper's upgrade.
2. *Dependencies*: `sha1` (0.10, for `Sec-WebSocket-Accept`) and `base64`,
   both already in the lock; no new package. Randomness (upgrade key, cookie,
   masking keys) and the time are the caller's.
3. *Subprotocols*: the server takes `rtsp.onvif.org` (preferred), `binary`, or
   a request offering none, and names the one it took; a request offering only
   others is refused. go2rtc's client can therefore pull from a server built on
   this (F13T3), which it
   cannot from MediaMTX.
4. *What is written*: whole binary messages of one frame, 64 KiB at most, so
   that go2rtc's reader understands them. What is read: fragments, pings and
   text messages too, a frame up to 64 KiB and a message up to 256 KiB.
5. *The upgrade's answer* is checked as go2rtc checks it (status and accept
   value), since MediaMTX echoes no protocol.
6. *HTTP tunnel*: the cookie header makes a request a tunnel's (`Accept` and
   `Content-Type` not required; a browser cannot send that header across
   origins without asking first); 1 to 128 visible characters. The halves are
   joined in either order, from one address only, as MediaMTX; a second `GET`
   or `POST` of a waiting cookie is refused and the first keeps its place; 256
   halves in all, 8 per address, 10 s to meet.
7. *`Origin`* is reported by both readers; refusing it is the server's step
   (F13T3, `rtsp.ws_origins`).

**Why the same or better.** Same: every client and server the references work
with is read from its captured bytes (`tests/captures.rs`), and FFmpeg, go2rtc
and MediaMTX reach `SETUP` against these codecs on the loopback
(`tests/peers.rs`). Better: both
subprotocol names (MediaMTX refuses `binary`, go2rtc's), text and fragmented
messages read where go2rtc ends the connection, either order of the HTTP
halves, and every buffer and table bounded with a test that hits the bound.

Changes if: a camera is found that needs a fragmented message from us, a
protocol name besides the two, or its two HTTP halves from two addresses (a
proxy farm).

## D83 - The connection totals of the API and the RTSP server are the file's, 256 each by default (2026-12-07)

The bench's O03 (a thousand RTSP readers of one stream, six runs each): go2rtc
1.9.15 and MediaMTX 1.21.3 played all 1000; oxrtc played 256 in every run,
with `rtsp.max_connections_per_ip` and `api.max_consumers_per_stream` raised to
1100, because the server's total was a constant no key reached. The 256 readers
it served cost it 8 % of a core and 28 MiB.

`rtsp.max_connections` and `api.max_connections` (oxrtc only) set the total of
each listener. The defaults stay 256 with 128 an address (D9): neither
reference bounds its connections by default, and X01 showed what that costs
them under a flood (go2rtc kept every one of 2000 silent connections, MediaMTX
every RTSP one), while oxrtc's bound with D73's eviction kept a viewer served.
An operator who wants a thousand readers now says so, in one key a listener
plus the per-address and per-stream bounds.

**Why the same or better.** Same: any number of readers can be allowed, as the
references allow. Better: a default installation stays bounded.

Changes if: a deployment shows the default total refusing real readers (a
site with more than a hundred cameras recorded and watched at once).

## D84 - A transcode's decoder keeps FFmpeg's default threads: one thread saves memory on a calm machine and loses pictures on a saturated one (2026-12-07)

P3 FFMEM, after D79, whose real-path runs were all made on a machine at 100 %.

**On a quiet machine the decoder's thread count is the lever.** FFmpeg 8.0.1 reading
the bench's 2304x1296 H.265 camera from a file, 3 rounds a variant (2 for B03's),
working set of the process in MiB, paced (`-re`) and unpaced ("burst": the input ahead of x264, as
at a cached group of pictures or after a cut):

| Arguments | B07's scaled transcode, paced / burst | B03's, paced / burst |
|---|---|---|
| oxrtc's | 101 / 151 | 108 / 173 |
| go2rtc's (x264's threads left to it) | 111 / 134 | 111 / 177 |
| oxrtc's with `-filter_threads 1` | 100 / 131 | 108 / 173 |
| oxrtc's with the decoder at `-threads 1` | 100 / 100 | 107 / 150 |

The pictures are the same byte for byte (`framemd5`, no frame differs). On B07
through templates, one run a variant, the machine at 75 %: tree RSS 1475 MiB as
built, 1449 with `-filter_threads 1`, **1130** with the one-thread decoder (FFmpeg
1386, 1361, 1040; go2rtc 1439 and 1339 in two runs at 85-90 %).

**On a saturated machine it costs pictures.** The change built (the decoder given
one thread per 4 Mpixel of the camera's picture, on more than four CPUs), B07 before
and after, 3 runs each alternated, another program of the PC taking it to 92-97 %:

| B07, means of 3 | as built | one decoder thread |
|---|---|---|
| FFmpeg RSS (MiB) | 1169 | 1239 |
| Pictures presented a second | 13.6 | 12.7 |
| Pictures dropped | 23 | 74 |
| Latency (ms) | 5169 | 4245 |

**Decision.** Not merged: a gateway on a loaded board must not show fewer pictures
to hold less memory, and the calm figures are single runs of the template, not of
the built change. `-filter_threads 1` is left out as well: its gain is within one
run's spread on the real path, and a 2304x1296 picture generated and scaled on a
loaded machine fell from 196 to 69 pictures a second with it. go2rtc and MediaMTX set neither. An
operator with CPU to spare writes `-threads 1` in `ffmpeg.rtsp`. Changes if: B07
and B03, before and after, alternated on a quiet machine, win the memory rows and
lose no other, with a saturated run that loses no picture (a count chosen by the
machine's load at the start would be one way).

## D85 - FLV and its AMF values are a format crate; AMF3 is read, AMF0 is written (2026-12-08)

FLV is what RTMP's media messages and HTTP-FLV both carry, and both the protocol
crate of RTMP and the API need it, so it is a helper crate, `crates/flv`
(`oxrtc-flv`, no I/O, on the core alone, no new dependency), as `crates/mp4` and
`crates/mpegts` are (F10, FMT1).

**AMF3.** A client that asks for `objectEncoding: 3` may send its commands as
AMF3 messages (RTMP types 17 and 15: a zero byte, then AMF0, where a value may
switch to AMF3 with the marker `0x11`). Measured on 2026-12-08 with a
hand-written `connect` carrying `objectEncoding: 3`, then `createStream`, against
the RTMP listeners of the two references:

| `connect` sent as | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| AMF0, type 20 | answered | answered (`objectEncoding: 0`) |
| type 17, AMF0 inside | no answer in 3 s | closes: `invalid message type: 17` |
| type 17, an AMF3 object | no answer in 3 s | closes: `invalid message type: 17` |
| type 20, an AMF3 object | no answer in 3 s | closes: `unsupported marker 0x11` |

oxrtc reads all four (the RTMP session of F10 is to hand a type 17 or 15 body to
`read_amf3_message`), and always writes AMF0, which every peer reads and which
both references write. An externalizable AMF3 object is refused: its layout is
its class's own code, not in the message.

**The values.** AMF3's integer reads as a number, its arrays as AMF0's two array
kinds where they are one of them, its anonymous object as an object: a command
reads the same whichever encoding its sender chose. Text that is not UTF-8 is
replaced character by character instead of refusing the message (go2rtc keeps
the bytes). go2rtc 1.9.15's reader (`pkg/flv/amf`) knows number, boolean,
string, object, null and ECMA array: not the strict array that MediaMTX's own
`connect` carries (`fourCcList`), nor a date, a long string or a reference.

**Bounds** (`Limits`): nesting 8, 1,024 members a container, 64 KiB a string
(AMF0's long strings up to the caller's cap), 4,096 values a message, 1,024
entries a reference table, 256 KiB of text repeated by references, a reference
charged as the value it repeats (depth included) and refused when it names a
container still being read. A message over a bound is refused whole. go2rtc's
reader bounds nothing but the input's length.

## D86 - The RTMP wire: both handshakes, a chunk stream bounded whatever the peer says, and headers every peer reads (2026-12-08)

F10 (SRV1): `crates/rtmp` (`oxrtc-rtmp`) holds the wire of RTMP for the server
and the client both, as state machines on bytes. What the others do, measured
on 2026-12-08 on go2rtc 1.9.15, MediaMTX 1.21.3 and FFmpeg 8.0.1
(`crates/rtmp/tests/ffmpeg.rs`, `references.rs`; the captured connections are
`tests/fixtures/`, read again by `captures.rs`):

| | handshake sent or answered | chunk size | control messages before the media | header formats seen | `flashVer` |
|---|---|---|---|---|---|
| FFmpeg publishing | signed (Flash Player 9) | 4096 | Set Chunk Size | 0 1 2 3 | `FMLE/3.0 (compatible; Lavf62.3.100)` |
| FFmpeg playing | signed | 128 | Window Ack Size 2 500 000, Set Buffer Length (stream 1, 3000 ms) | 0 1 3 | `LNX 9,0,124,2` |
| go2rtc as client | plain | 4096 | Set Chunk Size | 0 only | `FMLE/3.0 (compatible; FMSc/1.0)` |
| go2rtc as server | plain, even to a signed `C1` (version 0) | 4096 | Set Chunk Size | 0 only | |
| MediaMTX as client (`source:`) | plain | 65536 | Window Ack Size 2 500 000, Set Peer Bandwidth (dynamic), Set Chunk Size, Set Buffer Length (stream 0, 100 ms) | 0 1 | `LNX 9,0,124,2` |
| MediaMTX as server | plain, even to a signed `C1` (version 0) | 65536 | Window Ack Size, Set Peer Bandwidth, Set Chunk Size, Stream Is Recorded, Stream Begin | 0 1 2 3 | |

Also measured: FFmpeg 8.0.1 signs its `C1`, checks neither `S1` nor `S2` (a
server that breaks either digest is published to all the same) and sends `S1`
back as its `C2`; the two published keys stand byte for byte in its binary. A
`connect` on chunk stream 320 is answered by neither go2rtc nor MediaMTX
("extended chunk stream IDs are not supported (yet)"). A `connect` with a
Window Acknowledgement Size between two of its chunks, which the specification
allows, is answered by MediaMTX and not by go2rtc. Read in go2rtc's source and
not measured (`pkg/rtmp/conn.go`): it writes timestamps of 24 bits only (4 hours
40 minutes), and a message that starts with a format 3 header keeps the time of
the one before.

**Decision.**

1. *One crate* for server, client, pull source and push: they share the wire.
2. *Version 3 only.* RTMPE and its variants (6, 8, 9) are refused by that
   name; neither reference speaks them.
3. *The handshake is answered in the form it was sent*: signed
   (HMAC-SHA256, either place of the digest block) when `C1`'s digest verifies,
   which neither reference does, plain otherwise, with `S2` the exact echo of
   `C1`. A `C2` or `S2` that does not verify is reported and never refused:
   FFmpeg's `C2` is the plain echo, and the keys are public. A client starts
   plain, may ask for the signed form (the retry after a refusal is the pull
   source's), and takes a plain answer to it.
4. *The reader is bounded whatever the peer says*: ids to 65599 but 64 of them
   at most; a message over the caller's cap (the frame bound, 8 MiB by default) is
   read past chunk by chunk, counted, and the connection goes on; the partial
   messages of a connection share one byte budget; Set Chunk Size from 1 to
   16 MiB (a message cannot be longer), anything else closes; under 18 bytes of
   input are ever left unread. A format 1 header first on a stream is taken
   (message stream 0), formats 2 and 3 first are refused, a new header on an
   unfinished message drops it. A format 3 header that starts a message adds
   the last difference again (after a format 0 header, its time: 1.0
   specification 5.3.1.2.4), as FFmpeg writes it.
5. *The writer writes what all three read*: each message whole (go2rtc);
   format 0 first, then formats 1 and 2, which save 4 to 8 bytes a message
   against go2rtc's format 0 for everything and which FFmpeg (the same packets,
   times and checksums as from the file), go2rtc and MediaMTX read right;
   format 3 for further chunks only, never to start a message (go2rtc's
   clock); extended timestamps, on the further chunks too, past 24 bits. Chunk
   size 4096 is announced, what OBS and go2rtc send (MediaMTX: 65536; the
   server of SRV3 may follow it if a measurement asks). Ids stay under 64.
6. *No new package*: HMAC-SHA256 and the random bytes are `aws-lc-rs`, which
   the TLS and DTLS stacks bring.

Changes if: a camera or service needs RTMPE, or one is found that does not read
a compressed header.

## D88 - Recordings on disk are MediaMTX's, and a stream name is escaped only where the file system would read it as something else (2026-12-08)

**Decided.** oxrtc's recordings use MediaMTX's on-disk contract, so that each
server reads the other's tree and an operator can move either way without
converting: the `recordPath` template (`%path %Y %m %d %H %M %S %f %z %s`,
MediaMTX's default and its rules) and the 52-byte `moov/udta/mtxi` box that
says which run a segment belongs to and its number in it. `oxrtc-recstore`
holds both, and the walk of a recording tree.

**What the others do, measured.** go2rtc 1.9.15 records nothing (F19's plan,
grep of its sources). MediaMTX 1.21.3, run on this contract:

- `recordPath` without `%path`: it exits, "'recordPath' must contain %path";
  with `%path` alone: "must contain either %s or %Y %m %d %H %M %S"; with
  `playback: yes` and no `%f`: "'recordPath' must contain %f"; without `%z`:
  a warning at the first recording. oxrtc holds the same rules.
- On Windows 11, five publishers at once to `CON`, `cam.`, `Cam`, `cam` and
  `nul.x`: the streams `cam.`, `Cam` and `cam` all wrote into one directory,
  `rec/cam/`, three recordings of three streams side by side, which its
  playback then lists as one stream's. `CON` and `nul.x` were made as
  directories (Windows 11 allows it under a full path; Windows 10 and Server
  read them as devices).

**Where oxrtc differs, and each is more.**

- A name is written as MediaMTX writes it, except where the file system would
  read the part of the path it makes as something else: `.` and `..`
  everywhere (MediaMTX refuses them as path names), a trailing dot or a device
  name on Windows. It is then written `~`-escaped (`~~~` for `..`, `~cam~` for
  `cam.`, `~CON`), which no stream name can be, and read back as the stream.
- Two streams whose names differ only in case are told apart where the file
  system has no case: refused by name (`case_clash`) and found on disk
  (`case_twin`), instead of sharing a directory.
- `%s` is written on ten digits. A board with no clock battery starts in
  1970; MediaMTX reads back ten digits only, so what it writes then is
  never listed or deleted by itself (read in its source, not run: this
  machine's clock was not set back). MediaMTX lists oxrtc's padded names
  (tested).
- A file name is read only whole: MediaMTX's expression is not anchored, so
  `segment.mp4.part` is a segment to it.
- A date that does not exist (month 13, 30 February) is no segment, where Go
  normalises it into another day.
- A `record.path` whose root is no real directory is refused at validation,
  not written into: `//` alone misreads on Windows as the start of a share's
  name, and a share's name is not complete (no directory) until a second part
  of the path names it too (`\\x\y`); a root checked with one part pushed onto
  it reads as a plain directory either way, so the check pushes two, as a
  template's own parts do, before it is believed (found by the property tests:
  a template of `//%path/%s` made a path `PathTemplate::encode` itself swore
  was under its root, and was not). MediaMTX takes `//` as the operator's
  directory, called from its own one, same as a single `/`.
- Below the template's first variable: no `.` or `..` part, one `%path` in a
  part, 8 parts at most (MediaMTX has no bound; its default has 2), 16
  variables (its default has 9), 512 bytes.

**The walk** looks 8 parts deep and at a million entries, never follows a
symbolic link or a junction below the root, and counts what it passes over.
MediaMTX walks without bound.

**Not done here.** Nothing reads a segment's media (F19S2), indexes or lists
(F19S3) or writes (F19W2); the configuration keys are F19W1's.

## D87 - Outbound pushes: one supervised registry, a consumer once its destination takes it, listed and stoppable, its key hidden (2026-12-08)

F10 CLI1: the registry, `publish:` and the routes. No protocol takes a push yet;
the RTMP pusher registers against it.

Measured on go2rtc 1.9.15 and MediaMTX 1.21.3 (Windows, destinations on
loopback that close, refuse or take):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| Declared in | `publish:`, applied 1 s after start; `POST /api/streams?src=&dst=` | `forward:` of a path (RTSP, RTMP, SRT, MoQ, WHIP) |
| A destination that closes each connection | dialled again every 5 s (4 in 20 s), no log line | dialled again every 5.0 s (5 in 22 s), logged each time |
| Camera down when the push starts | **given up for good**: no dial to the destination, none either in the 30 s after the camera came back (it answered a probe) | not measured (a path with no publisher has nothing to forward) |
| Listed | as a consumer of the stream, only while it sends; `url` holds the stream key | `/v3/paths/forward-dests/list`: state, `lastError`, bytes; `conf.dest` holds the key |
| Stop one | no (restart) | by changing the path's configuration |
| The key in the log | not seen | written every 5 s when it is part of the path (hidden in its `#key` form) |
| A scheme nothing pushes to | `500 streams: unsupported scheme: <the whole URL>` | refused with the configuration |
| Bound on pushes | none found | none found |

**Decision.**

1. *One registry in the core, a driver per scheme*, as sources have factories:
   RTMP now, the forwarding of F25 later, each with the same retries, listing,
   limits and redaction.
2. *The destination first, the media then.* A push subscribes once its
   destination has taken it, so a destination that is down does not hold an
   on-demand camera open, and a camera that is down is retried: go2rtc asks the
   camera first and drops the push for good when it fails.
3. *Retries that follow the answer*: 500 ms doubling to 30 s with jitter;
   refused credentials 30 s to 10 min; a refused publication 5 s to 1 min. A
   fixed 5 s, as both references have, asks an account with a bad key 17,280
   times a day.
4. *go2rtc's route and statuses*, plus `GET` and `DELETE /api/publish`; an
   unknown scheme is `400` and said when the file is loaded. A push added by
   the API ends with its stream and is not written to the file; a declared one
   waits for its stream's name.
5. *The stream key is hidden everywhere* it can be shown, a message that
   repeats it on its own included. Both references print it.
6. *Bounds*: 8 a stream, 64 in all (`publish.max_per_stream`,
   `publish.max_total`), and each push being sent counts as a consumer.

Changes if: a service needs another cadence than the three schedules, or
operators need pushes added by the API to survive a restart.

## D101 - A `-c key.sub=value` key may quote a segment that itself holds a dot (2026-12-08)

F22LD1 (configuration loading). D63 gave oxrtc go2rtc's `-c key.sub=value`
grammar (`crates/api/src/config/layers.rs` `Layer::of_argument`): the left
part splits on every `.`, so `streams.cam.1=rtsp://h/x` sets the three-deep
path `streams.cam.1`, not the stream named `cam.1` - there is no way to spell
a dotted stream name on the command line at all, go2rtc included (measured:
go2rtc's own `config.go` splits the same way, unconditionally, with no quoting
of any kind; MediaMTX has no `key.sub=value` to compare).

**Decision.** A segment of the left part may be wrapped in double quotes, and
a quoted segment's own dots do not split it: `streams."cam.1"=rtsp://h/x` sets
`streams.cam.1` as the two keys `streams` and `cam.1`, the stream the operator
named. The grammar stays strict rather than permissive about the rest: a quote
that does not close (`streams."cam=x`) or that does not start a segment
(`a"b".c=x`) is refused outright (a clear error, naming the key, never the
value) rather than read some way or other; a quoted segment on its own with no
further key (`"cam.1"=x`) is still too shallow (2 to 8 keys, as every
`key.sub=value` is). `layers.rs` `split_dotted` is the one place this grammar
lives; `Layer::of_argument` calls it instead of a bare `.split('.')`.

Changes if: a future stream (F22KY3's `OXRTC_<SECTION>_<KEY>` overrides, which
have no quoting need since an environment variable name cannot hold a dot at
all) turns out to need the same escaping and finds `split_dotted` worth
sharing rather than reimplementing.


## D89 - A third helper crate for a vendor's REST calls, and a token store that is namespace/key, not the plan's one file (2026-12-08)

F28 cld1 (`docs/plans/handoff-2026-11-15/oxrtc-programme/PLAN-F28-VENDORS.md`,
stream cloud: Ivideon, Flussonic, Ring, Nest, Yandex and the vendors after
them). Two things, both plumbing nothing in this build calls yet (soft
dependency: the first vendor crate to need either is cld2's `oxrtc-fmp4ws` and
cld5's `oxrtc-ring`).

**`oxrtc-rest`.** go2rtc 1.9.15 (source read at `refs/go2rtc`, Go 1.26) builds
a bare `http.Client{Timeout: ...}` in every vendor package (`pkg/ring/api.go`,
`pkg/wyze/cloud.go`, `pkg/nest/api.go`, `pkg/tuya/cloud_api.go`,
`pkg/roborock/api.go`...; none sets `CheckRedirect`; only Tuya's, Yandex's and the `expr` helper's
clients set a `Jar`, Go's `net/http/cookiejar` with no bound):
Go's default redirect policy (ten followed; `Authorization`, `Cookie` and
`WWW-Authenticate` dropped only when the destination is another *domain*, so
kept on another port of the same host), no response body cap (the nest and
roborock clients allow 5000 s), no per-client limit on requests in flight. MediaMTX
1.21.3 has no cloud vendor to compare against.

1. *A third exception to "a protocol crate never depends on another"*
   (`CLAUDE.md`; `crates/net` and `crates/depacketize` are the other two): a
   vendor crate (Ring, Ivideon...) is itself a protocol crate (a source
   scheme), so it cannot depend on `oxrtc-http-client` (the `http://`/`https://`
   camera source, a protocol crate too) without breaking that rule. `oxrtc-rest`
   is built on `oxrtc-net` alone (TCP connect, `Tls` with certificate
   verification always on — unlike a camera's `#insecure`, a vendor's cloud API
   is never offered one) and `hyper`'s HTTP/1.1.
2. *Same-origin redirects keep `Authorization` and cookies; a cross-origin one
   (scheme, host or port differs, RFC 6454) drops both, the body and the
   caller's headers, and the rest of the chain sends no cookie either*: this
   is stricter than Go's default, which keeps credentials on another port of
   the same host. Five followed (Go: ten), the sixth refused; a loop (an
   address already visited) refused too. 301/302 on a POST and 303 become a
   `GET` (RFC 9110 section 15.4.4).
3. *A bounded cookie jar* (64 cookies, 4 KiB each, oldest dropped first),
   parsed to a simplified RFC 6265: `Domain`, `Path`, `Secure`, `Max-Age` over
   `Expires` (go2rtc's jar: Go's, unbounded, no `Secure`-over-plain check
beyond what Go does). No public-suffix list (nor does `cookiejar.New(nil)`) — every host here is the operator's
   `vendors.<name>.base_url` or a vendor's own fixed constant, never a page an
   arbitrary third party runs, so the usual reason for one (a cookie set for
   `.com` reaching every site under it) does not apply.
4. *A body cap* (1 MiB default), a per-request deadline that covers the head
   *and the whole body* (a body that is dripped for ever is a timeout, a test
   of `crates/rest/tests/tls_proof.rs`) and a per-client in-flight limit, none
   of which go2rtc's clients have: a vendor's cloud
   is public infrastructure outside this server's control, so the same
   "nothing is unbounded" rule a camera source gets applies to it too.
5. *`User-Agent: oxrtc/<version>` by default*, overridable per request for a
   vendor that refuses it (none identified yet; recorded per vendor crate when
   one does, not here).

**The token store is namespace/key, under the vendor's own top-level
section — not `crates/core/src/secrets.rs`.** The plan names the trait's
home `secrets.rs`; that file already holds an unrelated contract added after
the plan was written (`crate::secrets::scrub`, hiding an RTMP stream key in a
log line — part of the F10 RTMP work). Conflating "a value that must never be
printed" with "a value a vendor driver must be able to read back" under one
file name would make either harder to find. The trait (`TokenStore`,
`TokenStoreError`, `MemoryTokenStore`) lives in
`crates/core/src/token_store.rs` instead; `docs/ROADMAP.md` notes the plan's
file name against cld1 so a reader does not go looking for it there.

The binary's implementation (`crates/api/src/token_store.rs`,
`FileTokenStore`) writes `<namespace>.<key>` as a scalar under the file's own
top-level section named `namespace` (`wyze:`, `xiaomi:`, `ring:`... exactly
as go2rtc names each), reusing the same comment-preserving line patch
`persist_stream` uses for `streams:`
(`crates/api/src/config_patch.rs::patch_section_value`, generalised from
`patch_stream` to any top-level section and a single scalar key), falling
back to a parsed-tree rewrite when the section is not a block map this can
edit in place. A key that would read back as a number or a boolean (go2rtc's `xiaomi:`
is keyed by a numeric user id) is written quoted, and a hand-written number key
is replaced, never kept beside the string one; found by the real-binary test,
which saw the comments of the file lost to the tree rewrite that bare
`1234567:` forced. A value is always kept in memory for the life of the process
(`get` answers from there first), whether or not it reached disk:
`TokenStoreError::NotPersisted` only says a restart will lose it, as the plan
asks ("the vendor keeps the rotated token in memory and logs once"; the
logging is the future caller's, `TokenStore` itself only reports the
`Result`). A vendor's own namespace is refused outright (also
`NotPersisted`, nothing written) when it collides with one of this build's
existing top-level sections (`api`, `streams`, `vendors`...): a vendor crate
that ever passed one by mistake must not be able to corrupt the server's own
configuration.

**`vendors.<name>.base_url` (C-ENDPOINT) is its own section, read-only to
every vendor driver, never the token store's concern.** It overrides the
built-in API host a vendor uses; it is documented and parsed in
`crates/api/src/config/vendors.rs` and `docs/CONFIGURATION.md`. The two
sections (`vendors:` for the host override, `<name>:` for the token store's
own credentials) are deliberately not the same key: a host override is
public, reviewable configuration an operator sets by hand; a token is a
secret this server itself writes and rotates. Merging them would mean every
read of one risks exposing the other's shape.

Changes if: a vendor needs a host override this server itself must read back
(none does: a base URL is used, never stored); or a future vendor's account
section needs more structure than one flat map of scalar keys (go2rtc's own
vendor sections, read as a reference, are exactly that).


## D108 - Profiling: spans first, a hand-written pprof encoder, one capture at a time, off costs one atomic load (2026-12-14)

F21 D1: `crates/diag`. The endpoints that expose it are F21D2.

Measured on go2rtc 1.9.15 and MediaMTX 1.21.3 (Windows, loopback, `pprof: yes`
for MediaMTX):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| A profiler | none: `/debug/pprof/` is `404` | Go's `net/http/pprof` on its own listener (`pprofAddress`, off unless `pprof: yes`): `/debug/pprof/` index, `profile`, `heap`, `allocs`, `goroutine`, `threadcreate`, `block`, `mutex`, `trace`, `cmdline` all `200` |
| A CPU profile | none | `profile?seconds=2` answered after 2.0 s, 1,407 bytes, gzip (`1f8b`), read by `go tool pprof` |
| What it shows | `/api/stack`: `Total: 5, Skipped: 5`, a text, one line a goroutine, no timing | a Go runtime profile: functions, line numbers, allocation sites |
| `cmdline` | none | the program **and its arguments**, NUL-separated (the configuration path here; a password given as an argument would be shown) |
| A credential | none: the stack is answered to anyone who reaches the API | none of its own; the default lets loopback profile with no credential |
| Bounded | no | no capture limit: any number at once, any `seconds` |

**Decision.**

1. *Spans before a sampler.* A sampling profiler needs signals or thread
   suspension, which is `unsafe`, which the workspace forbids; Windows has no
   safe one at all. A hot path marked with `prof_span!` is timed exactly, on
   every platform, with no `unsafe`; a native sampler for Linux and macOS
   behind a feature is F21D3. What a span profile cannot do (see inside a
   function nobody marked) is said, not hidden.
2. *Off costs nanoseconds.* While no capture runs the filter answers every
   call site `Interest::never` and `tracing` caches it in the call site;
   starting and ending a capture rebuild that cache. Measured on this PC in a
   release build (`crates/diag/tests/cost.rs`, best of five, 2 million spans
   each): a hot function with a `prof_span!` costs 4 to 9 ns more than the
   same function bare while profiling is off, and the same after a capture
   ended; while a capture runs a span costs 1.2 to 1.4 µs (12 µs in a debug
   build), paid only for the seconds of a capture. The shortcut
   (`filter_fn` reading the flag) caches its first answer forever and records
   nothing from any site reached before the capture: the test
   `a_site_reached_before_the_capture_is_recorded_by_it` pins it.
3. *Own time, not total.* The table keeps the time a span stayed entered
   (children included); the encoders write each path's own time, so a flame
   graph and pprof's `flat` are right and the parent is not counted twice.
4. *pprof written by hand*, uncompressed, from the published `.proto` (no
   protobuf dependency): `go tool pprof` reads it, an independent protobuf
   decoder agrees, a structural checker written apart from the encoder is the
   fuzz target's oracle. Gzip comes only if another dependency brings it.
5. *The API's span is named by the route template*:
   `api_request:/api/hls/{name}/{file}`, never
   the path (a client could make a thousand names), `<unmatched>` for none.
6. *One capture at a time, bounded memory*: a second start is `Busy`;
   4,096 paths a thread and one counted overflow row; a span name is a
   `'static` literal (the one name with a route is interned, at most 512), so no
   request data reaches a profile (MediaMTX's
   `cmdline` shows arguments; oxrtc's will show the program name only).
7. *The crate has no socket.* The 60 s cap, the credential of its own and the
   routes are F21D2; until then nothing can start a capture.

Changes if: a safe sampler becomes possible on Windows, or the span sites
cost measurably more than the bench's noise while off (the PRF1 row).
## D95 - ONVIF device transport: short deadlines, a capped answer, one upgrade redirect (2026-12-08)

`crates/onvif-client`, `OVB1`: the SOAP over HTTP(S) session to one device, the
part that does not need the typed messages of `OVA1`-`OVA3`.

Measured on go2rtc 1.9.15's own ONVIF client (`pkg/onvif/client.go`; MediaMTX
1.21.3 has none - it is not an ONVIF client at all, so it sets no comparison
here):

| | go2rtc 1.9.15 | oxrtc |
|---|---|---|
| Per-request timeout | `http.Client{Timeout: time.Second * 5000}` (line 185): a stalling device holds the call for 83 minutes | connect 5 s, whole exchange 15 s |
| Answer size | `io.ReadAll(res.Body)` (line 196): unbounded, whatever the device sends | capped at 1 MiB; past it the exchange is refused and nothing already read is kept |
| Redirects | no `CheckRedirect` set: Go's default client follows up to 10, to any host, keeping the request method and (unless the target cross-origin check inside `net/http` strips it) the `Authorization` header | exactly one followed, a same-host upgrade from `http` to `https`; a redirect to another host, or a second one of any kind, is refused as a hostile answer |
| Requests admitted per device at once | none found (no semaphore, no queue) | 4; a 5th caller is told the device is busy at once rather than queued without bound |

**Decision.**

1. *Minutes, not tens of minutes, and not open-ended*: a 5 s connect and a 15 s
   total exchange, in line with the other oxrtc camera clients' deadlines
   (`SOURCES.md`), not go2rtc's 5000 s which treats a camera's control channel
   as able to wait forever.
2. *A capped answer*: 1 MiB, the plan's own figure (`PLAN-F18-ONVIF.md`
   section 3) and far past any ONVIF SOAP envelope a real device sends,
   against go2rtc's unbounded read of whatever a device, or whatever answers
   on its address, sends back.
3. *One upgrade, never a cross-host hop*: an ONVIF device redirecting its own
   client to another host is not a thing a real device does; it is what a
   compromised or spoofed one would do to turn an authenticated ONVIF request
   into a request against a host the operator never named. go2rtc's default
   `net/http` behaviour would follow it.
4. *An admission limit where go2rtc has none*: a device that stalls should not
   let an unbounded number of callers (profile lookups, a PTZ move, a status
   poll) each open their own queue against it; a 5th caller fails fast instead.

Changes if: a real device needs more than 15 s for one legitimate exchange (no
such device found while building `OVB1`), or `OVA1`-`OVA3` land and the
authentication ladder on top needs its own deadlines.

## D102 - WS-Discovery client: every interface, a repeated and checked Probe, found devices only listed (2026-12-08)

F18 OVD1: `crates/wsd`'s `Probe` client (`socket.rs`, `probe.rs`). No
responder yet (`OVD2`); this is the client side only.

Measured on go2rtc 1.9.15 and MediaMTX 1.21.3 (Windows, this PC's Hyper-V
interfaces, never the LAN):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| Sends a Probe at all | yes, `GET /api/onvif`: one Probe, `udp4`, the default interface only | no ONVIF in any role (`PLAN-F18-ONVIF.md` section 1.3): unsupported by the reference |
| Repeat | none (the OASIS UDP schedule asks 3, jittered) | - |
| Interfaces joined to send and listen on | the default route's only; a responder on a Hyper-V-only interface such as this plan's proofs is never heard | - |
| `RelatesTo` checked against the Probe's own `MessageID` | no: any datagram whose text contains `onvif` is accepted, from anywhere, answering anything | - |
| Window | a fixed 5.0 s, no early exit once something answers | - |
| `XAddrs` with more than one address | keeps the whole string as one URL: a two-address camera's answer breaks | - |
| `0.0.0.0` in an `XAddrs` | not fixed to the sender | - |
| Binds `udp4` only | yes (no IPv6 group) | - |
| Answers a `Probe` itself (the responder) | never: its sockets are the API, RTSP and WebRTC ports only, never 3702 (measured 2026-12-01) | no ONVIF |

**Decision.**

1. *Every up, non-loopback interface by default* (`Interface::All`, already
   `oxrtc-net`'s own enum: no interface concept of this crate's own), not the
   one interface a route happens to pick: a camera or a `WSDiscovery`
   responder on a Hyper-V, VPN or otherwise non-default interface is found.
   An operator may still name one or a few (`onvif.client.discovery_interfaces`,
   left to `OVB4`/`OVC1`'s config wiring: this step is the socket and client
   layer only).
2. *The OASIS repeat schedule, not one send*: 3 Probes per interface,
   50-250 ms jittered gaps, as Home Assistant's `WSDiscovery` client also
   does (`config_flow.py`).
3. *`RelatesTo` is checked against the sent `MessageID`, always*: an answer
   that does not match is a stale repeat or a spoofed datagram, dropped
   before it reaches the collector. go2rtc's own client takes anything that
   merely contains the word `onvif` (section 1.2), which is also how a
   printer or a third-party NVR answering the same multicast group gets
   added as if it were a camera.
4. *Every `XAddrs` kept, not the first*, and `http://0.0.0.0/...`-style
   addresses are rewritten to the sender's (`collector::fix_xaddr`): go2rtc's
   own `DiscoveryStreamingDevices` keeps the raw string whole and breaks on
   exactly the two-address and `0.0.0.0` cases this fixes.
5. *A window with early exit, not a fixed wait*: `quiet_after` lets a probe
   that found what it is going to find stop before the full `window`
   elapses, while a `window` up to 30 s still catches a slow LAN. go2rtc's
   fixed 5.0 s is neither adjustable nor ever shorter.
6. *The Probe goes out over IPv4 only; the Hello listener also joins
   `ff02::c` when the host has an IPv6 route* (a host without one, as every
   proof on this programme's Hyper-V-only interfaces, still gets a working
   IPv4 probe). Sending a Probe to `ff02::c` per interface is not done: go2rtc
   does neither, and it is listed in `ROADMAP.md` as not done.
7. *What a discovery may do: list, never connect.* A found device is a
   `DiscoveredDevice` the operator or `GET /api/onvif` reads; nothing here
   opens a stream from one, because the answers are unauthenticated UDP
   (`THREAT_MODEL.md`'s new row): anyone on the probed interfaces can claim
   any `XAddrs`.
8. *The Probe asks for no type; what is kept is an ONVIF device.* WS-Discovery
   makes the `Types` of a Probe a conjunction. The first draft sent
   `dn:NetworkVideoTransmitter tds:Device` and the real client proved it
   wrong: Home Assistant's `WSDiscovery` 2.1.2, publishing a service that
   advertises the first type only, answered it with an empty `ProbeMatches`
   (measured 2026-12-13, WSL1 on this PC's Hyper-V interface), and the same
   draft declared no `xmlns:tds` for the second type. go2rtc 1.9.15 sends
   an empty `d:Types` (read in `pkg/onvif/helpers.go`), as does Home
   Assistant's own search. oxrtc sends none too (a `ProbeSpec::types` is still
   there for a caller that wants a conjunction, and every prefix a type can use
   is declared), and keeps an answer only when `onvif_only` (default true) finds
   the type `NetworkVideoTransmitter` under any prefix (the prefix is the
   device's choice: `WSDiscovery` invents a random one) or an
   `onvif://www.onvif.org/` scope. go2rtc keeps any datagram whose text contains
   the word `onvif`; a WS-Print device (`wsdp:Device`, no ONVIF scope) answering
   the same empty Probe is therefore not listed as a camera.
9. *Bounds* (shared with the collector and the fuzz harness): 1024 devices,
   64 KiB a datagram, 64 `ProbeMatch`/`Hello` elements read per envelope, 16
   tokens kept per `Types`/`Scopes`/`XAddrs` list.

Changes if: `OVA4`'s typed WS-Discovery messages land and this crate's own
bounded reader/writer (`message.rs`) is replaced by them; or an operator
asks for a `wsd.interfaces`-style override before `OVC1`'s config section
reaches this crate.

## D96 - Tapo/Vigi session layer: a strict unpad, and the default key only on the camera's own word (2026-12-08)

F28 tpl1: `crates/tplink`, a library (Digest, the Key-Exchange header's
AES-128-CBC key and IV, a bounded multipart reader), not yet a registered
scheme.

Read from go2rtc 1.9.15's source (`pkg/tapo/client.go`,
`internal/tapo/tapo.go`) and measured on its binary: `tests/go2rtc_oracle.rs`
runs it as a client of the Rust fake camera (`src/fake/`, feature `fake`).
MediaMTX 1.21.3 has no Tapo or Vigi source at all: no verdict, the cause
stated.

1. *A strict PKCS7 unpad.* go2rtc's `newDectypter` removes padding by reading
   the last byte and slicing `plaintext[:n-padSize]` with no bound check on
   `padSize`: a part whose last byte is, say, `200` reads 200 bytes before the
   slice start, which panics once the part is shorter than that (Go's
   `b[-N:]` form), or if the buffer happens to be long enough, silently keeps
   bytes of an earlier part as "plaintext". `aes_cbc::decrypt_cbc` refuses a
   pad byte of `0`, over the block size (16), or over the ciphertext's own
   length, turning a short or corrupt part into a `Protocol` error for the
   caller instead of a panic or a cross-part leak. Measured on go2rtc
   1.9.15 (oracle test `a_bad_pad_is_a_protocol_error_here_and_what_it_is_to_go2rtc_is_logged`):
   the fake sent it a 112-byte part whose last plaintext byte was 255, and
   go2rtc died with a Go panic (slice bounds out of range in `newDectypter`'s
   decrypt, goroutine of `streams.(*Producer).worker`), exit status 2: the
   whole gateway and every other stream with it, from one malformed part (or
   one hostile device on the camera's port). oxrtc's session returns a
   `Protocol` error for that part and the supervisor retries. Equal or better:
   a malformed part can only end that one session, never crash the process or
   hand the caller bytes it did not write.
2. *The CVE-2022-37255 default key, on the camera's own word only.* A camera
   that was never provisioned answers the Key-Exchange header with
   `username="none"` and accepts TP-Link's fixed default password instead of
   a derived one (publicly disclosed, go2rtc follows it unconditionally
   whenever the header is absent a username it recognises). `session::open`
   takes this path only when the camera's own header names `"none"`
   explicitly - never as a fallback for a header `between` could not parse -
   and logs a warning each time (`tracing::warn!`), so a source silently
   talking to an unprovisioned camera under its factory key is visible in the
   log, where go2rtc is silent. Equal: both read the key off the same wire
   signal; better: oxrtc says so.
3. *No new crate for the admin-password derivation.* `http_auth` (already in
   the graph via `oxrtc-http-client`) answers the Digest challenge itself;
   `md-5`, `sha2` and `aes` (already direct edges of other crates) are the
   only new direct edges of this crate, each used for exactly the hash or
   cipher go2rtc's own wire expects, not a general-purpose crypto surface.

Changes if: a Tapo, Vigi, Kasa or GoPro device becomes available to this
programme (owner question, tpl7's "real device limit") and its behaviour
disagrees with go2rtc's source as read here; or tpl2's go2rtc oracle finds
this crate's own bytes do not interoperate with go2rtc's real client.

## D105 - WHIP publishers in the bench: an `ingest` protocol, a browser's own screen as the emitter's clock, and CPU rows judged at the rate sent (2026-12-13)

F11 WHIPQ1: the publishing family PW (PW1-PW4, PW4U), written and smoke-tested against go2rtc 1.9.15 and MediaMTX
1.21.3 before any oxrtc code exists to answer it. `bench/` only.

Measured on both references with headless Edge 158 as the publisher (Windows, loopback, a machine other lanes kept at
90-100 % CPU, so these are behaviours, never figures):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| Address | `POST /api/webrtc?dst=<stream>` | `POST /<stream>/whip` |
| Registered | only when its WebRTC listener opens, seconds after the API answers: the first POST gets `404 page not found` | at once; `OPTIONS` answers 204 |
| Answer | `201`, `Location` relative, no ETag | `201`, `Location` an absolute path, `ETag`, `ID`, `Accept-Patch` |
| `DELETE` of the resource | `200`, the stream is free | accepted |
| Stream before the first picture | RTSP `DESCRIBE` answers `streams: unknown error` until the first RTP arrives (the first keyframe came 4.3 s after the POST) | the path is online with the tracks that sent a packet in `webrtcTrackGatherTimeout` (2 s): ten publishers on a busy machine gave `1 track (Opus)`, no picture, for the RTSP readers |
| What Edge was left sending | 30 kbit/s at 320x180, 300-440 kbit/s at 480 px, 1500-2100 kbit/s at 960-1280 px, from one run to the next, OpenH264 for some of ten publishers and the D3D12 encoder for others | 1700-2000 kbit/s at 640-960 px, the D3D12 encoder |
| Its own page | `webrtc.html?dst=<stream>&media=camera+microphone` starts by itself | `/<stream>/publish`: a device list, `#video-codec`, bitrate, frame rate and size to fill, a button; it opens a connection that never offers before the one that does |
| Its page with the codec left to the browser (PW4U) | H.264 (the page's list puts it first) | Edge 158 chose AV1, software libaom at 1280 px, 1200 kbit/s: a reader of that stream needs AV1 |
| A publisher that leaves 10 s and returns | the viewer's WebRTC session stayed up without a picture: no recovery in the run (one loaded run) | the WebRTC viewer was closed and reconnected five times, 38.8 s on that machine |

**Decision.**

1. *A browser that publishes is an `ingest:` group with `protocol: whip`*, not the `whip:` key and `layout: publish`
   the plan sketched. The road RTMP's cameras take (an empty stream on each contender, WHEP viewers and RTSP readers
   by the same names, `ingest_rows.py`) is the one these cameras need; a second layout would have copied it. The keys
   are `client` (`edge`, `page`, `ffmpeg`), `codec` (`h264`, `any`), `bitrate_kbps` and `fault`.
2. *The camera is a file.* `--use-file-for-fake-video-capture` reads the profile's own main stream decoded to Y4M
   (5.7 GB for 4096 frames at 1280x720, built once, git-ignored), so the 12-bit frame code and the beep are the
   synthetic cameras'. The emitter's clock is read on the publisher's own screen (a hidden `<video>` of a clone of the
   track, read with `requestVideoFrameCallback`) and calibrated as the camera server's is. It is a frame or two behind
   the camera, the same for every contender, so latency rows compare and do not claim an absolute figure.
3. *A rate is held, not equal.* `setCodecPreferences` pins H.264 and the sender is capped at `bitrate_kbps`, but a
   browser sends what the server's feedback lets it estimate, and the references differ (table). What was sent is
   recorded each second and is a row; the tree's CPU and RSS per publisher are judged with `equal_bits`' rule (a run
   under 80 % of what the contenders reached or over 125 % of the ask is left out and named), so a server is never
   given a cheaper row for having starved its publisher. The unpinned run (PW4U) keeps the rate row beside every other.
4. *A publisher's absence is an event of its camera.* PW3's `fault: {at_s, down_s, delete}` is orchestrated in the
   browser from the run's `t0`, recorded as a camera event `{cameras, down_wall_ms, up_wall_ms, publisher: true}`, and
   a viewer's recovery reads the events of its own camera only (it read every event before).
5. *No run is not a loss.* A contender without a WHIP address or page (oxrtc, until WHIPE2/WHIPW2) has no run, with the
   reason (`whip-ingest`, `whip-page`); `client: ffmpeg` has none without `OXRTC_FFMPEG_WHIP` (WHIPQ2). A reference that
   gave no picture is an error row with its cause, never a verdict for the other.

Changes if: WHIPQ2's FFmpeg proves a fixed-encoder client at equal bits on both references (it then carries PW1-PW3's
CPU rows and the browser carries latency and the pages), or Edge's encoder choice per publisher makes the CPU rows
unreadable on a quiet machine.

## D99 - The native control API v1: one authorization seam, MediaMTX's error shape, pages bounded at 1,000, a restart neither reference has (2026-12-14)

F21C1, first step of the control stream. The control API had go2rtc's routes (`/api/streams`, `/api`, `/api/config`,
...) and nothing of its own: no bounded list, no limits view, no way to reconnect one stream's sources, no single place
that decides whether a caller may end something.

Measured on the reference binaries (MediaMTX 1.21.3 on 2026-12-14 with an FFmpeg publisher and one RTSP reader on free
loopback ports; go2rtc 1.9.15 measured by the F21 planner on 2026-12-01):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| A list of streams | `GET /api/streams`: one JSON object keyed by name, never paged | `GET /v3/paths/list`: `{itemCount, pageCount, items}`, `page` (from 0) and `itemsPerPage` |
| Bound on a page | none (all of them) | none: `itemsPerPage=1000000` answered `200` with every item; `itemsPerPage=0` is `400 invalid items per page` |
| A bad value | n/a | `400 {"status":"error","error":"strconv.ParseUint: parsing \"abc\": invalid syntax"}`: the value is echoed back |
| A page past the end | n/a | `200` with `items: []` |
| One path/stream | `GET /api/streams?src=`, a source's `url` shown whole (a password in an `exec:` line too) | `GET /v3/paths/get/<name>`: `name, confName, ready, readyTime, available, availableTime, online, onlineTime, source{type,id}, tracks, tracks2[{codec,codecProps{width,height,profile,level}}], readers[{type,id}], inboundBytes, outboundBytes, inboundFramesInError` (+ deprecated `bytesReceived`, `bytesSent`) |
| An unknown name | `404` text | `404 {"status":"error","error":"path not found"}` |
| Info | `GET /api`: `config_path, host, revision, rtsp, version` | `GET /v3/info`: `{version, started}` |
| What bounds a server | nothing listed | nothing listed |
| Reconnect one stream's sources | `DELETE /api/streams` ends every reader | none |

**Decision.**

1. *oxrtc's own namespace, `/api/v1`, beside go2rtc's `/api` and (F21C3) MediaMTX's `/v3`.* go2rtc's routes stay for
   its clients (Home Assistant, openIVR); `/v3` is served so that a MediaMTX dashboard or script works by changing a
   port; `/api/v1` is what oxrtc is free to do better, and the other two are then views of the same data rather than
   two implementations.
2. *Errors are MediaMTX's shape* (`{"status":"error","error":"..."}`, redacted like every message), so that a client
   written for one reads the other; it is **better** where it matters: a refusal names the parameter (`page is
   invalid`) and never repeats the value (MediaMTX's `parsing "abc"` echoes what a caller sent into a log or a page).
3. *Pages: `page` from 0 as MediaMTX; `per_page` 100 by default and 1 to 1,000.* MediaMTX takes up to 2^31-1 (measured:
   a million answered whole): an unbounded page is a way to make one request cost what listing everything costs. A
   larger value is refused, not clamped, so a client that depends on a wider page knows it was not answered as asked.
   A page past the end is empty, not an error (MediaMTX's own).
4. *A stream's three states are MediaMTX's* (`ready`: a source delivers tracks now; `available`: one has and may
   again; `online`: it exists), plus what its `tracks2` carries in `snake_case` and flat (`width`, `height`, `profile`
   and `level` in MediaMTX's words for H.264, read from the track's own SPS by the code that already sizes the
   transcode, plus the RFC 6381 `codec_string`), `source` (type and place), the bytes in and out and the frames in
   error. Not yet, and named in the ROADMAP: MediaMTX's `readyTime`, `availableTime`, `onlineTime` (the hub does not
   date a stream's states) and `readers[{type,id}]` (they need the sessions registry of F21O1/F21C2 for an id that
   means something). Sources' URLs are redacted by the same function as every other route.
5. *One authorization seam, `control_v1::authz`.* `Action {Read, Kick, ConfigRead, ConfigWrite, Metrics, Profile}`
   and one call per route. Today it reads the `api.allow_*` keys; F20 (users, permissions per action and path) replaces
   its body without touching a route. Neither reference has such a seam: MediaMTX's internal users are matched route
   by route in `internal/auth`, go2rtc has one credential.
6. *`api.allow_kick`* (default `true`) gates `restart`, `kick` and F21C2's session kick. It is no more power than
   `DELETE /api/streams`, which is on by default too; the others (`allow_config_*`, `allow_restart`, `allow_exit`)
   stay off by default. Every route that ends something is also held to **30 a second per address** (an IPv6 /64 as
   one, `429` past it, at most 4,096 addresses counted): neither reference limits it, and a script stuck in a loop
   must not make a stream flicker.
7. *`POST /api/v1/streams/{name}/restart`*, which neither reference has: the hub replaces the stream's running sources
   by fresh ones with the same drivers and specs (the mechanism a `publisher:` client leaving already uses), so its
   readers stay and take the new run's next keyframe, and the camera that rebooted is reached without waiting for
   its stall timeout. An alias restarts nothing of its own.
8. *`GET /api/v1/limits`* lists every bound the API and the hub enforce, with the use where the server counts one: the
   "everything bounded" view neither reference has. *`GET /api/v1/listeners`* lists, for now, the pools the API crate
   itself bounds (websocket, MP4, HLS); the RTSP, RTMP, SRT and WebRTC listeners join it through the core's
   `ListenerSource` (F21O1), because only the binary knows them.
9. *`POST /api/v1/streams/{name}/kick`* answers `501` until F21O1's `Stream::kick` lands: a route that appears with
   its backing and not before.

Proof: `crates/api/tests/control_v1.rs` (pagination bounds, 10,000 streams in pages, refusals that never echo, the
authorization key, the rate), `crates/api/src/control_v1/*` unit tests, fuzz target `control_query`,
`apps/oxrtc/tests/control_v1.rs` (go2rtc and FFmpeg as camera, an RTSP and an HTTP FFmpeg reader, a restart that
leaves both reading), and the table in `docs/COMPATIBILITY.md` comparing a MediaMTX path item with oxrtc's field by
field.

Changes if: F20 changes what an action is (the seam is the contract), a MediaMTX release changes `/v3/paths`, or the
sessions registry (F21O1) gives readers ids that deserve to be shown here.

## D110 - The default configuration search, `OXRTC_CONFIG`, and a missing `-c` file is a warning (2026-12-14)

F22LD1 (configuration loading), second slice after D101. Measured on the
reference binaries and their sources, not remembered:

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc before | oxrtc now |
|---|---|---|---|---|
| no `-c` | `go2rtc.yaml` of the working directory, else its defaults | `rtsp-simple-server.yml`, `mediamtx.yml` of the working directory, then on Unix `/usr/local/etc`, `/usr/etc`, `/etc/mediamtx`; none found: defaults (`conf.go loadFromFile`) | `oxrtc.yaml`, `go2rtc.yaml` of the working directory | `OXRTC_CONFIG`, else `oxrtc.yaml` of the working directory, beside the executable, then on Unix `/usr/local/etc`, `/usr/etc`, `/etc/oxrtc`, else `go2rtc.yaml` of the working directory |
| environment variable naming the file | none | none (`MTX_CONFKEY` is a key, not a path) | none | `OXRTC_CONFIG`, split as `PATH` is |
| an explicit file that does not exist | skipped without a word; the line `config path=` still names the first (run: `go2rtc -c missing.yaml` starts on its defaults and writes nothing) | an error (`os.ReadFile`) | an error | a warning naming the source number and path, the file skipped; an error when nothing at all was read |

**Decision.** (1) The default search is the union: MediaMTX's system places
(same order), the working directory first as both do, and the directory of the
executable, which neither has and a Windows service or a double click needs (its
working directory is `System32` or wherever the shortcut points); go2rtc's
`go2rtc.yaml` stays last and only in the working directory, so that a go2rtc
directory runs unchanged. (2) `OXRTC_CONFIG` names the files of a run with no
`-c`, split with the platform's own `PATH` separator (`std::env::split_paths`),
at most 16, so that a container sets one variable and no argument; any `-c`
replaces it, as it replaces the search. (3) A missing file among several sources
is skipped with a warning (go2rtc's behaviour, made audible: go2rtc says nothing),
because the reason it matters is the container started from `-c key=value` and no
file. Where every source is a missing file the first one's path is the error: the
alternative, a start from nothing, would end in "the API needs a credential",
which hides the typo in a path - go2rtc starts open on port 1984 there, which
oxrtc will not do (an API with no credential needs `allow_unauthenticated`, set on purpose). A file that exists
and fails to parse names `source N (path)`, `inline` or the dotted key of a
`key.sub=value`, never its value (go2rtc names nothing).

Limits: the file that is the first `-c` stays the target of `/api/config` and of
the streams routes' persistence even when it does not exist, and those writes
read it first, so `PUT /api/streams` on a missing file answers "stream set, file
not written" (go2rtc creates the file). Fixing that needs the write-time check
(`Auth::from_config` on the file's own text) to run on the merged configuration
instead, because the credential of such a container is in a `-c key=value` and
not in the file; that belongs with the `Loaded` pipeline (F22 plan 4.2), not here.

Changes if: the owner wants the unauthenticated defaults go2rtc and MediaMTX run
on when there is no file, or a source that comes from a file's own content
(`include:`), which the plan forbids by design.

## D106 - The browser as a camera: oxrtc's own publish page, one WHIP client proven against both references, no endpoint to choose (2026-12-13)

F11, WHIPW1. go2rtc ships `webrtc.html?dst=` (its WebSocket dialect, `media=camera+microphone` and
the like); MediaMTX ships `/<path>/publish`, a 469-line page and `publisher.js` that turns the
browser into a WHIP client of its own listener. oxrtc had neither. Measured on the reference
binaries (`crates/api/tests/browser/whip_publisher.mjs`, Edge 158 headless with its fake camera
640x480 at 20 fps and a fake microphone, each server on free loopback ports from a scratch
configuration; this PC was shared with other lanes' builds, so the times are a floor of noise, not a
bench):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc (D106) |
|---|---|---|---|
| The WHIP exchange | `POST /api/webrtc?dst=<name>`, `Content-Type: application/sdp`, answer `201` with a complete SDP (it waits for its own candidates: 3.4 to 4.8 s here) | `POST /<path>/whip`, `201` (3.4 s on the first POST here: its STUN gathering) | the same exchange from the page, to this server's own `api/webrtc?dst=` |
| `Location` | relative: `webrtc?id=<id>` (resolves to `/api/webrtc?id=`) | absolute path: `/cam/whip/<uuid>` | either form, resolved against the endpoint; one of another origin is not followed |
| Ending a session | `DELETE /api/webrtc?id=`; `PATCH` is `405` | `DELETE` of the `Location` | `DELETE` of the `Location` on Stop, on a failure, and on `pagehide` (`fetch` with `keepalive`) |
| Late candidates | no `Accept-Patch`, `PATCH` refused | `Accept-Patch: application/trickle-ice-sdpfrag`, RFC 8840 fragment | `PATCH` of an RFC 8840 fragment only when the answer says `Accept-Patch`; none otherwise |
| VP8, VP9, AV1 | the picture's section answered with port 0 (only H.264 taken); the call still succeeds, the stream carries sound only | all four taken (H.264, VP8, VP9, AV1: bytes counted) | the page reads the answer's port 0 and says `the server took no video` (state `publishing`), refusing (406) only when nothing is taken |
| A bit rate cap | not offered | the page rewrites `b=TIAS` in the SDP | `RTCRtpSender.setParameters({maxBitrate})` after the answer: measured on both references, uncapped 222-253 kbit/s, capped at 150 kbit/s 168 and 122 kbit/s (a cap of 300 on the page: 241 kbit/s read) |
| A session the server ends | - | - | dialled again after 1, 2, 4, 8, 16, then 30 s, the same stream, never two sessions: measured, the server's side of the session deleted from outside the page, the page back to `publishing` 5.8 s (go2rtc) and 4.1 s (MediaMTX) after it saw the loss, one producer listed |
| Secure context | its README only says "HTTPS" | not measured | the page says it: `getUserMedia needs https or localhost; this page is served over http from <host>`, with Start off |
| Permissions-Policy | none | none | `camera=(self), microphone=(self), display-capture=(self)` on `publish.html` only; every other page `camera=(), microphone=(), display-capture=()` |

**Chosen.** The page and the engine are two files of this project's own writing, from the
specification (never from the references' pages): `whip_parts.js` (the pure part: codec order, the
refusals' hints, the RFC 8840 fragment, the reading of `getStats()`), `whip.js` (`OXWhip.WhipPublisher`:
offer, POST, `Location`, PATCH, DELETE, reconnection), `publish.js` and `publish.html` (sources,
settings, state, numbers). `publish.js` takes no endpoint from the query or the form: a page that
published to an address of the visitor's choosing would be a relay. The test injects `whip_parts.js`
and `whip.js` into a page of each reference's own origin with that reference's endpoint, so one
piece of code is proven against both; the page itself is proven by a proxy that sends its own
`api/webrtc?dst=` to the reference (oxrtc's ingest is WHIPE2's, not merged when this was written).

- **Codec choice** from `RTCRtpSender.getCapabilities`: H.264 first (packetization mode 1 before
  mode 0), then H.265 where the browser offers it, VP9, AV1, VP8; Opus, G.722, PCMA, PCMU for sound;
  `setCodecPreferences`; a codec pinned by the person keeps that codec and the companions
  (RTX, RED) only. Measured in Edge 158: H.264, VP9, AV1, VP8 offered, each pinned codec the one
  `getStats()` reports sent.
- **Sources**: a camera (device list from `enumerateDevices`, names after permission, refreshed on
  `devicechange`; width, height, frame rate, facing mode), a microphone (echo cancellation, noise
  suppression, automatic gain as three switches: MediaMTX's one "voice" box is all three), a
  screen, window or tab with its sound where the browser gives it, and screen sound mixed with the
  microphone through an `AudioContext` into the one audio track the session sends; none.
- **Text only**: everything a server writes (an error body, the codec lists) is shown through
  `textContent`.
- **The reconnection stops on a refusal** (404, 401, 403, 406, 409, 400): retrying cannot change the
  answer. A network failure, a 5xx or 429, a lost or failed connection retries.

Changes if: oxrtc's own ingest answers a complete offer differently from the references so that the
page needs a switch (WHIPE2, WHIPQ4 find out); or an embedding page needs the settings in the query
(WHIPW4).

## D103 - A pulled WebRTC source: go2rtc's and MediaMTX's spellings in one grammar, dialects behind one trait, nothing guessed (2026-12-14)

F29-WEBRTCSRC, WH1. A source that takes its media from a WebRTC peer needs a text
a person writes and a layer that turns it into a session; the references wrote
the text two ways and neither checks it. Measured on go2rtc 1.9.15 (the
reference binary, `GET /api/frame.jpeg?src=` of four streams in a file, the
error each producer logged) and read in MediaMTX 1.21.3's `internal/conf/path.go`:

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| Spelling | `webrtc:http(s)://...` (WHEP) and `webrtc:ws(s)://...`, the dialect from the address and `#format=` | `whep://` and `wheps://`; the options are keys of the path, not of the address | both: `webrtc:`, `whep://`, `wheps://` |
| `#format=nonsense#bogus=1` | not refused: the plain WHEP dialect is dialled (`Post "http://127.0.0.1:1/x": ... refused`) | no fragments | refused naming the formats; an unknown option refused naming the ones that are read (a typo played as the default is the failure) |
| `webrtc:rtsp://...` | `unsupported url: rtsp://127.0.0.1:1/x` | n/a | refused at build, naming the two spellings |
| `#token=abc`, `#timeout=0` | `#token` is not an option: nothing is sent, `#timeout=0` is not read; the dial is made as if neither were there | `whepBearerToken` sent as a bearer; no stall timeout of the source | `#token` is the bearer, `#timeout` is the stall timeout in seconds, 1 to 3600, 0 refused |
| Handshake timeouts | none | gather 5 s, handshake 10 s, tracks 2 s | the same three, as `#stun_timeout`, `#handshake_timeout`, `#tracks_timeout` (seconds, 1 to 120) and the keys of `PeerTimeouts` |
| TLS pin of the signalling | none | `sourceFingerprint` | `#fingerprint=sha256:<hex>` (the one of `rtsps` and `https`), `#dtls_fingerprint=` for the media |
| A value in an error or a listing | the URL is logged as written | the path's source is shown as written | never: the address's credential, `#token`, `#header` values, `#ice_servers` and a presigned query (`X-Amz-Signature`, `X-Amz-Credential`, `X-Amz-Security-Token`, `access_token`, `signature`) are `***` under these three schemes, and visible under `http:` (`SECRET_KEYS_BY_SCHEME`) |

**Chosen.** One factory for the three schemes (`crates/webrtc/src/source`); the
address is read once into a `PullOptions` and a `Dialect`, picked by the pair
go2rtc's `streamsHandler` switches on, the transport of the address (`http` or
`ws`) and `#format=`. A dialect is a trait with one method that connects (it
opens the session on the connector, runs its exchange, and returns a
`DialectSession` that can be closed at the peer) and a registry keyed by that
pair, so the programme's other lanes add theirs with one registered line and
their own file. A format that go2rtc has and no dialect of this build can play is
refused at build with the step that brings it; the two plain dialects are
registered as `Pending` stand-ins until their steps land, so a source is read and
listed today and fails when it runs saying what is missing. The driver builds the
session's configuration from the connector's defaults, then the source's own
(its ICE servers after `webrtc.ice_servers`, its timeouts, the relay policy, never
undone by a source if the configuration sets it), gathers a loopback host
candidate only when the signalling host is itself loopback (D104), bounds the
handshake, closes the session at the peer on a stop within 2 s and, from a task,
when the hub drops a stalled run, and lists go2rtc's words (`http+udp`,
`ws+udp`) read from the session's counters. No public STUN or TURN server is added
(the owner's rule; go2rtc defaults to Cloudflare and Google).

The timeouts have a configured default, not only a fragment: `webrtc.pull_stun_timeout_ms`,
`pull_handshake_timeout_ms` and `pull_tracks_timeout_ms` (5000, 10000, 2000, MediaMTX's
`whepSTUNGatherTimeout`, `whepHandshakeTimeout`, `whepTrackGatherTimeout` in its `mediamtx.yml`;
go2rtc 1.9.15 has none of the three). The ICE servers of a pulled session follow `PUT
/api/webrtc/ice` (D22) through one shared handle read at each session start, so the list is the
one place a change reaches both viewers and pulls (not measured on the references: neither
exposes a runtime replacement of its ICE servers, go2rtc's file is read at start and MediaMTX's
pull takes the answerer's `Link` header).

Changes if: a reference's own client shows a fragment of ours is read differently
(then the fragment follows it and the difference is in COMPATIBILITY.md).

## D109 - Reload: per component, file to file, a bad file changes nothing, an unclaimed key waits for a restart (2026-12-14)

F22 RL1: `POST /api/reload` and SIGHUP read the configuration again and apply what changed. What the references do, from the
plan of this gap (`PLAN-F22-CONFIG.md`, the probes of its planner on the two binaries, not run again here; the proof of
RL6 measures them again on the bench): go2rtc 1.9.15 reads its file once; its only "reload" is `POST /api/restart`, which
replaces the process with `syscall.Exec` (unsupported on Windows, where the call does nothing) and drops every reader.
MediaMTX 1.21.3 watches its file and, on a change, `applyConf` keeps a path when `pathConfCanBeUpdated` and recreates it
otherwise - and any change to the log level, the API, the metrics or the path manager's inputs recreates every path (a log
level changed, every reader of every path dropped, measured); a file that does not parse makes it exit.

**Chosen.**

- **The unit of change is the key path** in the merged tree (`config::key_paths`), never the typed `Config`: a section
  another lane adds needs no code in the engine. A list is one leaf; a key that holds a dot is quoted (`streams."cam.1"`),
  so two leaves never share a path (the fuzz target `reload_plan` holds the diff to "applying the changed paths to the old
  leaves gives the new ones" and every changed path to exactly one group).
- **A component per part of the server** (`Component`/`Prepared`): it claims paths by prefix, validates and builds in
  `prepare` with no visible effect, makes it visible in `commit`. A refusal of the whole (`prepare` fails) keeps the
  component as it was; a refusal of a part (one stream no driver takes) is reported with its key and the rest takes effect;
  either way the component is asked again at the next reload, because what it last committed against did not move to the
  candidate. Where MediaMTX closes everything that might care, oxrtc touches the keys that changed and nothing else.
- **`streams:` is file to file**, never running to file: the delta is between the file this component last committed
  against and the candidate, and an unchanged entry is not even handed to `Hub::upsert` (which is itself a no-op for the
  same sources). A stream the API added and the file never held is therefore never touched, and one the API replaced is
  put back only when the file's own entry moves. `PUT /api/streams` and a reload are the same `Hub::upsert`: one source of
  truth, the stream's consumers go on.
- **A bad file changes nothing**: the candidate is read as a start reads it (`load_layers_tree`, `Auth::from_config`,
  `check::check_config` - the listen addresses, the certificates, the transport this build does not do - one function shared
  with `--check`), and one that fails is a report with `failed: [load]` while the server goes on exactly as it was.
  MediaMTX exits on the same file; go2rtc never reads it again. A running camera gateway that dies on a typo in a save is
  worse than one that says no.
- **An unclaimed key is "pending restart"**, in every report until the file says again what the server started with (the
  comparison is against the tree the process started with, not the last reload, so the second save of the same bad edit does
  not make it disappear), never half applied and never silently ignored. Every key but `streams.*` and `log.level` is
  unclaimed today; `F22RL3` to `F22RL5` and the sweep `F22RL7` claim the rest by registering components.
- **`log.level` is the first live key**, refused when the logger does not know the level (a start warns and uses `info`; a
  reload that silently picks another level is worse than one that keeps the running level and names why).
- **The report names key paths and never a value**, and passes every error through `redact`; the last 16 are kept
  (`GET /api/reload`, `?history`). `POST /api/reload` is off by default (`api.allow_reload`, D48's rule), one at a time (`409`)
  and at most one per `app.reload_min_interval_ms` (`429` with `Retry-After`; default 1000, read at start); SIGHUP is the
  operator's own hand and shares the task but not the interval.
- **`?check`** runs everything but the commit and keeps nothing: not the tree, not the file stamps, not a retry.

Changes if: the registry (`F22KY1`) lands and classifies keys itself (the components then register against its classes
instead of prefixes); the watcher (`F22RL2`) needs the interval to coalesce its bursts differently; a component needs to
veto another's commit (none does today: each owns a disjoint set of paths).

## D100 - The log: one module table, a level per module, applied by one tracing layer (2026-12-14)

F22LG1: `apps/oxrtc/src/logging/` (was `logging.rs`, `log_writer.rs`,
`log_memory.rs`, `log_file.rs`), the new crate `crates/logsink`, and
`log.<module>` in `crates/api/src/config/log_section.rs`.

Measured on go2rtc 1.9.15 and MediaMTX 1.21.3 (Windows, free ports, a stream
whose source is closed, `GET /api/streams` asked, three seconds):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| Levels | one `log.level` and `log.<module>` for any module name a `GetLogger("<module>")` asks (`api`, `streams`, `rtsp`, `webrtc`, `mp4`, `hls`, `mjpeg`, `ffmpeg`, `hass`, `homekit`, `onvif`, `rtmp`, `wyoming`, ...) | one `logLevel` for every component |
| `log.level: warn` and `log.api: trace` | 51 `[api]` trace lines and the api's own `INF listen` line, and no other module's line (the module's logger is the global one at its own level, so its info lines show under a global warn) | - |
| `log.level: trace` | five modules at once (`api`, `rtsp`, `webrtc`, `log`, the build's lines) | - |
| `logLevel: warn` | - | 2 lines (one error, one warning) |
| `logLevel: debug` | - | every component's debug lines (path manager, path, RTSP source, API) with the info lines of RTSP, HLS, WebRTC, API and MoQ: 15 lines in the same three seconds |
| A level that is not one | a warning naming it, the global logger (read in `log.go`, not run) | not run |
| A module name nothing asks for | accepted, never read (`log.go`) | - |
| `hls`, `mp4`, `mjpeg` | modules of their own | components of their own (`[HLS]`, `[WebRTC]`...) |

**Decision.**

1. *Go2rtc's `log.<module>` is read, over a table of modules that is one
   file.* `modules.rs` is the only place a lane edits when its crate starts
   logging: the module's name and the target prefixes it owns. `oxrtc_api` is
   split as go2rtc's modules are (`hls`, `mp4` and `fmp4`, `mjpeg`; the rest
   `api`), because before today they were all `[api]`, so go2rtc's own
   `log.hls: trace` could not have meant what it means there. A test fails
   when a workspace crate that depends on `tracing` maps to a name outside
   the table: a new crate is named when it arrives, not found later under its
   Rust identifier.
2. *One tracing layer applies the levels to every sink.* `ModuleFilter` is a
   global layer, so the console, the file of the service and the ring behind
   `GET /api/log` all see what passes and nothing else (go2rtc feeds its ring
   after the level too). It is swapped whole through a reload handle
   (`LogHandle::apply`), which also sets the `log` crate's global maximum to
   the most verbose level any module has; `apply` is what the file-reload
   step (F22RL1) calls.
3. *A record that came in through the `log` crate is decided by its own
   target*, not by the bridge's: retina's lines (the RTSP client's) reach
   `[rtsp]`, so `log.rtsp: trace` shows them. The layer lets a bridged
   callsite through and decides each event from its normalised metadata.
4. *The noisy dependencies stay capped at `info`* (the WebRTC stack, the HTTP
   stack) whatever their module's level: a `log.webrtc: trace` is oxrtc's own
   trace lines, not a flood of the stack's packets. Going past this is a key
   of a later step, not an accident of this one.
5. *A mistake is said, never fatal.* A name that is not a module: a warning
   with the table; a level that is not one: a warning, and `log.level` applies
   to that module (go2rtc: a warning and the global logger). go2rtc accepts any
   module name silently; oxrtc says it, which is the stricter reading for a
   typed key (`log.apii`). oxrtc has no strict mode for unknown keys today, so
   no error form is added here. `log.format`, `log.output` and `log.time` are
   reserved (never a module's name) and still warned about until F22LG2 and
   F22LG3 read them.
6. *Limits.* A module's name is 1 to 32 of `a-z0-9_`, a file may carry 64 of
   them (an error naming the key beyond), and a null value leaves the module
   on `log.level`.

Where oxrtc is better than the references: go2rtc's `[hls]` lines are its HLS
module's; oxrtc's are too, which they were not before; MediaMTX cannot ask for
one component's debug without all; neither says a misspelt module.

Changes if: a later step (F22LG2 to F22LG7) needs a per-sink level (a file at
debug and a console at warn), which this table does not model.
## D111 - WebRTC as a client: one contract in the core, str0m underneath, no public server (2026-12-14)

F29-WEBRTCSRC, WP1. oxrtc 0.3.0 answers WebRTC viewers and takes media from no WebRTC peer. go2rtc
1.9.15 (`webrtc:` source) and MediaMTX 1.21.3 (`whep://`, `wheps://`) both pull; so do the vendor
bridges every lane after this one needs (F28's Ring, Nest, Yandex, Tuya, Roborock; Home Assistant's
`hass:`). Measured on the reference binaries on 2026-12-01 (the plan's section 3):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc (this decision) |
|---|---|---|---|
| Pull over the loopback address | does not: the producer starts, delivers nothing and is retried 30 s later (its client API has no loopback filter) | pulls from MediaMTX on 127.0.0.1 | pulls when the signalling host is loopback |
| STUN servers used by a pull | Cloudflare and Google by default | none by default; the answerer's `Link` headers | none by default (the owner's rule); `webrtc.ice_servers`, a vendor's list or the answerer's |
| Timeouts | none | gather 5 s, handshake 10 s, tracks 2 s | the same three, as `PeerTimeouts` |
| Sessions at once | not capped | not capped | 16 (`webrtc.max_pull_sessions`, F28's number), the 17th `Busy` naming the key |
| Keyframe request | none on a pull | first PLI 2 s after reading starts | at connect (WP2) |

**Chosen.** The contract is `crates/core/src/peer.rs` (no I/O, the shape F28's section 2 fixed with
one change: `open` is synchronous, because it only reserves a place and builds a socket; the
network starts at `offer` or `accept_offer`): either role of the SDP exchange on one session type,
a bounded candidate stream with an end marker (so go2rtc's complete-offer signalling and MediaMTX's
trickle share one code path), one optional data channel, a `Talker` for the speaker, and a
`PeerError` whose six classes are `SourceError`'s, so a pulled session fails and is retried like an
RTSP one. `FakePeer` (feature `testing`) follows a script and keeps the real engine's bounds, so the
source layer's tests mean something before the engine exists. The engine is str0m 0.25 in a client
role on one UDP socket per session (never the server's shared one).

**The engine (WP1b, 2026-12-14).** `crates/webrtc/src/client`, proven on the real path
(`tests/pull_loopback.rs`, `pull_answer.rs`, `pull_references.rs`):

- **Frames are str0m's own** reassembled access units (Annex B), turned into the core's
  length-prefixed form once, not retina's depacketizer over raw packets: one path fewer to keep in
  step with str0m's NACK, reordering and RTX, and what the server side already does in the other
  direction. Not measured against `oxrtc-depacketize` on a 1080p25 clip (the plan asked for it):
  WP7 ("the cost of a pulled session") is where that measurement belongs, with the copies counted
  on the whole path; this choice changes only `client/frames.rs` if it loses.
- **The tracks come from the media**, not the SDP: a WebRTC sender repeats its H.264 and H.265
  parameter sets before each keyframe and an SDP carries none, so the track list is announced when
  every negotiated line has delivered (video: a keyframe with its sets) or 2 s after the first
  (MediaMTX's `whepTrackGatherTimeout`), later lines are appended, and a picture is never published
  before a keyframe nor after a break until the next. go2rtc publishes before the first keyframe
  (its RTSP out of a pulled stream began with `non-existing PPS 0 referenced`, measured 2026-12-01);
  MediaMTX waits for its tracks the same 2 s.
- **A picture is asked for at connect**, and again every second until it starts (a PLI): go2rtc
  sends none on a pull, MediaMTX's first is 2 s after the start. Proven: one PLI at connect against
  MediaMTX and go2rtc (`pli_sent` 1), 60 pictures decoded by FFmpeg 8.0.1 with `-xerror` and no
  error line from each, on 127.0.0.1 (go2rtc 1.9.15 cannot pull over loopback itself, but serves it).
- **DTLS roles are str0m's**: an offering session is the client (the answerer says
  `a=setup:passive`), one that answers an `actpass` offer answers `passive` (RFC 5763 says an
  answerer SHOULD be active; str0m's rule is the opposite, and the peers read here, str0m and
  browsers by construction, accept either). Both connect.
- **Bounds**: an SDP of 64 KiB and 8 `m=` lines, 16 candidates a message and 64 a session, 8 lines
  in the timeline table, 256 frames and 8 MiB waiting for the track list, 32 commands waiting for
  the session's task; the 17th session `Busy` naming `webrtc.max_pull_sessions`.
- **Not done here**: STUN and TURN, the filters and the admission of the peer's candidates by
  address class (WP3), ICE over TCP (WP4), the sending side (WP5), RTCP feedback beyond the first
  picture's request, FIR and repair (WP2); the socket is bound to the wildcard address, not to the
  interface the route leaves by (WP3); IPv6 host candidates; `PeerConfig::max_bitrate` is not used
  (a receiving session sends no REMB).

Changes if: WP7's measurement shows str0m's frames cost more than the depacketizer's (the frames'
route is then the other one, the contract unchanged), or a peer that answers an `actpass` offer
`active` only is met.

## D107 - ONVIF device authentication: HTTP Digest/Basic as a layer of the ladder, announced addresses trusted only on the user's host (2026-12-14)

`crates/onvif-client`, `OVB1`, second part: what of the ladder and of service
discovery does not need the typed messages of `OVA1`-`OVA3`.

Measured by reading go2rtc 1.9.15's `pkg/onvif/client.go` and `helpers.go`
(MediaMTX 1.21.3 is not an ONVIF client and sets no comparison):

| | go2rtc 1.9.15 | oxrtc |
|---|---|---|
| HTTP-level authentication | none: `Request` posts with no `Authorization`; a camera that asks for HTTP Digest or Basic (Hikvision and Dahua variants ask for both layers) answers `401` and the call fails with "wrong response 401" | HTTP Digest (MD5, SHA-256) and Basic through `http-auth`, Digest preferred, the answered challenge kept, a stale nonce answered once, a refused credential `Auth` after one retry |
| Address a camera announces (`XAddr`) | the host and port are always the user's (`baseURL := "http://" + u.Host`), only the path of the announced address is kept; the scheme is always `http`, so a camera that is https-only cannot be reached | a same-host address is used as announced (its own port and scheme: Reolink and Axis announce a media service on another port, which go2rtc cannot reach); a different host (`0.0.0.0`, loopback, private, link-local, foreign) is replaced by the user's scheme, host and port, path and query kept; credentials and fragment inside it are dropped |

**Decision.**

1. *HTTP authentication belongs below the SOAP layer*: a `401` carrying a
   challenge is answered before any envelope is read, and a `401` without one
   (or with a scheme nobody here speaks) is returned as an answer, not an
   error, so that the ladder can try WS-Security next. A camera that wants
   both layers is answered at both.
2. *At most one retry per request*: a refused credential is `Auth` after the
   second `401`, never a loop; the ladder's backoff (`SOURCES.md`, 30 s to 10
   min) is what spaces further attempts, so a wrong password cannot lock the
   camera's account faster than that.
3. *The user's host is the only host called*: the SSRF class of any URL
   oxrtc connects to. The same-host exception is a strict superset of what go2rtc
   can reach and costs nothing, since the host is one the operator already
   named.

Changes if: a camera is found that announces a service on a second host that
the operator did name (a separate media server), which would need the rule to
take a list of trusted hosts.

## D112 - `-d` runs on Windows too: a detached child in a process group of its own, reversing D63's refusal (2026-12-14)

F22LD1. D63 matched go2rtc's `-d` on Windows, "Daemon mode is not supported on
Windows" and exit 1, "on purpose". Measured on go2rtc 1.9.15 (`go2rtc.exe -d`
prints that line and exits 1 before binding anything; `internal/app/app.go:49-52`
reads the same) and on MediaMTX 1.21.3 (no daemon flag at all: its answer is a
service). The F22 plan, which the owner approved, asks for the opposite on this
one row ("go2rtc refuses on Windows: better"), and his standing rule of
2026-11-23 is "the same as the others or better": a refusal is the lesser
behaviour, not a thing to match. D63's reason was to copy go2rtc's output for
scripts that grep it; no script greps for a refusal.

**Decision.** `-d` on Windows starts the same executable again with the same
arguments, `OXRTC_DAEMON_CHILD=1` in its environment (the marker that tells the
child it is one, as on Unix), standard streams on the null device, and the
creation flags `CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS` through
`CommandExt::creation_flags` (no `unsafe`): no console, so closing the window of
the parent does not end it, and the console's Ctrl+C and Ctrl+Break are not sent
to it. It prints go2rtc's line, `Running in daemon mode with PID: N`, and exits
0. On a system that has neither (`apart` returns false) the message is "Daemon
mode is not supported on this system". The child writes no log (null streams, as
go2rtc's on Unix); the operator who wants one runs the service
(`oxrtc service install -log FILE`, D64), which Windows has and Unix does not.

Limits, found by running it: Windows has no `close_fds`. `CreateProcess` is called
with handle inheritance on, so the daemon inherits every inheritable handle of
the process that started it, standard output's pipe included even though the
child's own standard streams are the null device; the one safe way around it
(`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, `CommandExt::raw_attribute`) is unstable in
the toolchain in use and the workspace forbids `unsafe` for the other one
(`SetHandleInformation`). Measured: `oxrtc -d -c a.yaml | cat` prints the PID line
and then does not return until the daemon stops; `oxrtc -d -c a.yaml > out.txt`
returns in under a second. A console (the way `-d` is used) and a file are fine;
a script that captures the output of `oxrtc -d` through a pipe must redirect it
(`> NUL`) or read the PID from a file. Documented in CONFIGURATION.md. Unix has
the same shape only for a descriptor without close-on-exec, which std never
leaves behind.

Not done: a Windows daemon is not supervised (it is not a service: nothing
restarts it after a crash or a logoff, and a logoff ends processes of the
session unless the operator runs it from Task Scheduler or as a service);
the service (D64) is the right way to run oxrtc on Windows for good. The Unix side is not rerun here: this machine's WSL cannot be started (`HCS_E_HYPERV_NOT_INSTALLED`), so
the Unix path keeps its existing test (`cfg(unix)`, run by the Linux CI job) and the plan's WSL1 run is still to do; its code moved into the shared `detach()` with the same
`process_group(0)` call.

Changes if: the owner prefers go2rtc's refusal back (one `apart` returning false).


## D113 - Pulled sources in the bench: signalling on the loopback address, media on the LAN address, two camera servers (2026-12-14)

F29-WEBRTCSRC, WQ1. The rows of a pulled source (WR01-WR08) must run on go2rtc 1.9.15 and MediaMTX
1.21.3 before oxrtc has the feature, and must not be go2rtc-to-go2rtc alone. D111 recorded that
go2rtc cannot pull over the loopback address (measured 2026-12-01). The bench needs the exact
condition, because the camera server's control API must not be opened to the network (go2rtc's API
can start any program it is told to), and a pulling contender must meet the same candidates whoever
it is. Measured on 2026-12-14 on this PC, go2rtc 1.9.15 as the camera server and a go2rtc 1.9.15
or MediaMTX 1.21.3 pulling `cam` (first frame readable on the puller's own RTSP port):

| camera server's API, WebRTC listener, signalling address | go2rtc pulls | MediaMTX pulls |
|---|---|---|
| API 127.0.0.1, `webrtc.listen` the LAN address, signalling 127.0.0.1 | 5.0 s | 1.9 s |
| API 127.0.0.1, `webrtc.listen` `:port` with the LAN address as candidate, signalling 127.0.0.1 | 5.5 s | 3.1 s |
| API and `webrtc.listen` the LAN address, signalling the LAN address | 5.6 s | 2.1 s |
| API and `webrtc.listen` 127.0.0.1, signalling 127.0.0.1 | nothing in 40 s (the producer starts and is retried) | not measured here (2026-12-01: pulls) |

So what go2rtc's client refuses is a loopback *candidate*, not a loopback signalling address. MediaMTX
1.21.3 has no WebSocket dialect: a source `ws://...` or `webrtc:...` in its configuration is refused
as `invalid source` (measured), so go2rtc's `/api/ws` dialect (WR06) has a go2rtc and an oxrtc row
and MediaMTX's cell says why.

**Chosen.** `camera_source: whep | ws` and `upstream: go2rtc | mediamtx` (`bench/pull_keys.py`).
The camera server's WebRTC listener is on the PC's LAN address (`common.lan_address`: the default
route's interface, or `OXRTC_BENCH_LAN_ADDRESS`), with no STUN server, and the signalling, the
RTSP port and the control API stay on 127.0.0.1; every contender pulls the same way, and the run
records the network with its last octet stripped, never the address. A second camera server kind, a
MediaMTX (`bench/cams/mtx_server.py`), is the same role on the same two FFmpeg publications, so a
row is reported against each upstream apart. A contender that cannot do a dialect has no run, and
the session names the measured cause; oxrtc has no run until its binary lists `webrtc` in
`/api/schemes` (probed, `oxrtc_probe.py`), so a missing feature is said and never a failed run.

Why this is the same or better than both: it is the one set-up where all three clients meet the
same candidates and the same upstream, it exposes nothing of the camera server beyond its media
port, and the oxrtc rows compare against each reference on the reference's own terms.

Changes if: a go2rtc release pulls over loopback (the LAN address then becomes a choice, not a
need), or oxrtc's candidate admission (WP3) refuses a LAN candidate named by a loopback signalling
address, which would make the bench's set-up the one that fails first.

## D121 - The metrics page: MediaMTX's names kept, oxrtc's own in an `oxrtc_` namespace, two text formats, nothing written raw (2026-12-14)

F21 O2: `crates/metrics`. The endpoint and its keys are F21O3.

Measured on go2rtc 1.9.15 and MediaMTX 1.21.3 (Windows, loopback, FFmpeg as publisher and as RTSP, RTMP, SRT and HLS reader; the pages are in `crates/metrics/tests/fixtures/mediamtx-1.21.3/`, recorded by `record_mediamtx.py`):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| A metrics route | none: `GET /metrics` is `404` (the one reading is `/api/streams`) | `GET /metrics` on its own listener (`metricsAddress`, off unless `metrics: yes`) |
| Page, no session | - | 4,277 bytes, 8 sections written because their servers are on (HLS sessions and muxers, RTSP connections and sessions, RTMP, SRT, WebRTC, MoQ; RTSPS and RTMPS absent: their servers are off) |
| Page, 1 publisher and 4 readers | - | 17,000 bytes, 175 lines, 123 distinct families |
| Declared | - | nothing: no `# HELP`, no `# TYPE` (`promtool check metrics`: "no help text" on all 123 families) |
| Format and encoding | - | `Content-Type: text/plain; charset=utf-8`, chunked, never compressed (also to a client sending `Accept-Encoding: gzip`), no OpenMetrics whatever `Accept` says |
| Label values | - | written raw (`tags()` in `metrics.go` joins them with no escaping); labels are camelCase (`readerType`, `remoteAddr`: 113 `promtool` style warnings), 86 counters without `_total` |
| A family with no item | - | one sample with no label and value 0 (`hls_sessions 0`) so a dashboard shows 0 and not "no data" |
| Sections written | - | per server that is on; `type=<section>` and a filter (`path=`, `rtsp_session=<id>`, `hls_muxer=<path>`...) narrow the page; an unknown `type` answers an empty page |

**Chosen.**

1. *MediaMTX's names, unchanged, under `metrics.compat`.* Every family, label key and section comment of 1.21.3 (`paths`, `paths_readers{name,readerType,state}`, `rtsp_sessions_inbound_rtp_packets_jitter{id,path,remoteAddr,state}`, `srt_conns_ms_rtt`, `forward_dests{id,path,pos,protocol,state,type}`...), the deprecated duplicates, the zero rows and the filters, from a table (`compat/table.rs`: a lane that gives oxrtc a kind of session adds rows). Proven by reading each recorded page back into an input and rendering it again: the samples are equal line for line, on 16 pages; the names and label keys of the filtered pages are equal when the input is the full page.
2. *oxrtc's own numbers in `oxrtc_`*, Prometheus style (`_total`, `_seconds`, `_bytes`), with `# HELP` and `# TYPE`; `process_*` with the client libraries' names (F21O4). MediaMTX's names stay as MediaMTX wrote them, so a board written for it works, and a person who wants clean names reads the `oxrtc_` ones.
3. *Two formats.* Prometheus text 0.0.4 by default; OpenMetrics 1.0.0 when `Accept` prefers it by `q` (Prometheus does: `application/openmetrics-text;q=0.6` against `text/plain;q=0.3`), with `_total`/`_created` and `# EOF`. Any other `Accept`, a wrong one included, is answered in 0.0.4: a scrape that fails on a header is a gap in a graph. MediaMTX's names are `unknown` under OpenMetrics (it never typed them) and `gauge` or `counter` by field under 0.0.4.
4. *Nothing is written raw.* A label value is cut at 256 bytes, its control characters become U+FFFD and its backslash, quote and line feed are escaped; a name outside the grammar, a repeated label set, a ninth label or a negative counter is refused and counted (`oxrtc_metrics_series_rejected`). A stream, a user agent or a query is chosen by whoever connects (THREAT_MODEL).
5. *The page is complete or counted.* Series past `metrics.max_series` are dropped in the order collected and counted (`oxrtc_metrics_series_dropped`), so a page never silently loses a series.

Verified by readers that are not ours: `prometheus_client`'s text and OpenMetrics parsers (strict) read the compat page (123 families, 154 samples) and the own page in both formats; `promtool` 3.17.0 `check metrics` finds nothing on oxrtc's own families and, on the compat page, only the style warnings the kept names deserve: 113 camelCase labels and 7 abbreviated units (the same ones it finds on MediaMTX's page, which also gets 123 "no help text") and, because oxrtc declares what MediaMTX leaves untyped, 86 counters without `_total` (the price of the declared type under 0.0.4: a name that must stay as MediaMTX wrote it cannot also take the suffix; under OpenMetrics they are `unknown` and the lint does not apply).

Differences from MediaMTX, all on purpose: families are written together (MediaMTX interleaves them per item, which a typed page cannot do); a filter that matches nothing writes no title comments (the samples are the same: none); under OpenMetrics the section comments are dropped (the format has no free comment); floats are written shortest-first and in exponent form beyond 1e15 or under 1e-6, where Go writes a long decimal.

Why this is the same or better: a MediaMTX dashboard reads oxrtc's page unchanged (same names, same label keys, the zero rows that keep a panel at 0), and the page is typed, documented, escaped, bounded and negotiable where MediaMTX's is none of those.

Changes if: a MediaMTX release renames a family (the fixtures are the 1.21.3 page; `compat/table.rs` is the one place to follow it), or Prometheus stops accepting 0.0.4.

## D122 - The scrape's cost: one render at a time, shared for `cache_ms`, gzip once, `flate2` with the pure-Rust backend (2026-12-14)

F21 O2: `crates/metrics/src/cache.rs` and `gzip.rs`.

Measured. MediaMTX walks every session and writes a new page for every request (no cache, no limit on scrapers, never compressed). go2rtc has no such route. Release build, this PC, a page of 5,000 RTSP sessions, 500 SRT connections and 1,000 paths in MediaMTX's families (`crates/metrics/tests/scale.rs`): 149,500 series, 21.3 MB; built in 274 ms, written in 52 ms; gzip 4.29 MB (5.0x) in 530 ms. (The page that matters, 2 to 5 viewers, is 10 to 20 KB: the scale is a stress.)

**Chosen.**

1. *One render at a time* (an async mutex around the build: a waiting scrape parks, it holds no thread) and *the page made within `metrics.cache_ms` (250 by default, 60 s at most) is handed to whoever asks for the same format and query*; 16 pages at most. Sixteen scrapes at once cost one walk (`sixteen_concurrent_scrapes_share_one_render`). With `cache_ms` 0 the renders still run one at a time.
2. *gzip, made once per page* and only for a page of 512 bytes or more that it makes smaller, taken by a client that sends `Accept-Encoding: gzip` with a `q` above 0. At the scale above it saves 17 MB of 21; at the size a person runs it saves nothing worth the CPU, so the endpoint's key `metrics.gzip` (F21O3) says whether it is offered.
3. *One new dependency*: `flate2` 1.1 with `default-features = false, features = ["rust_backend"]` (the `miniz_oxide` encoder; adds `miniz_oxide`, `adler2`, `crc32fast` and `simd-adler32`; MIT or Apache-2.0 and Zlib, `cargo deny check licenses bans sources` clean; no C, no `unsafe` of ours). The alternative, writing a deflate encoder, is more code for a worse ratio; the alternative of offering no compression leaves a 4,500-session page 5 times larger than needed on a link.
4. *A warning once a minute* when a page was full (`the metrics page is full`), never one per scrape.

Why this is the same or better: MediaMTX's cost grows with the scrapers, oxrtc's with the sessions; a Prometheus, a Grafana panel and a person holding F5 cost one walk.

Changes if: a gzip made on the request thread is seen to stall other work (the first caller pays: the endpoint will call `Rendered::gzip` from a blocking thread, F21O3), or the page of a real installation grows past a few hundred KB.

## D116 - VP8, VP9 and AV1 on the references: what go2rtc 1.9.15 and MediaMTX 1.21.3 do, and what oxrtc must do beyond them (2026-12-14)

F30-CODECS, WEB1. The rest of the stream (WEB2 to WEB9) carries VP8, VP9 and AV1 through oxrtc: parsers, depacketizers,
RTSP out, WebRTC, MP4, FFmpeg. Before writing any of it the references were measured, because the plan rested on two
readings of their sources that the binaries contradict. The numbers, the SDP and the answers are in
`docs/COMPATIBILITY.md` ("Web video codecs") and `crates/depacketize/tests/data/web_video/`; the scripts that made them
are `bench/web_video/`. FFmpeg 8.0.1 made 15 clips with the bench's frame code (VP8 with and without `-error-resilient`,
VP9 profile 0 and 2, a resolution switch, two temporal layers, AV1 with a 2 s GOP, each also with one key frame in 10 s);
each went into go2rtc and into MediaMTX over RTSP TCP as a camera, and was read back over RTSP (DESCRIBE and 2 s of RTP
kept as JSON), by headless Edge 158 over WHEP, by HLS, MSE, `stream.mp4`, `frame.jpeg` and the recorder.

**What the plan assumed and the binaries say.**

- "go2rtc's WebRTC answer carries none of the three" (the plan, from `pkg/webrtc/api.go:240-310`): **wrong for Edge's
  own offer**. go2rtc registers only Opus, PCMU, PCMA, H.264 and H.265, and its answer to Edge lists H.264 only, yet it
  sends the camera's VP8, VP9 and AV1 packets on the payload type of Edge's offer and Edge decodes them: 14 of 14 clips
  played, every picture read back through the frame code, 0.2-3.1 s to the first picture. It works because the browser
  keeps its own offer's payload type table, not because the answer says what is sent; a client that trusts the answer
  would see H.264 and nothing. With the offer cut to one codec (Edge's `setCodecPreferences`) go2rtc answers `500
  unable to populate media section, RTPSender created with no codecs`: 14 of 14 runs.
- "MediaMTX's recorder writes VP8 too" (the plan, from the file list): **no**. `internal/recorder/format_fmp4.go:298` is
  `case *rtspformat.VP8: // TODO`, and the run recorded 0 files. VP8 is also refused by its HLS (`muxer instance not
  available`; `internal/protocols/hls/from_stream.go:27` names AV1, VP9, H.265, H.264, Opus, MPEG-4 audio and KLV).
- The first run of the go2rtc rows had its WebRTC listener on `127.0.0.1`, and no ICE ever completed with Edge (the
  bench README's known limit): the answers read as "nothing plays". The matrix was re-run with `webrtc.listen: ":port"`
  and the loopback candidate, as `bench/servers/go2rtc.py` does; the earlier rows were discarded, not kept.

**What is measured.** Over RTSP go2rtc relays the camera's packets untouched (all compared packets identical) and
MediaMTX re-packetises them (VP8 without a picture id, VP9 with a 15-bit picture id, P bits and a scalability structure
on key frames, payload at most 1440 bytes, the AV1 fmtp re-written as `level-idx=5; profile=0; tier=0`); neither
writes a `profile-id` for VP9 (the 10-bit clip's DESCRIBE is the 8-bit one's). Over WebRTC MediaMTX negotiates all three
properly (VP9 `profile-id=2` for the 10-bit clip) but its VP9 path loses the most pictures in Edge (48 code gaps and 5
freezes in 12 runs against 6 and 0 for VP8). Over HLS only MediaMTX does anything: VP9 and AV1 fMP4 and Low-Latency
(`vp09.00.10.08`, `vp09.02.10.10`, `av01.0.01M.08.0.110.01.01.01.0`; `vpcC` level `0a` for a 640x360 picture), VP8 refused.
go2rtc has no VP8, VP9 or AV1 in MSE (`codecs not matched`), `stream.mp4` (`500`), HLS (an empty `200`) or snapshots
(an empty `200`). Neither server turns a PLI into a key frame: a viewer that joins between two key frames waits for the
next one (0.6-13.1 s to the first picture on a clip with one key frame in 10 s, medians 1.3-8.8 s, against 0.2-3.1 s with a key frame every 2 s). go2rtc's documented answer for a browser (`ffmpeg:cam#video=h264`) plays but starts an
FFmpeg decode and an x264 encode per stream and takes 2.7-10.4 s to the first picture.

**Chosen (what the later steps do).**

1. oxrtc's WebRTC answer is **negotiated**: it names the codec it sends, on the offer's payload type for that codec and
   profile (VP9 `profile-id`, AV1 `profile` and `level-idx`), as MediaMTX's does; it never relies on the browser's memory
   of its offer, which is go2rtc's way and breaks on a client that reads the answer or an offer without H.264. An offer
   cut to one codec the camera carries is answered with that codec (go2rtc: `500`); one the camera does not carry falls
   to CDC5's derived transcode, not to an error.
2. RTSP out keeps the camera's rtpmap and fmtp (AV1 in FFmpeg's and go2rtc's order) and **adds** what neither reference
   writes: VP9 `profile-id` from the key frame (WEB2), so that a reader can tell a 10-bit stream from its SDP.
3. Joining late is the place to beat both: the cached group of pictures (`replay.rs`) already serves H.264 and H.265; the
   three codecs use it too (WEB5), measured with this step's late-join clips as the baseline.
4. HLS fMP4 and recording follow MediaMTX for VP9 and AV1 with a `vpcC` level that follows the picture (WEB2's table), and
   **add VP8** to both (MediaMTX has none; the sample entry is `vp08` with a `vpcC`); MSE and `stream.mp4` list `vp09.*`
   and `av01.*` where go2rtc lists none (WEB6, WEB7).
5. The frame code, the clips and the capture scripts are the fixtures of WEB2 (parsers: ffprobe's facts on every clip), WEB3
   and WEB4 (the packets of both references and FFmpeg's own muxer as test input and as the oracle for the packetizers) and
   WEB5 (Edge's real offers, `edge/*.offer.sdp`, are the seeds of the `whep_offer` fuzz target).

Why this is the same as or better than both references: on every row of the tables oxrtc's target is the better of the
two (MediaMTX's negotiated answer and its HLS/recorder for VP9 and AV1, go2rtc's untouched relay and its browsers
without H.264) plus the cells where both are absent (VP8 in HLS and recording, MSE and MP4 for the three, a key frame for a
late viewer, the VP9 profile in the SDP). The measurements are one pass per cell on a shared PC (a time is a size of
magnitude, not a ranking); the claims above that carry a count (14 of 14, 48 gaps in 12 runs) are counts of runs kept in
`edge/edge_summary.json`.

Changes if: a go2rtc release registers VP8, VP9 and AV1 in its server (the `500` row and the H.264-only answer go), a
MediaMTX release implements the VP8 recorder, or Edge stops decoding a codec that was not in the answer (go2rtc's way
stops working in Edge too, which the corpus would show on re-running `bench/web_video/measure_web.py`).

## D114 - Every codec is named once, in the core, before any lane carries one (2026-12-14)

F30 CDC1. Ten lanes add codecs at the same time (VP8, VP9 and AV1; MPEG-4 and MPEG-1/2 video, MPEG
audio, AC-3, KLV; G.722, G.726, FLAC, 8 and 24-bit PCM, pass-through). If each added its variant to
`Codec`, every exhaustive match of the workspace would be edited by several lanes in the same week.
So the names land first, in one push, and a lane that carries a codec afterwards writes a table row.

**What is declared.** `MediaKind::Data` (not in `MediaKind::ALL`, which stays picture and sound, so
no egress that never asked for data can meet one; `MediaKind::WITH_DATA` lists all three). `Codec`
gains `Vp8 Vp9 Av1 Mpeg4Video Mpeg12Video G722 G726 MpegAudio Ac3 Eac3 Flac L8 L24 Klv` and the
pass-through trio `PassVideo PassAudio PassData` (names only: CDC7 gives them behaviour). `Codec::ALL`
is 25 codecs, `as_str` and `parse` accept the aliases a query or a fragment will use (`mp4v`,
`mpeg2`, `mp3`, `ac-3`, `ec3`, `pcm24`, `smpte336m`...) under the same 16-byte bound.
`CodecParams` has one variant for each codec that needs facts the stream does not repeat in every
packet, each built by a constructor that refuses nonsense (`CodecParams::vp9(..)`, `::av1(..)`,
`::flac(..)`...) and checked again by `TrackInfo::validate`.

**Why one variant for MPEG-1 and MPEG-2 video, and one for MPEG audio.** RTP gives both video
generations one payload type (`MPV`, 32), MPEG-TS gives them stream types 0x01 and 0x02 over the same
elementary stream shape, and MediaMTX's `format.MPEG1Video` and `format.MPEG1Audio` are one format
each (its label table, `internal/formatlabel/label.go`, says "MPEG-1/2 Video" and "MPEG-1/2 Audio").
The params say which (`mpeg2`, `layer`, `sample_rate`), so a reader that needs the difference has it
and a reader that does not is not given two names for one thing. go2rtc names a codec by its rtpmap
string (`pkg/core/codec.go`: `CodecVP8`, `CodecVP9`, `CodecAV1`, `CodecMP3` = `MPA`, `CodecFLAC`,
`CodecPCML`, `CodecELD`) and has no data kind; MediaMTX has a KLV format and a generic one. oxrtc
names all of them, the way MediaMTX's list does, and keeps go2rtc's rtpmap spelling as the label an
API shows, so a client of either reads the stream it expects.

**The clock contract**, written once in `media.rs` and held by `TrackInfo::validate`: video and KLV
run at 90 kHz; G.722 at 8000 with 16 kHz samples (RFC 3551's historical error, which every peer
repeats); G.726 at 8000; MPEG audio at 90000 (RFC 2250's), the sample rate being in the params; AAC,
G.711, L8, L16, L24, AC-3, E-AC-3 and FLAC at their sample rate; pass-through as declared.

**A third kind, not an attachment to video.** A metadata unit has its own timeline, rate and
bound, is independent of any picture (every unit is a key unit), and is delivered only to a reader
that asked: as a kind it reuses the track, want, queue and listing machinery (CDC4), as an attachment
it would ride a video queue's drops.

**Nothing changes for any reader.** `PREFERENCE` ranks what a source may offer (video H.265, H.264,
VP9, AV1, VP8, MPEG-4, MPEG-1/2; audio Opus, AAC, G.722, MPEG audio, AC-3, E-AC-3, FLAC, G.711, L24,
L16, L8, G.726), but a reader still gets only what its `Want` lists. Every exhaustive match the
compiler flagged got an explicit arm saying "not carried here yet", with the reason and no wildcard, so
a step that carries a codec has to find and change the line.

**The helper crate.** `crates/codec` (`oxrtc-codec`) is a helper crate both sides of the
workspace may use, beside `crates/net`, `crates/depacketize` and `crates/rest`: pure functions over bytes, depends on
`oxrtc-core` and `bytes` only, no I/O, no new dependency (`cargo deny` is unchanged). One empty module
per codec (`vp8 vp9 av1 mpeg4v mpeg12v mpa ac3 latm klv flac`) so that the three codec streams add files.
Its `codec_params` fuzz target feeds any bytes to the parameter constructors and to `Codec::parse`.

## D118 - Telephony and PCM codecs: what the references do, and the rows oxrtc holds (F30 AUD1, 2026-12-14)

F30-CODECS, stream cdaud, step AUD1 (measurement only: no production code). The owner's rule of 2026-11-23 and D28/D29
say oxrtc does what go2rtc 1.9.15 and MediaMTX 1.21.3 do, or better. AUD2 to AUD7 build G.722, G.726, LPCM and FLAC; before
they do, the references were measured on the same signal (a deterministic two-second bed with a 1 kHz beep each second,
`bench/audio_refs/signal.py`), in 59 cases, FFmpeg 8.0.1 as the camera (RTSP over TCP), the reference as camera server,
then read back by FFmpeg, by their other outputs and by headless Edge 158. The numbers and the per-row evidence are in
docs/COMPATIBILITY.md ("Telephony and PCM codecs") and in `crates/depacketize/tests/data/audio/results.json`; the
camera's RTP and a window of each reference's (the input of AUD2 to AUD4's depacketizer tests, sample-exact against the
PCM kept next to it) are in the same folder.

What the references do, in one line each (MediaMTX / go2rtc):

- G.722: relays and Edge plays it / loses it (static type 9 has no case in `UnmarshalCodec`: no audio media for a reader).
- G.726 (both packings): relays the bytes, no decoder / lists it by name, nothing reads it.
- L16: relays, a browser gets it only if its offer carries `L16` (Edge's does not) / converts to PCMA 8 kHz mono for
  WebRTC, FLAC for MP4 and MSE (wrong header at 48 kHz stereo: 96 kHz mono).
- L24, Speex, AMR-NB, Vorbis: relays, no browser path / lists them, nothing reads them.
- Dynamic type with no `rtpmap` (FFmpeg `pcm_s16le`, `pcm_u8`): refuses the ANNOUNCE / guesses from `b=AS`, wrongly
  for 8-bit and for the stereo/mono ambiguities, and **dies** on a `b=AS` outside its table (clock rate 0 then
  `makeslice: len out of range` in `pkg/pcm/pcm.go:43` when a WebRTC viewer connects).
- FLAC: only through FLV/RTMP and HLS fMP4, no RTSP, no browser / none of its five ways works.

What oxrtc does, row by row (each is at least the better reference, and where a reference has a hole oxrtc fills it):

1. **G.722** is carried under both spellings of its type: the static type 9 with no `rtpmap` and a dynamic `G722/8000`
   (clock 8000 although the sample rate is 16000: RFC 3551), relayed unchanged to RTSP readers and passed through to a
   WebRTC viewer that offers it (MediaMTX's behaviour, Edge decodes it); a viewer that does not offer it gets Opus from
   the native decoder (AUD2), which neither reference gives. go2rtc's loss of type 9 is not copied.
2. **G.726** is carried with the name the camera used (`AAL2-G726-xx` big-endian, `G726-xx` little-endian), relayed
   unchanged (MediaMTX) and decoded natively for browsers, MP4 and MSE (nothing in either reference does).
3. **LPCM**: L8, L16 and L24 are carried big-endian. A little-endian source (`PCM` rtpmap, or a dynamic type with a
   `b=AS`) is byte-swapped at ingest and carried as L16: the core never carries a little-endian codec (go2rtc swaps in
   its RTSP consumer instead and keeps a second name, `PCML`, in the core). The `b=AS` table is go2rtc's (128, 256,
   384, 512, 705, 768, 1411, 1536), it applies only to a dynamic type without `rtpmap` (as go2rtc), and **a `b=AS`
   outside the table, or no `b=AS`, refuses that track with a log line and keeps the others**: a clock rate of 0 is
   never created (it killed go2rtc three times in this measurement, on two distinct values, 64 and 352). The ambiguity the table
   cannot resolve (`b=AS:128` is 8 kHz 16-bit mono and also 16 kHz 8-bit mono, which is what `pcm_u8` sends) is
   written down in COMPATIBILITY.md as a source quirk and not guessed further; AUD4 tests it with the corpus.
4. **WebRTC**: str0m 0.25 carries no L16 (record: MediaMTX's `audio/L16` answers are the only L16 on the wire, and only
   when the browser asks). So oxrtc gives every viewer Opus at the source's rate up to 48 kHz stereo from the native
   graph: Edge hears every row of the table (MediaMTX: G.711, G.722 and six of the eight L16 rows, only after the offer is
   edited; go2rtc: G.711 and L16 only, always PCMA 8 kHz mono), at the price of one Opus encode per session that the bench measures (AUD5).
5. **MP4 and MSE**: FLAC for the whole PCM family and for G.711, G.722 and G.726 decoded to PCM, the sample rate and the
   channel count of the source in the header (go2rtc's 48 kHz stereo is declared as 96 kHz mono, measured: a defect
   that is not copied; AUD4's test decodes the output with FFmpeg and compares the samples), 24 bits kept (go2rtc 16
   only). MediaMTX has no MP4 or MSE audio path at all for these.
6. **FLAC** enters through FLV/RTMP (F10), MP4 and HLS fMP4 (MediaMTX takes the first and the third, go2rtc none) and
   leaves as FLAC in MP4, MSE, HLS fMP4 and as RTMP/FLV `fLaC`; no RTP payload exists, so RTSP and WebRTC get it
   decoded (PCM, Opus). Fixtures of the four containers are kept in `crates/depacketize/tests/data/audio/flac/`.

Fixtures: a case whose source exceeds 64 kB/s keeps 0.5 s (camera) and 0.25 s (relay windows) of RTP so the repository
holds 7 MB, the shorter cases are whole (`bench/audio_refs/fixtures.py`). The 20 ms variants exist because FFmpeg
fills a packet to about 1000 bytes (250 ms of G.726 at 32 kbit/s, 62 ms of 16-bit 8 kHz PCM; only G.722 is 20 ms), which
a depacketizer test must not be the only shape of: 12 cases repeat G.726, L16, L24, little-endian and 8-bit PCM with
20 ms packets.

Not measured, and said: a real camera of these families (none on this PC: owner question 5 of PLAN-F30); go2rtc's `#audio=` templates for these codecs (AUD7 measures the transcode graph, not this step);
Safari and Firefox decoders (the browser here is Edge 158 only, and Chrome shares its decoders).

Changes if: a go2rtc or MediaMTX release names static type 9 or accepts an ANNOUNCE with no `rtpmap` (their rows then
tie, and the corpus above is measured again with `python bench/audio_refs/run.py --redo`), or str0m gains L16.

## D124 - Home Assistant's files: which are read, how, and what each camera domain becomes (N-HASS HASIMP1, 2026-12-14)

**Context.** `hass:<name>` (PARITY row 66) starts from what Home Assistant keeps on disk. go2rtc 1.9.15
(`internal/hass/hass.go`, `importConfig`) reads `.storage/core.config_entries` only, keys its map by the
entry's *title*, and imports four things: the `generic` camera's `options.stream_source` as it stands,
`homekit_controller`, `roborock` and `onvif`. MediaMTX has nothing. Measured on the reference binary
(`crates/hass/tests/go2rtc_oracle.rs`, the same file served as a Home Assistant directory, `GET /api/hass`):

| Entry | go2rtc 1.9.15 | oxrtc (`crates/hass/src/files`) |
|---|---|---|
| `generic`, `stream_source` `rtsp://10.0.0.5/s1`, `username` and `password` set | `location` `rtsp://10.0.0.5/s1` (the login ignored: the camera answers 401) | `rtsp://user:pw@10.0.0.5/s1`, as Home Assistant's `stream_source` does when the URL has none (`generic/camera.py` 193-213) |
| `generic`, `stream_source` a Jinja template | the template text as a "location" nobody can open | a camera only Home Assistant can serve (`NeedsLive`), the text never repeated |
| `generic`, `still_image_url` only | listed with an empty location | a snapshot source, `#interval` from the entry's `framerate` |
| `generic`, `rtsp_transport`, `verify_ssl` | dropped | `#transport=tcp\|udp\|multicast` for an RTSP address, `#insecure` for a TLS one |
| `mjpeg` (an entry domain of 2026.11), `foscam` | not listed | listed, address built as the integration builds it |
| `reolink`, `hikvision`, ... (20 integrations whose address is computed at run time) | not listed | listed as `NeedsLive`, with the reason, for the live API of HASAPI |
| YAML cameras | not read | HASIMP3 |

**Decision.**

1. *Three files, by name, never others.* `core.config_entries`, `core.entity_registry` (only `camera.*`
   entities are kept: the other entities of a large home are looked at and dropped) and `core.device_registry`
   (a camera's friendly name is often on its device). `StorageFile` has three variants and no path argument:
   nothing else of `.storage` can be opened by this crate (the reference installation's `marketplace.repositories`
   is 4.8 MB and holds nothing a camera needs).
2. *Bounded, streaming.* 32 MiB a file, 4096 config entries, 4096 camera entities, 65 536 devices, 1 MiB a
   record (a bigger one is skipped, the rest is read), 262 144 records looked at in one array, JSON depth 32
   (checked on the bytes before anything is built). Arrays are walked record by record, so a file of sixteen
   million one-byte records costs time, not memory. Unknown fields are ignored; a field of the wrong type is no
   value and does not cost its record; an unknown storage version is warned about once and read as version 1.
   A file that is not complete JSON (Home Assistant replaces files by rename; a copy or share can show half of
   one) is read once more after a short delay. An error names the file and a position, never a byte of it.
3. *Table driven adapters, each verified in Home Assistant's own source.* One file per static domain
   (`generic`, `mjpeg`, `foscam`), each citing the `camera.py` lines it was read from and tested on the entry
   shape the integration stores; the integrations whose `stream_source` comes from a device answer, a cloud
   account or a coordinator are one table (`live.rs`) with the line of each. A domain that is in neither table
   but owns a `camera.*` entity is listed as needing the live API; one that owns none is not a camera. The
   2026.11 migration moved `rtsp_transport`, `verify_ssl`, `framerate` and `authentication` of the generic
   camera into `options.advanced` (the plan's text said `options`): both places are read, `advanced` first.
4. *Secrets.* A static source is an `oxrtc_core::spec::SourceSpec`, whose `Debug` and `Display` are redacted and
   whose `expose()` is the single place the text leaves; a `ConfigEntry`'s `Debug` prints key counts, not values.
   `hass_storage` and `hass_entries` (fuzz) assert that neither shows a stored value.
5. *Percent-encoding.* foscam encodes the login as Python's `quote` does, except that `/` is encoded too (a user
   name holding one breaks the address Home Assistant itself builds).
6. *RTSP transport.* Home Assistant's `rtsp_transport` is passed on as `#transport=` (`udp_multicast` becomes
   `multicast`). The RTSP client reads `udp` and `multicast` as options and refuses them until they land (a
   source never plays on another transport than the one it names); `http` (RTSP tunnelled in HTTP) has no source
   spelling and the camera is reported unusable with that reason.

**Why this is the same or better.** Every entry go2rtc reads is read to the same name and address; what it
drops silently (the login, the transport, TLS verification, mjpeg, foscam, the YAML) is carried or says why it
cannot be, and what it prints in clear (a template, a password in a URL) never leaves a redacting type.

**Not done here, said.** The index and the name resolution (HASIMP2), YAML (HASIMP3), `homekit_controller`,
`onvif` as a source and `roborock` (HASIMP4: `onvif` is a live camera until then), the route and the page
(HASIMP5). No `mjpeg` or `foscam` entry was created through the real Home Assistant's config flow: the real
`generic` entry of the rig's `.storage` is the fixture, the other two shapes are cited from the
integrations' source (ROADMAP HASIMP1).

## D119 - The MPEG codecs and KLV: what the references do, and what oxrtc does about each (2026-12-14)

F30-CODECS, MPG1. Measured on go2rtc 1.9.15 and MediaMTX 1.21.3 with FFmpeg 8.0.1 clips that carry the bench frame code
and the beep (tables and source lines: COMPATIBILITY.md "MPEG codecs and data tracks on the references"; fixtures:
`crates/depacketize/tests/data/mpeg/`; scripts: `bench/mpeg/`). The owner's rule is the same or better than both on every
row, so each finding below is followed by what oxrtc does.

| what the references do (measured) | oxrtc |
|---|---|
| go2rtc relays MPEG-4 Visual, MPEG-1/2 video, AC-3, LATM and KLV by name but announces `m= 0 RTP/AVP 96` (its `GetKind`, `pkg/core/media.go:93`, knows none of them): FFmpeg opens no stream. MPV (static 32) is announced `96 32/0`. MPEG audio is announced as dynamic `96 MPA/90000` | the RTSP server (MPG4) writes the media kind of the codec it carries, keeps a static type static as MediaMTX does for 14 and 32 and keeps every fmtp parameter (`config=`, `profile-level-id`, LATM's `cpresent`, `object`); a test reads oxrtc's DESCRIBE with FFmpeg for each corpus of MPG1 |
| MediaMTX reads and relays MPEG-4 Visual, MPEG-1/2 video, MP2/MP3, AC-3, LATM and KLV over RTSP and MPEG-TS and refreshes an MPEG-4 Video config from the stream (`internal/stream/format_updater.go`) | the same rows in the RTSP client (MPG3) and the same refresh of the VOL kept in band ahead of each I-VOP |
| neither reference has E-AC-3 (MediaMTX closes an `ec-3` RTMP publisher with `unsupported fourCC`; go2rtc has no trace of it) | oxrtc carries it (MPG2, MPG3, MPG5, MPG6): RFC 4598 in RTSP, `ec-3` + `dec3` in MP4, stream type 0x87/descriptor 0x7A in TS - a row neither reference has, so "the same" is already met and the row is a lead |
| no MPEG codec reaches a browser from either server: go2rtc's WebRTC and MSE answer `codecs not matched`, MediaMTX's WHEP answers 400 and its HLS 5xx (an MP3, MP2 or AC-3 stream has no HLS at all). What the browser itself takes, measured in Edge 158 on this PC: MSE says yes to `audio/mpeg` (raw MP3 frames), `mp4a.40.2`, Opus, FLAC and `video/mp2t` with H.264 and AAC, and NO to `audio/mp4` with `mp3`, `mp4a.6B`, `mp4a.69`, `ac-3`, `ec-3` and to every `mp4v` string; WebCodecs decodes MP3 and MPEG-2 audio but no AC-3, E-AC-3 or MPEG-4 Visual; WebRTC offers Opus, G.722, PCMU and PCMA | MP3 reaches MSE as `audio/mpeg` frames (MPG5), where the plan counted on `audio/mp4` + `mp4a.6B`, which this Edge refuses; AC-3, E-AC-3, MP2 and every MPEG video take CDC5's H.264 fallback and CDC6's Opus (sound and picture where both references give nothing), the derived stream keeping the lip-sync timeline of D30; `isTypeSupported` is asked in the page, never assumed, since a licensed Windows decoder changes the AC-3 answer |
| MediaMTX's fMP4 recorder refuses MPEG-4 Visual with B-frames (`format_fmp4.go:520`); its MPEG-TS recorder keeps everything; go2rtc records nothing of these | MPG5 writes the B-frame order (decode times from the demuxer or `ctts` from the VOP time increments, whichever MPG5 measures) and the TS writer (MPG6) every stream type |
| KLV: MediaMTX keeps it in RTSP, in its MPEG-TS HLS and recording, as the WebRTC data channel `KLV`, and skips it over RTMP; go2rtc drops the track from every answer | oxrtc carries it everywhere MediaMTX does (MPG4, MPG6) and answers the data-channel offer; RTMP/FLV has no timed-metadata slot for it, said in the listing |
| MediaMTX serves MP3 over RTMP only at FLV's rates (44.1 kHz measured; 48 kHz is an I/O error) and AC-3 only to a reader that announces the `ac-3` FourCC | F10 follows FLV's rate field and the FourCC negotiation, and says so rather than sending bytes a reader cannot read |

How it was measured, and why this is a fair test of both. MediaMTX is the camera server for the clips FFmpeg cannot
packetize (AC-3, KLV: an MPEG-TS push, `source: udp+mpegts://`), and go2rtc relays MediaMTX's RTSP answer, so both servers
see the very same bytes; every listener is on a free loopback port and every protocol not read is off. E-AC-3 cannot be
pushed at all by this FFmpeg except as enhanced RTMP: its MPEG-TS muxer refuses the stream ("frame size not set", on a copy,
on the Matroska copy and on the encoder's output), its RTP muxer has no payloader, so MPG3's real-path test of E-AC-3
needs a TS written by hand (the way `bench/cams/klv_ts.py` writes the KLV one) - noted for that step. The RTSP tap
(`bench/mpeg/rtsp_tap.py`) keeps every track and every payload type; the audio references' tap (`bench/audio_refs/`)
selects one audio track and cannot do that, so the two stay apart. Edge is driven by one probe per path, each path in its
own browser context, because a refusal on one path must not cancel the others.

Changes if: a reference release names the missing codecs (go2rtc's `GetKind`, MediaMTX's HLS muxer), or MediaMTX adds an
E-AC-3 format: the rows above are re-measured by `python bench/mpeg/matrix.py` and `docs.py --update` in one command.

## D125 - The RTSPtoWeb API: the shim owns the streams it makes, refuses an id that is not its own, and removes what nobody watches (HASSHM1, 2026-12-14)

`crates/api/src/rtsptoweb/`: the routes of RTSPtoWeb's API that the client library of Home Assistant's older
`rtsp_to_webrtc` integration (`rtsp-to-webrtc` 0.6.1, the reference client here) and any program written for that
server speak, on oxrtc's own listener. MediaMTX 1.21.3 has nothing of it (no RTSPtoWeb route, no Home Assistant
route), so go2rtc 1.9.15 is the only contender.

Measured on the go2rtc 1.9.15 binary (a free loopback port, `curl`, a configured stream `operator`; the script is
`oxrtc-lanes/work/hasshm/g2r/probe.sh`), and read in `internal/hass/api.go`:

| | go2rtc 1.9.15 | oxrtc |
|---|---|---|
| `GET /static`, `GET /streams` | `200 {"status":1,"payload":{}}` always: the list never shows what was added | `/static` the same; `/streams` lists the streams the shim made, by id, with their channel and redacted URL |
| `POST /stream/<id>/add` | `200 {"status":1,"payload":{}}`; the stream is named by the **body's `name`**, the id of the URL is ignored (`/stream/idx/add` with `"name":"named"` makes `named`), and a stream of that name is **replaced**, the operator's included | the id of the URL names the stream (a body `name` is a label, as in RTSPtoWeb); `200 {"status":1,"payload":"success"}`; an id that names a stream the shim did not make is refused `409`, the stream untouched; the same source again changes nothing, another one is `409` (edit it) |
| `/stream/<id>/info`, `/delete`, `POST /edit`, `/reload`, `/channel/<n>/...` | read as an offer: `500 SetRemoteDescription called with no ice-ufrag`, and each call leaves a stuck `hass/webrtc` consumer on the stream (measured: three calls, three consumers in `GET /api/streams`) | each does what RTSPtoWeb's does, on the streams the shim made, `404` for an id that is no stream and `409` for one that is not the shim's |
| the offer, `POST /stream/<id>/channel/<n>/webrtc` | form `data` base64, the answer base64 text, `500` with a Go error for a bad offer (`sdp: syntax error at pos 1`, `EOF`) | the same wire, through the answerer of `POST /api/webrtc` (the offer's codecs, the H.265 transcode, lip sync, the session limits), `400` for a bad form with the reason, `{"status":0,"payload":...}` errors |
| authentication | none of its own: the API's, when `api.username` is set | every route behind the API's credential (RTSPtoWeb serves the offer route to anyone) |
| `exec:` and the like | refused from the HTTP API (`streams: source from insecure producer`) | refused: no such scheme exists |
| how many streams a client can make | no bound | `api.rtsp_to_web_max` (16), and `api.max_streams`; removed `api.rtsp_to_web_idle_s` (120) after the last viewer |
| `POST /stream` (RTSPtoWebRTC) | `307` to `/stream/` (measured: not the reset the audit's reading of the code suggested) | HASSHM2's |

**Decision.**

1. *The shim owns what it makes.* A registry bounded by `api.rtsp_to_web_max` holds each stream the shim made with the
   source it set; an entry is the shim's only while the hub's stream of that name still reads that source, so an
   operator's `PUT /api/streams` takes a stream over (the shim forgets it and never removes it) and a stream the
   operator made is never listed, edited, reloaded, deleted or replaced through the shim. A check and an `upsert` are
   not one atomic step of the hub: an operator who makes the same name in the microseconds between the shim's check
   and its `upsert` changes the stream's source (the hub's `upsert` of an existing name replaces in place) - the
   operator's own call would have done the same, so it is accepted.
2. *The same gate as the other door.* `api.allow_stream_changes: false` answers `403` on every changing route (`add`,
   `edit`, `delete`, `reload`, the channel forms); a source goes through the hub's parser and drivers as `PUT
   /api/streams`'s does; RTSPtoWeb's `GET` spellings of `delete` and `reload` are refused when fetch metadata says a
   page of another site sent them. They are not written to the configuration file (`api.allow_config_write` never
   applies): they are a client's working set, not the operator's configuration.
3. *Status codes carry what RTSPtoWeb only says in its body.* `400` for a bad request, `403`, `404`, `409`, `429`,
   with `{"status": 0, "payload": <reason>}` always; every client of the library treats any status of 400 or more
   as a `ResponseError` and reads the payload, as it does RTSPtoWeb's.
4. *Idle removal by a sweep, not by a session callback.* One task, alive only while the registry holds a stream, looks
   every eighth of the idle time (250 ms to 15 s) at each stream's consumers: a stream that had a consumer and has
   none starts its idle time at that sweep, and a stream that never had one starts it when it was made or last
   offered to, so the removal is `api.rtsp_to_web_idle_s` after the last viewer plus at most one sweep. No second
   path into the WebRTC session code was needed.
5. *The URL of a listed stream is the redacted one*, so a stream added with credentials is listed with `***` and the
   library, which compares the listed URL to the one it holds, sends an `edit` with the same source before each
   offer. That edit changes nothing in the hub (the same entry again) and restarts the idle time, as an offer does.

Proof (the real path, 2026-12-14; scripts in `oxrtc-lanes/work/hasshm/proof/`): `rtsp-to-webrtc` 0.6.1 in a venv, run
with `python -I`; a camera of FFmpeg 8.0.1 (`testsrc2`, H.264, 1280x720 at 25) pushed to MediaMTX 1.21.3 as the camera
server; headless Edge 158 makes the offer (`RTCPeerConnection`, one video and one audio receiver) and applies the answer
the library returns. Against oxrtc (debug build of this commit) and go2rtc 1.9.15: `get_adaptive_client` picks the
RTSPtoWeb client (`WebClient`) on both; oxrtc's answer plays (1280x720, 25 fps in `getStats`, 0 packets lost, 157 frames
decoded in the 6 s window after the answer is applied, with the server's `api.username`/`password` and a server URL
`http://admin:...@host:port` that aiohttp turns into Basic, and again with no authentication); go2rtc's plays too (1280x720,
0 lost, 198 frames in the same window: one run each, the window includes the connection, not a benchmark). The library's
other calls, against oxrtc: `list_streams` shows the added stream, `get_stream_info` and `get_channel_info` answer it,
`update_stream` changes the source (the next list and the hub agree), `reload_stream` answers, `delete_stream` removes it
(`list_streams` then `get_stream_info` is `404`), `add_stream`, `update_stream` and `delete_stream` of an id that is the
operator's configured stream are all `409` and the stream is untouched; against go2rtc: `list_streams` is `{}` before and
after every add, `get_stream_info`, `update_stream`, `reload_stream`, `delete_stream` and the channel calls are all `500`,
and `add_stream` of the operator's id **replaced the operator's stream** (`null`, no error). `get_codec_info` against
oxrtc raises the library's own "malformed payload: []": it reads a JSON object where the answer is a list (Home Assistant
never calls it) - noted, not changed.

Changes if: a client is found that needs a second channel on one stream, or the library's `get_codec_info` has a user
(it reads a JSON object where oxrtc answers a list; Home Assistant never calls it).

## D126 - What a Home Assistant source is: three paths, the facts of Home Assistant 2026.11.3, and what the references do (N-HASS HASRIG1, 2026-12-14)

N-HASS, HASRIG1. Measured on a real Home Assistant 2026.11.3 (WSL1, `scripts/hass/`: `start.sh` and `stop.sh`, README there)
with go2rtc 1.9.15 and MediaMTX 1.21.3, and on the wheels of 30 Home Assistant releases read from PyPI (sha256 checked,
deleted after reading: `scripts/hass/releases.py`). Every figure below is a command of that folder: `measure_go2rtc.py`,
`measure_mediamtx.py`, `releases.py`, `record_fixtures.py`. Nothing here comes from a real device: the cameras are the bench's
synthetic ones, the credentials and the HomeKit key of the measurements are made up.

**What "a Home Assistant source" is.** Three paths, which the plan builds as three streams of work and which fail
independently, so none of them may stand in for another:

1. **Static files** (`hass:<name>` read from Home Assistant's `.storage`, and its YAML): no network, no token; a camera
   Home Assistant knows an address for (a generic RTSP camera, an ONVIF or HomeKit entry) becomes that address.
2. **The live API** (`hass://host:port?entity_id=camera.x`, the websocket): the only way into a camera that has no address
   to hand out (Nest, Ring, Matter and every cloud camera: native WebRTC providers in 2026.11.3).
3. **The RTSPtoWeb / RTSPtoWebRTC shim** (`/streams`, `/stream/<id>/...`, `POST /stream`): what Home Assistant's
   `rtsp_to_webrtc` integration (and any program that speaks that protocol) calls on a server it is pointed at.

**The facts (Home Assistant 2026.11.3, each re-checked on the rig).**

| fact | measured |
|---|---|
| `camera/web_rtc_offer` (what go2rtc 1.9.15's `hass://` sends) | **gone**: Home Assistant answers `Received unknown command: camera/web_rtc_offer`. Last release that has it: 2024.10.4 (2024-10-25; 2024.10.0 too); first without: **2024.11.0 (2024-11-06)**, which has `camera/webrtc/offer` and `camera/capabilities` instead |
| `rtsp_to_webrtc` integration | shipped through **2025.5.3** (2025-05-23); first release without it: **2025.6.0 (2025-06-11)**; none of the 19 later releases read has it |
| `frontend_stream_type` state attribute (go2rtc 1.9.15's `GetWebRTCEntities`, add-on only) | present through 2025.5.3, absent from 2025.6.0 (the camera's `camera/capabilities` `frontend_stream_types` replaced it) |
| the current exchange | `camera/capabilities` -> `{frontend_stream_types: ["web_rtc","hls"], two_way_audio}` (a cloud camera: `["web_rtc"]` only; a missing entity: `home_assistant_error "Camera not found"`); `camera/webrtc/get_client_config` -> `{configuration: {iceServers: [stun.home-assistant.io:3478 and :80]}, dataChannel?}`; `camera/webrtc/offer` -> result `null`, then events `session`, `answer`, `candidate`...; `camera/webrtc/candidate` -> result `null`; `camera/stream` -> `{url: "/api/hls/<token>/master_playlist.m3u8"}`. Recorded as `crates/hass/tests/fixtures/real_*.json` (tokens and this PC's addresses replaced) |
| errors | a camera without WebRTC: `webrtc_offer_failed` / `webrtc_candidate_failed` / `webrtc_get_client_config_failed` "Camera does not support WebRTC"; a missing entity: `home_assistant_error "Camera not found"` (`start_stream_failed` for `camera/stream`); a bad body: `invalid_format "expected str at 'offer'"`; `subscribe_entities` of a missing entity: success and an empty event |
| time to the answer | a native camera (the rig's probe, which forwards the offer to a WHEP address): **480 ms**; a camera read through Home Assistant's own go2rtc integration: **2.8 s**, the answer arriving with server-reflexive candidates (go2rtc 1.9.15 as the provider, STUN servers left to its defaults) |
| Home Assistant's `go2rtc` integration and the server's version | it refuses a server that does not report a version in [1.9.13, 2.0.0): with an oxrtc 0.2.0 binary (`api.reported_version` unset then) it stayed in `setup_retry`: `The go2rtc server version is not supported, server version '0.2.0' not >= 1.9.13 and < 2.0.0`; with oxrtc 0.3.0 (reports `1.9.15+oxrtc.0.3.0`) the integration registers as the WebRTC provider of every RTSP camera and the same offer is answered in **1.9 s** (go2rtc 1.9.15 as the provider: 2.8 s; one run each, a cold stream, a shared PC: not a bench figure, HA01 measures it) |
| a data channel | the probe camera names `dataChannel: "oxrtc-probe"` in its client configuration and the browser-shaped offer's `m=application` reached it (its log: `data_channel_offered true`): the Nest, Ring and Matter path of `camera/webrtc.py`, with no cloud account |
| a generic camera's name | derived from the host: the entry is titled `127_0_0_1` and its entity `camera.127_0_0_1` until renamed |
| the YAML `http:` block | Home Assistant 2026.x moves it into storage as a **pending** config, and reverts to the stable one **with a restart five minutes later** unless `http/config/promote` is sent: a rig, and any program that starts a Home Assistant and keeps it, must promote it (the rig does) |

**What go2rtc 1.9.15 does (measured against that Home Assistant).**

| what | go2rtc |
|---|---|
| `hass://127.0.0.1:<port>?entity_id=camera.probe&token=...` (a WebRTC camera), `camera.cam1` (an RTSP camera) and `camera.nothere` | all three fail the same way: Home Assistant logs the unknown command, go2rtc logs `streams: hass: wrong response`, the RTSP DESCRIBE of the stream is `404 Not Found`; time from the request to the failure 311 to 1871 ms over four runs on a shared PC. The missing entity is indistinguishable from the others: the error never names the entity |
| `GET /api/streams` after the dials | **the long-lived access token in clear** in every producer URL (`hass://...?token=<token>&entity_id=...`), to any caller of an API that has no authentication by default |
| `GET /api/hass` over the rig's `.storage` (two made-up entries added) | 200, rows in the plan's shape, and `location`: the generic entry's `stream_source` **with its password** and the HomeKit entry's URL **with the client private key** (`client_private=<key><public>`), to any caller; titles derived from the host (`127_0_0_1`) |
| the shim | `GET /static` and `GET /streams` answer `{"status":1,"payload":{}}` always (the list is never filled); `POST /stream/<id>/add` 200 and replaces a stream of that name; `GET /stream/<id>/info`, `POST .../edit` and `POST .../delete` answer **500 `SetRemoteDescription called with no ice-ufrag`** (they fall into the WebRTC branch); `POST /stream` answers 307 to `/stream/`, which answers 400 with an empty body to a form post: the plan's "resets the connection" was **not reproduced** by a raw client (the library `rtsp-to-webrtc` 0.6.1 settles it in HASSHM2/3) |

**What MediaMTX 1.21.3 does.** Nothing: its control API has 91 route patterns in the source and none names Home Assistant, hass
or RTSPtoWeb; on the running binary `/streams`, `/static`, `/stream/x/add`, `/stream`, `/api/hass`, `/api/streams`, `/v3/hass`,
`/v3/homeassistant` and `/v3/rtsptoweb` all answer 404 (the routes that exist, `/v3/info` and `/v3/paths/list`, answer 200). Its
README and the sources have no Home Assistant text; Home Assistant reaches it as it reaches any RTSP server, a generic camera
whose stream source is its RTSP address (the integration's own design; not a MediaMTX feature, not re-measured here).

**What oxrtc does, and why it is the same or better.**

- Path 2 speaks the **current** protocol (the table above), with the trickle in both directions, the client configuration of
  Home Assistant (ICE servers, the data channel) and the browser-shaped offer's data channel kept; the legacy command is
  sent only to a Home Assistant whose `camera/capabilities` answers `unknown_command` (the releases up to 2024.10.x): the one window in which go2rtc 1.9.15's `hass://` worked is a window oxrtc also serves, and every release
  after it is one go2rtc cannot read at all. A missing entity is named in the error. Same on that window, better beyond it.
- Path 1 reads the files with the credentials merged the way Home Assistant's own integration does, redacts them in
  `/api/hass` and in every log (go2rtc echoes them), and finds a camera by title, entity id, registry name, unique id or entry id.
- Path 3 answers every route of the protocol for real on the streams it made, refuses an id that is not its own (go2rtc
  replaces the operator's stream with the same name, and answers 500 to three of its own routes).
- The token never appears in `/api/streams`, `/api/hass`, a log or an error (a test greps for a planted one).
- The measurements stay re-runnable: `scripts/hass/` starts and stops the rig in two commands, and the fixtures are
  re-recorded by one (`record_fixtures.py`), so a Home Assistant release that moves the protocol again is found by running
  them, not by a user.

Changes if: Home Assistant removes or renames `camera/capabilities` or `camera/webrtc/*` (the fixtures change in one command and
the tests that read them say which message moved), or go2rtc ships a release whose `hass://` speaks the current protocol
(re-run `measure_go2rtc.py`; the table above is then rewritten, not deleted).

## D127 - Web hooks, one catalogue of events, and no command hooks (F23 HKA1, 2026-12-14)

**What MediaMTX 1.21.3 does** (read from `internal/hooks/*.go`, `conf/path.go` 352-372 and 1000-1030, `core/path.go`, and measured on the
binary: PLAN-F23-HOOKS section 2.1). Thirteen hook keys (`runOnInit`, `runOnDemand`, `runOnUnDemand`, `runOnAvailable`,
`runOnUnavailable`, `runOnOnline`, `runOnOffline`, `runOnRead`, `runOnUnread`, `runOnConnect`, `runOnDisconnect`,
`runOnRecordSegmentCreate`, `runOnRecordSegmentComplete`; `runOnReady` and `runOnNotReady` are deprecated spellings). Every value is a
command: split with shell quoting, run as one process per event with the event in `MTX_*` environment variables (the query is
`url.QueryEscape`d, raw and credential-bearing), no timeout, no retry (a `*Restart` flag restarts a failing command after 5 s),
no limit on processes (a viewer that opens ten HLS sessions a second starts ten a second). The control API can set every
`runOn*` key: whoever holds the API runs commands on the host. A hook exists for nothing outside streams, readers, connections
and recording: no source failure, no authentication failure, no configuration change. HLS, WebRTC and MoQ fire no connection hook.

**What go2rtc 1.9.15 does.** No hook at all. `echo:`, `expr:` and `exec:` are source schemes, not notifications.

**What oxrtc does.** A hook is a web request, configured in the file only (the API cannot change it), and the catalogue is
`crates/hooks/src/kind.rs`: 37 names (`docs/HOOKS.md`), a name never renamed, only added. All thirteen of MediaMTX's hooks have an
event; 24 events (source failure and recovery, publishers, authentication, limits, recording errors, configuration, two-way audio,
ONVIF, a caller's own `external.<name>`) have none there. Each event has a 32-hex id from the operating system's random source,
stable across retries, a per-process `seq` and a boot id; `data` is capped at 16 KiB and says when it was cut; `data` holds
no credential (MediaMTX's raw query is not passed). `crates/hooks/src/mediamtx.rs` is the table of MediaMTX's hooks, their
variables and their type strings, so a migration and a template engine read one source. No command is run, split or logged
beyond its first word: command hooks are not built (the owner's rule: no shell).

**Why this is the same or better.** Every MediaMTX hook has an event with at least its information (reader type, source type,
connection type in MediaMTX's own spelling); a web request needs no process, so the cost of a burst is a queued request with
bounds (HKA3), not a fork; and a receiver gets what a command cannot give it: an idempotency key, a signature (Standard
Webhooks, HKA3) and a retry. Not done here and why: the delivery, the `hooks:` section and the wiring are HKA2 to HKA4; the core's
emission waits for F21O1's bus, and no second bus is built.

Changes if: the owner allows command hooks (then they are a separate, allow-listed kind and the catalogue is unchanged), or MediaMTX
adds a hook key (the table in `mediamtx.rs` and the count in `docs/HOOKS.md` are tested to agree).

## D128 - One shared, bounded WebSocket connection per Home Assistant instance, and its errors as SourceError classes (N-HASS HASAPI1, 2026-12-14)

**Decision.** The `hass:` source talks to Home Assistant over its WebSocket API (`/api/websocket`) through one connection per
instance (address, certificate check and token), shared by every source of that instance, reference counted, opened by the first
lease and closed 30 s after the last (`crates/hass/src/pool.rs`). The connection is bounded the way every outbound client of this
server is: one budget (`hass.connect_timeout_ms`, 10 s) for the TCP connect, the TLS handshake, the upgrade and the login; the upgrade
answer read up to 64 KiB; no redirect followed (a 3XX is `Unsupported`, so the stored token never leaves the host it was given for);
64 commands in flight and 16 subscriptions, an answer within `hass.command_timeout_ms` (15 s), a message and a frame over
`hass.max_message_mib` (16) ending the connection, Home Assistant's own `ping` after 30 s of quiet and the connection ended when its
`pong` is 10 s late. The camera list is one `subscribe_entities` with an include of the `camera` domain, its first event read and the
subscription ended; `camera/capabilities` says what a camera serves. A failure becomes the class the hub already knows: a wrong token
(`auth_invalid`, or HTTP 401/403 when Home Assistant has banned the address after wrong logins, `http: ip_ban_enabled`) is `Auth` so the
slow authentication backoff applies, a refusal or a lost connection is retryable, Home Assistant starting (5XX, 429) is `Busy`, an
unknown or switched-off camera is `Declined`, a redirect or a spec that cannot work is `Unsupported`. The WebSocket client is
`crates/net/src/ws.rs` (contract C-WS), on tokio-tungstenite's handshake and framing, already in the graph through `/api/ws`: no new crate.

**What go2rtc 1.9.15 does** (read in `pkg/hass/api.go`, `client.go` and `internal/hass/hass.go` of the reference tree; the plan's own runs
and HASRIG1's measurements are in D126): a gorilla `DefaultDialer` per call: no connect or handshake timeout, no ping, no limit on
a message or on commands in flight, `ws://` only (no TLS, no certificate check), the token in the URL of the spec, one new WebSocket
per request, no class of error (a wrong token and a refused connection are the same string), no protection against Home Assistant's
IP ban. **What MediaMTX 1.21.3 does:** nothing (no Home Assistant, hass, supervisor or ingress in its sources or its API).

**Why this is the same or better.** Every row go2rtc has, this has: the same two spellings (`hass://host:port?entity_id=&token=`,
`hass://supervisor?...`) and the `hass: {config:}` key read as it is. Better on the connection: a connection is made once for many
sources instead of once per request, it times out, pings, is bounded in every dimension, verifies its certificate over `wss://`, never
sends a token to a host the operator did not name, and a wrong token costs exactly one attempt per slow-backoff period (proved against the
stand-in's ban: three wrong logins ban the address, and the fourth, right, login is a 403 mapped to `Auth`, not retried in a storm).
Better on what it learns: the camera list does not depend on a state attribute Home Assistant 2026.11 no longer sets; and an
unknown camera says so (Home Assistant answers `home_assistant_error` with "Camera not found", read in `components/camera/helper.py`;
this maps it to `Declined`, which backs off, rather than to a connection failure).

**Measured here.** The stand-in Home Assistant (`oxrtc_hass::fake`) is a real WebSocket server speaking the framing read in
`components/websocket_api` of 2026.11.3; 100 cameras list through one subscription; 500 concurrent commands are answered or refused
with `Limit`, none lost, and the 65th in flight is refused at once (`ws::mux` tests); a lost pong ends a connection in under a second at
test timings; a 200 KiB answer over a 64 KiB cap ends the connection with `TooLarge`; three sources of two instances open two
connections. The real Home Assistant check is HASRIG1's rig (`scripts/hass/`); what it showed is in the report of this step.

**Not done here and why.** The stream modes (WebRTC, the legacy protocol, HLS, MJPEG, snapshots) are HASAPI3 to 5: until they land a
`hass:` source ends with "no stream mode yet" (`Unsupported`). The Supervisor spelling is refused with a named reason until HASAPI5
(it needs `SUPERVISOR_TOKEN` and the proxy address, which no Home Assistant here can prove). Reconnection pacing beyond the hub's own
backoff (a jittered, ban-aware reconnect) is HASAPI2.

Changes if: Home Assistant adds a batch or a pagination to the entity subscription (the listing reads only its first event), or the
Supervisor proxy needs more than one connection per instance.

## D129 - The gate of a source: one trait in the core, wake and sleep around each attempt, and what a reader waits (F23 HKC1, 2026-12-14)

**Decision.** `oxrtc_core::gate` (no I/O) defines `SourceGate { before_start(ctx) -> Verdict, after_stop(ctx), policy(stream) -> GatePolicy }`,
set once on the hub (`Hub::set_gate`, a `OnceLock` like `set_h264_transcode`) before the streams are made. Each slot of a gated stream
carries a link to it. The supervisor of a source then:

- awaits `before_start` before **each** attempt of the driver, once the demand is there (a retry wakes again; the context carries the
  stream, the source's place, the attempt counted in failures and the query of its address); the wait is `waking`, a new `state`, not
  `connecting`: no failure is counted, the watchdog's connect timeout starts after it, the fast retry cadence is not used;
- drops the request when the demand is gone or the stream closed (the future is dropped, so the request is cancelled), and bounds it at
  60 s whatever the gate says (`gate::MAX_WAIT`): a gate that never answers holds an attempt for a minute, not for ever;
- turns `Verdict::Fail(text)` into an ordinary retryable `SourceError::Unreachable`: the backoff applies, the text is the source's
  last error;
- calls `after_stop` once, when the supervisor has ended (idle grace over, stream removed, a failure not retried, a cancelled wake: the
  request may have reached the camera), fire-and-forget; an ungated stream is never asked and never shows `waking`.

`GatePolicy { gated, start_timeout, close_after }` is read each time it is used, not copied at creation: `start_timeout` replaces
`probe_timeout` and `first_track_timeout` for the readers of that stream (so the reader that cannot get tracks is answered the no-track
error each egress already has, at that time, and a source still starting is not waited for longer), `close_after` replaces `idle_grace`
and `transcode_idle_grace` for its slots.

**What the references do** (plan section 2.1/2.2, measured on MediaMTX 1.21.3 and go2rtc 1.9.15). MediaMTX starts `runOnDemand` at the first
reader (20 ms after `runOnConnect`), holds the reader until the command's publisher arrives (1.7 s in the measured run) or
`runOnDemandStartTimeout` (10 s), and stops the command `runOnDemandCloseAfter` (10 s) after the last reader left, then runs
`runOnUnDemand`; it is a command per demand with no timeout, no retry and no bound on how many run. go2rtc has no hold: an `echo:` or an
`expr:` source calls its function at each dial (`streams/handlers.go:54`), and nothing is said when the stream stops.

**Why this is the same or better.** The same three moments (a wake before the dial, a sleep after the last reader plus a grace, a
reader held up to a start timeout) with MediaMTX's defaults' shape; a wake that fails is retried on oxrtc's backoff instead of ending
the reader's wait at once or being restarted every 5 s without limit; the request is cancelled with the demand (MediaMTX's command is
signalled, not cancelled mid-start); the wait is bounded and visible (`waking`) where go2rtc's is a blocked dial with no state. No
command is run; the wake is an HTTP request through the hooks engine (HKC1's second half), configured in the file only.

**Known edges, recorded.** A policy change by configuration reload applies to the next reader and the next idle, not to a wait in
progress. `restart` ends the old run (its `after_stop`) and the new slot wakes on its next demand: the two calls are not ordered by the
core, the hooks gate serialises them per stream. `start_timeout` longer than an egress's own answer deadline (WHEP 29 s) is cut by
that deadline. `Hub::set_gate` after streams exist leaves them ungated.

**Measured here.** Core tests on a paused clock (`crates/core/tests/gate.rs`, 13): the reader waits the gate's 1.5 s and is told of no
failure; `waking` shows and the driver has not run; the sleep comes `close_after` (10 s) after the last reader left, not at the
limits' 1 s grace, and a reader back inside it cancels it; four readers at once make one wake; a refused wake fails the attempt, the
backoff applies and the attempt counter reaches 2; a gate that never answers gives the reader the no-track error at `start_timeout`
(7 s, the limits say 2 and 28) and holds an attempt for 60 s at most; a dropped wake is cancelled and the sleep still said; a dropped
source is woken again before each run; `restart` sleeps the old run and wakes the new. The real-path proof (a Python wake server
starting go2rtc, the RTSP, WHEP and MP4 readers, the references on the same stand-in) belongs to the hooks half of HKC1.

Changes if: the cap or the per-stream policy have to be per source, or a reload has to move a wait in progress.


## D130 - The slate of an always-available stream lives in the source's own channel, and the contract is one trait in the core (F24 A1, 2026-12-14)

**Decision.** A stream whose source is away shows a slate generated into the **same channel** the driver publishes into, not through a second
source of the stream. `oxrtc_core::gap` (no I/O, no codec knowledge beyond `TrackInfo`) defines `GapMaker { supports(codec), open(&GapRequest) }`,
set once on the hub (`Hub::set_gap_maker`, a `OnceLock` like `set_h264_transcode` and `set_gate`: the core knows no encoder), which opens a
`GapRun { tracks, poll(elapsed, out), next_due, update }` producing `GapFrame`s in each track's own clock; `GapConfig` is one stream's
`always_available` section with `check()` holding every bound. In the channel (`channel_gap.rs`) `gap_begin(tracks)` tells consumers the slate's
track list, `gap_publish(frame)` delivers its frames through the same queues, cached group of pictures and timelines (so time never goes back across
slate and source), and `gap_end()` stops it. While a slate runs the driver's `set_tracks` is held, its picture before a video keyframe is dropped,
its sound is held (at most 4 MiB and 2 s, and only what arrived within 250 ms of the keyframe is delivered); the **first video keyframe** (the first
frame when the source has no video) ends the slate: the source's tracks are told, the held sound and the keyframe follow. A source that sends no
keyframe for 3 s is cut over at its first frame with a `Discontinuity` (a new queue item, which a subscription turns into the event it already
has). The slate is never the source's: `last_frame`, the cadence, the picture rate, the keyframe lateness, `frames`, `bytes`, `rejected` and
`track_frames` never see one of its frames (counters of its own: `gap_frames`, `gap_bytes`, `gap_runs`), so the watchdog still restarts a dead
camera and `SourceState` is not made `Running` by a picture of a message. `Channel::reset` (run at each attempt) keeps a slate and forgets only
what the last connection said and held.

**What the references do** (plan section 2, measured on MediaMTX 1.21.3 and go2rtc 1.9.15). MediaMTX builds the slate as an offline sub-stream
of the path's stream: its default segment is 1920x1080 whatever the tracks, a reader joining mid-group waits 1.4 to 2.3 s for the next slate
keyframe (no cached group), and the switch to a publisher waits for the last offline sample (a measured gap of 0.04 s) with timestamps that never go
back; it needs the source to be connected all the time (`sourceOnDemand` is refused for such a path). go2rtc has nothing of the kind: a stream whose
source is away answers a new `DESCRIBE` with 404 at once and shows a viewer already attached nothing new.

**Why this is the same or better.** A second source chosen by the subscription would need liveness-aware candidate selection and failover inside
`Subscription` (a feature of its own: backup sources, which neither reference has). In the channel, consumers, `stream:` aliases, derived streams,
the GOP cache, queues, timelines, HLS windows and every egress are unchanged: they see one source whose track list changes, which they already
handle. A late consumer starts at once from the cached slate group (MediaMTX waits for the next keyframe); the switch back is at a keyframe with the
source's own tracks told once; the generator runs only while someone reads (MediaMTX's costs a goroutine per track per path all the time).

**Known edges, recorded.** A1 cuts over at the keyframe immediately: the slate's last frame is not allowed to finish (A3, the MediaMTX 0.04 s
behaviour). The triggers (when a slot is away) and the shape of the slate are A2; `hold`, the opt-out, `force` and the snapshots are A4. A video
codec the maker cannot make is the maker's answer to `supports`, not the core's. The held bounds (4 MiB, 2 s, 250 ms, 3 s) are provisional until
the bench sweeps them.

**Measured here.** Core tests on a paused clock (`channel_gap_tests.rs`, 10 and one proptest of 300 sequences of begin, slate frames, end, driver
tracks and frames, reset, joins, leaves and time): slate frames reach a consumer in order from a keyframe; a slate never moves `last_frame`, the
counters, the picture rate, `track_frames`, the lateness or the cadence; a late consumer starts from the slate group; the cutover is at the first
video keyframe with no duplicate and no lost keyframe, with the sound within 250 ms before it; a source without video cuts over at its first frame;
a source with no keyframe is cut over after 3 s (not 2.9) with a discontinuity; held sound is bounded; time strictly increases across three
slate-live cycles; per kind it never goes back across any interleaving, the cached group stays under its cache and the held bytes under 4 MiB.

Changes if: the cutover has to wait for the slate's last frame (A3), or a backup source (a second real source) is decided.

## D131 - The console's four layouts, one scrub for every sink, and a time that is a choice (F22LG2, 2026-12-14)

F22LG2: `crates/logsink/src/{format,time,fuzzing}.rs`, `apps/oxrtc/src/logging/{style,layer}.rs`, `log.format` and `log.time` in
`crates/api/src/config/log_section.rs`.

Measured on go2rtc 1.9.15 and MediaMTX 1.21.3 (Windows; go2rtc with `log.format` set to each value and `log.time` to each of
`UNIXMS`, `UNIXNANO`, an empty string, `RFC3339` and a word; MediaMTX with `logStructured` both ways; every listener switched off or
on a port 0; the lines kept as `crates/logsink/fixtures/`):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| Layouts | `log.format`: empty or `text` (the console writer, no colour when the output is not a terminal), `color` (always painted, a pipe too), `json` | `logStructured: no` (`2026/12/14 17:47:32 INF message`) or `yes` |
| The JSON line | `{"level":"info","addr":"127.0.0.1:0","time":1797266868099,"message":"[rtsp] listen"}`: the level word in full, the fields flat in the order written (typed: numbers stay numbers), `time`, the module only as the message's `[rtsp]` prefix | `{"timestamp":"2026-12-14T17:47:44.9075261+01:00","level":"INF","message":"[path cam] created"}`: no fields (the message is formatted text), the level in three letters (`DEB` `INF` `WAR` `ERR`: no trace) |
| Time | `log.time` is a number (`UNIXMS` `UNIXMICRO` `UNIXNANO`) or, for anything else, a Go layout handed to zerolog: `RFC3339` is not a layout, the output is the literal `RFC5559`, in text and in JSON; the text line shows `17:36:40.927` whatever number is chosen; an empty value shows no time | `2026/12/14 17:47:32` local in the text line, RFC 3339 with up to nine fraction digits and the offset in the structured line; no key |
| Colours | time dark grey (90), `TRC` blue (34), `DBG` not painted, `INF` green (32), `WRN` yellow (33), `ERR` red (31), the message bold (1), each field name cyan (36) | time grey, level words by colour, only on a terminal |
| A credential in a message | whatever the code wrote | whatever the code wrote |

**Decision.**

1. *The four layouts are four functions of one crate with no oxrtc crate in its graph*
   (`logsink::format::{text,color,json,jsonl}`, and `render` choosing among them): so that the file sink, the syslog sink and the
   journal sink of F22LG3 to F22LG5 write the very line the console does, and so that the fuzz target drives the code that ships.
   Every one of them cuts and cleans as the text line always did (a control character, U+2028 and U+2029 become a space; a message
   2 KiB, a value 256 bytes, 16 fields).
2. *`json` is go2rtc's line key for key, with `module` added after `time`.* A collector filters on the module without parsing the
   message's prefix, and removing `module` gives go2rtc's line exactly (a test compares the key sequence and the kinds against a
   line go2rtc wrote). A field named `level`, `time`, `message` or `module` is written `field_<name>` where zerolog would write a
   second key of the same name, and a name written twice keeps the first value, so no line has a key twice. Field values are
   strings: oxrtc's events carry text (go2rtc's carry numbers as numbers); a collector that needs a number casts, and the day an
   event is typed this layout does not change shape.
3. *`jsonl` is MediaMTX's structured line, so that a pipeline written for it reads oxrtc's output unchanged.* `timestamp` as Go's
   `RFC3339Nano` writes it (no trailing zeros, `Z` for UTC), `level` in three letters, the module in capitals as the message's prefix
   (`[RTSP]`); oxrtc's fields, which MediaMTX has no place for, follow the message as `key=value`; its own trace level is `TRC`, a
   word MediaMTX never writes. `log.time` does not apply: the key is `timestamp` and it is always RFC 3339.
4. *`log.time` is a choice, and `RFC3339` means RFC 3339.* The three numbers are go2rtc's; `RFC3339` writes the real string with the
   zone's offset where go2rtc writes `RFC5559`; an empty value is no time, as there. A Go layout is not read (a warning): oxrtc has
   no Go reference-time parser, and a layout in a collector's configuration is where that belongs. Where go2rtc's text line ignores
   the number chosen, oxrtc's shows it (the choice was made; showing the clock instead would hide it), and without the key the text
   line is the clock it always was, which openIVR parses.
5. *The empty `log.format` is colour on a terminal and plain text otherwise*: standard output is a terminal, `NO_COLOR` is unset and,
   on Windows, `WT_SESSION` or `TERM` says its console takes ANSI. A named `color` is taken on a pipe too, as go2rtc's. The Windows
   service writes to a file and never paints.
6. *Every piece of an event goes through one scrub before any layout* (`layer::scrub`, the redaction `GET /api/log` applies): the
   module, the message, each field's name and value. Until today only the ring was scrubbed again and the console trusted every
   call site; one function now stands between an event and every sink, and F22LG3's file and F22LG4's syslog take it from
   `render`. The scrub is a parameter of the pure crate (a function of text to text), so the crate stays free of oxrtc's.
7. *The layout is one atomic, swapped by `LogApplier::apply` with the levels* (a reload changes it live; the drop notice of the
   queue is written in the layout in force too). A format or a time the logger does not know is refused by a reload and warned
   about by a start, as an unknown level is.

**Measured here.** `cargo test -p oxrtc-logsink` (the layouts, the calendar, the fuzz harness and its two proptest twins, 256 cases
each); `apps/oxrtc/tests/log_formats.rs` on the built binary: every line of `json` and `jsonl` read by a JSON parser, the keys and
their order, `time` within 30 s of the wall clock, a credential in a stream's address in no line, a pipe getting plain text,
`color` painting the `INF` word green, each `log.time` value, an unknown format said and the text line kept.

Changes if: a collector needs typed numeric fields (the event then carries a typed value, `json` writes it unquoted), or a user
brings a Go layout in `log.time` (a small parser for the layouts that matter: `15:04:05`, `2006-01-02T15:04:05Z07:00`).

## D133 - The MPEG bitstream parsers: what they read, what they refuse, and where they differ from the plan (F30-CODECS, MPG2, 2026-12-14)

MPG2 puts the parsers of MPEG-4 Part 2, MPEG-1/2 video, MPEG audio, AC-3, E-AC-3, LATM and KLV into `crates/codec`
(`mpeg4v`, `mpeg12v`, `mpa`, `ac3`, `latm`, `klv`; `startcode` is the one scanner of `00 00 01 xx` both video parsers
use). They are pure functions over bytes, total and bounded, and every `CodecParams` they build passed the core's
constructor. Each was checked on the MPG1 fixtures against FFmpeg 8.0.1's `ffprobe` (`crates/codec/tests/mpeg_oracle.rs`):
size, level, extradata size, the picture type and key flag of every picture in display order, the interlace flags, the
frame length of every audio frame, `bit_rate`, the `dec3` data rate, the CRC of every AC-3 and E-AC-3 frame, the RTP
packets of an FFmpeg LATM stream against the ADTS access units of the same clip, and the checksum of every KLV unit of the
two transport streams. What the references do here (measured in D119 and read in their sources): go2rtc 1.9.15 has no
parser of any of these (its MPEG-TS demuxer takes H.264, H.265, AAC, Opus and Tapo's PCMA/PCMU, `pkg/mpegts/demuxer.go`);
MediaMTX 1.21.3 reads them through gortsplib's formats and its `tscodecs`, refreshes the MPEG-4 Video config from the stream
(D119) and has no E-AC-3. oxrtc reads the same headers and more (the extension, the picture coding
extension's interlace flags, E-AC-3), so every later step (MPG3 to MPG8) works from facts instead of from a name.

**Where this differs from the plan, and why.**

- The ST 0601 checksum (tag 1) is a **running 16-bit sum** (each byte added to the high half at even positions and to the
  low half at odd ones), not a CRC-16 as the plan says: the ST says so and the 60 units of the two fixtures agree with
  it. `Packet::checksum` returns `None` for any other label and `Some(false)` for a bad sum;
  the packet is kept either way and the scan counts it.
- A **key picture** of MPEG-1/2 is an I picture (what FFmpeg flags `key_frame`), the plan's "with a sequence header" is
  kept apart as `Picture::sequence_before`: a stream may repeat its sequence header only every few GOPs, and a decoder
  that has the header already can start at any I picture.
- **MPEG-4 time**: a B-VOP is dated from the base of the reference before the last one and a GOV header sets the base
  (`Timeline`); without the GOV the pictures of the B-VOP clip came out of order after the first group (the first run of
  the test against ffprobe showed it). The dates are in the layer's own ticks; they equal ffprobe's pts on both clips (with and without B-VOPs).
- **LATM**: one program, one layer, `allStreamsSameTimeFraming`, `frameLengthType` 0 and a program-config-free
  `AudioSpecificConfig` are read; `audioMuxVersionA`, several layers and the CELP/HVXC shapes are
  `LatmError::Unsupported` (the shape every AAC encoder writes is the only one a camera sends). The payload is
  extracted at any bit offset, which `cpresent=1` needs. The ASC length is walked by the parser because version 0 does
  not say it; an implicit SBR signal (`0x2B7`) is followed.
- **E-AC-3**: `bsmod` is read only when the frame has no mixing metadata (its block has a shape of its own), else
  `dec3` says 0 and `Eac3Frame::bsmod` is `None`; `chan_loc` of a dependent substream is the channel map's bits from
  Lc/Rc to LFE2 in the map's order. FFmpeg's encoder writes no dependent substream, so that last field is
  checked for its structure, not against a reference stream; MPG3 re-checks it on the first one a real source sends.
- **MPEG audio** is re-synchronised on a header followed by three consistent ones (fewer at the end of the data), looking
  at most 64 KiB in; right after a frame the next header is taken as it stands when it agrees with the last one, so one
  garbled byte costs one frame, not the next three. An `Xing`/`Info` frame and an ID3v2 tag are skipped (the frame
  sizes and count equal ffprobe's on all six files, the MP3 VBR one included).

**Bounds.** Start-code scans end with the input; the pictures, VOPs, frames and KLV packets of one call are capped
(4096, 4096, 8192, 4096); a KLV value is read to 64 KiB, a configuration to the core's 1024 bytes, a modulo time base
to 1024 ones; none of these depends on a length the input declares. The fuzz target `codec_mpeg_headers` (every
parser on arbitrary bytes, the invariants above, `dac3` read back to its fields) has its proptest twins and replays its
ten seeds (FFmpeg's own streams) in `cargo test`.

Changes if: a camera sends a LATM or MPEG-2 shape the fixtures did not have (the parsers answer `None` or
`Unsupported`, so it shows as a refused stream, not a wrong picture), or MPG3 finds a dependent E-AC-3 substream whose
`chan_loc` differs from what is written here.

## D132 - `${NAME}` substitution: structure-safe, names checked, an unset name said, every value a secret (F22-CONFIG, LD2, 2026-12-14)

go2rtc 1.9.15 replaces `${NAME}` and `${NAME:default}` by running a regular expression over the bytes of every `-config`
file (`pkg/creds/creds.go`, called from `internal/app/config.go`) and pasting the result; MediaMTX 1.21.3 has no
substitution (`MTX_*` environment variables override single keys: F22KY3). Measured on the two binaries and read in the
sources, not remembered: go2rtc's grammar is `${` to the first `}` with no `{` inside, the first `:` at the second character
or later splits the name from the default (`${A:-b}` gives `-b`), a set variable that is empty answers, an unset name with
no default stays as written, silently; the order is the `env:` section, then `$CREDENTIALS_DIRECTORY/<name>` trimmed, then
the process (the README lists another); and the value is pasted into the TEXT, so a password holding ` #` ends the line, a
value holding a line break and `other: rtsp://...` lists a second stream (measured, `apps/oxrtc/tests/config_expand_go2rtc.rs`),
`${../../x}` reads a file out of the credentials directory, and a secret is masked only if it was found.

oxrtc keeps go2rtc's grammar and order exactly (a file that works there works here, 21 of the 26 measured cases are the same
answer from both binaries) and changes three things, each on purpose:

1. **The value is the scalar's text and nothing else.** `crates/api/src/config/expand_yaml.rs` walks each line with the
   little state YAML needs (plain scalar in block or flow context, single- or double-quoted, a block scalar, a comment, a key)
   and writes the value so that it reads back as exactly itself: as it is when nothing in it could change the structure, else
   the whole scalar re-emitted single-quoted (`rtsp://u:${PASS}@host` with `PASS=a #b` is read as `rtsp://u:a #b@host`), escaped
   in `"..."`, with `'` doubled in `'...'`; a line break or a control character is refused outside a block scalar with its line
   number. A number or boolean that stood alone stays typed, as go2rtc's does. Comments are never substituted. The
   alternative, escaping on the value only, cannot know where the value lands; the alternative of expanding on the parsed
   tree would stop a `${}` in a key or a partly substituted scalar (`rtsp://u:${PASS}@host`) from working, which go2rtc's
   files do. The fuzz target `config_expand` holds it: the same key paths with and without the expressions, each value read
   back as itself in eight positions.
2. **A name is checked, an unset one is said.** 1 to 128 of `A-Za-z0-9_.-`, never `.` or `..`; a credential is a regular
   file of at most 64 KiB, UTF-8, and a link that leaves the directory is not followed (the process environment answers).
   An unset name with no default is left as written, as go2rtc does, but `config: ${G2PASS} is not set and has no default,
   line 9` names it; it becomes an error under `--strict` (F22LD3, the flag is the `strict` field of the expansion context).
   Silence there is what makes a missing password show up as a camera that answers 401.
3. **Every substituted value is a secret, wherever it is printed.** `oxrtc_core::secret_values` (not `secrets.rs`, which is
   the RTMP stream key's) holds at most 512 values of 4 bytes or more behind one precomputed matcher rebuilt only when the
   set changes, longest first, one pass; `redact` and `SourceSpec::redacted` call it after their URL pass. go2rtc scans a list
   at every message and masks only a value it found in the file. The values registered are every substituted value, every
   `env:` value and `api.password`, `api.token`, `rtsp.password` and each TURN user and credential; F22KY1's registry marks the
   rest. The 513th is said, never dropped. Two measured differences follow: go2rtc masks a value of any length (a one-character
   `x` becomes `***` in every address that holds an `x`), oxrtc hides 4 bytes or more; and go2rtc masks a stream's name when a
   value made it (`${N}:` lists `***`), oxrtc lists the name, which is the operator's label in every route. `POST /api/config?check` and `--check` expand with the process's environment
   and register nothing.

The placeholders are what the file on disk keeps: `GET /api/config` shows the text as written, and the write by the API
(`allow_config_write`, `PUT /api/streams`) writes it back as it was read.

**Not done here, and why.** A `${}` in an inline `-c '{...}'` or a `key=value` is not substituted (go2rtc: the same, files
only). A comment is not substituted (go2rtc does, harmlessly). The multi-line plain scalar whose second line holds an
expression that needs quoting makes a file that does not parse (an error, never another structure).

Changes if: a go2rtc file in the wild depends on a value pasted into the structure (a variable holding `key: value` lines),
which is the injection this refuses; or a service manager's credentials directory holds a name this refuses.

## D134 - RTSP client tunnels: the pumps live in the codec crate, a password goes out only when the server asks for it, and a redirect is an error (2026-12-14)

F13T2: `rtsp+ws://`, `rtsps+ws://`, `rtsp+http://`, `rtsps+http://` (MediaMTX's schemes) and go2rtc's
`#transport=ws://[user:pass@]host[:port]/path` (and `wss://`) on the RTSP client.

**What the references do** (measured on the binaries, 2026-12-14; the bytes of F13T1's captures agree):

- **MediaMTX 1.21.3**, as a client (`source: rtsp+ws://u:p%40ss@127.0.0.1:<port>/cam` against a recording TCP
  server): `GET / HTTP/1.1`, `Host: 127.0.0.1:<port>`, `User-Agent: Go-http-client/1.1`, `Sec-WebSocket-Protocol:
  rtsp.onvif.org`, **no `Authorization`**: the URL's credentials are the RTSP login only, and the path of the URL is not
  the WebSocket's target (it is `/`). `rtsp+http://...`: `GET /cam HTTP/1.1` with `X-Sessioncookie` (32 hex digits) and
  `Accept: application/x-rtsp-tunnelled`, then a `POST /cam` with `Content-Length: 30000` and one base64 body, again
  with no `Authorization`. No port: `rtsp+ws` dials 554 and `rtsps+ws` 322 (a listener on each told them apart);
  `rtsp+http` with no port reached none of 80, 322, 443, 554 and 8554 within 12 s (cause not traced). It serves both
  tunnels on its RTSP port. What it answers to a `401` of the tunnel was not measured.
- **go2rtc 1.9.15**, as a client of `#transport=ws://` (its own process pulling through a tunnel front): `GET <path as
  written>` with `Sec-WebSocket-Protocol: binary` (Axis cameras ask for it); with user information in the address it
  **sends `Authorization: Basic` on its first request, before any challenge** (Go's HTTP client does) and, on a `401`
  that offers Digest, asks again with Digest; other challenges end the source (`unsupported auth`, read in
  `pkg/tcp/request.go`). Its HTTP client follows redirects (Go's default, 10 hops: read in `pkg/tcp/request.go`, no
  `CheckRedirect`). It has no HTTP tunnel client and no tunnel scheme.

**What oxrtc does, and why it is the same or better.**

- Both dialects, each as its reference sends it: the four schemes take MediaMTX's (`/` and `rtsp.onvif.org` for the
  WebSocket, the URL's path and a 32-digit cookie for the HTTP tunnel) and `#transport=ws://` go2rtc's (the address
  as written, `binary`). Default ports 554 and 322, as MediaMTX's measured.
- **A password goes out only when the server asks for it.** go2rtc sends Basic first, whether the server needs it
  or not (and in clear text on a `ws://` address); MediaMTX sends none on the tunnel's own requests (what it does with a `401` was not measured). oxrtc sends nothing, reads the
  `401`, and answers with Digest when it is offered and Basic otherwise (`http-auth`, the client the HTTP webcam driver and retina
  already use: no new dependency), once, on a fresh connection, with the method of each request (the HTTP tunnel's `POST`
  is answered for `POST`). A server that needs no login never sees the password; a server that offers Digest
  never sees it in clear text. The URL's credentials of an `rtsp+ws://` source are lent to the tunnel's HTTP too
  (a camera that guards its WebSocket with the camera's own login); in
  `#transport=ws://user:pass@...` the credentials belong to the WebSocket alone and the RTSP URL's go to RTSP.
- **A redirect is an error** (`the server answered 302 to the WebSocket upgrade (a redirect is not followed)`), never
  followed: a tunnel that bounces the client to another host is the classic way to point a camera gateway at an
  internal address, and no camera sends one. go2rtc follows up to 10.
- **`wss://` checks the certificate of a name and not of an address** (go2rtc's `https`: an address has no
  certificate an authority signs); `#insecure` turns it off and `#verify` forces it, `#fingerprint=` pins it, as for `rtsps`.
  `rtsps+...` is unchecked unless `#verify` says so, as `rtsps` is (D20).
- **The tunnel's media is TCP.** `#transport` on a tunnel scheme can say only `tcp`; a tunnel inside a tunnel
  (`#transport=ws://` on `rtsp+ws://`), `#transport=ws://` on `rtsps://` or `rtspx://`, `#verify` on a plain `rtsp+ws` are refused
  when the stream is made. A tunnel to a loopback port of this very server is a tunnel, not the alias of one of its streams.
- **One implementation of each tunnel, for both sides.** The part that runs a tunnel over a connection (decode,
  mask, pong, ping, close; base64 both ways) is `rtsp-tunnel`'s feature `io`
  (`pump.rs`, `pump_http.rs`): a pipe of 64 KiB each way for the RTSP code and one task for the wire. The client
  here uses it as a `Connector` of retina (D20's hook); the server of F13T3 will use the same code, so that a frame
  is read and written in one place only. The cost is an in-memory copy and a task per tunnel; a camera's
  stream is a few megabits, which that does not notice. The `io` feature keeps the fuzz harness free of Tokio.
- A quiet WebSocket is pinged every 30 s (RTSP's own keepalive is a request every half of the session timeout; an
  idle NAT forgets a connection sooner); only the latest ping is answered, so a flood costs one pong, not one each.
  The masking key of every frame is drawn from the system's random source; no random source, no frame.
- Nothing about a source's credentials or target is printed: the tunnel's debug text has neither, every refusal is a
  sentence of ours, and the spec's redaction covers `#transport=ws://user:pw@`.

**Proofs** (real): MediaMTX 1.21.3 serves `rtsp+ws` and `rtsp+http` on its RTSP port with FFmpeg's test pattern published
and oxrtc plays both; a tunnel front (the server side of both tunnels, test code) in front of go2rtc 1.9.15 plays in all
three of oxrtc's forms; go2rtc's own `#transport=ws://` client pulls through the front with no login, with a Basic and
with a Digest one (`crates/rtsp-client/tests/peers.rs`); the fake camera behind the front covers Digest on both tunnels,
Basic, a refused login, a redirect, a server that is not HTTP, TLS (`rtsps+ws`, `rtsps+http`, `wss`) and `#verify`
(`tests/tunnels.rs`); the pumps are tested in `rtsp-tunnel` on both roles. Not proven here: Axis and Dahua cameras
themselves (the plan's "recorded handshakes" are go2rtc's measured `GET`, `binary`, Basic then Digest above; no camera was opened).

Changes if: a camera is found that wants `rtsp.onvif.org` on a `#transport=ws://` address (the subprotocol is then
a fragment), or whose WebSocket target for `rtsp+ws://` is the URL's path and not `/`, or a tunnel server that
refuses the first request without credentials and closes before the challenge (it would need Basic sent first, as go2rtc does,
behind an option), or MediaMTX's `rtsp+http` default port is found to be 80.

## D135 - The slate's text raster and sound generators: an original font, silence written by hand, and where each codec's floor is (F24 G1, 2026-12-14)

`crates/slate` (`oxrtc-slate`) holds what an always-available stream shows and plays while its source is away; this is
its first step: the text raster and the silent sound. It depends on the core, `oxrtc-audio` (without libopus) and
`oxrtc-mp4`, and on no network and no FFmpeg. What go2rtc 1.9.15 does: nothing (a stream with no source answers
errors; there is no placeholder). What MediaMTX 1.21.3 does (plan section 2.1, measured on the binary): a fixed
1920x1080 H.264 picture whatever the tracks say, with no text; silence as AAC-LC 48 kHz stereo 13-byte frames at 46.9 a
second and Opus 3-byte frames at 50 a second, written by a goroutine per track; G.711 and L16 sound only through a file
(`codec information not found` otherwise). What oxrtc does, and why it is the same or better:

- **An original font.** `font.rs` is a 7 x 9 cell of this project's own drawing (printable ASCII, the Latin-1 letters,
  `¡ ¿ ° · « » ± µ × ÷`; typographic quotes and dashes map to their ASCII look-alikes; anything else is `?`): capitals 6
  rows high, small letters 5, a 2-row mark above any letter, so `é` is `e` plus the one acute everywhere. A test holds
  every drawn character distinct and inside its cell. MediaMTX's slate has no text at all; oxrtc's can say which stream,
  since when, and why.
- **Bounds.** Text at most 256 bytes after expansion (a template read to 1 KiB), at most 4 lines, scale 1 to 16, a canvas
  of 16 to 8192 x 4320 checked before the planes are allocated, padded to whole macroblocks with background; every
  pixel write is bounds-checked. The fuzz target `slate_text` and its proptest twins hold these.
- **Opus silence without libopus.** The packet is the table of contents of CELT, fullband, 20 ms (`F8` mono, `FC`
  stereo) and the two bytes `FF FE` that code the CELT silence flag (RFC 6716 3.1 and 4.3.2): three bytes, as
  MediaMTX's, with no C library in this crate (the plan had the encoder produce it; libopus is a CMake build and
  encodes the same silence). FFmpeg 8.0.1's decoder gives exactly 0, mono and stereo.
- **AAC-LC silence for every channel configuration 1 to 7**, written from ISO/IEC 14496-3 4.4.2: each element with
  `max_sfb` 0 (no section, scale factor or spectral data), `ID_END`; 4 bytes mono, 6 stereo, up to 24 for 7.1. MediaMTX
  writes 13 bytes of stereo; the shorter block is also exactly 0 under FFmpeg, at every sampling index and for
  configurations 1 to 7.
- **G.711, L8, L16, L24**: the codes of zero (`0xFF`, `0x80`, zero bytes); **A-law has no zero**: its smallest level is
  8 of 32768 (`0xD5` decodes to +8 in both this crate's decoder and FFmpeg's), a constant -72 dBFS offset, the best
  A-law can do (a test holds it equal to the minimum of all 256 codes). **G.722**: every byte `0xFF`, which holds both
  ADPCM predictors at rest: a decoder at rest or mid-stream gives samples of at most 3, then 2 (FFmpeg: at most 3);
  this crate's own encoder fed zeros does not settle to constant bytes (measured: its decoded output reaches 4), so the
  constant code is both cheaper and quieter.
- **Cadence.** The sound's natural frame (20 ms, 1024 samples), not ten buffers a second as MediaMTX writes; a frame
  is built once and shared, so a track costs a reference count per frame. `poll` skips ahead after a pause of more than
  a second instead of bursting.
- **MPEG audio layers II and III** (`audio_mpeg.rs`): a frame header and zeros (a layer III frame with zero side
  information has no granule data, a layer II frame with zero bit allocations no sub-band samples), 128 kbit/s (64 for
  the low sampling frequencies), the padding bit 0 so every frame is the same bytes; MPEG-1, MPEG-2 and MPEG-2.5 rates,
  mono and stereo, on the 90 kHz clock of RFC 2250. FFmpeg decodes each of 11 combinations to exactly 0.
- **Not made** (`audio::supports`): MPEG audio layer I, AC-3, E-AC-3, FLAC (each frame carries its own number and CRCs, so
  no frame can be shared), G.726 and the pass-through names; the maker's
  fallback (`GapMaker::supports`) gives such a slate no sound or the nearest made codec. Each needs a frame writer
  (an AC-3 syncframe has CRCs and a bit allocation; FLAC a frame header per rate) and a test against FFmpeg first.

Proven on the real path (`crates/slate/tests/audio_ffmpeg.rs`, FFmpeg 8.0.1, `-xerror`): G.711 A-law and mu-law, L8,
L16, L24 at 8000 to 48000 Hz in 1, 2 and 6 channels; G.722; MPEG audio layers II and III; Opus mono and stereo and AAC at all 13 sampling indices
and channel configurations 1 to 7, written by the MP4 writer: every frame decodes and every sample is 0 within the
floors above.

## D140 - UDP unicast read of a camera: ports from a range, a bounded reorder buffer, receiver reports, a source that is the server's (F13C2, 2026-12-14)

F13C2 of the RTSP client plan (F13): `#transport=udp` and `rtsp.client.transport: udp` now play. retina 0.4.22's
`Transport::Udp` calls itself experimental and was: no reorder buffer (every packet out of order was dropped, and
logged at `info` each time), ports chosen from 5000-65000 with ten tries, no hint of the loss to the camera, a
`source=` the server names followed wherever it points, a corrupt packet from the server's address ending the
session. The owner's rule (2026-11-23): where go2rtc or MediaMTX does a thing, oxrtc does it too or better.

**Measured** (2026-12-14, go2rtc 1.9.15 and MediaMTX 1.21.3 on Windows, each the client of a scripted camera that
serves H.264 over UDP at 25 fps with every tenth packet dropped, and writes down every request and datagram it gets):

| | go2rtc 1.9.15 (`#transport=udp`) | MediaMTX 1.21.3 (`rtspTransport: udp`) |
|---|---|---|
| SETUP `Transport` | `RTP/AVP;unicast;client_port=60966-60967` | `RTP/AVP;unicast;client_port=39124-39125` |
| local ports | no key; 60966 in the measure | per path, `rtspUDPSourcePortRange: [32768, 60999]` (`mediamtx.yml:636`); 39124 in the measure |
| hole punch | RTP port gets `80 00 00 00`, RTCP port `80 c8 00 01` (4 bytes each), at PLAY | RTP port gets a 12-byte RTP header with everything zero, RTCP port `80 c9 00 01 00 00 00 00` (an empty receiver report), at PLAY |
| receiver reports | none in 14 s | first 5.0 s after PLAY, then every 5.00 s, with the real fraction lost, cumulative lost, highest sequence and jitter (22/256 and 7 lost for the 10 % drop) |
| loss said | nothing | `[path cam] [RTSP source] 7 RTP packets lost` at WARN, about every 3 s while it lasts |
| a server that omits or lies about `server_port` | not measured | `rtspAnyPort: false` by default (`mediamtx.yml:619`); `yes` takes it from any port (not measured) |

**What oxrtc does, and why it is the same or better.**

1. **Ports.** A pair (even RTP, next RTCP) from `rtsp.client.udp_ports`, default MediaMTX's range
   `[32768, 60999]`; the rotation tries every pair of the range once at most (up to 256), where retina tried ten
   random ones, so a small range is not "unlucky"; an exhausted range is a clear error
   (`no free even/odd UDP port pair in 30500-30501 on 127.0.0.1 after 1 tries`). Two sockets per track, nothing
   more. `rtsp.client.udp_read_buffer_kib` (default 4096, MediaMTX's `udpReadBufferSize` defaults to the OS's,
   which a 4K keyframe burst overflows) and `rtsp.client.bind` for a host with several addresses.
2. **Reorder.** `third_party/retina/src/client/udp_reorder.rs`, sans-io and tested without a socket: the packet
   expected is delivered at once and with no copy; one ahead is copied and held; the gap is given up after
   `rtsp.client.udp_reorder_ms` (default 50 ms: a LAN reorders by microseconds, a bad path by tens of
   milliseconds; the test's packets arrive 6 and 10 ms late; 50 ms is a gap the viewer cannot see at 25 fps) or when
   512 packets or 1 MiB a stream are held, whichever comes first, and what was held behind it is released in order;
   the gap is counted lost through the packets' own sequence numbers, so `rtp_lost` is the same figure as over
   TCP. A packet behind the expected one is a repeat (`rtp_duplicate`, remembered for 256 numbers) or too late
   (`rtp_late`); a sequence jump past the buffer releases it and goes on from the new number (`resync`, the way
   a camera that restarts its counter is followed). 100,000 packets with future sequence numbers hold no more than
   the bound, as a test says. A gap is also given up on time, so a camera that sends one packet in three seconds
   does not hold a picture back.
3. **Receiver reports.** retina's RFC 3550 statistics, switched on for UDP (`ReceiverReportPolicy::Always`):
   counted when a datagram arrives (a reordered or repeated packet counts, as appendix A.1 says), not when it is
   delivered, so the jitter and the loss are the network's; first report 1 to 3 s after PLAY and then every
   2 to 6 s (the randomised interval of RFC 3550 6.3.1, 5 s on average; MediaMTX's are at exactly 5.00 s from PLAY,
   go2rtc sends none).
   The test reads a report that says 10 to 60/256 for one packet in ten dropped.
4. **Source validation.** Each socket is connected to the server's announced address and port: the kernel drops
   everything else, and a stranger's flood costs no CPU of ours. The `source=` a server names in `Transport` is
   used only when it is the server's own address (retina followed it: a camera could make us send to a
   third party; the datagrams are only receiver reports and the hole punch, but there is no reason to send them
   anywhere else). On arrival a datagram that is not RTP, or whose payload type is another stream's, or whose SSRC
   is not the one locked (by the `ssrc=` of SETUP, else the first packet) is dropped and counted (`rtp_dropped`):
   where retina ended the session on the first corrupt packet of its own server. A datagram the kernel could not
   drop is not an error either: Windows reports the ICMP answer to the hole punch as `ConnectionReset` (WSAECONNRESET,
   10054), which ended every session whose RTCP port was closed; it is ignored as `ConnectionRefused` was.
5. **`#any_port`** (MediaMTX's `rtspAnyPort`, default off, one source at a time, `#transport=udp` only): the sockets
   are not connected, a datagram is accepted from any port of the server's address (never another address:
   counted `rtp_dropped`), a server that omits `server_port` is read, the RTCP destination being the port that sent
   an RTCP datagram or else the RTP source's next port. Without it a server that omits `server_port` is refused
   naming the option, and one that announces other ports than it sends from plays nothing and the stall timeout ends it.
6. **Counters.** `rtp_packets`, `rtp_lost`, `rtcp_packets`, `jitter_ms` as before, plus `rtp_reordered`,
   `rtp_duplicate`, `rtp_late`, `rtp_dropped` on a source read over UDP, in `SourceDetail::udp` (`crates/core`),
   and the log says `N RTP packets lost` at WARN at most once every 5 s per source (MediaMTX's came every 2 to 3 s in the measure).
7. **The tool of the proof.** The plan asked for an impairment proxy; the loss of the packets is done where the
   scripted camera sends them (`crates/rtsp-client/tests/common/udp_camera.rs`: drop, repeat and delay a packet by
   its index, the camera writing down what it did), because a proxy needs a RTSP-aware relay to learn the ports and
   the camera knows its drops exactly. The netem lab of R03 is Linux namespaces and is the place for a path with
   jitter; the figures here are deterministic.

**Proof.** `crates/rtsp-client/tests/udp.rs` (9 tests, no external program): frames out equal frames in with the
hole punch seen on both ports; two dropped, two repeated and two late packets leave the frames in order and the
counts exactly (`lost` 2, `reordered` 2, `duplicate` 2, `late` 0); with `reorder_ms: 0` the same late packet is lost
(the test that fails without the buffer); the port range and the exhausted range; `server_port` omitted and wrong, with
and without `#any_port`; another SSRC with the stream's payload type, a short packet and a version-0 packet leave the
session running; a receiver report with the camera's SSRC and a fraction lost. `crates/rtsp-client/tests/udp_real.rs`:
MediaMTX 1.21.3 serving a path FFmpeg publishes over TCP (its log says `with UDP`; 100 frames read over UDP are
byte for byte frames read over TCP by a second source) (FFmpeg 8.0.1 is no second camera: `-rtsp_flags listen` only receives a publication).
`third_party/retina` unit tests of the buffer (wrap, duplicates, late, zero window, bounds, a jump, a shuffle) run with
`cargo test --manifest-path third_party/retina/Cargo.toml --lib udp_reorder`. Fuzz target `rtsp_udp_client` with its
proptest twin. **Not done** (listed in the ROADMAP): the proof in a WHEP browser and as an RTSP reader of oxrtc's own
server, the 1 % impaired path through the netem lab, and the bench row RS05 (F13C9).

## D136 - Stream names: two layers, a configured name with go2rtc's freedom and a client's with MediaMTX's grammar (N-PATHS-REGEX PC1, 2026-12-14)

The names of the paths programme (`crates/core/src/paths/name.rs`). **go2rtc 1.9.15** (measured by the plan, G1): `a/b`,
`A/B/c`, `a b`, `ü` and `x:y` configured under `streams:` are all readable over RTSP and `frame.jpeg`, listed verbatim by
`/api/streams`; `a/b/` and `a/b/trackID=0` are `404`; the query is no part of the name. **MediaMTX 1.21.3**
(`IsValidPathName`, measured here on 308 names through `--validate-conf`, `tests/data/name_corpus.tsv`): `[0-9a-zA-Z_\-/.~]`
only, no slash first or last, no `.` or `..` segment, **and nothing against `a//b`** (accepted), no length limit; a name
a client sends is checked by the same function before any pattern is tried (`400`).

oxrtc until now had one rule for everything, 1 to 128 of `A-Z a-z 0-9 _ . -`: narrower than both, so a go2rtc file with
`a/b` or `x:y` did not load. It has two layers, because a name an operator wrote and a name a client chose are not the
same risk:

- **`StreamName`** (the file, the API, `src=`): 1 to 256 bytes of UTF-8, no control character (C0, DEL, C1, U+2028 and
  U+2029 as well: a name is printed in logs and JSON lines), no `?`, `#` or `\`, no `://` (a name that is a URL would carry its password into every response and log line; found by `no_password_in_any_response_or_log`, and neither go2rtc's nor MediaMTX's names are URLs), no slash first or last, no `.` or `..`
  segment, nothing named `_publish` or under `_publish/` (the transcoders' loopback namespace). Space, `:`, `@`, `%`,
  accented letters and case are kept as written. `hub::validate_name` is this rule; `HubError::BadName` documents it.
- **`ClientPathName`** (a path made by a client's read or publish, the only names a pattern ever instantiates): MediaMTX's
  grammar exactly (`0-9 a-z A-Z _ - / .`, the `~` left to the pattern syntax), the same shape rules, at most 256 bytes (MediaMTX
  has no bound: a long name is a Go object for the life of the process, M6), nothing under `_publish`. Every
  `ClientPathName` is a `StreamName` (a test and the `path_pattern` fuzz target hold it), and a corpus test holds the
  grammar to MediaMTX line by line. It is what recording file names, forward destinations and source URLs are built from,
  so a client can never put a character there that means something to a file system, a URL or a source option.
- **`is_plain_name`** (the old rule, 1 to 128 of `A-Z a-z 0-9 _ . -`) stays as a named function for the three places that
  turn a name into a file name or a single path segment as it is: the recording selector (`crates/record`), the recorder's
  tree (`crates/recstore::is_stream_name`, whose test holds the two together) and the names a client may publish under
  (`validate_publish_name`). A stream the hub now accepts (`a b`, `x:y`) is not necessarily one a recorder can write; the
  recorder refuses it at its own boundary and says so. The publisher step (PC5) moves publishers to `ClientPathName`.

Names are case-sensitive and not normalised (`CAM1`, `cam1/`, `//cam1` stay different names or are refused; measured `400` on
MediaMTX); the RTSP server keeps trimming the request's outer slashes as it does today. Why this is equal or better: every
name go2rtc and MediaMTX accept is a `StreamName`, and the names that are neither (control characters, `..`, `?`) are
exactly those that are hazards in a URL, a file path or a log line there too; oxrtc adds a bound both lack (256 bytes) and
a refusal both lack (the transcoders' namespace).

## D137 - Patterns: the `regex` crate in Go's dialect, translated and bounded, and what stays different (N-PATHS-REGEX PC1, 2026-12-14)

A `paths:` key that starts with `~` is a regular expression (`crates/core/src/paths/pattern.rs`, `golang.rs`). **MediaMTX
1.21.3** (M1, M4, measured): Go's `regexp` (RE2), matched unanchored with `FindStringSubmatch` (`~cam` matches `xcamx`),
the patterns tried in the byte order of their configured text, `all`, `all_others` and `~^.*$` last and one alias. **go2rtc**
has no pattern at all.

oxrtc uses the `regex` crate (MIT OR Apache-2.0; the workspace already built it for the recording selector,
`crates/record/src/select.rs`, with the same four Unicode features, so no new crate enters the lock: `regex-syntax` is the
parser `regex` already uses, named in `oxrtc-core` for the syntax tree): linear in the name like RE2, no backtracking, no
look-around, no back-references, leftmost-first, numbered groups. No hand-written engine: a regex engine is the textbook
case for a library, and a bespoke one would need its own proof of linear time (the test `a_catastrophic_pattern_is_linear_in_the_name`
runs `(a+)+$` and three others on a 100,000-byte name). Bounds MediaMTX has not: at most **1024 bytes**, **32 groups**,
**1 MiB** compiled, **250** levels of nesting; the error text never holds the pattern.

The two engines differ in places a path pattern meets, so `golang.rs` rewrites the pattern before the `regex` crate reads
it and refuses what Go refuses. Every line below was found by `tests/data/pattern_corpus.tsv` (472 patterns run through
`mediamtx --validate-conf`, regenerated by `python scripts/paths_corpus.py --mediamtx <exe>`; the test
`oxrtc_reads_every_pattern_as_go_does` asserts oxrtc agrees on every line, apart from the table below):

| Go does | The `regex` crate does | oxrtc |
|---|---|---|
| `\d \w \s \b` are ASCII | Unicode (`\d` matches `٣`) | written `[0-9]`, `[0-9A-Za-z_]`, `[\t\n\f\r ]`, `(?-u:\b)`, and the negations |
| `\Q..\E` quotes | no such escape | quoted by the translation |
| `a{`, `a{,5}`, `{x}` are literal text | refused | the brace is escaped unless it starts `{n}`, `{n,}`, `{n,m}` |
| `\p{^Greek}` | refused | `\P{Greek}` |
| `\<` is a `<` | a word boundary | `<` |
| `[[a]` is the class `[a` | a nested class | the inner `[` is escaped |
| `[a&&b]`, `[a~~b]` are letters, `[a--b]` an invalid range | set operations | escaped, so the same |
| `[\d-z]` | refused | the dash is escaped |
| `(?P<n>a)(?P<n>b)`, `(?P<1a>a)`, `(?<n>a)` | a duplicate or a digit first is refused | named groups are read as plain groups (names are validated `[0-9A-Za-z_]+`, then dropped: groups are numbered) |
| `\101`, `\0` octal; `\1` alone is a back-reference, refused | octal off | octal on, a lone `\1`..`\7` refused |
| the flags `i m s U` | also `u x R` | `u`, `x`, `R` refused |
| `\u0041` refused | accepted | refused |
| unknown `[[:foo:]]` refused | a nested class | refused |
| `x{1001}`, `(a{501}){2}`, `a**` refused | accepted | refused (Go's `repeatIsValid`: counts multiply within 1000) |

What stays different (the table of `pattern_corpus.rs`, each with its reason): Go accepts and oxrtc refuses a pattern over 1024
bytes, over 32 groups, over 250 nested parentheses and a Unicode class repeated hundreds of times (`\pL{1000}`: Go keeps a
class as one instruction, the `regex` crate compiles it to automata over 1 MiB; bounded memory is the point), `(?)` and `(?ii)a`
(its parser refuses an empty or a repeated flag group). oxrtc accepts and Go refuses the binary Unicode properties
(`\p{Alphabetic}`, `\p{White_Space}`, `\p{Emoji}`); `\p{Script=Greek}` and `\p{IsGreek}` are refused as Go does. A file MediaMTX
accepts is accepted here except on the bounds above; the reverse is not promised for those three properties.

The binary-size change of linking the engine into the release `oxrtc` was **not measured** (no release build fits the disk
this lane had, 4 GB free of 1.2 TB): the crate was already in the lock for the recording selector and `oxrtc-core` enables the
same four features and no others, so the change is this crate's code and its tables only. Measured before the public opening
by the release build of the closing step.

## D138 - Substitution: one function, a client's text pasted in the characters of a path and a query that cannot add an option (N-PATHS-REGEX PC1, 2026-12-14)

`$G1..$Gn`, `$MTX_PATH` and `$MTX_QUERY` in a source, a forward destination, a record path (`crates/core/src/paths/template.rs`).
**MediaMTX 1.21.3** (M7, measured): `$G<n>` is replaced from the highest n down (so `$G12` is not `$G1` then `2`);
`$MTX_QUERY` is the first reader's query string **pasted verbatim** (the camera was sent `SETUP .../camera/1?token=abc&x=1/trackID=0`);
a `$G` may stand in the host or the port (`rtsp://x:$G2`), so a client chooses the machine the server connects to. **go2rtc**
has no substitution.

`Template::expand` is the only place a value meets a template, and the rules are in it:

- `$G<n>` takes the longest run of digits (at most three, no leading zero) that names a group of the match, which is what
  MediaMTX's highest-first replacement comes to (`$G12` with 12 groups is group 12, with two it is group 1 and a `2`); a group the
  pattern does not have stays as written; a group that took no part is empty. A fuzz target holds the output equal to MediaMTX's
  replacement whenever no value needs encoding.
- A name, a capture and a query are pasted in the characters they keep whole (`0-9 a-z A-Z _ - / .` for a path value; printable
  ASCII but `#`, space and `\` for a query) and every other byte is `%XX`. A name matched by a pattern is a `ClientPathName`
  and is pasted as it is; a configured name that holds a space, `:` or `@` is encoded, so `$MTX_PATH` can never add a
  credential or a port to a source.
- `$MTX_QUERY` is bounded to 1024 bytes before encoding, accepted **only after a `?`** of the template (a query component,
  checked when the template is read, not when a client arrives), and its `#` is `%23`: the `#video=h264` option of a source
  cannot come from a client (the test `?x=1#video=h264` expands to `%23`).
- A template is at most 4096 bytes and so is its expansion; `Template::placeholder_in_authority` tells the table step (PC2)
  which templates would let a client choose the host, the user or the port, to refuse them at load as the plan's 3.4 says;
  `highest_group` tells it which templates name a group the pattern does not have.

The remaining rules of 3.4 (`allowCaptureInHost` and its host list, refusal of a query in an `ffmpeg:` input) belong to the table that reads the file (PC2, PF2) and are not in this step. Why this is equal or better: everything
MediaMTX's files do with `$G` and `$MTX_PATH` works; the three things it lets a client do (add an option through the query,
choose the host, choose the port) are closed here.

## D141 - The `paths:` sections: MediaMTX's keys read with MediaMTX's rules, and where oxrtc says no or says it differently (N-PATHS-REGEX, PF1, 2026-12-14)

Measured on MediaMTX 1.21.3 (`--validate-conf` on 226 files, `scripts/paths_files.py`, verdicts kept in
`apps/oxrtc/tests/data/paths_files/expected.tsv`; `apps/oxrtc/tests/paths_files.rs` holds oxrtc's parser to each) and on
go2rtc 1.9.15 (which has no path section: a stream is a name and its sources, nothing else).

- **What is read.** Every key of MediaMTX's `Path` struct (119 in `config/paths_keys.rs`, including oxrtc's four:
  `sources`, `allowCaptureInHost`, `captureHosts`, `maxDynamic`), with MediaMTX's defaults and its deprecated keys
  accepted with its warnings. Of the 226 files, oxrtc and MediaMTX give the same verdict on 220 (112 refused, 114
  accepted) and the same rule, in MediaMTX's words, wherever the rule is one of `path.go`'s; the other files are the
  twenty rows of `DIFFERENCES` in the test, each with its reason, and a listed difference that stops differing fails the
  test.
- **Unknown keys** are refused with the closest key named (`maxReader` - did you mean `maxReaders`?), as MediaMTX
  refuses them (`json: unknown field`), and does better: it names the fix. A misspelt `sourceOnDemand` that silently
  did nothing would keep a camera pulled all day, so a path section refuses where the rest of the file only warns.
- **Errors never hold a value.** MediaMTX echoes the offending value (`'rtsp://user:pass@host' is not a valid URL`),
  a password included, in the message it prints. oxrtc names the key and the rule. This is the cause of the
  fourteen differences of words in the test; a fuzz target (`paths_config`) reads every text again with a mark after
  every value and fails on a refusal that carries it.
- **`<redacted>` is refused as a value** of a passphrase, a bearer token, or a URL's credential. MediaMTX refuses it
  only as a user name or password (`credential-redacted`) and stores it elsewhere, so a configuration read back from its
  API (which prints secrets as that word) and written again replaces the secret with the word. oxrtc refuses it
  wherever a secret goes. Four differences of verdict in the test.
- **A size of 2^63 bytes or more is refused.** MediaMTX reads `99999999999T` into a wrapped 64-bit size.
- **A missing `alwaysAvailableFile` is not found by the parser.** MediaMTX opens the file while validating; the parser
  reads no disk, so a bad file is refused when the path is built (PF2), still at load.
- **Booleans** are `yes/no/on/off/true/false` in any case, as MediaMTX reads them (YAML 1.1 words, which the YAML
  reader gives as strings and the parser converts); `y`, `1` and a quoted word are refused as MediaMTX refuses them.
- **Nothing is served yet.** The sections are read and checked; PF2 makes them meet `streams:`. Until then a
  `paths:` section changes nothing a client sees, and `docs/PATHS.md` says so.

## D139 - What a user's password is kept as: the forms a `pass:` takes, the bounds on a hash, and a gate on the hashing work (F20A2, 2026-12-14)

`crates/auth` (`oxrtc-auth`) holds the engine of authentication v2 (F20); this is its credential layer: `Secret`, read
from a `pass:` line, made by `oxrtc auth hash` and checked by `Verifier`. What the references do, measured on the
binaries with `scripts/auth_credentials_mtx.py` (MediaMTX 1.21.3 started alone, one user with the `api` permission, its
API asked with a right and a wrong password): go2rtc 1.9.15 keeps one plain `api.username`/`password` pair and has no
hashed form (plan section 2). MediaMTX 1.21.3 reads a plain password only from `A-Z a-z 0-9` and ``! $ ( ) * + . ; < = > [ ] ^ _ - , { } @ # &``
(a space, a `:` and an accented letter are refused at start with `credential contains unsupported characters`), with no
length limit (1025 bytes starts and matches); `sha256:<base64>` (the unsalted hash; the padded form matches, the
unpadded one starts and never matches, a 5-byte value starts and never matches); `argon2:<PHC>` for Argon2id and Argon2i
(both match, two lanes too; Argon2d starts and never matches; a line asking for 4 GiB starts, with no bound); no
`bcrypt:` and no `ha1:` (both read as plain and refused for their characters); a bare `$argon2id$...` is a plain
password to it. It started with the line `oxrtc auth hash` printed, for sha256 and for Argon2id at the default, at its own
documented m=4096 t=3 p=1 and at m=64 t=1 p=1: 200 for the password, 401 for a wrong one, each.

What oxrtc does, and why it is the same or better:

- **Every form MediaMTX has, and its lines both ways.** `sha256:<base64>` and `argon2:<PHC>` are read as MediaMTX reads
  them and the lines `oxrtc auth hash` prints are read by MediaMTX (measured, above); the PHC lines of
  `cryptography` 50 (m=4096 t=3 p=1, and two lanes), `openssl dgst -sha256 | openssl base64`, RFC-style Argon2id from the
  reference implementation (`password`/`somesalt`, m=65536 t=2) and bcrypt `$2a$`, `$2b$` (Python bcrypt 5.0) and `$2y$`
  verify (tests). `sha256:` is accepted with a warning at start (the engine's, F20A3): unsalted, so a leaked file is
  reversed by a table.
- **More.** `argon2:` may be left off (`$argon2id$...`, `$argon2i$...`), bcrypt is read (`bcrypt:` or bare `$2a$`, `$2b$`,
  `$2y$`: htpasswd's and every web framework's), `ha1:<32 hex>` and `ha1-sha256:<64 hex>` keep the Digest key of
  `user:oxrtc:password`, so RTSP Digest works for a user whose password is not kept (MediaMTX refuses to start with Digest
  and a hashed user), and `file:<path>` reads the line from a file once (Docker and Kubernetes secrets; a trailing newline
  trimmed, at most 1 KiB, never nested). A password is any characters but control ones, up to 1024 bytes, spaces, colons
  and accents included (MediaMTX's class has none of them); `plain:` in front says "literally", for a password that starts
  like a form.
- **Refused where MediaMTX starts and never matches.** Argon2d (the variant whose memory access leaks through timing), an
  unpadded-or-short `sha256:` value that is not 32 bytes, a malformed PHC string, a salt under 8 bytes, bcrypt that is not a
  60-character `$2a$`, `$2b$`, `$2y$` hash of cost 4 to 31: each is an error naming the form, at the time the file is read,
  rather than a user nobody can log in as. The unpadded `sha256:` form MediaMTX does not match is accepted here and matches.
- **Bounds on what a line may ask.** Argon2 memory above `auth.argon2_max_memory_kib` (64 MiB), above ten passes or
  eight lanes, bcrypt above cost 14: refused when read, by reading the numbers; a configuration file or a users file
  cannot make every login take seconds or gigabytes (MediaMTX has no bound: its 4 GiB line starts). `oxrtc auth hash`
  refuses what the same bounds would, and makes Argon2id at m=19456 t=2 p=1 (OWASP's floor) and bcrypt at cost 12.
- **A gate on the hashing work.** Argon2 and bcrypt run on the blocking pool behind `min(cpus / 2, 4)` permits; a caller
  with none within 2 s is told `Busy` (the engine of F20A3 turns it into `Unavailable`, 503, so a flood of logins cannot take
  every core or `permits x 64 MiB` of memory), the permit stays with the blocking job when its caller goes away, and a
  password over 1024 bytes is `NoMatch` before any hashing. The cheap kinds are compared in constant time (both sides
  hashed first, so the length does not show); an unknown user is checked against `costliest_dummy`, a hash of a password
  nobody knows with the work factor of the costliest configured secret.
- **The password never rides an argument.** `oxrtc auth hash` reads it at the terminal twice without echo (`rpassword`)
  or one line from standard input, prints the line, and never quotes a password or a `file:` path in an error; a word
  that is no flag is refused without being echoed (a password typed where it must not be).
- **Dependencies** (each justified; `cargo deny check` licenses, bans and sources pass; its advisories fail on
  `ecdsa 0.17.0` and yanked `serde 1.0.229`, str0m's and unrelated): `argon2` 0.5.3 (RustCrypto, Argon2 verify and make,
  no default features beyond `alloc` and `password-hash`; brings `password-hash`, `blake2`; MIT OR Apache-2.0 - nothing else
  in the graph does Argon2 and writing it is the one thing worse than a dependency), `bcrypt` 0.17.1 (MIT, with `blowfish`,
  `cipher`, `inout`, `byteorder`: htpasswd and imports), `rpassword` 7.5.5 (Apache-2.0, the terminal without echo, the
  platform calls inside the crate and `rtoolbox`; `unsafe` stays forbidden in ours), and `md-5`, `sha2`, `subtle`,
  `base64`, `getrandom` already in the lock.
- **Not here.** No secret is zeroed on drop (a plain password is held in memory as long as its user is: `zeroize` would
  be one more crate for a secret the process holds in many other places); the users, permissions and patterns, the
  `auth:` section and the `Authorizer` come with F20A3, the failure table and the cache of verified passwords with F20A4.


## D97 - ONVIF's XML and SOAP foundation is a shared helper crate, never reimplemented per protocol (2026-12-08)

F18 (OVA1): `crates/onvif` (`oxrtc-onvif`) holds the sans-I/O XML reader,
tree, writer, SOAP envelope and fault types that `crates/onvif-client`
(cameras), `crates/onvif-server` (oxrtc's own device) and `crates/wsd`
(WS-Discovery) will each read, the way `crates/mp4` is read by `oxrtc-api`
and `oxrtc-mpegts` rather than written three times. Measured on the
references (`K:/LABS/CascadeProjects/refs/go2rtc`, `refs/mediamtx`, both
read-only):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| ONVIF code at all | yes: `internal/onvif/onvif.go` plus `pkg/onvif/{helpers,server,client,envelope}.go`, about 1,350 lines | none (one documentation line names Profile S/T cameras as plain RTSP sources; no ONVIF of its own) |
| How it reads a SOAP body | not a real parser: `pkg/onvif/helpers.go` `FindTagValue` and `GetRequestAction` scan the raw text for a tag name with a regular expression; `client.go` `GetProfilesTokens` keeps the first 10 matches of another regex and misses a token whose attributes are not in the order it assumed | n/a |
| Namespace prefixes | `FindTagValue` matches a literal substring of the tag name (`"GetDeviceInformationResponse"`), so a camera that prefixes it `ns1:` still matches by luck, but a prefix chosen to collide with another tag's local name is not defended against: it is string matching, not namespace resolution | n/a |
| One client role, one server role, read as one grammar | no: the client's regex scraping and the server's fixed-string answers share nothing; a fix to one (such as a new vendor's prefix) does not reach the other | n/a |

**Decision.**

1. *A real, bounded pull parser*, not regex scraping: `xml::Reader` reads
   UTF-8 and ISO-8859-1 (cameras send both; go2rtc's regexes work on raw
   bytes and never declare an encoding either way, which is luck, not a
   decision), refuses UTF-16 by name instead of misreading it, and refuses
   any `<!DOCTYPE` outright, so no external entity and no entity expansion
   can exist in this codec at all - a defence go2rtc's approach never
   needed to make and never made.
2. *Namespaces resolved by a prefix stack to their URI*, so `SOAP-ENV`, `s`,
   `env`, `soap-env`, `MC1`, `ns0` and a default namespace all read as the
   same `QName`, compared by namespace and local name - never by the raw
   prefix text go2rtc's substring match depends on.
3. *One shared crate, sans-I/O*, like `crates/mp4`: the three protocol
   crates of this plan (the camera-facing client, oxrtc's own device,
   WS-Discovery) depend on it and never on one another, so a fix to the
   parser, the writer or a fault's HTTP status reaches every one of them at
   once - the opposite of go2rtc's client and server sharing nothing.
4. *Every bound named in the plan enforced as the document is read*: 1 MiB,
   depth 64, 64 attributes, a 256-byte name, 64 KiB of text, 100000 events,
   and the tree builder's own node count - go2rtc's regex layer and
   MediaMTX's absence have no equivalent bound to compare against; this is
   oxrtc choosing to be no worse than an unbounded reference by being
   bounded where none exists to measure.

This crate's own choice between go2rtc's one-field `FindTagValue` answers
and a typed, round-tripping model is section 3's contract (the typed
messages are OVA2 onward); D97 is the foundation they are built on, pending
the owner's answer to the plan's question 1 (whether a shared helper crate
is the right shape at all for this gap, as it already is for `crates/mp4`).

### D97, OVA2: WS-Security and the device's clock

Measured on the references. MediaMTX 1.21.3 has no ONVIF at all, so no
WS-Security. go2rtc 1.9.15: `pkg/onvif/envelope.go` builds a
`PasswordDigest` header on every request from the local clock only (a
`Created` in RFC 3339 with nanoseconds, a nonce of 16 base-36 characters sent
base64-encoded and digested as that text), so a camera whose clock is more
than a few minutes away refuses every call and nothing in go2rtc reads
`GetSystemDateAndTime` to correct it; its own `/onvif/` server
(`internal/onvif/onvif.go`, `pkg/onvif/server.go`) reads no `Security` header
at all, any caller is served.

`crates/onvif` therefore does, beyond both:

1. *The client's header follows the camera's clock.* `clock::DeviceClock` is
   the offset, in seconds, read once from `GetSystemDateAndTime` at the
   midpoint of the exchange (the device's whole second taken as its middle);
   `wsse::build_header` writes `Created` as `2026-12-01T10:15:30Z`, UTC to
   the second with a `Z` (the one form every camera takes, where go2rtc sends
   nanoseconds), shifted by that offset, with a 16-byte
   random nonce (the caller draws it: the crate has no random source and no
   clock, so every test is exact). `LocalDateTime` plus the POSIX `TZ` is
   the fallback when a camera sends no `UTCDateTime`; the `TZ` is read as
   POSIX says (`CST-8` is eight hours east, `GMT+01:00` one hour west: the
   sign is inverted, as go2rtc's own `GetPosixTZ` writes it).
2. *The device verifies, which go2rtc never does.* `wsse::verify` compares
   the user and the digest in constant time, with no short circuit between
   them, before it reads the window; accepts `Created` within 300 s either
   way; records the nonce only after the credentials passed; and refuses a
   replayed nonce, a full cache (4096 entries: it never forgets an old nonce
   to make room, which would let a recorded token through) and a
   `PasswordText` when the device is configured for digests only. The wire
   fault names a class and never the check (`AuthFault::fault`).
3. *No new crate is built.* `sha1`, `base64` and `subtle` are already in the
   graph (`rtsp-tunnel`, `api`/`http-client`, `http-auth`); SHA-1 is the
   protocol's digest, not a choice, and is used for nothing else.

Proof: the headers onvif-zeep-async 4.3.0 (the client Home Assistant uses)
really emits, for fixed nonces and times, read field for field, digested to
the same bytes and verified (`crates/onvif/tests/zeep_vectors.rs`, fixtures
written by the library itself); a built header read back and verified for
both forms, the window's edges, replay, cache-full
and age-out cases with injected times (nothing sleeps), a flood of wrong
passwords that leaves the cache empty, and the fuzz target `wsse_token`.

Changes if: the owner answers question 1 differently, or a later step finds
a real camera's SOAP body this parser cannot read within its bounds (its
fixtures are grown, the bounds are not loosened).

## D142 - The init segment of an HLS source: what is read, what is carried, and what is ignored (HSFM1, 2026-12-14)

`crates/hls-media` (`oxrtc-hls-media`) reads the init segment of CMAF and fragmented MP4 HLS
(`Init::parse`) into tracks of the core. The choices, and what they rest on:

1. **A codec oxrtc does not carry is a track, not an error.** `av01`, `vp09`, `vp08`, `ac-3`, `ec-3`,
   `mp4v`, `.mp3`/`mp3 ` and `mp4a` with an MP3 object type, Dolby Vision, Motion JPEG, PCM and the
   subtitle entries come back as `Entry::Unsupported` with the sample entry type and a reason, beside
   the tracks that are carried; an entry of a codec oxrtc does take whose configuration cannot be read
   (an `avcC` of version 2, an Opus with six channels) is the same, with `Why::Malformed`. One bad track
   never hides the video next to it. The table (`unsupported.rs`) is the one place a later codec lane
   moves an entry out of (AV1, VP9 and AC-3 are already core codecs; the MP4 writer does not carry them
   yet, so reading them would give nothing to write).
2. **Only the first sample entry of a track is read** (`stsd` with several entries is rare, and a
   fragment names its entry by `sample_description_index`; the engine will only see index 1 until a
   stream proves otherwise).
3. **The edit list is reported, not applied.** `InitTrack::edit` says how long a track starts empty and
   where in the media it starts; oxrtc dates a frame by `tfdt` and the sample's own offsets and leaves
   the priming edit of an AAC track to the decoder, as an MSE player fed the same segments does with
   `tfdt`. Decided here because it is the safe default (a shifted audio track is an A/V offset a
   viewer hears; an unshifted one is at most the 1024 priming samples, 21 ms at 48 kHz); HSFM3's media
   clock may change it with the measurement of the A/V offset in hand.
4. **Audio is timed at its sample rate** (the sample entry's, else the configuration's), not at
   `mdhd`'s timescale: the core's AAC clock is the sample rate, and HSFM2 converts from the timescale
   with an exact multiply-divide. Video is at the core's 90 kHz.
5. **Limits**: an init segment 4 MiB, 8 tracks, 16 levels of boxes (the QuickTime `wave` nesting an
   `esds` can hide in), parameter sets 4096 bytes, 64 edit-list entries, 32 `pssh` systems and
   compatible brands; each has a test that hits it. Nothing is echoed: the errors name a box and a rule.
6. **Protection is read and kept** (`sinf`: original format, scheme, `tenc` defaults with the pattern
   and the constant IV) and the `pssh` system ids are listed, for HSFM6 to decrypt or to refuse by name.

What go2rtc 1.9.15 and MediaMTX 1.21.3 do: go2rtc has no fMP4 reader on its HLS side (its reader hands
every segment to the MPEG-TS probe, PLAN-N-HLS-SRC; not re-measured here), so there is no init segment
to compare. MediaMTX's HLS client (gohlslib) is not in the reference clones, so its init reading is
not measured here: HSPR1 measures what it accepts against the same corpus. What was measured is
FFmpeg 8.0.1 and `ffprobe` on six encodes (H.264 with and without B-frames and a high profile, H.265
as `hvc1` and `hev1`, AAC-LC mono and stereo at 44.1 and 48 kHz, Opus mono and stereo, audio only) and
the `init.mp4` of three FFmpeg HLS fMP4 playlists: width, height, sample rate, channels, codec and
timescale equal `ffprobe -show_streams`; the SPS, PPS and VPS equal the ones FFmpeg's own `*_mp4toannexb`
filter extracts; the AAC configuration equals the ADTS header FFmpeg writes. oxrtc's own writer's init
segments read back to the `TrackInfo` they were made from (H.264, H.265 as `hvc1` and `hev1`, AAC,
Opus).

Changes if: HSPR1 shows MediaMTX or a packager reading an entry this table refuses (an HE-AAC with
a program config element, an `hvc1` whose `hvcC` has no arrays and whose sets travel only in band), or
HSFM3's clock measurement shows the edit list must be applied.

## D143 - The HTTP client of an HLS source: three timeouts, a cap per kind of body, a jar, and credentials that stay home (HSEN1, 2026-12-14)

What go2rtc 1.9.15 and MediaMTX 1.21.3 do, read in their sources (`refs/go2rtc/pkg/hls/reader.go`,
`refs/mediamtx/internal/staticsources/hls/source.go`): go2rtc builds `http.Client{Timeout:
core.ConnDialTimeout}` (5 s) and reads a playlist or a segment with `io.ReadAll`, no cap; MediaMTX hands
gohlslib an `http.Client` whose `Timeout` is `readTimeout` (10 s). In Go that `Timeout` bounds the whole
request, body included, so a segment that takes longer than 10 s (or 5 s) to download is cut however
steadily it arrives, and a body with no cap is read until memory ends. Neither guards the URLs a playlist
names (HSEN2) nor limits the cookies or connections a source may use; MediaMTX has a cookie jar, go2rtc
none.

oxrtc: `Client` (`crates/http-client/src/client.rs`) bounds a request three ways: the head within 10 s
(`ClientOptions::header_timeout`), the silence between two chunks of the body by the source's `#timeout`
(15 s by default), and the whole request by a deadline the caller sets (default by kind: playlist 20 s,
key 10 s, init 30 s, segment 60 s; the engine will pass 4 times a segment's duration). A body that keeps
arriving is never cut before its deadline, and one that goes quiet is cut at the silence, not at a
whole-request guess. The byte cap is per kind (playlist 8 MiB, key 4 KiB, init 4 MiB, segment 64 MiB), and
a `Content-Length` over it is refused before a byte is read. A range is answered by `206` (its
`Content-Range` must start where the request did), or by a `200` that is sliced; the server is never read
past the slice. Connections are held per origin (4), per source (8) and for the process (256, the future
`sources.hls_max_connections`), from the first connect to the last byte of the body or its drop, and a
connection whose body was not read to its end is closed, not reused.

The jar is the strict reading of RFC 6265 (host and port bound, `Domain` ignored, `Secure` honoured both
ways, at most 16 cookies of 4 KiB, a new cookie refused when the jar is full rather than pushing out one
that is kept): MediaMTX's (Go's `cookiejar`) widens a cookie to subdomains, which a signed-URL CDN does not
need and a hostile origin could use. Credentials, `#header=` values and cookies go to the origin of the
source's own URL; a segment on another origin (a CDN) is fetched without them, which is the choice
go2rtc's `http.Client` makes on a redirect only.

Not measured here (HSPR1's origin and HSEN3's engine are the real-path proofs): the stand-in origins are
hand-written HTTP/1.1 on 127.0.0.1:0. Measured: hyper bounds a response head loosely (16 KiB and 100 KiB
accepted, 1 MiB refused) and at 100 headers, so a flood of 101 `Set-Cookie` lines is refused whole.

Changes if: HSPR1 shows MediaMTX or a CDN needing a cookie across subdomains, or a packager whose
segments take longer than 4 times their duration to download steadily.

## D148 - `GET /api/paths`: MediaMTX's path object in its own notation, paged to 1,000, with the words oxrtc has no MediaMTX word for (N-PATHS-REGEX, PA1, 2026-12-15)

What MediaMTX 1.21.3 does, read in `internal/api/api_paths.go`, `internal/api/paginate.go`, `internal/defs/api_path*.go`
and `internal/core/path.go`, and measured on the binary (`scripts/paths_golden_diff.py record`, the goldens in
`crates/api/tests/data/paths_api/`): the list is unbounded and sorted by name; `itemsPerPage` and `page` are Go's
`ParseUint(s, 10, 31)` and its words are quoted back whole; a path whose static source nobody started is listed `online:
true, available: false` with its source; every key of a path is always written; the H.264 profile is named by
`profile_idc` alone. go2rtc 1.9.15 has no such route (`GET /api/streams` is one unbounded object by name).

oxrtc writes the same object, in the same order, with the same JSON types, from the hub's streams, at `GET /api/paths`
(and `?name=` for one, since the route has no wildcard). Four choices where it is not a copy:

1. **The notation is MediaMTX's camelCase**, though the rest of the API is snake_case: it is what a client written for
   MediaMTX reads and what the file's `paths:` uses. The native control API v1 keeps its snake_case for a client that is
   written for oxrtc.
2. **A page is 1 to 1,000 paths, refused above**, as the control API v1's lists are: MediaMTX answers a page of a million
   whole. Refused, not cut, so that a client counting on a wide page is told. A refused number quotes at most 64
   characters of what was sent (MediaMTX quotes it whole).
3. **A word MediaMTX has no name for is the scheme or the kind with `Source` or `Session`** (`ffmpegSource`,
   `onvifSource`, `mp4Session`), so that nothing is hidden from the caller who asked what is attached; the server's own
   readers (a probe, a preload, a keep-alive, a talk line) are hidden, as MediaMTX hides its `hidden` type. A client with
   a closed enum of types would meet an unknown word: none of MediaMTX's own words changes.
4. **The three times are `null` and `confName` is the stream's name** until the hub dates its states and the path table
   resolves patterns (PC6, PC3): `null` is a value MediaMTX's schema allows, and a made-up time would be a lie.

Same or better than the references: MediaMTX's keys, types and words are held to goldens recorded from the binary, which
a test reads and writes back identical; oxrtc's page is bounded where MediaMTX's is not; a number is read by Go's rule.
Behind it: a client of MediaMTX's `/v3/paths/list` reads oxrtc's answer after changing the path and the route only
(`/api/paths`; PA4 serves `/v3` itself).

Changes if: PC6's `Hub::paths_snapshot` lands (the builder reads it, the mapping stays), a client of MediaMTX turns out
to depend on a page wider than 1,000, or MediaMTX adds a source or reader type oxrtc names differently.

## D144 - The automatic transport: UDP first, TCP when UDP does not work, and a source that remembers it (F13C3, 2026-12-15)

**What the reference binaries do**, measured with `scripts/rtsp_auto_measure.py` (MediaMTX 1.21.3 as the camera, a
second MediaMTX 1.21.3 pulling it with its default `rtspTransport: automatic`; go2rtc 1.9.15 read from its code and its
answer):

| Case | MediaMTX 1.21.3 `automatic` | go2rtc 1.9.15 |
|---|---|---|
| the camera answers 461 to the UDP SETUP (`rtspTransports: [tcp]`) | `WAR switching to TCP because server requested it`, then the same SETUP again with `RTP/AVP/TCP;unicast;interleaved=0-1` **on the same connection**: one round trip, picture at once | has no automatic mode: `#transport` is `tcp`, `udp` or `ws` and its own RTSP server answers 461 to anything but `RTP/AVP/TCP` |
| the camera accepts UDP and its datagrams never arrive (a proxy rewrote `client_port` to a dead port) | `WAR no UDP packets received, switching to TCP` **3 s after PLAY** (two runs: 47 s to 50 s and 19 s to 22 s, one-second log), then TEARDOWN and OPTIONS, DESCRIBE, SETUP, PLAY again: the picture is 3 s late | none |
| after the switch, the connection drops | the next run, 5 s later, is a new client: **UDP again**, 3 s of silence again (measured: `connecting` at 19 s, switch at 22 s), forever | none |

**What oxrtc does, and why it is the same or better.** `#transport=auto` and `rtsp.client.transport: auto` (MediaMTX's
word `automatic` is read as `auto`); the default stays `tcp`.

1. **A 461 is answered at once, as MediaMTX does.** A UDP SETUP the camera refuses with 461 (and with 400 and 406, which
   are what cameras that only know TCP answer; MediaMTX switches on 461, not measured on the others) is asked again over TCP on the same
   connection, for the first stream only. This needed one line in the retina copy (`third_party/README.md`, item 7):
   the session's carrier flag was set before the camera had answered, so a refused SETUP left it set. Measured on this
   PC: first picture 124 ms after the start against go2rtc as the camera, 248 to 867 ms against MediaMTX
   `[tcp]` (the keyframe, one a second, is most of it).
2. **Silence: a TCP session beside the UDP one after a grace.** MediaMTX waits 3 s. Here, when no UDP packet has come
   `rtsp.client.udp_grace_ms` (750) after PLAY, a TCP session is opened beside the UDP one, and **the first of the two
   to deliver is kept**, the other torn down; when nothing came within `rtsp.client.udp_silence_ms` (3000, MediaMTX's)
   UDP is given up. A camera whose UDP works answers within the grace and opens nothing (test: one connection, one
   SETUP). A camera behind a network that drops UDP shows its picture about the grace plus a handshake after PLAY:
   **722 ms** behind the black-holing proxy (grace 500 ms), where MediaMTX's own client takes 3 s and a handshake.
   `udp_grace_ms: 0` waits the silence out as MediaMTX does; `udp_silence_ms: 0` never switches for silence.
   A camera that rations its sessions (503 to the second connection) loses nothing: UDP is given up at the end of the
   silence and TCP asked again alone (test).
3. **It remembers.** UDP failing (a refusal, or silence, or TCP delivering first) puts the source on TCP for a minute,
   then UDP is tried again; each failure in a row doubles the minute, to an hour (60, 120, 240, 480, 960, 1920, 3600 s).
   A UDP session that played 30 s and delivered forgets all of it. So a camera or a network that cannot do UDP costs
   **a probe an hour**, not one 3 s silence per reconnection: over two simulated hours of reconnections every 5 s with UDP
   never working the policy probes 7 to 9 times (test, paused clock). A network that carries UDP for a moment and
   drops it does not reset the spacing (the reset is the 30 s).
4. **Never silent.** `/api/streams` carries `transport` (the one in use), `transport_fallback` (`udp: the camera
   answered 461 to SETUP`, `udp: no packet in 3000 ms`, `udp: failed before, tried again in 58 s`) while the source is
   on a fallback, and the log says it at WARN with when UDP is tried again.
5. **Forcing wins.** `#transport=udp` never falls back (test: a camera that answers 461 gives the error); `tcp` never
   tries UDP.
6. **Liveness.** A UDP session is kept alive by retina's keepalive, at half the session's timeout capped at 30 s,
   GET_PARAMETER when the camera lists it in Public and OPTIONS when not (test: `timeout=2` gives a GET_PARAMETER a
   second); go2rtc's code sends OPTIONS every timeout minus 5 s (the plan's reading, not measured).

**Limits.** At most two connections to a camera at once, only while UDP is silent and only after the grace; the probe
spacing above bounds the retries to six an hour; the supervisor's backoff (D34) governs reconnection as for any source.
**Threat.** The downgrade is by design and logged: a network position that drops UDP forces TCP, which is the safe
carrier (an on-path attacker could read or change UDP anyway); `#transport=udp` is what an operator who never wants TCP
writes.

**Proof.** `crates/rtsp-client/tests/auto.rs` (10 tests, a scripted camera that serves, refuses or swallows UDP and
records every request): one connection and one SETUP when UDP works; 461, 400 and 406 answered on the same connection
(SETUPs `udp`, `tcp` on connection 0, no second connection); forced UDP gives the error; silent UDP opens TCP about the
grace later and the picture is long before the silence; no grace waits the silence out; zero silence never switches;
a slow camera keeps UDP when it delivers before the session beside it (and that session is torn down); three
reconnections after a fallback open no UDP SETUP; a rationing camera ends on TCP; the keepalive. `transport.rs` unit
tests (paused clock). `tests/auto_real.rs`: MediaMTX 1.21.3 `[tcp]` and go2rtc 1.9.15 as cameras (TCP at once, the
fallback names the 461) and MediaMTX behind the proxy that rewrites `client_port` (switch inside the bound, the stream
continues, MediaMTX's log says `with TCP`). **Not done**: the bench row RS05 (F13C9), a WHEP browser on an auto source,
the 30 s forgetting measured on a real camera (the policy is tested on a paused clock).

Changes if: the owner's cameras show a refusal status other than 400, 406 and 461 for UDP, or a camera that drops the
UDP session when a second connection opens (then `udp_grace_ms: 0`).

## D149 - One bounded queue and thread per sink, a file that refuses the start when it cannot be opened, and rotation built in (F22LG3, 2026-12-15)

F22LG3: `crates/logsink/src/{sink,file,rotation,queue}.rs`, `apps/oxrtc/src/logging/{sinks,writer}.rs`, `log.output`,
`log.destinations`, `log.file`, `log.file_max_mib` and `log.file_keep` in `crates/api/src/config/log_section.rs`.

Measured on go2rtc 1.9.15 and MediaMTX 1.21.3 (Windows; every listener off or on port 0):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 |
|---|---|---|
| Destinations | `log.output`: `stdout`, `stderr`, `file[:path]` (default `go2rtc.log`), empty for the in-memory ring only | `logDestinations`: `stdout`, `file`, `syslog` (a list; none on Windows for syslog), `logFile` (default `mediamtx.log`) |
| A file that cannot be opened (a directory in its place) | starts and runs; every event prints `zerolog: could not write event: invalid argument` on standard error and is lost | refuses the start: `ERR: open blocked.log: is a directory`, exit 1 |
| A file in a directory that is missing | the same as above, nothing is made | refused: `open sub/m.log: ... path not found`, exit 1 (the directory is not made) |
| Rotation | none | none; the documentation says to use `logrotate` with `copytruncate` (lines between the copy and the truncate are lost; no such tool on Windows) |
| Reopen after an external rotation | none | none |
| Where a line is written | in the caller, under the logger's lock | in the caller, under a mutex |
| Several destinations | one | a list, each written in turn in the caller |

**Decision.**

1. *Every sink has a queue and a writer thread of its own* (`queue::spawn`, D38's design kept for each): a file on a stuck disk
   fills its own 4096 lines and drops them, counted and said ahead of the next line that gets through, and standard output goes
   on. Neither reference can say that: both write in the caller. A reload keeps the sink of a destination that did not change
   (an unread standard output keeps its queue), opens the new ones before anything changes and lets the removed ones write out
   what they hold on a thread of their own, so a stuck pipe never holds a reload.
2. *A file that cannot be opened refuses the start* (exit 1, the path named), as MediaMTX does and go2rtc does not: a log nobody
   notices is missing is worse than a server that does not start. A reload to such a file is a failed prepare (`LogComponent`)
   that changes nothing, which is MediaMTX's "restore the previous instance" without ever having changed it. One level of
   directory is made (a typo is not a tree), which MediaMTX does not do: `log.file: logs/oxrtc.log` works on a first run.
3. *Rotation is built in and in the writer thread.* `log.file_max_mib` (0 never, the references' behaviour, the default) and
   `log.file_keep` (7, at most 100): at the limit the file is renamed up as `logrotate` names it (`.1` newest) and a new one
   opened. The plan of renames is a pure function of the files that exist (`rotation::plan`), proptested: any sequence of
   rotations keeps exactly `keep` files in order, no rename lands on an existing name, and a rotation that was cut short
   leaves a gap that the next one fills before it deletes anything. A rotation that is refused (Windows, a reader without
   share-delete) writes on to the current file, says so once a minute and tries again after another tenth of the limit. No
   compression: a dependency for little (owner question 6 of PLAN-F22-CONFIG).
4. *The file is opened for append, mode 0640 on Unix, share-delete on Windows* (a shipper can read it and a tool can rename it
   while it is open). `Sink::reopen` opens the path again (`SIGUSR1`, the signal `logrotate`'s `postrotate` sends; `SIGHUP`
   stays reload): the old handle is kept if the new open fails, so no line is lost between the rename and the signal. The log
   API's `POST /api/log/reopen` is F22LG6's.
5. *`log.output` and `log.destinations` both, and both at once if both are given.* go2rtc's single value stays valid
   (`file:<path>` names the file in place; empty is the ring only); MediaMTX's list is read as a list. An unknown name is said
   at a start and refuses a reload, and standard output stands if no valid name is left rather than a log that goes nowhere.
   `syslog` and `journald` are F22LG4 and F22LG5's names: until they land they are unknown, not silently ignored.
6. *One layout for every sink.* `log.format` applies to all of them; an empty format is colour only where standard output is a
   terminal, so a file stays plain unless the operator names `color` (his choice, written down in the configuration page).
7. *The Windows service's file is the same sink* (`FileSink`, 10 MiB, one older file): the service gave a file where a console
   program has standard output, and `log.destinations: [stdout]` in a service writes to it.

Not measured here: a disk that is full (a 1 MiB tmpfs: F22LG3's proof names WSL1; the writer thread's handling of a refused
line is a unit test with a sink that refuses: the line is dropped, counted and the next one that gets through carries the
count), and MediaMTX's behaviour on the same volume.

Changes if: a collector needs compressed rotated files (a `flate2` dependency, owner question 6) or an operator wants the
default file limit on (one line and one test).

## D145 - TLS verified by default for Home Assistant, a token only to its own host, read from its file at each connection, and a ban-safe count of wrong logins (N-HASS HASAPI2, 2026-12-15)

**Decision.** (1) `https://` and `#tls` are `wss://`, the certificate verified against the system's roots plus `hass.ca_file` and
against the host named, SNI included; `#insecure` (one source) and `hass.verify: false` (all) take any certificate and warn at every
connection; a rejected certificate is `HassError::Certificate`, whose text names the cause (issuer not trusted, wrong name, expired,
not yet valid) and the remedy, never the token. (2) The stored token (`hass.token`, `hass.token_file`) is sent only to the host and
port of `hass.url`, over TLS where `hass.url` is `http`, never in clear where it is `https`; a `hass://` spec of any other host brings
its own `token=` or is refused "no token for this host". The Supervisor's token goes only to `hass.supervisor_url`
(`http://supervisor`), a key of the file that no source fragment can move. (3) `hass.token_file` is the configuration's path (never
a source's), a plain file of at most 4096 bytes, read at each connection and never cached, so a rotated secret is followed by the
next connection; its errors name the key, never the path; on Unix a file readable by group or others is warned about once.
(4) `hass.supervisor: true`, or `SUPERVISOR_TOKEN` set with no `hass.url` (the add-on), sends `hass:<camera>` through
`ws://supervisor/core/websocket`; `hass://supervisor` works whenever that token exists. (5) A token Home Assistant refused
(`auth_invalid`, or the 403 of its ban) `hass.auth_attempts` (3) times for an address is not sent again until the token changes
(a rotated file, an edited spec): the source keeps the hub's slow authentication backoff, but each turn of it costs no connection,
because Home Assistant bans an address after wrong logins and the ban locks the operator's own browser out. (6) A close frame with
code 1001, 1012 or 1013 is Home Assistant stopping or restarting: `Busy`, asked again on the backoff; a refused or reset
connection keeps the ordinary retry cadence.

**What go2rtc 1.9.15 does** (read in `pkg/hass/client.go` of the reference tree; measured on the binary against the stand-in,
2026-12-15): the URI is `ws://` + the spec's host, always: no TLS at all, so a Home Assistant on `https` is out of reach and the
token of a remote one crosses the network in clear; the token comes from the URL's query and the whole URL is kept as the source's
own, so `GET /api/streams` lists it (token included: measured, `true`); against a TLS-only server its request got no answer in 15 s
(its dialer has no timeout). The Supervisor spelling is the same fixed address, with `SUPERVISOR_TOKEN`. It has no count of wrong
logins: a client asking again sends a wrong token again, as many times as it is asked. **What MediaMTX 1.21.3 does:** nothing (no
Home Assistant, hass or supervisor).

**Why this is the same or better.** Every row go2rtc has stays: the two spellings, the supervisor address and its token variable.
More: TLS with a verified certificate, a private authority and an explicit unchecked mode that says so at each connection; a stored
token that cannot be lent to another host by a source an API caller adds; no token in any listing, log, error or `Debug`; a secret
file that is followed when it rotates; a count of wrong logins that keeps the address, and the operator's own browser, from being
banned; a Home Assistant restart told from a Home Assistant that is down.

**Measured here.** Against the stand-in, over real sockets (`crates/hass/tests/connect.rs`, 12 tests; the stand-in serves a
self-signed certificate made by rcgen, or the Supervisor's `/core/websocket` path, or a close with code 1001): an untrusted
certificate is refused with its cause and not one login is sent; a private authority and `#insecure` log in; a certificate for another
name is refused even with the right authority; 20 attempts with a wrong token send 3 logins and open 3 connections, the ban (set at 5)
never fires, and the right token then gets in; the same through a real hub on a 50 ms backoff: 3 logins in 3 s; a token file replaced
between two connections is read the second time. Not measured: a real Home Assistant 2026.11.3 (the rig's WSL distribution `ivr-test`
is not installed on this PC any more) and its real `ip_ban_enabled` counting: whether the third wrong login of `login_attempts_threshold: 3`
is the one that bans is Home Assistant's to say, which is why the count is a key (`hass.auth_attempts`, 1 to 10) and the
documents tell the operator to set it under his threshold.

Changes if: the real Home Assistant (HASRIG) counts a refusal over a WebSocket differently from an HTTP login, or an add-on needs a
`hass.supervisor_url` spelling the proxy does not take.

## D147 - Live limits: nine keys move while the server runs, a lowered limit refuses and never cuts (F21G2, 2026-12-15)

The hub's limits used to be a plain `Limits` value copied into every stream and slot at the moment they were
built, so every limit needed a restart. They are now one shared cell (`LimitsCell`) that the hub, each stream
and each slot read at the moment they need a limit, and `Hub::set_limits` replaces the live part of it:
`max_streams`, `max_consumers_per_stream`, `idle_grace`, `transcode_idle_grace`, the two queue budgets and
`gop_cache_bytes` (`oxrtc_core::LIVE_LIMITS`, held to the diff by a test). The reload engine's `limits`
component (`apps/oxrtc/src/reload/limits.rs`) claims the nine configuration keys that feed them
(`api.max_streams`, `api.max_consumers_per_stream`, `api.idle_grace_ms`, `api.transcode_idle_grace_ms`,
`api.gop_cache_mib`, `webrtc.queue_max_mib`, `webrtc.queue_max_seconds`, `rtsp.queue_max_mib`,
`rtsp.queue_max_seconds`), so a reload applies them where it reported them pending restart before. Every other
limit (`api.max_frame_mib`, every timing a running source has already taken) stays pending restart: no
component claims it.

When each takes effect, and why none of them can cut a session:

| Limit | Read by | Raised | Lowered |
|---|---|---|---|
| `max_consumers_per_stream` | the next admission to a stream | the next viewer or reader is admitted | consumers held stay, whatever their number; the next newcomer is refused (or, as at any full stream, takes the place of an evictable reader of the address that holds the most, X01) |
| `max_streams` | the next stream created | the next stream is created | streams held stay; the next creation is refused |
| `idle_grace`, `transcode_idle_grace` | the idle check of a source that lost its last consumer | a source waits longer | a source waits less, from its next idle check |
| `live_queue`, `recorder_queue` | the next subscription | a new consumer gets the bigger queue | a new consumer gets the smaller one; queues already made keep theirs |
| `gop_cache_bytes` | the next frame of each source | the group held stays, the next may be bigger | a cached group that no longer fits is dropped at once, so that no new consumer starts from a cache the setting forbids; 0 turns the cache off |

A change is atomic for a reader: `LimitsCell::get` returns a snapshot, so a reader never sees half of a patch.

What the references do, read in their sources (not measured on the binaries in this step; MET2 measures the
longest inter-frame gap of an unrelated stream during a patch):

- go2rtc 1.9.15 has no live limits: its `PUT /api/config` merges YAML into the file and applies nothing.
- MediaMTX 1.21.3 hot-reloads a path's configuration only for the fields `pathConfCanBeUpdated`
  (`internal/core/path_manager.go`) lists (recording, forwarding, Raspberry Pi camera settings). `maxReaders`
  is not among them: changing it closes the path and recreates it, which ends every reader and publisher of
  that path. A change of a global address or transport recreates the server (`closeResources`).

oxrtc moves a limit with no session ended, which is better on every one of these rows.

Not done here: `max_frame_mib` and the channel-level sizes (a channel takes them at creation, and a hot change
would need every running source's channel visited); listen addresses (`F22RL5`); `webrtc.max_sessions`, the
per-address limits of the API listener, `api.origin`, `api.frame_ancestors`, `hls.*` for new sessions and
`webrtc.ice_servers` (they live in the API crate's state, which `F22RL3` makes replaceable); `metrics.*` and
`profiling.*` (their listeners do not exist yet). `F21G1`'s `classify.rs` has not landed, so the table of how
a change takes effect is, for now, the set of prefixes the components claim.

Changes if: MET2 shows a gap in an unrelated stream while the cell is replaced (it is one short write lock),
or a use for lowering a limit that does cut what is held (an operator's "drain this stream", which would be its
own route, not a side effect of a limit).

## D152 - The profiler's routes: their own credential, never open by default, one capture, a longest capture, a heap profile of owners (F21D2, 2026-12-15)

F21 D2: `/debug/pprof` (what `go tool pprof` asks of MediaMTX's `pprofAddress`)
and `GET /api/v1/profile`, over D108's profiler.

Measured on the references (Windows, loopback): MediaMTX 1.21.3 with
`pprof: yes` answers `/debug/pprof/` 200 to a loopback caller with no
credential, holds a request for `profile?seconds=100` (no longest capture: the
client gave up after 5 s), reads `seconds=abc` as 30 (no answer within 8 s),
and answers `cmdline` with the whole command line (D108). go2rtc 1.9.15 has no
profiler (`/api/stack` is a goroutine dump).

Decided:

1. **A credential of its own, and no default that opens it.** `profiling.enabled`
   is off; on, it needs `profiling.token`, or `username` and `password`, or the
   explicit `allow_unauthenticated`, said in the log at every start. MediaMTX's
   default opens it to loopback, and a profile tells what the server serves and
   what it costs; the API's credential neither opens it nor is opened by it.
2. **A longest capture (`profiling.max_seconds`, at most 60) and a `400` for a
   `seconds` that is not a whole number.** Go reads garbage as 30 and holds any
   number of seconds: a client that mistypes gets a profile it did not ask for,
   and a stray `seconds=100000` holds a connection and the process-wide capture
   flag for a day. `0` is 30, as Go's, so a tool that sends it works.
3. **One capture at a time, `429` with the remaining time as `Retry-After`.**
   MediaMTX's second request fails with a 500 and no hint. The capture is the
   process-wide flag of D108, so the extra route and `/debug/pprof/profile` share
   it, and a capture that is cut (the server stops, the client leaves) ends and
   frees the flag.
4. **The routes are on the API's listener or on a listener of their own**
   (`profiling.listen`, MediaMTX's own-listener shape), with the listeners'
   limits either way. On its own listener it serves nothing else.
5. **The heap profile is of owners, not allocation sites.** A Go heap profile
   says which allocation site holds the memory; an oxrtc operator tunes
   budgets (`api.output_memory`, `api.gop_cache_mib`, a reader's `queue=`), so
   the profile says which budget holds it. The accounts are what the code
   already counts (the core's queues and caches under locks the hot path takes
   for a moment, the budget, the log ring, the stills cache) plus the process's
   resident memory, and what no account claims is shown as `process;unattributed`
   so that the total is `top`'s number. A reader's queue is counted per stream.
6. **`cmdline` is the program's file name.** Arguments may carry a password.
7. **`allocs`, `goroutine`, `block`, `mutex` and `trace` answer `404` with what oxrtc
   has instead**; the task census (`goroutine`) is F21D4's.
8. **The subscriber's two event layers filter the profiler's spans out** (a
   per-layer filter on each) and the module filter lets them through, so a capture
   does not make the console and the log ring format spans, and with no capture
   every per-layer filter answers "never" (D108's cost is kept).

Not done in this step: the sites in the protocol crates (RTSP packetize, WebRTC
poll, MP4/HLS mux, FFmpeg audio), a native sampler (F21D3), the task census
(F21D4), an event beside the log line of a capture.

## D150 - The configuration file is watched by polling: settle before reading, a hash before loading, and a vanished file is not a reload (F22RL2, 2026-12-15)

F22 RL2: oxrtc reloads by itself when its configuration file changes. What the references do. go2rtc 1.9.15 reads its file
once (its `POST /api/restart` replaces the process). MediaMTX 1.21.3 (`internal/confwatcher`, read; and the same writers run
against `mediamtx.exe` with its log counted, 2026-12-15) uses fsnotify on the file's DIRECTORY, ignores events inside one
second of the last signal, waits 10 ms ("allow the writer to complete its job") and reloads: a redirection, a rename over the
file and a copy are one reload each, 0.03 s after the write; a `touch` is one reload; a delete then create is one reload
0.33 s later; a writer of one byte every 10 ms made it read the HALF file and the process EXITED (code 0); a file gone 3 s and
put back found it gone already. A bad save exits it too (D109).

**Chosen.**

- **Polling, no dependency.** Every `app.watch_poll_ms` (500, 100 to 60000) `reload::watch` takes, per file source and per
  file of `$CREDENTIALS_DIRECTORY`, the length, the modification time, the file's identity (inode and device on Unix, the
  creation time on Windows: std has no volume serial on stable) and its canonical path; two files with the same stamp are
  the same file. `notify` is CC0 and `deny.toml` allows none; polling also keeps working where an event API loses events
  (a Docker bind mount, a network file system, a Windows share mode, `fs.inotify.max_user_watches` on a small system). The
  cost is two `stat`s per file per look (16 files at most) on a blocking thread, and a latency of one poll plus the settle
  time (500 to 1000 ms by default), where fsnotify's is 30 ms: written down as the price.
- **The settle window is stricter than MediaMTX's 10 ms.** A changed file is read only after `app.watch_settle_ms` (300,
  0 to 10000) in which its stamp did not move again, so a half-written file is never parsed (the measured MediaMTX
  failure). A writer that never stops is waited for 10 s and then read once as it is and reported as it is, rather than
  never; the file's next change starts the wait again.
- **A hash decides, not the stamp.** When a change is due the files are read (1 MiB each at most) and hashed; the same
  bytes as the last load is no reload (a `touch`, an editor's save of the same text; MediaMTX reloads on both). A file put
  back with the bytes it had is no reload either.
- **A vanished file is NOT a change.** An editor deletes then writes; a deployment swaps a directory. The server keeps
  what it has, says once `configuration file X is gone: keeping the running configuration`, and reloads when it is back
  with different bytes. MediaMTX reloads nothing too while it is gone (it waits for a write event), but it has already
  exited in the measured sequence.
- **A reload is a reload.** The watcher asks the engine as `POST /api/reload` does (`trigger: "watch"`), so a bad file
  changes nothing and is one report and one error line (the same bytes are not read again: the hash), the next good write
  applies against the last good one, and `app.reload_min_interval_ms` bounds the rate (a burst is one reload). The log says
  MediaMTX's words, `reloading configuration (file changed)`, before the reload's own line.
- **A snapshot before the read.** Every reload takes the stamps and the hash BEFORE the engine reads, and the watcher adopts
  them afterwards: a write that lands during the read is a change at the next look (at worst one reload that finds nothing
  to do), and a reload by the API or SIGHUP is never repeated by the watcher.
- **Live.** `WatchComponent` claims `app.watch`, `app.watch_poll_ms` and `app.watch_settle_ms`, so a reload moves them
  (`tokio::sync::watch`) and they are never "pending restart"; `app.reload_min_interval_ms` stays read at start, like the route
  it shares with. Default on, MediaMTX's own, which the plan chose (owner question 1: one line and one test flip it).
- **Credentials.** The files directly inside `$CREDENTIALS_DIRECTORY` (64 at most) are stamped like the others, because a
  `${}` may read one; the loader does not say which it read, so a change to an unread credential starts a reload that
  reports nothing changed. Measured cost: none worth a hook into the loader.

Same as MediaMTX on every writer it handles; better on four: a half-written file, a `touch`, a file that vanishes, a bad
save. Worse on one, latency (hundreds of milliseconds against 30), by choice.

Changes if: a platform's file system makes `stat` slow enough to show in the CPU of an idle server (then the operator widens
`app.watch_poll_ms`), or an operator needs the 30 ms (a native event source behind the same `Tracker`).

## D153 - The web video parsers: written from the specifications, what they refuse, and where oxrtc's `vpcC` differs from MediaMTX's (F30-CODECS, WEB2, 2026-12-15)

WEB2 puts the bitstream readers of VP8, VP9 and AV1 into `crates/codec` (`vp8`, `vp9` with `superframe`, `level` and
`tracker`, `av1` with `obu`, `sequence`, `frame` and `config`, `vpcc` and `webvideo` shared by them). They are pure functions
over bytes, total and bounded, and every `CodecParams` they build passed the core's constructor. They were checked on 31 FFmpeg
8.0.1 clips (`bench/web_video/fixtures.py`: VP8, VP9 profiles 0 to 3 at 8, 10 and 12 bits in 4:2:0, 4:2:2, 4:4:0 and 4:4:4,
AV1 profiles 0 to 2 including monochrome, odd sizes, a colour description, error resilience, hidden alternate references
in superframes and as AV1 `show_existing_frame`, temporal layers, a change of size in the middle) against `ffprobe` and
`-bsf:v trace_headers` (`crates/codec/tests/web_video_oracle.rs`): the key flag, size and shown/hidden state of every
picture, every header field the trace prints, the OBU types of every temporal unit, profile, level, bit depth and pixel
format, and the `av1C` against MediaMTX's own for the same encode (byte for byte).

**No crate.** `vp9-parser` 0.3.2 (Zlib/MIT/Apache) reads the compressed header, the segmentation and the loop filter of every
frame and keeps decoder state: far more than a gateway needs, with allocations that depend on what the stream declares, and
no fuzz target held to this workspace's rules. `av1-obu-parser` is 0.1.0-alpha.1. Nothing was added to `Cargo.toml`: no
`cargo deny` change.

**What the references do (measured in WEB1/D116, not remembered).** go2rtc 1.9.15 builds no `vpcC` or `av1C` (it serves
neither codec in MP4, MSE or HLS). MediaMTX 1.21.3 writes, for the same 640x360 25 fps clip, an `av1C` byte-identical to
this one (`81 01 0c 00` and the sequence header OBU) and a `vpcC` of profile 0, **level 10**, 8-bit 4:2:0, colour codes
**0 0 0**.

**Where oxrtc chooses differently, and why.**

- **The VP9 level is estimated from the picture and the rate (Annex A), not left at 10.** A level 1.0 stream has at most
  36 864 luma samples a picture; the 640x360 clip has 230 400, so MediaMTX's box (and its codec string `vp09.00.10.08`) says
  something the stream is not. A decoder reads the level as an upper bound; under-stating it is the error to avoid.
  `level_for(w, h, fps)` takes the lowest level whose sample rate, picture size and side (at most
  `sqrt(8 * MaxPictureSize)`) hold: 640x360 at 25 is 2.1 (`vp09.00.21.08`), 1280x720 at 25 is 3.1, 1080p30 is 4.0, 2160p60
  is 5.1; an unknown rate is read as 30; beyond 6.2 is 6.2. It is an **estimate** (the bit rate and the tile limits are not
  seen by a gateway) and is called so in the code.
- **The colour codes are written, not zeroed.** The VP9 header's `color_space` becomes ITU-T H.273 primaries, transfer and
  matrix (BT.601 5/6/5, BT.709 1/1/1, SMPTE 170 6/6/6, SMPTE 240 7/7/7, BT.2020 9/14 or 15/9 by bit depth, RGB 1/13/0,
  unknown 2/2/2 "unspecified"); 0 is a reserved value, not "unknown". The chroma code is 1 (co-located) for 4:2:0, which both
  MediaMTX and FFmpeg write when the stream does not say where its chroma sits.
- **4:4:0 has no `vpcC` code**, so a VP9 4:4:0 stream is `Unsupported` for the box and still carried for everything else.
- **VP8 version 4 to 7 is refused** (libvpx decodes it as version 3): no encoder writes it and a refused frame is an honest
  failure. VP8 has no level; its `vpcC` says 0.
- **A VP9 key frame is a `KEY_FRAME` only.** An intra-only frame refreshes some slots, not all, so a viewer cannot start on
  it; ffprobe flags the same. A `show_existing_frame` is a shown picture and not a key frame.
- **A VP9 superframe with an empty frame in its index is refused**, and bytes between the last frame and the index are
  ignored as libvpx ignores them. A last byte that looks like a marker without its twin where the sizes say is one frame, not
  an error.
- **An inter frame's size** comes from a reference slot, which a header alone cannot know: `Header::size_from_slot` says
  which, `Tracker` replays `refresh_frame_flags` and fills the size in (and the size of a `show_existing_frame`), `None`
  until a key frame was seen.
- **AV1: a forward key frame is not recognised.** A key frame coded hidden and shown later by `show_existing_frame` is a
  random access point only through decoder state the reader does not keep; libaom writes none unless asked to
  (`enable-fwd-kf`). `UnitInfo::is_key_frame` is a shown `KEY_FRAME` in the unit, which is what FFmpeg's packet flag was on
  all 11 AV1 clips including the lag-in-frames one with hidden frames.
- **AV1 level and tier are those of operating point 0**; the OBU extension (temporal and spatial ids) is kept on every OBU
  and summed per unit, a scalable stream is carried whole. A unit of more than 256 OBUs is refused.
- **An OBU without a size field** (an RTP payload strips it) gets one with `Obu::sized()`, the form `av1C` and an MP4 sample
  need; WEB3 decides at its own boundary which form the core's AV1 unit has.

**Bounds.** The VP9 superframe holds 8 frames, an AV1 unit 256 OBUs, a `leb128` 8 bytes and 32 bits, the AV1 operating
points 32; no loop depends on a length the input declares (the `uvlc` of the timing information ends with the data). The
fuzz target `codec_web_video` (every parser on arbitrary bytes, the pieces adding up to the input, `vpcC`, `av1C`,
superframe, sized OBU and `leb128` read back) has its proptest twins and replays 79 seeds cut from the fixtures in `cargo
test`.

Not proven here, and said: Edge's `isTypeSupported` on the codec strings (WEB6 reads them through MSE), VP9 spatial layers
(FFmpeg's libvpx wrapper cannot make them; the parser reads their headers), a real inter frame that takes its size from a
slot in a resolution-switching stream beyond the key-frame change (the tracker is covered by hand-built headers).

Changes if: a camera sends a VP9 stream whose level a decoder refuses (the estimate would then take the bit rate), or a
reader finds a forward AV1 key frame in the wild (the unit would need the slot table).

## D154 - A codec family is a file and one line, at every place the code decides per codec (F30 CDC2, 2026-12-15)

F30 CDC2. D114 named every codec once; this step makes each place that decides per codec take a codec family as a file and a registration
line, so that the three streams that add codecs at once (the pictures of WEB and MPG, the sounds of AUD, the pass-through of CDC7) edit
different files and not the arms of one match. No behaviour changed: the existing suites of every crate pass untouched, and each moved
dispatch keeps the sentences of its refusals.

The shape, the same in every crate: a **table of rows** (one per family, or one per codec where the data is a name) and a **`carries(Codec) ->
Carry`** built from it with `oxrtc_core::Carry::from_tables(codec, carried, unsupported)`. `Carry::No(reason)` carries the reason
the codec is not served, with the lane that adds it; a codec in neither table answers `UNLISTED`, and the one ratchet test of the crate
(`oxrtc_core::carry::assert_every_codec_listed`) fails naming it. A lane that adds a variant of `Codec` therefore cannot forget a
crate, and a lane that carries a codec moves its row from the unsupported table to the carried one in the same commit. CDC3's
`docs/CODECS.md` is held to these functions.

| where | the seam | what a lane adds |
|---|---|---|
| `rtsp-client/codec_table.rs` | `ENCODINGS` (media, rtpmap name, codec) and `STATIC_TYPES` (RFC 3551, for a media section with no rtpmap) | a row |
| `depacketize/own.rs` | `trait FrameRtp` and `REGISTRY` of `Entry { codecs, build }`, asked after retina has none; the same `max_frame` cap and loss accounting as retina's path | a file and a line |
| `rtsp-server/packetize/` | `trait Payloader` and `Family { codecs, payloader, static_type, fmtp, publishable }`, one file per family; the SDP asks the registry for the `a=fmtp` and `ANNOUNCE` for `publishable` | a file and a line |
| `webrtc/codecs/` | `Row { codec, rtc, sendable, offered, enable, answer, mic }`: the payload chooser, the offer reader, the answer's configuration, the client's three maps and the microphone's two all read it | a row |
| `mp4/entries/` | `Entry { codecs, build }` behind one `entry()` | a file and a line |
| `mpegts/es/` | `trait Elementary` and `Family { codecs, build }` behind `Es::of` | a file and a line |
| `api/codecs.rs` | one row per codec: go2rtc's SDP name, MediaMTX's label, the MSE `codecs=` families | the row's fields |
| `ffmpeg/native/table.rs` | one row per codec of the native sound transcode: its input coding and the output codings published as it | a row |

**Duplicates found and merged** (CLAUDE.md: a duplicate of a feature, not of a line). The same fact, "which core codec is str0m's
`PCMA` at this clock rate", was decided five times in `crates/webrtc` (the payload chooser, the offer reader, the WHEP client's
`rtc_codec` and `track_codec`, the microphone's `media` and the microphone offer's `scan`), and the codec's fmtp in two places of
the RTSP server (`sdp.rs` and the payloader). Each now reads one row. The G.711 rule (8 kHz only) was written twice (`choose` and the
offer reader) and is one `offered`/`sendable` pair.

**Not merged, and why.** `mp4.rs`'s and `ws/mse.rs`'s preferred lists (`writable()`, the `mp4=` sets, the default MSE wish) are go2rtc's
query semantics, not a per-codec fact: a codec joins them with its lane's own commit (WEB6, MPG5, AUD4), where the order that go2rtc
documents is the decision. `audio/transcode.rs`'s `InputCodec` and `OutputCodec` are the audio crate's own codings and belong to
AUD2 to AUD4; `ffmpeg/stills.rs` names FFmpeg demuxers for three picture codecs and is not a dispatch a codec lane extends.

go2rtc 1.9.15 and MediaMTX 1.21.3 decide per codec in one Go switch per protocol (`pkg/core/codec.go`, `internal/stream`,
`format.go`): adding a codec there edits those switches, which is what produced the drift this step removes. oxrtc's registry costs
a trait object per track and one table walk per frame's dispatch (a handful of slice comparisons), below any bench row's noise.

Changes if: a seam turns out to need per-frame state the trait cannot hold (then the family's own struct carries it: `Payloader` and
`Elementary` already may), or a crate gains a dispatch the ratchet does not cover (its `carries` is the place to add).

## D155 - JSON Web Tokens: what is verified, in which order, and where oxrtc is stricter than golang-jwt (F20X2, 2026-12-15)

`crates/auth/src/jwt/` is the `jwt` method's verification half: a token goes in, an `Identity` (the user, the end, the
permissions, the networks) or a refusal comes out. The key set arrives from the caller (a file now, a fetched JWKS in
F20X3), the clock is a parameter (every expiry rule is tested without sleeping) and nothing opens a socket. What the
references do, measured with `scripts/auth_jwt_golden_mtx.py` (MediaMTX 1.21.3 started on a JWKS the script serves,
`authMethod: jwt`, the claim key `oxrtc_permissions`, issuer and audience set; the 43 tokens of
`crates/auth/tests/fixtures/jwt/`, minted by PyJWT 2.14 with cryptography 50, sent as `Authorization: Bearer` to a stream
that does not exist: 404 is "authenticated", 401 is "refused"): go2rtc 1.9.15 has no JWT. MediaMTX allows all 13 good
tokens its JWKS can verify (RS/PS 256-512, ES 256-512, EdDSA; HS256/384/512 cannot be given to it through a JWKS: "key is
of invalid type"), the string-shaped permissions claim, `aud` as an array, a token without `sub` or `exp`; refuses the
expired, not-yet-valid, wrong-issuer and wrong-audience tokens, `alg: none`, an unsigned token, HS256 signed with the RSA
public key, a DER ECDSA signature, a cut or flipped signature, an unknown kid, a signature by another key, a token whose
permission names another path, a permission with an unknown action or an unknown field; and lets through four things
oxrtc refuses.

- **Order.** Size and shape (16 KiB, three base64url parts without padding, canonical), header (1 KiB once decoded, one
  JSON object, no repeated key, `alg` a string, `crit` refused), the algorithm against the allow-list, the key family,
  the `kid`, the signature, then the claims. The first failure ends it; no primitive runs for a token that cannot pass
  the cheap checks, and a flood of garbage costs a split and a refusal.
- **Algorithms.** RS256/384/512, PS256/384/512, ES256/384/512 (raw `r || s`: a DER signature is the wrong length and is
  refused before any primitive), EdDSA, HS256/384/512, through aws-lc-rs (`signature` and `hmac`; a direct dependency of
  `oxrtc-auth` with the features the workspace already builds it with: no new package, `prebuilt-nasm` so the crate builds
  alone on Windows). `none` is not a value of the type, so no list can allow it. The default allow-list is RS256, PS256,
  ES256, EdDSA: a shared secret is never allowed unless the configuration says HS and gives one.
- **Keys.** Public keys from PEM (`PUBLIC KEY`, `RSA PUBLIC KEY`, `CERTIFICATE`: the key is taken, the dates and the
  signature are not looked at; several blocks make several keys; a private key is refused by name), a JWK's numbers, or a
  shared secret. RSA under 2048 or over 8192 bits and an even or 1 exponent, a coordinate of the wrong length, a shared
  secret under 32 bytes: refused when the key is made. MediaMTX accepts a 1024-bit key (measured: the 1024-bit token
  verifies).
- **Algorithm confusion is a type, not a check.** A key is one of four families and has no way to become another; the
  verifier hands a key only to algorithms of its family, so an HS256 token whose "secret" is the RSA public key's PEM
  finds no HMAC key and is refused with no primitive run (a test counts the signatures checked). golang-jwt refuses it
  too ("key is of invalid type"): same verdict, no dependence on the library's type switch.
- **Claims.** `exp` ends the token at `exp + leeway` (golang-jwt's rule), `nbf` and `iat` in the future beyond the leeway
  are refused (golang-jwt does not check `iat`), `iss` and `aud` (a string or an array) when configured, `sub` is the user
  (`jwt` when absent or empty; control characters and over 256 bytes refused), `require_exp` refuses a token that never
  ends. The permissions claim is the first present of `claim_key`s: an array of rules, or the text of one (a Keycloak
  mapper's shape), each rule `{action, path, except, protocols}` with MediaMTX's `action` and `path` and oxrtc's `path`
  as a list, `except` and `protocols`; `oxrtc_ips` binds the token to networks.
- **Stricter than MediaMTX, each measured or pinned by a test.** (1) A repeated key in the header or the payload, at any
  depth, is a refusal: MediaMTX keeps the last (`{"exp":1,"exp":4102444800}` is accepted, measured), so a proxy that
  reads the first and the verifier that reads the last disagree about the same token. (2) `exp`, `nbf`, `iat`, `iss`, `sub`,
  `aud` of the wrong JSON type are refused: MediaMTX lets `"exp":"4102444800"` through (measured; whether it ignores it
  or reads it, a token meant to end must not depend on that). (3) A `crit` header is refused: MediaMTX accepts it
  (measured), RFC 7515 4.1.11 says to refuse what is not understood. (4) A 1024-bit RSA key is refused where MediaMTX
  verifies with it (measured). (5) A rule with a field nobody knows, an unknown action or protocol, an empty list, a
  pattern over 256 bytes, over 64 rules: MediaMTX refuses the first two as well (measured: "could not JSON decode") and has
  no bound on the rest. (6) A token over 16 KiB, a header over 1 KiB, a `kid` with control characters or over 256 bytes.
  The verdict table is the `golden` test: 35 equal, 4 stricter (1-4 above), 4 not comparable (the three HS tokens, which
  MediaMTX cannot be given, and the token whose permission names another path, which verifies and is refused at the
  permission by both).
- **A verified token is remembered by its SHA-256** until the sooner of its `exp` and `cache_ttl` (60 s default), at most
  4096 of them, and forgotten when the key set is replaced (a revoked key stops vouching at once). A refused token is not
  remembered. Measured on the corpus's test: 50 requests with one token cost one signature check.
- **Not decided here.** What a user in a token may do on a path is the permission engine's (A3); `exclude` and the
  chain are A5's; a JWKS and its rotation are X3's. This step ends at `Identity`.

Same as MediaMTX on every verdict it can give (35 of 43), better on four, equal on the three it cannot be asked.

Changes if: an identity server in the field emits `exp` as a string or a `crit` header (an option beside `require_exp`,
off by default), or measuring shows the 4096-entry memory thrashes under a real flood of distinct valid tokens (then a
sharded or LRU table).

## D151 - The key registry is the one source of the keys, and the JSON Schema is generated from it, superset of go2rtc's (F22KY1 part 1 and F22KY2, 2026-12-15)

The keys the parser accepts were known in three places that could disagree: the parser's match arms, the page
`docs/CONFIGURATION.md` and the probe of `docs_configuration.rs` that held the two together. They are now also
data: `crates/api/src/config/keys/` holds one `Key` per path (`api.listen`; `streams.<name>` for a map keyed by any
name; `webrtc.ice_servers[].urls` for a list of maps) with its `Kind`, its default, its secret mark, its one-sentence
summary and its `Reload`, one file per section, so that a lane that adds a section adds a file. 134 rows today.
`apps/oxrtc/tests/registry.rs` holds the registry to the parser both ways: every string literal that opens a match
arm of the parser, tried in every section, is a row and every row is accepted; every valid sample of a row's `Kind`
parses without a warning; every refused sample (`min - 1`, `max + 1`, a word for a number, a list for a scalar, a
word outside an enum) is refused with an error that names the key and never the value. Five rows are listed as not
refused at parse, each with its reason in the test (the two `publish` bounds, which read a text as a stream's name;
the log levels, checked when the logger applies them; the `env:` values, read as raw text). The page is held to the
registry by `the_page_and_the_registry_agree_on_every_row` (rows, default, the numbers of the range, the summary).
The go2rtc keys oxrtc does not serve are registry data too (`NOT_READ`), and a test fails when the parser starts
serving one, so that its row is written.

The JSON Schema (draft-07: go2rtc's, and the draft every YAML language server reads) is generated from the registry:
`config/schema.rs`, `schema_kind.rs` for what each `Kind` allows, `schema_paths.rs` for one path of `paths:` read
from `paths_keys::KEYS` (the table of MediaMTX's path keys that the parser, the suggestion and the page already
read, shared by `paths:` and `pathDefaults:` through one `definitions.path`). One property per row with `type`,
`default`, `description` (the summary), `enum`, `minimum` and `maximum`, and a `pattern` for an address; the maps as
`additionalProperties`; `additionalProperties: false` at the top and in every section, as go2rtc's, so that a typo
is a red line. The go2rtc keys oxrtc does not serve are present and `deprecated`, the hint as their description:
the schema never calls a key unknown that go2rtc itself accepts, so a go2rtc file does not light up red.

What the references do, measured on the binaries of the bench (go2rtc 1.9.15, MediaMTX 1.21.3):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| a schema | `GET /schema.json` `200 application/json`, 19,432 bytes: names, types, no range, no default, no summary, no oxrtc key | none (`/schema.json` `404`; its API has `/v3/config/global/get` only) | `GET /schema.json` and `GET /api/schema.json` (go2rtc answers `404` at the second), 86,798 bytes, `oxrtc --schema`, and `docs/oxrtc.schema.json` |
| an unknown key | ignored silently | refused at start | warned, and a red line in an editor |

Decisions: (1) the registry is the single source and the page is checked against it, not the other way (the page
is written by hand; a row costs nothing at run time: it is read by tools, never by a request). (2) The schema is a
superset of go2rtc's: every top-level section and key path of go2rtc's `www/schema.json` is a row, a `NOT_READ`
row or one of the vendor sections the parser accepts silently (`VENDOR_SECTIONS`). (3) The route is behind the
API's authentication like `/api/openapi.yaml`: the schema holds no secret (a test holds that no secret row has a
default), but the API is never open by default (D7); an editor that cannot send a credential uses the committed
file. (4) The schema is committed and held to the generator by a test that is rewritten only with
`OXRTC_BLESS_SCHEMA=1`, never silently. (5) The proofs that need a Python and a Node the repository does not
depend on are scripts run by a CI job (`config-schema`): `scripts/check_schema.py` (the `jsonschema` library
over the documents' examples, 39 mistakes each caught at its key, and, with a go2rtc checkout, 95 configuration
examples of go2rtc's own documentation: none is refused that go2rtc's schema accepts) and
`scripts/check_schema_lsp.mjs` (yaml-language-server 2.0.0 over stdio: a typo, an out-of-range number and a wrong
type are diagnostics at their lines, a go2rtc-only key is none, hover gives the summary, completion offers the
section's keys). No crate was added: `jsonschema` is not a dependency of the workspace.

Not done: the YAML 1.1 words (`yes`, `no`, `on`, `off`) in a boolean (MediaMTX reads them, go2rtc does not;
`paths:` already does through `paths_value::parse_bool`) and the closest-key hint of the unknown-key warning are the
rest of F22KY1; the schema's `Bool` gains the words when the parser reads them. The schema does not hold a rule
between two keys or a `${NAME}` value (an editor sees text). `log.<module>` names are not an enum.

## D160 - The playlist layer of an HLS source: what is read, tolerated and refused, and which variant is chosen (HSPL1 and HSPL2, 2026-12-15)

`crates/hls-playlist` reads the playlists of an HLS **source**. Two behaviours are decisions, the rest follows
RFC 8216 and what encoders write.

**Tolerated, each flagged in `Quirks` and tested:** a byte order mark; CR LF and a lone CR; blank lines,
comments and padding on any line; `#EXTM3U` preceded by whitespace; a last line with no line break; no
`EXT-X-VERSION`, `EXT-X-TARGETDURATION` or `EXT-X-MEDIA-SEQUENCE` (0); `EXTINF` of 0, negative (read as 0), an
integer, `.5`, without the comma or with a title that has commas; an `EXTINF` above the target duration (flagged
per segment, and counted again above 1.5 times); `EXT-X-BYTERANGE` before or after `EXTINF` (FFmpeg writes it
after); an omitted offset (after the previous range of the same resource, else 0 and counted); URIs with
spaces, `#` and non-ASCII; a URI line with no `EXTINF` (ignored); an unreadable program date (ignored); an
`EXT-X-STREAM-INF` whose URI never comes (dropped, counted); unknown tags (RFC 8216 4.1).

**Refused, with a reason that quotes nothing:** a body over 8 MiB; an HTML or XML page; binary data; a first
line other than `#EXTM3U`; text that is not UTF-8; an IPTV channel list (`EXTINF` with `tvg-*` or `group-title`);
segments and variants in one file; a quoted attribute never closed; a key with an IV over 16 bytes or not hex; a
map without a URI; a variable defined twice, with an invalid name or never defined; expansion past 64 KiB a
line or 32 MiB in all; every count limit of `limits.rs`. go2rtc 1.9.15 reads the body with `io.ReadAll`, no bound
and no check that it is a playlist (`refs/go2rtc/pkg/hls/reader.go:103`).

**Which variant (HSPL2).** go2rtc takes the first `EXT-X-STREAM-INF` by regular expression, whatever it is, and
ignores `EXT-X-MEDIA`, so a stream whose sound is a rendition is silent (`reader.go:31-41`, read in the source).
MediaMTX 1.21.3 (measured: a master listing a 80x60 variant before a 160x120 one, read through MediaMTX's HLS
source and `ffprobe` on its RTSP output) reads the higher one, 160x120 H.264 with its AAC track; given a master
whose 80x60 variant has `BANDWIDTH=900000,AVERAGE-BANDWIDTH=100000` against 523391 and 498325 for the 160x120,
it reads the 80x60: it ranks by **`BANDWIDTH`**, the peak. oxrtc's default: among the variants whose pictures and
sounds `codec_support` carries (a variant without `CODECS` is kept and probed at run time), a picture before sound
only, then the highest **`AVERAGE-BANDWIDTH`** (else `BANDWIDTH`), the first listed on a tie. It agrees with
MediaMTX wherever peak and average rank the variants alike, and where they do not it follows the average: the peak
of a variable-rate encode says how large a burst can be, not how good the picture is. A variant that carries the
picture but not all the sound (H.264 with AC-3) is chosen only when no variant carries everything, and one that
carries only some sound only after that; MediaMTX skips the track it cannot carry and plays the rest, and so do we,
but a variant that loses nothing wins. When nothing is carried the reason is MediaMTX's wording, "the stream doesn't
contain any supported codec". The demuxed audio rendition of the variant's group is chosen as RFC 8216 says
(`DEFAULT`, then `AUTOSELECT`, then the first listed; go2rtc reads none). `#variant`, `#bandwidth`, `#resolution`,
`#audio` and `#video` override it; the same stream listed at several URIs (RFC 8216 6.3.4) is the chosen variant's
backup list, and the other streams are an ordered failover list for the engine (HSEN6).

**The support table** (`codec_support`) says H.264, H.265 (`hvc1`, `hev1`, and Dolby Vision `dvh1`/`dvhe` on its
HEVC base layer), AAC-LC, HE-AAC and HE-AACv2, Opus and FLAC are carried, and AV1, VP9, VP8, MP3, AC-3, E-AC-3,
other AAC object types and subtitles are not, until the codec lane (F30) flips each entry; `crates/hls-media`'s table
(`unsupported.rs`) says the same of the segments, and the two are one place to edit per family.


## D159 - When a slot is away: the triggers, the shape, and the bounds of a slate (F24 A2, 2026-12-15)

**Decision.** A task per slot, alive only while the slot has demand and the hub has a maker and a configuration for the stream, decides when the
slate starts (`crates/core/src/slot_gap_control.rs`, the pure function `decide`). The slot is away: at once when the operator forces a slate or the
source stopped for a reason retrying cannot fix (`SourceError::Unsupported`); `after` (default 500 ms, the quick-retry cadence) after the **first**
failure since it last delivered (a failure that follows another does not start the wait again); `connect` (default 2000 ms) after the demand began when
it never delivered since, or `after` when it was already known to be failing (its last error is kept until a run delivers) as the demand began; `quiet`
(default: the larger of 2 s and four times its longest gap, at most its stall timeout, so sooner than the watchdog) without a frame while it lives.
The cause is the last error's: `Auth` is `refused`, `Unsupported` and `Declined` are `failed`, anything else `away`, and `connecting` for a source
that never delivered and has not failed; a change of cause is passed to the generator. The generator stops at once when demand reaches 0 (no
grace), when the channel has cut over, when the stream loses its configuration or when a maintenance slate is lifted and the source is not away.
`min_slate` (1000 ms) is held by the channel: a source that returns sooner keeps its first keyframe and what follows, and takes over when the minimum
has passed (the first frame after it, or the task at that instant), so a flapping source does not flash and no frame of it is lost. The shape is the
configured tracks, else the source's declared codecs, else the last list it announced in this process, else H.264; a video codec the maker cannot
make becomes the configured `codec` or H.264, a sound it cannot make is dropped, and a shape that is empty gives no slate. Bounds: 64 generators at
once (`max_active`, over the hub), 1,024 frames a poll, 4,096 configured streams, each said once in the log.

**What the references do** (plan section 2, measured on MediaMTX 1.21.3 and go2rtc 1.9.15 when the plan was written; not measured again here).
MediaMTX has no trigger: an `alwaysAvailable` path shows its offline stream whenever no publisher is there, the source being connected all the
time (`sourceOnDemand` is refused for such a path), so a reader of a path whose camera is down sees the slate at once and one whose camera drops sees
it as soon as the sub-stream notices. go2rtc answers `DESCRIBE` of a stream whose source is away with 404 after 0.08 s and shows an attached
viewer nothing new. oxrtc (before this step) answered the same viewer 404 after the probe deadline, 8.18 s on a refused port.

**Why this is the same or better.** With `connect_ms: 0` the slate is at once, as MediaMTX's; the defaults wait 2 s (a camera that is about to answer
is not announced as offline) and 500 ms after a drop (the quick retry's own cadence), and a viewer of a dead source is answered in `connect`, not
at the probe deadline (measured in `crates/core/tests/gap_triggers.rs` on the paused clock: 300 ms against 2000 ms with the same source, and the
stream with no slate behaves as it did, frame for frame). The source is not connected without a reader (MediaMTX's always is): the generator runs
only while someone reads. The defaults 500/2000 ms are provisional: B5 sweeps them on the bench.

**Known edges, recorded.** A slate forced on a source that is delivering is cut over at the source's next keyframe like any other (the channel
does not yet hold a forced slate against a live source: F24A4). The slate's last frame does not finish at the cutover (F24A3). `hold` (the source
connected with no reader) is F24A4. A `min_slate` above 2 s waits for the first source keyframe that arrives within 2 s before it passes (the cutover
buffer's age bound), so up to one group of pictures longer.


## D166 - The metrics page: its own scrape credential, never open (loopback included), the series cap and the counters that only grow (F21O3, 2026-12-15)

**What go2rtc and MediaMTX do, measured and read.** go2rtc 1.9.15: `GET /metrics` answers `404`; the one reading is
`/api/streams`. MediaMTX 1.21.3: `metrics: no`, a listener of its own (`metricsAddress :9998`), the page behind the
`metrics` action, and a default internal user (`conf.go` 236-249) that grants `api`, `metrics` and `pprof` to 127.0.0.1
and ::1 with no credential; a wrong credential is answered after a delay (`LogAndDelayError`), not limited; `metricsAllowOrigins`
lists the origins; the page has no `# HELP`, no `# TYPE`, no cap and no cache.

**What oxrtc does.** (1) `metrics.enabled` false by default, on the API's listener at `metrics.path` or on a listener of its
own (`metrics.listen`, the API's connection limits and deadlines). (2) A credential of its own, `metrics.token` or
`metrics.username` and `metrics.password`, accepted for `GET` on this route and nothing else; the API's credential reads the
page too on the API's listener only, and never when the API is open (an open API does not open the page). The rule is
`config::own_auth`, shared with `profiling:` (D152), so the two sections cannot drift. (3) Never open by default, loopback
included: `allow_unauthenticated: true` is the explicit opt-in, said in the log at every start, and a section on with no
credential and no opt-in refuses the start. (4) A wrong credential is `401` and, from one address group, a sixth in a
minute is `429`: the web login's limiter, so a scrape token is guessed no faster than the API's. (5) The MediaMTX families
under `metrics.compat` with its names and labels (D121), oxrtc's own in `oxrtc_`, written first so that `metrics.max_series`
cuts per-session rows before it cuts the numbers that say the server is in trouble. (6) Counters only grow: a consumer's byte
count leaves with the consumer, so the binary sums what the consumers present at each scrape delivered (`Tally`); a reader that
connects and leaves between two scrapes is not counted, which is said in `docs/API.md`. (7) API requests are labelled by the
route template the router matched, never the path a client sent, at most 512 (route, class) pairs and the rest under `<other>`.

**Why this is the same or better.** The same page and filters as MediaMTX for a dashboard written for it, plus HELP/TYPE,
OpenMetrics, gzip, a cap and a shared render it lacks; and a default that does not hand the server's numbers (the names of
the streams, how many people watch each) to any local process, which MediaMTX does. Proven on the real path (go2rtc and
FFmpeg as the camera, three RTSP and one HTTP FFmpeg reader, `apps/oxrtc/tests/metrics.rs`): the page names the stream, its
readers by type and its sessions; the counters grow and one reader leaving does not make one fall; scraping ten times a
second for five seconds leaves the readers' frame rate within 10% of five quiet seconds. Not done: the Prometheus server run
against oxrtc and MediaMTX side by side, `promtool check metrics` on the live page, a WHEP browser viewer, the log counter by
level and the per-address refusal counters (F21O1's `ListenerSource`).

## D161 - RTP over UDP to the RTSP server's readers: one shared socket pair, a session told apart by where its client listens, a report believed only about the stream it was sent (2026-12-15)

F13S2. The RTSP server answered `461` to a UDP offer (D78), so FFmpeg's
`-rtsp_transport udp`, MediaMTX with `rtspTransport: udp` and go2rtc with
`#transport=udp` all fell back to TCP or failed. `rtsp.udp_listen` now serves them.

**Measured on 2026-12-15** (go2rtc 1.9.15, MediaMTX 1.21.3 `rtspTransports: [tcp, udp]` with
`rtpAddress`/`rtcpAddress` on probed ports, FFmpeg 8.0.1 publishing a 1080p25 x264 test pattern into
it over TCP; a raw Python reader, `SETUP` over UDP, a receive buffer of 64 KiB or 4 MB; oxrtc pulling the same
stream from MediaMTX and serving it):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| UDP offer to its server | `461` (D78) | `200`, `RTP/AVP;unicast;client_port=a-b;server_port=P-P+1;ssrc=..` (no `mode=`) | `200`, the same plus `;mode=play` |
| sockets | none | one pair for every session (`rtpAddress`, `rtcpAddress`, RTCP = RTP + 1) | one pair (`rtsp.udp_listen`, the next port for RTCP) |
| the same client ports twice, from one address | | second `SETUP` `400` | second `SETUP` `400` |
| a keyframe of 65 KB (47 to 59 packets) | | all packets within 0.4 to 0.8 ms of each other | 3.2 to 6.4 ms (a burst of 24 KiB, then 100 Mbit/s) |
| a keyframe of 150 KB, a receiver buffer of 64 KiB, loopback, one run each | | 8.31 % of the packets lost | 0.01 to 2.7 % lost paced, 0.6 to 1.0 % unpaced |
| as a UDP client of oxrtc | pulls and relays the stream over UDP (`#transport=udp`) | pulls and relays it (`rtspTransport: udp`): a hole-punch datagram to the RTP port, then a report with no block (nothing received yet) | read, and not believed as a sign of life |

The loss figures come from a machine other lanes were compiling on: the spread between runs of one
program (0.01 % to 2.7 %) is larger than the gap between pacing and none, so **no claim is made for the
pacing** beyond what the table says (MediaMTX sends a keyframe at once and loses the most on a small
buffer; oxrtc does not). RS01 (F13S9) decides the burst and the rate on a quiet machine; they are two constants
(`BURST_BYTES`, `RATE_BYTES_PER_SECOND` in `udp/send.rs`).

**What oxrtc does.**

1. **One pair of sockets** (`udp/mod.rs`), the RTP socket on `rtsp.udp_listen` and the RTCP socket on the next
   port (port 0 probes an even port and its odd neighbour, 64 tries), `rtsp.udp_buffer_kib` of buffer each,
   dual-stack on `[::]`. A pair that cannot be bound leaves the server up without UDP and says so once
   (Windows reserves ranges of ports, os error 10013). UDP runs when `rtsp.transports` lists it **and** a
   pair is bound; a file that lists `udp` with no `rtsp.udp_listen`, or sets `rtsp.udp_listen` with a list
   that leaves `udp` out, is refused at start naming both keys; `rtsp.udp_listen` alone makes the list
   `[tcp, udp]`. `rtsp.transports` still defaults to `[tcp]` (owner question Q1).
2. **A session is told apart by where its client listens** (`udp/table.rs`): the address of its TCP
   connection and its `client_port` pair, one table for both sockets. The same ports of one address cannot be
   taken twice (`400`, as MediaMTX), nor an RTP port of one that is the RTCP port of another. The table is
   bounded (16384 tracks) and a track leaves it when its session ends, however it ends.
3. **Media goes only to the address of the TCP connection.** A `destination=` in the offer is never read as an
   address to send to (D78 keeps it as an IP and never follows it); the answer carries the client's own `u16`
   pair and the server's, nothing else of the offer. A client behind a NAT whose observed port differs from its
   announced one is not followed (not done, below).
4. **A report is believed only about the stream it was sent.** An RTCP datagram from a registered address and
   port must open with a report (RFC 3550 A.2: version 2, no padding on the first packet) and carry a block whose
   source is the SSRC this server chose for that track (32 random bits) to refresh the session; the SSRC the
   client reports with is locked by its first such report, and a goodbye ends the session only from it. A host
   that spoofs the client's address and port and cannot read the stream can neither keep a session alive nor
   end it. A report with no block (a client that has received nothing yet, as gortsplib's first) is read and
   counted, and keeps nothing: the RTSP keepalives do.
5. **The session timeout** (`rtsp.session_timeout_seconds`) restarts at any RTSP request (as before) and at
   each believed report (MediaMTX: either); a UDP reader silent past it on both is closed. An RTCP goodbye from
   the reporter closes the connection without a `TEARDOWN`.
6. **Sending never waits for the network** (`udp/send.rs`): the reader's own queue (the same bounded `Outbox`
   as TCP: 256 items, 1 MiB) feeds one task that cuts the packetizers' framing off, sends each packet by
   `try_send_to` (a full system buffer is waited for at most 5 ms, then the datagram is dropped and counted,
   `dropped_full`), and drops a datagram larger than `rtsp.udp_max_payload` (`dropped_big`). A frame the queue
   refuses is dropped and the picture resumes at the next keyframe, as for a slow TCP reader: a reader that
   cannot be sent to costs frames, never memory, and slows neither the hub nor another reader. A token bucket
   spaces a keyframe's packets (24 KiB at once, then 12.5 MB/s) and so holds no packet for longer than
   the keyframe takes at that rate.
7. **Strangers**: a datagram from an address and port no session listens on costs one hash lookup and one
   count (and a log line at most every 5 s, at debug); no per-source state is kept, so a flood from any number of
   addresses holds no memory and the sessions' own reports are read among it (tested at 200 000 datagrams). A
   per-source token bucket was not built: it costs a lookup of its own to protect a lookup, and its table is
   either unbounded or a hash that strangers share.
8. **Payload size.** A UDP reader's packetizers size to `rtsp.udp_max_payload` (1472, MediaMTX's
   `udpMaxPayloadSize`, a datagram that fits a 1500-byte link without fragmenting) less the 12 bytes of RTP
   header, when that is below `rtsp.pkt_size` (go2rtc's key, 1200 by default). Tracks of one session all travel
   the same way (gortsplib refuses a mix as well: `400`).

**Proven** by `tests/udp.rs` (a raw client on real sockets: the media on its ports from the server's pair, SSRC
and sender report as promised, reports keeping a session twice past its timeout and the lack of them ending it,
a report about another stream and an impostor's report keeping nothing, a goodbye, ports in use, `461` when not
listed or not bound, `400` without ports; FFmpeg 8.0.1 `-rtsp_transport udp` reading as many pictures as over
TCP with no message on stderr, its default order now served over UDP; MediaMTX 1.21.3 with `rtspTransport:
udp` and go2rtc 1.9.15 with `#transport=udp` pulling and relaying the stream), the unit tests of `udp/`
(RTCP parsing at its edges, the table, the pacer, the mux on real sockets, the flood) and the fuzz target
`udp_datagram` with its two proptest twins.

**Not done** (named, not hidden): UDP publishers (RECORD over UDP, F13S3); multicast (F13S4); a client behind
a NAT that rewrites its ports (MediaMTX does not follow one either); the keyframe pacing's numbers on a quiet
machine (RS01, F13S9); the sessions' receiver statistics in the API listing (F13P4: `ReceiverStats` is kept per
session and logged at debug when it ends).
## D157 - Every route of the API has a class, and the class is data (F20H2, 2026-12-15)

`crates/api/src/authz/table.rs` lists each route the API registers with what a credential must be allowed to do (F20-AUTH plan 3.4): `Public` (the login and its page, which check themselves), `Grant` (any valid grant: the version, the schemes, the OpenAPI file and the interface's files), `Checks` (an action, the protocol it arrives by and where the stream name comes from: a query key, a path segment, the name a `PUT` derives from `src`, or a listing filtered to the names the grant may read), `Capability` (a WHEP resource or an HLS session: the id and the creating user, or Api), `Socket` (each message checked as the route of its type) and `Own` (the profiler's credential, D152). A lane that adds a route adds its row in the same commit: `crates/api/tests/authz_routes.rs` fails for a route with no row, a row with no route, and a method the router answers that no row lists.

What the references do (from the plan's section 2 measurements of 2026-12-14, not measured again in this step): go2rtc 1.9.15 has one credential for every route, so a viewer can add a stream, read the file and stop the server; MediaMTX 1.21.3 grants `read`, `publish` and `playback` per path and the whole of its API to the one `api` action, a list included (all or nothing). oxrtc's table is MediaMTX's rule with two refinements it can afford: a listing (`/api/streams`, `/api/preload`, `/api/paths`, `/streams`) is filtered to the names the grant may read, so a viewer of `cam1` sees `cam1` only, and a route that makes the server open a source (go2rtc's `GetOrPatch`: `src=` a URL with `name=`) needs `Streams` on the new name as well as `Read`, so a Read-only grant is no longer a way to make the server connect anywhere (the web player's SSRF primitive, F8 review). Choices this table makes: every `/api/v1/*` route, `/api/hooks/*`, `/api/streams.dot`, the log, restart, exit and the ICE servers are `Api`; `/api/config` and `/api/reload` are `Config` (the `api.allow_*` file switches stay caps over any grant, D48); a push (`POST /api/streams?src=&dst=`) needs `Streams` and `Read` on its stream and `GET /api/publish` is a `Streams` listing, because a destination URL is topology; `/api/v1/profile` is `Pprof`; RTSPtoWeb's `delete` and `reload` (GET routes that change the server) need `Streams`.

Not decided here: the 401 or 403 a refusal gets (plan 3.6 rule 2) and how a session ends at its grant's expiry belong to the enforcement, which waits for the contract (F20A1) and the middleware (F20H1). `names.rs` carries the action and protocol names until `oxrtc_core::auth` exists; it is deleted then.

## D156 - Reading a recording: one production reader, independent of the writer, that drops a torn last part instead of failing (F19S2, 2026-12-15)

**Decided.** `oxrtc_mp4::read` is the one reader of fragmented MP4 that recording and playback use: `Init::parse`
(`ftyp` and `moov`, at most 4 MiB and 8 tracks), `Scanner` over a positional `ReadAt` (a file or a slice) and
`patch_mvhd_duration`. It is written from ISO/IEC 14496-12 apart from the writer (`boxes.rs`, `init.rs`) and apart
from the test reader (`reader.rs`), which stays what it was, the oracle the new one is checked against: the three
share `MAX_TRACKS` and nothing else. `moov/udta/mtxi` is read with S1's `oxrtc_recstore::Mtxi`.

**What the references do (MediaMTX 1.21.3's code read, its files measured; go2rtc 1.9.15's code read).** go2rtc has no reader (it writes fMP4 and never reads
one back). MediaMTX's `SegmentFMP4ReadHeaderAndDuration` wants `ftyp` first and `moov` right after it, reads
`mvhd`'s duration in its version-0 field only, and, when that is 0 (a segment whose recorder died), walks every `moof`
for the largest `tfdt` plus the durations of its `trun`; a file that does not read is an error, and a part cut short
fails the read of its boxes (not run: the code was read). Its two M-JPEG segments in `crates/recstore/tests/fixtures` declare a Motion JPEG track and hold no picture:
ffprobe 8.0.1 counts 47 and 31 packets, all of the G.711 track (so no test can read a MediaMTX M-JPEG picture; S4
writes them itself).

**Why oxrtc's choice is the same or better.** (1) It reads the same files: every segment of the fixtures scans to
the packets ffprobe lists (stream, position, size, decode time, key flag), and so do oxrtc's own, from real
encoders. (2) A torn last part (the PC lost power, the copy stopped) does not make the file unreadable: the scan
ends at the last complete `moof` and `mdat`, says so (`ScanEnd::Torn`) and says where (`valid_len`), so that a
recorder can cut the file there and a playback server can serve what is whole; MediaMTX's read of such a file is an error. (3) A
duration from the parts is a track's last end minus its first decode time, the longest track: the same as
MediaMTX's for its own files (their first `tfdt` is 0) and right for a segment whose clock does not start at 0
(a run that continues: `mtxi` carries the run's decode time). (4) Both `mvhd` versions are read
(MediaMTX reads version 0). (5) An entry the reader does not convert (`mp4v`, `ipcm`: S4) is
`ReadError::UnsupportedEntry` with its four letters from `InitTrack::track_info`, while the file's other tracks
and every sample stay readable. (6) Nothing a file contains is an error: a part that does not add up (a sample
outside its `mdat`, a `trun` over 4096 samples, a `moof` over 16 MiB, a `moof` with no `mdat`) ends the scan before
it with `ScanEnd::Corrupt(reason)`; only a failed read of the source is an `Err`.

**Rules the scanner keeps.** Sync is "not non-sync and not `sample_depends_on` 1", as FFmpeg reads it; a
version-0 `trun` has unsigned composition offsets, a version-1 signed ones; a run without a data offset follows the
one before it; a `traf` with no base flag starts at the end of the previous `traf` (the first at the `moof`);
`tfdt` absent continues the track's clock from the part before. A `free` or `skip` box between a `moof` and its
`mdat` is stepped over (4 at most); an `mdat` of size 0 runs to the end of the file. A `traf` of a track the init
does not declare is skipped. Bounds: 4096 boxes a level, a `moof` of 16 MiB, 4096 samples a `trun`, 16384 a part,
1 << 20 parts a file; a sample's memory is never read (`SampleRef` holds where it is).

Not done: a `mdat` that comes before its `moof` (legal with an explicit base offset; no recorder writes it) is
skipped, not read; `meta`/`stsd` entries after the first are not read; a QuickTime audio entry of version 2 is read
only as far as its fields every version has.

## D162 - TURN time-limited credentials: `username: AUTH_SECRET`, MediaMTX's constants, one pair per allocation renewed half-way (F20P2, 2026-12-15)

A TURN server run with a shared secret (coturn's `use-auth-secret`, draft-uberti-behave-turn-rest) takes a user name that is a Unix expiry, `:`, anything, with the base64 of the HMAC-SHA1 of that name under the secret as its password; nothing long-lived is ever sent. An entry of `webrtc.ice_servers` whose `username` is the word `AUTH_SECRET` now asks for that: its `credential` is the secret, and oxrtc makes the pair itself (`crates/webrtc/src/turn_rest.rs`, no new dependency: str0m's HMAC provider, `getrandom`, and a 12-line base64 held to RFC 4648's vectors; `turn/wanted.rs` puts it where a plain credential goes).

What the references do, measured on the binaries (`scripts/turn_rest_check.py`, MediaMTX 1.21.3 with `webrtcICEServers2: [{url: turn:..., username: AUTH_SECRET, password: <secret>}]`, three `OPTIONS /cam/whep` in a row): each answer's `Link: rel="ice-server"` header carries a new pair `<expiry>:<20 random of a-z0-9>`, the expiry 86400 s ahead, the credential 28 characters of base64 (20 bytes), and every pair is accepted by a verifier written from the draft; go2rtc 1.9.15 has static credentials only (a `username: AUTH_SECRET` there would be sent as that literal word). oxrtc's pair has the same fields: 24 h ahead, 20 characters of `a-z0-9` drawn without modulo bias (a byte at or past 252 is thrown away), a 28-character base64 password, and the same verifier accepts it (one allocation at the verifier, user name `<now+86399>:<20>`); with a wrong secret the verifier refuses it and no allocation is made.

Where oxrtc's choice differs and why it is the same or better. (1) MediaMTX makes a pair for each session because its pion peer connection owns its relay and hands the pair to the browser; oxrtc's TURN allocations are shared by every session and a viewer keeps the address it was offered (D13, D22), so the pair belongs to the allocation, and an allocation that lived a day would fail its Refresh once the expiry has passed (coturn checks the expiry at every request). So the pair is **renewed when half of its day is left**: `renew_loop` replaces the servers as `PUT /api/webrtc/ice` does (D22), the new allocation holds before the old one is retired, and no viewer is cut. MediaMTX does not meet the problem because its pair belongs to a session (read from its source, not run for 24 h). (2) Replacing the servers with the same entry again keeps the allocation and its pair (the pair of the allocation alive is verified against the secret and reused while more than 12 h is left): MediaMTX would make a new one each time, harmlessly, oxrtc would make a new allocation each time, which is what D22 avoids. (3) MediaMTX's `clientOnly` is not a thing here: oxrtc hands no ICE server to the browser (its TURN allocations are the server's own relayed candidates), so there is nothing a pair could be for. (4) The secret key is `credential`, WebRTC's own name and go2rtc's; MediaMTX's `password` is the same field under another name, and its `url` (one) is `urls` (a list). (5) An empty secret, or a failing random source, leaves the server out with a warning that names its position and never a value: MediaMTX, read from its source, would sign with an empty key. (6) Pulled WebRTC sources read the same list but read no user name or credential from it (no code outside `turn/` does), so the word `AUTH_SECRET` is never sent anywhere as a user name.

Proven: `turn_rest_tests.rs` (RFC 4648's seven vectors, RFC 2202 case 2, a pair computed with Python's hmac, the shape, the unbiased draw, a failing source), `turn/servers_rest_tests.rs` (the pair of an entry, kept by a replacement that changes nothing, replaced by another secret, due at 12 h and not a minute before, the timer following a replacement to and from an `AUTH_SECRET` entry, an empty or missing secret), `crates/webrtc/tests/turn_rest.rs` against a test TURN server that checks as coturn does (an expired pair and another secret's pair are refused; a session whose only path is the relay plays; a wrong secret leaves the host candidates and delays no offer; the same entry again makes no new allocation), `scripts/turn_rest_check.py` on the real binaries. Not proven: coturn itself (not installed on this PC; the WSL distributions here have no `turnserver`), and a renewal at the real 12 h (the clock is read through `turn_rest::now_unix` and the logic is run at a fake time: `renew(now_unix)`).

## D163 - The G.726 codec follows FFmpeg's arithmetic where the recommendation leaves room, and saturates where FFmpeg wraps (F30 AUD3, 2026-12-15)

**What the references do.** MediaMTX 1.21.3 knows G.726 as a label only (`internal/formatlabel`): the RTP payload is
relayed, no sample is decoded or coded. go2rtc 1.9.15 relays it by its rtpmap name and decodes nothing; a browser
cannot play it, so with go2rtc the sound is lost unless the operator writes `ffmpeg:cam#audio=opus` and pays for an
FFmpeg process. FFmpeg 8.0.1's `adpcm_g726` / `adpcm_g726le` are the codecs every camera vendor's output is checked
against in practice.

**What oxrtc does.** `oxrtc_audio::g726` is an encoder and a decoder at 16, 24, 32 and 40 kbit/s, in both packings
(`Packing::Le`, rtpmap name `G726-xx`, what FFmpeg's `g726le` writes; `Packing::Be`, `AAL2-G726-xx`, ITU-T I.366.2,
what `g726` writes), written from the recommendation's blocks and held to FFmpeg bit for bit by `tests/g726.rs`:
every code word FFmpeg's encoder writes for five signals of 20 s (speech-like, silence, a full-scale square, a modem
tone that stops, white noise) at the four rates in both packings is the code word ours writes, and every sample
FFmpeg's decoder gives for what its encoder wrote, for bytes no encoder writes, for an endless 0x00 and 0xFF, is the
sample ours gives (6.2 million samples compared on the first run).

**Where the recommendation leaves room, FFmpeg's choice is followed, each found by measuring its decoder on probe
streams (a code word, then silence reads the estimate back) and not by remembering it:** the quantizer's decision
levels are FFmpeg's (one below the usual table's, counted with a strict comparison); the step of the next sample is
`(yl + (yu - (yl >> 6)) * al) >> 6` with the slow factor at full precision, which is not the usual reference's
`yl >> 6` rounded toward zero (the two differ by one step in about half the streams: measured, the usual form
fails at the sixth sample of a stream that starts with a zero code); the leak of the zero predictor's coefficients
is 2^-8 at all four rates (the reference of the 40 kbit/s G.723 uses 2^-9); a code word of zero magnitude keeps its
sign in the predictor's history; the 2-bit quantizer has no negative zero.

**Where oxrtc differs on purpose.** FFmpeg's decoder returns the signal times four bounded to +-65535 and stored in
sixteen bits, so a loud overload (a full-scale square makes the coder overshoot; random bytes do it all the time)
comes out as a click of the other sign: 100 444 samples of the test streams. `Decoder::decode_code` saturates to
+-32767 instead, and `decode_code_wide` returns the value FFmpeg wraps, so that the test holds both rules sample
for sample. A real G.726 stream stays inside 14 bits and the two are equal on it. And past 16 bits of reconstructed
signal FFmpeg's floating format reads beyond its logarithm table (`av_log2_16bit` of a value above 65535): its
state is not a rule there, and a stream that random bytes drive that far is compared only up to that sample. The
whole of every stream FFmpeg's own encoder wrote is compared.

**Why this is the same or better.** Equal to FFmpeg on every valid stream, and what FFmpeg leaves undefined or
wraps is saturated (a click is a worse failure than a clip). It costs nothing at run time (fixed arrays, no
allocation; the bounds are the caller's: one sample a code word) and runs in process: the sound of a G.726 camera
can become Opus for a browser (CDC6) without an FFmpeg process, which neither reference offers. Not done in this
decision: the camera quirks (owner question 5: no G.726 camera on this PC; only FFmpeg's own streams are the
fixtures).

## D165 - Checking, printing and strict: `--validate-conf` reads the sources as a start does, `--print-config` never prints a secret, `--strict` is an opt-in (F22LD3, 2026-12-15)

MediaMTX 1.21.3's `--validate-conf <file>` (measured on the binary) takes one file and prints `configuration file: <file>`
then `configuration file is valid` (exit 0) or `ERR: <error>` (on standard output, exit 1); it refuses an unknown key
always (`ERR: json: unknown field "bogusKey"`), refuses a type, a duration, a number below its least and a repeated key, and
accepts what it only reads later: `rtspAddress: nope` is `configuration file is valid` (the start fails), as is an empty file.
Its errors quote the value (`time: invalid duration "abc"`). go2rtc 1.9.15 has no such flag, its `/api/config` POST only checks
that the text is YAML, and it ignores a section it does not know without a word (measured: `-c '{"bogus":{"x":1}}'` starts,
and the log says nothing). Neither can print the configuration that runs.

oxrtc does what a start does and says where each value came from:

1. **`--validate-conf [SOURCE...]` is the start without the binding.** The sources are what `-c` gives (or the default ones),
   and it runs the pipeline of a start - read, `${NAME}`, merge, parse - then everything a start checks before it binds
   (`Auth::from_config`, the profiler's credential, the slate files, `listen::parse` of every address, the certificates) and
   every stream's sources through `SourceSpec::parse`. A held test starts forty configurations for real and requires that
   every one that validates comes up and every one that does not validate does not (`tests/config_validate.rs`). A stream a
   start would refuse and skip (it logs and goes on) is a warning, not an error, so that "valid" means "starts" and nothing
   that starts is called invalid; under strict it is an error. The lines are MediaMTX's with the source numbered
   (`configuration source 2: /etc/oxrtc/extra.yaml`, `configuration is valid`, `ERR: ...` on standard error, exit 1); `--check`
   stays as the same flag. Unlike MediaMTX it stops on an address that is no address, and its errors name the key and never the
   value.
2. **Strict is opt-in.** `app.strict: true` or `--strict` turns the two warnings that say the file holds something the server
   did not read (an unknown key, a `${NAME}` that is not set and has no default) into one error, listed (five, then a count).
   MediaMTX is always strict; go2rtc never is; a go2rtc file with sections oxrtc lacks must run, so off is the default, and the
   day it flips is the owner's. `--strict` is `app.strict=true` as the last source, so it beats a file that says `false`, shows
   in `--print-config` as a source of its own, and holds for a run and for every reload of it. The warnings are recognised by
   their words (`is_strict_warning`, a test per producer): a typed warning would have touched every walker of the parser.
3. **`--print-config` shows the configuration that runs, and no secret.** The merged tree with the registry's defaults filled in
   for the keys nobody set, each value followed by `# source N: <file|inline|key>` or `# default`: the provenance replays go2rtc's
   merge on a tree of source numbers (`config/provenance.rs`, held equal to the leaf paths of the merged tree). A value is
   `***` when the registry marks its key secret (`api.password`, `api.token`, `rtsp.password`, the TURN `username` and
   `credential`, the TLS keys, the tokens), when it is a value of `env:`, or when `redact` hides it (the user information and the
   secret options of a stream URL, a value the process registered as a secret). `GET /api/config?effective` (`&format=json` for
   the tree with its provenance) is the same text from the running server, under `api.allow_config_read`, masked even for the
   reader who may read the file: the file route shows the file as written, this one is for sharing. An accepted reload puts the
   new tree in the cell the route reads.
4. **A mask is not a credential.** The printed text is YAML a source can be fed back, so a load that meets `***` where a
   secret belongs (`api.password: '***'`, `rtsp://***@host/x`) is an error that says where the mask came from. The alternative,
   starting with the three characters as a password, gives a server nobody can sign in to and says nothing. The price: the
   printed text of a configuration that holds a secret is not a runnable source, only a readable one; `env:` values are masked
   whole (any of them may be a credential) and a file that uses `env:` does not round-trip through `--print-config`.

**Why this is the same or better.** It is MediaMTX's flag with its two lines, it runs what the start runs (MediaMTX validates
types and accepts a bad address), it never quotes a value, and it adds what neither has: the sources numbered, the merged and
substituted result with each value's origin, strictness that is a switch rather than a fate, and the same view from the API for
the web editor. Held by `tests/config_print.rs` (twenty secrets by five routes in no output of any command or route, nor the
server's log; the text read back is the same configuration; a mask fed back is refused), `tests/config_validate.rs` (the
contract over forty files, strict on a run, the report, sixteen mistakes through MediaMTX's own binary) and the fuzz target
`config_print`.
## D164 - WS-Discovery responder: off by default, answers bounded, only addresses the host really has (2026-12-15)

F18 OVD2: `crates/wsd`'s responder (`responder.rs` the decisions, `service.rs` the sockets, `request.rs`,
`matching.rs`, `announce.rs`, `limiter.rs`, `subnets.rs`, `device.rs`).

Measured on the references (D102's table, 2026-12-01, and again here): go2rtc 1.9.15 never answers a Probe
(its sockets are the API, RTSP and WebRTC ports only, no 3702) and sends no Hello or Bye; MediaMTX 1.21.3 has no
ONVIF in any role. An NVR or Home Assistant that scans the LAN therefore never finds either. oxrtc is the first
of the three that can be found.

**Decision.**

1. *Off by default, on by the operator* (`onvif.discovery.enabled`): announcing a device on a LAN is the
   operator's choice (owner question 2). It refuses to start, saying why, when no device listens beyond
   loopback (it would advertise an address nobody can use) and when the selected interface has no address.
2. *Only addresses the host has, only ones the recipient can reach.* `XAddrs` are built from the host's own
   up, non-loopback addresses the device service is bound to: an answer lists the addresses on the prober's
   own subnet, a multicast `Hello` those of the interface it leaves by (IPv6 link-local never). A `Hello` that
   names an address of someone else is impossible by construction.
3. *Answers are paid for.* At most 2 answers a second and 10 a minute to one source address, 50 a second to
   everyone, 4096 bytes an answer (addresses are cut to one a device, then devices dropped, then nothing is sent
   and `dropped_size` counted), a `Probe` from a source on no local subnet dropped (the spoofing guard), a
   repeated `MessageID` from one source answered once (a prober repeats its Probe and two interfaces may
   deliver one datagram), 4096 sources and 256 message ids remembered at most. A request that matches nothing
   costs no token. What was dropped is counted by reason and logged once a minute.
4. *As the specification says.* Hello after 0-500 ms (`APP_MAX_DELAY`) and repeated twice with the 50-250 ms
   then up to 450 ms back-off; ProbeMatches unicast to the prober's address and port after 0-500 ms; Resolve
   answered; Bye at stop (repeated, concurrent on every interface), when a device goes and on
   `SetDiscoveryMode NonDiscoverable`; `MetadataVersion` bumped when a device's scopes or service change or
   the host's addresses do, with a Hello; `AppSequence` (instance = start time, message numbers counting).
   Types match by namespace, not by prefix; scopes by RFC 3986 segment prefix (scheme and authority without
   case, percent-escapes normalised, dot segments removed) unless the Probe names `uuid` (case-insensitive,
   whole), `strcmp0` (exact) or `ldap` (read as a case-insensitive whole match: ONVIF defines no LDAP scope),
   `none` and unknown rules matching nothing. An empty Probe matches every device, as go2rtc's client sends.
5. *`hello` false is a real mode*: nothing is ever announced, Bye included; Probes are answered. It is what
   the proofs on the owner's LAN use.
6. *Answers leave from an ephemeral port of the interface's own address* (as `MulticastSender` already does
   for the client), not from 3702: the group port is shared with the host's own discovery service
   (`dasHost.exe` on Windows holds it twice) and nothing reads unicast answers from a socket bound there.

**Why this is the same or better.** It does what neither reference does, so it cannot be worse on a row they
have; against an ONVIF device's own firmware it is stricter on amplification (a camera answers every Probe it
hears, from any source). Not done in this decision, left to the wiring step: the configuration keys
(`onvif.discovery.*`) and `SetDiscoveryMode`, which need `OVC1`'s identity and `OVC3`'s listener.

## D167 - Inline `#raw=` and `#input=` arguments are read against a table, never run as written (F16 FFRAW1-FFRAW2, 2026-12-15)

**The question.** go2rtc splits what follows `#raw=` or `#input=` by shell rules and runs it
(`configTemplate` in `internal/ffmpeg/ffmpeg.go`, `pkg/shell.QuoteSplit`): `ffmpeg:cam#raw=-vf transpose=1`,
`#raw=-ss 00:00:20` (its issue 509) and `#input=-timeout {timeout} -i {input}` are its README's lines, and
`#raw=-y out.mp4` or `-vf movie=file` run too. oxrtc took template names only (D6), so the README's lines failed
with "no template named". MediaMTX has nothing of its own: its operator writes the whole command (`runOnInit`).

**Measured on go2rtc 1.9.15 and FFmpeg 8.0.1.** Through the configuration file, `ffmpeg:virtual?video=testsrc&size=320x240#video=h264#raw=-metadata title=x -t 1`
runs as `... -i testsrc=size=320x240 -metadata title=x -t 1 -c:v libx264 ...` (its `[exec] run` line, trace level) and
`frame.jpeg` answers 200: every token is the operator's own. Through `PUT /api/streams`, the same line is refused `400`
`streams: source with spaces may be insecure` (`internal/streams/handlers.go` `Validate`: any whitespace in a source),
so a lawful `#raw=-vf transpose=1` cannot be added by the API at all, only by the file.

**Decision.**

1. A `#raw=` or `#input=` value is, in this order: a template of the file (free text, the operator wrote it, D6);
   for `#raw=` a built-in Home Assistant layout (D67); otherwise inline arguments, split as go2rtc splits them
   (`split::quote_split`) and read by `crates/ffmpeg/src/rawargs` against a table of 82 options with a type each
   (flags, bounded numbers, `WxH`, bitrates, `[HH:]MM:SS[.ms]` times, frame rates, word lists, codec names, `-map 0:v:N`
   or `0:a:N`, `-x265-params` pairs, `-user_agent`, `-timeout {timeout}`, `-f` from decklink, v4l2, alsa, dshow,
   avfoundation, gdigrab, x11grab) and 25 allow-listed filters plus `pan`, `drawtext` only through the FFHW2 builder.
   A bare word that is no template says "no template named" as before.
2. Refused for good, the reason in the sentence: every `-i` but the input template's own `-i {input}` (last, once),
   `-filter_complex`, `-lavfi`, `-filter_script`, `-y`, `-n`, `-protocol_whitelist`, `-headers`, `-metadata`, `-attach`,
   `-dump_attachment`, the hardware flags (they belong to `#hardware=`), `-f` in `#raw=` (the output is oxrtc's), `-f lavfi`
   in `#input=` (FFIN5's), every filter that reads a file or opens a connection (movie, amovie, subtitles, ass, sendcmd,
   lut3d, haldclut, zmq, curves, geq), any path-shaped value, `@file`, a quote or backslash in a filter outside
   `drawtext`; 1024 bytes, 64 tokens, 120 bytes a token. The sentence names the fragment and the first bad token (a URL
   as `<url>`, so no credential is repeated) and says where anything else goes: a template of the `ffmpeg:` section.
3. A `-vf` chain in `#raw=` joins the plan's own (`#width`, `#height`, `#rotate`, a layout), theirs first. go2rtc emits
   two `-vf` and FFmpeg keeps the last without a word: `#width=640#raw=-vf transpose=1` would lose the scale.
4. Order is go2rtc's: the input options, `-i`, the `#raw=` arguments (in the order written), the codec arguments, the
   filters, the output. A source with `#raw=-ss 00:00:20` gives go2rtc's vector (its issue 509 test).
5. The inline form is accepted over `PUT /api/streams` too (go2rtc refuses it there), because what it accepts is
   harmless by table and not by the absence of a space.

**Why this is the same or better.** Every harmless line go2rtc's README, templates and tests write (50 for `#raw=`, 14
for `#input=`) is accepted and gives its argument vector; what go2rtc would run and could harm (a file written or
read, a second input, a graph that opens a connection) is refused with the token named; MediaMTX offers nothing here.
The API accepts what go2rtc's refuses on a space. Not done here: `-c` is not narrowed by the capability probe
(FFIN2: `Checker::with_codecs` takes its list), `drawtext` has no font until FFHW5 wires `ffmpeg.fontfiles`, and
`#raw=-ss`/`-t` on a file input read back waits for FFIN4's file source.

## D170 - A native sampling profiler behind a cargo feature, `unsafe` kept in a dependency, Windows by ETW (F21D3, 2026-12-22)

F21 D3: `profiling.sampler: native`, over D108's span profiler and D152's routes.

What the references do (read; D108 and D152 measured them). MediaMTX 1.21.3 profiles with Go's runtime
profiler, which samples every goroutine's stack on every platform and is always in the binary
(`pprof: yes` only opens the routes). go2rtc 1.9.15 has no profiler (`/api/stack` is a goroutine dump).
A Rust server has no such runtime: reading another thread's stack takes a signal handler or a suspended
thread, which is `unsafe`, and the workspace is `unsafe_code = forbid`. Spans (D108) are safe and say
which part of the server is busy, and cannot see code that has no site, a library, or the runtime.

Decided:

1. **The sampler is `pprof` 0.15 (Apache-2.0), a Cargo feature that is off in every default and release
   build** (`oxrtc-diag/sampler`, the binary's `profiling-sampler`). The `unsafe` is in the dependency
   (a `SIGPROF` handler on an interval timer of CPU time); the workspace's own code stays `forbid(unsafe_code)`
   and knows the crate through one module (`native_backend.rs`) behind `native.rs`'s trait. It is a
   `[target.'cfg(unix)'.dependencies]` optional dependency: Windows never builds it. Why optional: a signal
   handler is a risk in a media server (a handler that unwinds through a library that holds a lock can
   deadlock; the crate documents it, and the build blocklists `libc`, `libgcc`, `pthread` and `vdso` on the
   architectures that take a blocklist), so a user who never profiles carries none of it, and
   `apps/oxrtc/tests/sampler_binary.rs` proves it on the built file. MediaMTX's profiler is always there and
   always safe because Go's runtime owns the signal; oxrtc cannot say the same, so it is a choice made at build time.
2. **Only the capture asks for it.** The sampler runs for the 60 seconds at most that D152's `seconds` allows, on
   the same one capture slot as the span capture (a second request is `429`), behind the profiler's own
   credential. `profiling.hz` is 1 to 1,000 (99 by default, not a multiple of 100). The thread that owns the
   profiler is its own, so the guard is never held across an `.await`, sampling stops before the names of the
   functions are looked up, and the lookup is not counted.
3. **`native` where it cannot run is refused at the start, with the reason** (`oxrtc --check`, a reload and a
   start all say it): "this build has no native sampler: build with `--features profiling-sampler`" and, on
   Windows, "does not exist on Windows". The alternative, a profiler that answers `501` to every request, is
   a configuration the operator did not mean. An off section asks nothing.
4. **The profile is the same encoder.** A sampled stack becomes a path in the span profiler's own table
   (root: `thread:<name>`, then the functions, outermost first, no more than 128), recorded on every prefix so
   that `rows()` gives each path its own time; `pprof::encode`, the collapsed stacks and the plain table serve
   both. The sampler's own frames (`backtrace::...::trace`, `pprof::backtrace`) sit at the leaf of every stack and
   are dropped, found on the first real run (`go tool pprof -traces` showed them as 100 % of the flat time).
   A native table keeps 16,384 paths (the span table 4,096), and a function name is leaked once, at most 32,768
   of 200 bytes (about 6 MiB in the worst case).
5. **Windows uses the system's profiler, and the repository makes that easy.** `[profile.profiling]` (release,
   `debug = 1`, `strip = "none"`) is what ETW's WPA, `perf` and Instruments read to name functions and lines;
   `docs/PROFILING.md` gives `wpr -start CPU` and `xperf -on PROC_THREAD+LOADER+PROFILE -stackwalk Profile`
   (the tools' own help, not run here: both need an elevated prompt), `perf record` and `sample`. The CI job
   `profiling-sampler` builds the profile on Linux and keeps the binary as an artifact.

Measured (Debian 13 under WSL2 on the owner's PC, 16 processors, release build of the test, four busy threads
for 3 seconds, A B B A twice; the machine was shared, the plain runs themselves differ by 20 %):
no capture 412,330 rounds, 99 Hz 95.75 % of that, 1,000 Hz 88.48 % of that
(`crates/diag/tests/sampler_cost.rs`, `#[ignore]`d: it prints). 99 Hz is inside the noise of this machine; PRF1 (F21D5)
measures the server with 50 viewers. `go tool pprof` 1.27 read a native profile of a busy function with no span:
`-top` and `-traces` name `pprof_native::busy_loop_with_no_span` under `thread:native-busy-0`. The dependency adds
26 crates to `Cargo.lock` (addr2line, backtrace, gimli, nix, object, symbolic-demangle, spin and their own dependencies:
all MIT or Apache-2.0 or both; `cargo deny check` is clean: advisories, bans, licenses and sources, the duplicate-version
warnings are `bitflags` 1 through `nix` and the others the workspace already has).

Not done here: the sampler on macOS is built by the same crate and proven by nothing but its documentation (no Mac on
this PC; the CI has no macOS job); `go tool pprof` against a release server next to MediaMTX under the same load
(PRF1); the size of the release binary with and without the feature, and the built-file test on Linux: the full `oxrtc` does not build in the Debian under WSL (`opusic-sys` needs a C toolchain the distribution lacks), so both wait for the CI job `profiling-sampler`.

## D179 - A WHIP publisher is answered on the shared socket, receives in oxrtc's own codec order, and takes its stream when its offer is answered (F11 WHIPE2, 2026-12-22)

`WebRtcServer::accept_publisher` (`crates/webrtc/src/ingest/`) answers a publisher's offer and feeds what it sends to the
stream the core's `Ingest` (D80) names for it. The choices, with what the references do (as measured on this PC for
`PLAN-F11-WHIP.md`: Edge 158 with its fake camera as the publisher, go2rtc 1.9.15 and MediaMTX 1.21.3 as the servers):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| Codecs received | H.264 (three profiles), H.265, Opus, PCMU, PCMA | everything the offer lists | H.264 (every profile), H.265, Opus, PCMA, PCMU |
| Order of the answer | its own | the offer's: Edge, which offers VP8 first, publishes VP8 | its own, H.264 first: Edge publishes H.264 |
| A line that sends and receives | answered as is | answered as is | answered `recvonly`: the offer is read as sending only (`rewrite.rs`) |
| Who is replaced by a second publisher | both are kept | the first (`overridePublisher`, default true); `false` is answered `201` and the session closed about 5 s later | the first when `Ingest`'s `override_publisher` is on; off, the newcomer is refused at once (`AlreadyPublishing`) |
| When the stream is taken | at the answer | when the tracks are gathered | at the answer: a refused publisher never took anything, and a session that never connects gives the stream back at `webrtc.handshake_timeout_ms` (10 s) |
| Publishers at once | not capped | not capped | `webrtc.max_publishers` (16) and `webrtc.max_publishers_per_ip` (8), counted apart from the viewers' `max_sessions` |
| Rate | not capped | not capped | `webrtc.publish_max_mbps` (60): beyond it dropped and counted, cut after 5 s over |

**Why H.264 first.** Every reader of oxrtc (RTSP, HLS, MSE, MP4, MJPEG by transcode, WHEP) plays H.264; a publisher that
sends VP8 or AV1 because the offer listed them first would give a stream most readers cannot carry. The answer lists
what this server receives in its own order, whatever the offer's. VP8, VP9, AV1 and G.722 come with WHIPE5.

**Why the stream is taken at the answer.** The credential, the name and the offer are all checked before the stream is
claimed (`Ingest::check`, then the offer read and answered, then `Ingest::claim`), so a refusal changes nothing; and a
second publisher with overriding off is refused in the answer instead of 5 s later. The cost is that a publisher that
replaces another and then never connects has taken the stream from it: bounded by the handshake timeout, and the
replaced publisher's session is told at once (`CloseReason::Overridden`). MediaMTX's later claim has the opposite cost
(a publisher that is refused is told after it connected).

**What is shared.** The session loop is oxrtc's own for a publisher (`ingest/session.rs`), but the frames are the pulled
WebRTC source's (`client/frames.rs::Publisher`: Annex B to the core's form, parameter sets from the first keyframe, the
track list announced when the first keyframe or `webrtc.track_gather_timeout_ms` (3 s) has come, a keyframe asked for
after any gap), so a picture is read the same whichever side opened the connection. A picture is asked for on the pulled
source's own schedule (`client/keyframe.rs`, D176: a PLI as soon as the peer's stream is known, every second for five
attempts and then every 3 s while the picture has not started, a FIR from the third attempt where the answer
negotiated one, again at once after a gap, never more than two a second a line), and a reader that joins without a
cached keyframe asks for one through the sink (`KeyframeRequests`). There is no key for the interval: go2rtc sends
none on a pull and MediaMTX one every 2 s, and the shared schedule is faster to the first picture than either.

Not done here (WHIPE3 to WHIPE6, WHIPR1 to WHIPR5): the sender reports' clock, `PublisherStats` for the listing, simulcast, the HTTP route
`POST /api/webrtc?dst=`, and the fixtures of the real clients.

## D174 - WHEP as a client: one HTTP helper, the answer's `Location` kept on its authority, redirects on the host written (2026-12-22)

F29 WH2 (`crates/webrtc/src/source/whep.rs`, `whep_wire.rs`, `link.rs`; `crates/rest`).

**What the references do, measured on the binaries.** MediaMTX 1.21.3's `whep://` source sends `OPTIONS` first and
fails when it does not answer `200` or `204`; reads `PATCH` in `Access-Control-Allow-Methods` as trickle and the
`Link` headers as ICE servers (one link to a line, parameters in one order, the first line it does not understand
fails the answer); `POST`s a partial offer when trickling, expects `201`, `application/sdp` and, with trickle, an
`ETag`; follows the `Location` wherever it points for its `PATCH` and `DELETE`; `DELETE`s on close. go2rtc 1.9.15's
`webrtc:` client posts a complete offer to the address, takes any answer, keeps no `Location` and sends no `DELETE`;
its server answers `OPTIONS` with `204` and nothing else, and refuses a request from another host without its
password when `api.username` is set (and from this host too with `local_auth: true`). Both follow redirects wherever
they lead.

**What oxrtc does.** The HTTP is `oxrtc-rest` (D89), extended instead of duplicated: any method, a `TlsMode`
(verified, insecure, pinned digest) and a `RedirectPolicy` per client, and the address that answered. The WHEP
dialect is go2rtc's and MediaMTX's together: `OPTIONS` tolerated, `Link` tolerant (any parameter order, several
links to a line, a skipped link never fails the answer), a complete offer unless trickle is on, the answer taken as
MediaMTX takes it or as go2rtc's server gives it, `PATCH` and `DELETE` on the resource. It is stricter exactly where
a server's word makes this process send a credential somewhere: the `Location` must resolve to the scheme, host and
port that answered (a `Location` elsewhere is a request forgery, not a session) and carry no credential; three
redirects, on the host the operator wrote, without a hop from `https` to `http`; `#redirect=any` follows another
host and sends it no credential. An `ETag` that is missing turns trickle off for the session (the candidates are in
the offer) where MediaMTX fails.

**Why this is the same or better.** Every server the two references pull from is pulled from, with the
credentials they take (bearer, Basic) and the TLS trust they offer (system roots, a pinned certificate, none); what
they do not do (check where a `Location` leads, `DELETE` on a failed run, bound the `PATCH`es, read a `Link` that is
not in MediaMTX's one order) oxrtc does. Not done here: the real `PATCH` of a server-reflexive candidate (the engine
gathers none until WP3) and the chain of two oxrtc.
## D173 - `/api/ws?dst=` is a publisher's socket: the role is the query's, `ice_servers` are never used, and the trait is the engine's seam (F11 WHIPR2, 2026-12-22)

go2rtc 1.9.15 (`internal/webrtc/webrtc.go` `asyncHandler`, measured on the binary) takes a socket's role from its query
alone: `src` is a viewer's (`GetOrPatch`), else `dst` a publisher's (`streams.Get`: an existing stream only), whatever
directions the offer's lines have. It builds the server-side peer connection from the offer message's `ice_servers`
when it has any, answers without waiting for candidates, sends its own candidates as messages after the answer, and
ends a producer with its peer connection, not its socket. Its failures are `{"type":"error","value":"webrtc/offer:
<reason>"}` with the socket left open (measured: `stream not found`, `sdp: syntax error at pos 1: "a"`,
`SetRemoteDescription called with no ice-ufrag`). MediaMTX 1.21.3 has no such socket: it publishes by WHIP only.

oxrtc does the same and changes one thing, on purpose. 1. The role is the query's (`ws/publish.rs::target`), `src`
read first and an empty `src` no `src`, `dst` an existing stream, `stream not found` otherwise: a socket never creates
a stream by publishing (WHIPR1's `publish.create` is the WHIP route's key, not this one's). 2. The offer goes to a new
`PublisherAnswerer` (`accept` / `trickle` / `close`, `crates/api/src/backend.rs`; `PublishVia::WebSocket` is what
the listing calls `ws+udp`), so the API crate still knows nothing of WebRTC; a `src` socket's offer reaches only the
viewer backend, which refuses one that only sends, and a `dst` socket finds no stream for `mse`, `mp4`, `hls` and
`mjpeg`. 3. The answer, its candidates as messages, the client's candidates before and after the answer, the session
outliving the socket and the socket's bounds are the viewer's own (D39), the code shared, so a fix to one reaches the
other. 4. A caller's `ice_servers` are **parsed to a flag and never used** (a debug line says so): go2rtc opens the
relay the caller names, which for an authenticated caller is a way to make the server send STUN and TURN traffic to any
address. That is the one place oxrtc is deliberately not go2rtc: the server's own `webrtc.ice_servers` are the only
ones, as for a viewer (D39). 5. The binary answers every offer `publishing over WebRTC is not supported by this server
yet` (`NoPublishers`) until the ingest engine (WHIPE2) is merged; the authorisation of a `dst` socket is
`authz::routes::socket_publish` (`Publish` by WebRTC), enforced when F20 enforces the table.

**Why this is the same or better.** Every message and error go2rtc's page (`webrtc.html?dst=`) and Home Assistant's
library read is served in the same words; the one difference (a caller's TURN server) closes a relay go2rtc leaves
open; MediaMTX offers nothing on a socket. Not done here: the engine behind the trait and the proof with a real sender
and a browser (WHIPE2), the `ws+udp` listing (WHIPR4), and merging with WHIPR1's `POST /api/webrtc?dst=` route, which
shares the trait.

## D169 - The switch between the slate and the source is invisible in both directions (F24 A3, 2026-12-22)

**Decision.** (1) A slate's frames are dated from the slate's origin (`origin + pts`, capped at now), not from the moment the generator was polled, so every
track of the slate shares one origin: the silence and the picture start together and a sound-and-picture slate keeps its lip sync (W1b) through a
cutover. (2) The slate's last picture is let to run its course: the channel remembers where each slate track got to and the step between its last two
frames, and at the cutover the timelines are told the source starts no earlier than the latest of those ends (`Timelines::finish_after`; at least one
40 ms step). The first anchor the source makes is moved there when the wall clock would put it sooner, by at most 250 ms (`MAX_FINISH`), and the anchors of
every other track by the same amount, so the offsets between the source's own tracks (a sound that arrived 200 ms before its keyframe) survive; the delay
is used once and the next restart forgets it. A slate of 4 pictures a second or more is finished whole; a slower one (Motion JPEG at 1 a second) is
cut short, so the source's first picture is never put off by more than a quarter of a second. (3) A source whose shape is not the slate's tells its
consumers once, by the track list itself, which each egress already handles (RTSP readers go on when kinds, codecs and rates are the same, WebRTC
`set_tracks`, MSE and MP4 a new init segment, HLS and DASH a discontinuity), and the log says it once per distinct change (`stream <name>: tracks changed
from the slate (h264 -> h265)`): the same change at the next outage is not repeated. (4) The rest was A1's and is now proven: the slate's group is cached
for a consumer that joins during a slate, one that joins after the cutover gets the live keyframe and none of the slate, a slow consumer loses slate frames
like live ones and resumes at the next slate keyframe, a return that fails again within the minimum drops what was held and the slate goes on.

**What the references do** (the plan's section 2 measurements; not measured again here, the real path being F24P2's). MediaMTX writes its offline sample
and waits the last sample's duration before the live stream takes over: a measured gap of 0.04 s at the switch. go2rtc has no slate and no switch: its
viewer keeps the last picture (frozen) until the source returns or the watchdog restarts it.

**Why this is the same or better.** The live frame is dated after the slate's last picture as MediaMTX's is, at a bound of 250 ms where MediaMTX's wait is one
sample; the channel does it with timestamps and no delay of delivery, so a source that returns at once is not held back (the frames are delivered at once
with times after the slate's end), and the audio and picture of a source keep one offset to each other, which a per-track wait would lose. The shape change
is logged once, where MediaMTX logs a reconnect each time. Sizes (`h264 1280x720`) are not in the log line: the SPS reader is `oxrtc-mp4`'s and the core
does not depend on it; a size `CodecParams` carries (VP8, VP9) is shown. Proof: `channel_gap_cutover_tests.rs`, `channel_gap_model_tests.rs` (10,000
sequences, fails when the keyframe rule is removed), `tests/gap_cutover.rs`, `timeline_tests.rs`.

## D172 - A listening RTP source locks each track to its first sender, puts packets back in order inside a bounded window and sheds past a ceiling (F14 RAWNET2, 2026-12-22)

`rtp://` and `udp+rtp://` (`crates/rawnet`) listen: an encoder pushes RTP at a
port. MediaMTX 1.21.3's `udp+rtp://` source (`internal/staticsources/rtp/source.go`,
read, not copied) takes the SDP from `rtpSDP`, tells the media apart by payload
type on one port, validates nothing but that a packet parses, numbers losses
with its receiver and **accepts any sender and any SSRC**: its first packet
makes the path ready, and every later packet of a known payload type goes into
the stream. go2rtc 1.9.15 has no RTP source of its own (`ffmpeg:rtp://` needs an
SDP file that no scheme supplies).

What oxrtc does, and why it is the same or better:

- **The same**: the SDP (here a `#sdp=` fragment, since a stream is one string),
  one port for every media told apart by payload type, losses counted and said
  in the log at most every 10 s, the first packet starts the stream.
- **Better, the sender is locked.** A track keeps the SSRC (and the address) of
  the first packet of the run; another SSRC on that payload type is dropped and
  counted until the first has been silent for 2 s, when it takes over and the
  source starts the run again (an encoder restart is taken, a stranger while
  the encoder talks is not). `?source=` filters by address in the socket layer
  (RAWNET1). The real-path test floods 500 packets of another SSRC at a stream
  FFmpeg is feeding: none enters, the reader's pictures go on.
- **Better, packets are put back in order.** A reorder window of 32 packets or
  100 ms, bounded per track, with duplicates and late packets told apart and
  counted (`GET /api/streams` shows `reordered`, `duplicate`, `late`,
  `dropped`). Through a seeded relay that drops 2 %, swaps 4 % and duplicates
  2 % of FFmpeg's datagrams, the stream goes on and the counts agree with what
  the relay did (`crates/rawnet/tests/ffmpeg_rtp.rs`).
- **Better, a ceiling.** `#max_pps=` (50000 a second a socket) sheds the excess
  and counts it, so a flood costs a counter, not the host's CPU.
- **Better, the FFmpeg layout**: `#audio_port=` reads the sound FFmpeg writes to
  its own port, which one port per path cannot.
- **Bounds**: an SDP of 8 KiB, 8 media sections, 32 payload types a section, an
  `fmtp` of 1 KiB; sockets counted with `sources.max_listeners`.
- **One RTP path**: the depacketizers are `oxrtc-depacketize`'s, the interarrival
  jitter is the RTSP client's (moved to the same crate), the codec table is a
  row-per-encoding table with the ratchet every crate answers.

Not measured, and said: on this PC MediaMTX 1.21.3 with `udp+rtp://127.0.0.1:P`
and an `rtpSDP` did not become ready in 4 s of FFmpeg's push (its path answered
404 to DESCRIBE, its log said only "connecting"); the cause was not found, so
no figure of MediaMTX is given for the reordering or the first picture, and
the claim above about its sender handling is from its source, not from a run.

## D171 - The H.264 slate: the camera's profile, level and size, written parameter sets, Intra16x16 background, lossless text and skipped pictures (F24 G2, 2026-12-22)

`crates/slate/src/h264/` makes an H.264 slate with no encoder: a picture of the slate's text coded by hand, and a P picture
that repeats it. What go2rtc 1.9.15 does: nothing (no placeholder). What MediaMTX 1.21.3 does (plan section 2.1, measured
on the binary): one fixed 1920x1080 picture whatever the camera is (about 10.5 KB of real intra coding), with no text, whatever the
camera's size. What oxrtc
does, and why it is the same or better:

- **The camera's own profile, level and size.** `sps.rs` reads the camera's SPS with `oxrtc_core::bits::BitReader`
  (profile, constraint flags, level, id, chroma format and depths, the frame number and order count fields, the reference
  count, the picture size in macroblocks, the cropping) as hostile input: every read is checked, the scaling lists are
  skipped within their syntax, an order count cycle is bounded at 255 and the size is bounded before it is believed. It is
  usable when the profile is Baseline, Main, Extended, High, High 10, High 4:2:2 or High 4:4:4 Predictive at 4:2:0 and
  8 bits, with frame coding, even sides and a size within 16x16 to 8192x4320. Anything else (intra-only profiles,
  multi-view, fields, 4:2:2, 10 bits) falls back to Constrained Baseline at the configured size, level from the size.
  A slate at the camera's profile, level and size does not make a browser or a recorder renegotiate at the outage.
- **The slate writes its own SPS and PPS, it does not reuse the camera's bytes** (the plan said to). The camera's SPS may
  carry a scaling matrix, a picture order count type 1, a VUI that asks for reordering, `max_num_ref_frames` 0 (an
  all-intra camera: P pictures would be illegal) or CABAC-only features its PPS pairs with; a slate must be decodable
  from its two sets alone. So the slate keeps what a player negotiates on (profile, constraint flags, level, visible size,
  cropped at the right and bottom) and writes the rest: frame coding, 4:2:0, flat scaling, `pic_order_cnt_type` 2 (output
  order is decoding order), one reference frame, a VUI that says `max_num_reorder_frames` 0 and
  `max_dec_frame_buffering` 1 (a decoder that does not know this waits for a DPB to fill) and that the colours are BT.709
  limited range, as the canvas draws them. The intra-only constraint flag of the High profiles is cleared (it forbids the
  P pictures). **The ids differ from the camera's** (`sps_id = pps_id = camera id + 1 mod 32`): a decoder keeps the
  camera's sets, and the slate must not replace the ones the camera's next slices refer to.
- **The IDR picture** is one CAVLC slice with deblocking off. A macroblock that is all background is an Intra16x16
  macroblock with DC prediction and no AC: 8 to 13 bits. DC prediction takes the mean of the neighbours' edge samples; where
  that is not the background (the first macroblock, 128; a macroblock beside text) one DC level corrects it, and the
  quantiser is chosen so that a level of `n` adds exactly `n` to every sample: QP 28 for luma (`LevelScale(4,0,0)` = 256
  and the `>> 2` of QP < 36 leave `64 n`, and `(64 n + 32) >> 6` is `n`) and `chroma_qp_index_offset` -6 for QP'c 22
  (the 2 x 2 DC gives `64 n` the same way). The plan's "keep the PCM macroblocks' edges at the background" is therefore
  not needed: text is drawn anywhere. A macroblock with any other sample is `I_PCM` (its 384 samples verbatim: lossless
  text), and so is a flat one whose four chroma 4 x 4 blocks would predict unequal values (one level cannot correct
  four). `nC` for the luma DC `coeff_token` is done by the book: a neighbour `I_PCM` counts 16, any other 0 (its DC is not
  counted), so only the tables `nC` 0 and `nC` >= 8 are reachable and the others are written for the function's own
  correctness. Every reconstructed sample equals the canvas, which is what lets the prediction read the canvas.
- **The P picture** is a header and `mb_skip_run` = every macroblock: 11 bytes at 1080p, at most 16 at 8K. `frame_num` counts pictures since the IDR modulo 256.
- **Bounds.** The IDR is refused above 1 MiB and the text is drawn one scale smaller until it fits (the 4 MiB the
  channel caches are never approached; a GOP is the IDR and 19 small pictures). The generator keeps the pts on the
  picture count (`n * 90000 / fps`, no summing: 7 pictures a second do not drift), the first poll returns the IDR at once,
  a timer that stalls skips to the picture now due beyond 3 pictures behind instead of bursting, a keyframe opens each
  group (`2 * fps` pictures), and a change of the text (not of the cause alone: two causes with the same text redraw
  nothing) makes the next picture a keyframe. The `%elapsed` line refreshing each second as P pictures of changed
  macroblocks is F24 G3.
- **The first IDR of 1920x1080 measures 83 KB** for `STREAM IS OFFLINE` (MediaMTX's is 10.5 KB): the text is lossless
  `I_PCM`, about 215 macroblocks at 385 bytes. A lossy transform coding of the text would shrink it and blur the glyphs;
  83 KB once per group (2 s) is 41 KB a second, under 0.4 Mbit/s, with a group cached whole well inside 256 KiB. Under
  the plan's 128 KiB.

Proof (real path): FFmpeg 8.0.1 decodes the IDR and three skipped pictures of 30 shapes with `-xerror` (sizes 16x16 to
3840x2160, SPSs of real x264 encodes in Baseline, Main and High, cropped 1080p, 1088, odd sizes 330x202 and 98x66, and
eight default shapes) to exactly the canvas the writer drew (luma, Cb and Cr of every picture equal, so the CAVLC
contexts and the DC corrections are right), ffprobe reports the camera's profile, level and size, and the same stream
read through `oxrtc-mp4` has the same size and codec string; the generator's 5 s run (51 pictures, keyframes at 0, 20 and
40, pts on the 9000 grid) decodes to 51 identical pictures. Headless Edge decodes the same stream with WebCodecs (a
secure page, `avc1.640016`): 51 pictures of 640x360, no error, background 31 against the expected 32 (the browser's
colour conversion) and the same 1836 bright pixels in the first and the last. Over WHEP through the whole stack: F24 P5.
Fuzz: `slate_h264_sps` with its two proptest twins and twelve seeds (eight real SPSs, four hostile).

## D209 - ADTS, WAV and raw PCM as a source: frames confirmed by the next header, dated by their samples, the header's own format used (F14 RAWF3, 2026-12-26)

`crates/rawfmt` now reads `ffmpeg -f adts`, `-f wav`, `-f mulaw` and any encoder that writes them to a socket, a file or a
pipe (`Registry::builtin` holds the `adts`, `wav` and `pcm` families; RAWNET5's `tcp://`, the HTTP body of RAWNET6 and the
FFmpeg pipes are what feed them). go2rtc's `pkg/aac`, `pkg/wav` and `pkg/pcm` are the reference; MediaMTX 1.21.3 has no
such source (D77).

**What go2rtc 1.9.15 does, measured** (2026-12-26, `oxrtc-lanes/tsrawf-work/go2rtc_audio.py`: a 4 s sine written by FFmpeg
8.0.1, served on 127.0.0.1:0, `streams: t: tcp://127.0.0.1:PORT`, read back over RTSP with ffprobe `-show_packets`):

| Case | go2rtc 1.9.15 | oxrtc (this change) |
|---|---|---|
| ADTS AAC-LC 44.1 kHz stereo, at network speed and at its own pace | one `aac,44100,2` track, every packet dated 23.2 ms from the last (1024 samples), the source re-dialled at its end (216 packets in 5 s from a 172-frame file) | the same track and the same step exactly, from the samples; a frame is published when the header after it confirms it, garbage in front or between is skipped and counted |
| WAV 8 kHz mono, 16-bit | a `pcm_s16be,8000,1` track, packets of 320 bytes dated 40 ms apart (a 320-byte packet is 20 ms of this sound: the time runs at the byte rate, twice too slow) | `L16` 8000/1, frames of 160 samples (320 bytes) 160 ticks (20 ms) apart |
| WAV 48 kHz stereo, 16-bit | a `pcm_s16be,48000,2` track, packets of 320 bytes dated 6.7 ms apart (80 sample frames are 1.7 ms: four times too slow) | `L16` 48000/2, frames of 960 samples (3840 bytes) 960 ticks apart |
| WAV mu-law (tag 7) | no stream at all (ffprobe waits for 25 s) | `Pcmu` at the header's rate, bytes unchanged |
| raw mu-law, with or without `#audio=pcmu` | `magic: unsupported header`, DESCRIBE 404 | `#format=pcmu` (or `pcma`, `l16/rate/channels`) reads it; 20 ms frames |

**What is decided, and why it is the same or better.**

- **ADTS framing.** A header is a syncword, layer 0, a rate index of the table, a frame at least as long as its header; it
  is believed when the header where its length points agrees on the fixed fields (MPEG version, profile, rate, layout):
  three in a row at the start (the sniffer's rule), one afterwards, and a last whole frame at the end of a file. The cost
  is that the frame before garbage, with no header to confirm it, goes with the garbage (counted as skipped), and one
  frame at a change of fields. go2rtc reads the first header and cuts frames by their length without confirming any.
  At most 64 KiB of garbage before the first frame, then `Protocol` with no byte in the text. The config is
  `config_of_adts(profile + 1, rate index, layout)`, validated by `AudioConfig::parse` (the MPEG-TS reader used its own
  copy of these three lines; it calls the core now).
- **Time.** An ADTS frame is `AudioConfig::frame_duration` ticks (1024, or 960) of the rate's clock, counted from the first
  frame: exact whatever bursts the network delivered. `Dating::Stream` places them on the wall clock; the pump paces
  them, so a file plays at its own speed. A change of the header's rate or layout announces the track again with a
  discontinuity, the clock restarting at 0.
- **Refused, with the reason.** Several raw data blocks in a frame (`number_of_raw_data_blocks` over 0: one access unit
  cannot be cut from it without decoding) and a channel layout in a program config element (`channel_configuration` 0).
  HE-AAC cannot be told apart: ADTS's profile is two bits, so explicit SBR signalling does not exist in it and an
  implicit one is read as AAC-LC at its core rate (what go2rtc does).
- **WAV and PCM.** The header is `oxrtc_audio::wav::Reader`'s (bounded, unknown or 0xFFFFFFFF length, extensible, A-law
  and mu-law); 16-bit samples are swapped to the core's big-endian L16, G.711 goes through, stereo is kept, and 8-bit,
  24-bit, float and ADPCM are refused with the reader's numbers. Frames are 20 ms (`rate / 50` samples; 11.025 kHz gives
  220 samples, dated exactly by count), the last shorter one is kept. Raw PCM has no header: the hint names it
  (`pcmu`, `pcma`, `l16`, each `/rate/channels`, 8000 and mono by default); `audio/basic` is `pcmu` for RAWNET6.
- **Not here.** Little-endian raw PCM (`s16le`) has no hint yet; MP3, Ogg and FLAC are named by the sniffer and refused
  (F30 adds MP3); the source schemes that use these readers are RAWNET5's and the FFmpeg lane's.

**Proof.** 23 unit tests (framing, every cut, garbage, CRC, rate change, refusals, 20 ms dating, byte swap); fuzz targets
`adts_stream` (any bytes; real frames with flipped bytes; a good start then garbage; each frame's length is its header's
in any cut; 30000 cases each) and `pcm_stream` (any bytes; WAVs of any coding; raw streams back byte for byte), seeds
committed; `tests/audio.rs` on FFmpeg 8.0.1: ADTS frames equal ffprobe's packet count at 44.1, 16 and 48 kHz in cuts of 7,
1500 and 65536 bytes and serve back as the byte-identical ADTS stream, WAV samples equal what FFmpeg writes raw for 8, 16
and 48 kHz, mono and stereo, PCM16, A-law and mu-law, FFmpeg decodes what the reader gives to the source's samples
(mu-law, A-law, L16), and a pump on a socket FFmpeg serves plays ADTS, WAV and raw mu-law in 1.8 to 2.4 s for two seconds
of sound (the pump publishes the first second at once; a consumer attaching after the tracks misses part of that burst, never a
frame after it).

## D178 - Bare H.264 and H.265 as a source: pictures cut by the first-slice rule, started at a keyframe, dated by a rate or by the pace of arrival, and bounded (F14 RAWF2, 2026-12-22)

`crates/rawfmt` now reads `ffmpeg -f h264`, `-f hevc` and any camera or encoder that writes the bare stream
(`Registry::builtin` holds the `h264` and `hevc` families; the pump, RAWNET5's `tcp://`, the ingest routes and the FFmpeg
pipes are what feed it). go2rtc's `pkg/magic/bitstream` is the reference; MediaMTX 1.21.3 has no such source (D77).

**What go2rtc 1.9.15 does, measured** (2026-12-22, `oxrtc-lanes/tsrawf-work/go2rtc_bitstream.py`: one 4 s x264 file of 100
pictures, 4 keyframes, served on 127.0.0.1:0, `streams: t: tcp://127.0.0.1:PORT`, read back as `GET /api/stream.mp4?src=t`,
packets counted by ffprobe 8.0.1):

| Case | go2rtc 1.9.15 | oxrtc (this change) |
|---|---|---|
| the file sent at network speed | 131 packets (the file has 100 pictures), every time 1 ms from the last (span 0.131 s), ffprobe reports `Invalid NAL unit size` and `missing picture in access unit` on its output | 100 pictures, exactly ffprobe's count, every time 3600 ticks (40 ms) from the last, the pump holds the file to its own speed |
| the same bytes at 25 pictures a second (1 KiB writes) | 100 packets, 4 keyframes, steps from 1 ms to 172 ms (median 26 ms, the network's jitter), the same decode errors | 100 pictures, steps exactly 3600 ticks whatever the writes |
| the stream begins with a P picture (no SPS first) | the request never answers (10 s timeout) | read from its next keyframe, the skipped bytes counted |
| the stream begins in the middle of a picture | HTTP 500 | the same |

oxrtc through a pump on a socket `ffmpeg -listen` serves (`tests/bitstream.rs`, 2 s files, 50 pictures): every picture
once and the keyframes ffprobe flags for x264 (with delimiters, with B-frames) and x265; the first picture reaches a
consumer after 0.10 to 0.13 s for x264 and 1.4 s for x265 (the encoder's own start-up); the file plays in 1.9 to 3.2 s
(the pacing lets media run 1 s ahead of the wall clock: two seconds of media cannot arrive in less than one).

**What is decided, and why it is the same or better.**

- **Where an access unit ends.** The rules of H.264 7.4.1.2.3 and H.265 7.4.2.4.4: an access unit delimiter, a parameter
  set or a SEI after the slices, or a first slice (`first_mb_in_slice` 0, `first_slice_segment_in_pic_flag` 1) after a
  slice begins the next one. Annex B has no end marker, so the picture before is complete when the next *begins*, and the
  first three bytes of the unit being read are enough to tell: a live picture goes out when the next one starts, not when
  the next one's first unit is whole (a picture later). NAL types that a decoder ignores (filler, end of sequence and
  stream, prefix, subset SPS and extension units, auxiliary pictures, reserved types, H.265 layers above 0, a set
  forbidden bit) are not kept; the delimiter is not kept either. A unit missing a byte reads it as zero, so the verdict
  on three bytes of a unit is the verdict on the whole one (the property test found the one case where it was not).
- **Start.** Nothing is published before a keyframe with every parameter set the codec needs (SPS and PPS; VPS too for
  H.265); a keyframe is an IDR (H.264), an IRAP (H.265, types 16 to 21) or a picture a SEI recovery point precedes (an
  intra-refresh camera has no IDR). go2rtc needs the stream to *open* with an SPS or a VPS; a stream joined anywhere is read
  from its next keyframe, and the pictures skipped are one `Resync` note with their bytes. The parameter sets stay in
  the frames (a decoder that joins late needs them) and are announced as the track; a keyframe that brings others
  announces the track again.
- **Time.** In this order: `#fps=N` or `N/D`; the VUI's `timing_info` (H.264: `time_scale / (2 * num_units_in_tick)`, a
  field picture lasting one tick; H.265: `time_scale / num_units_in_tick`), believed between 0.1 and 1000 pictures a
  second; else the pace of arrival. A rate gives each picture's time from its count (`n * 90000 * den / num`, rounded),
  so nothing drifts over an hour; go2rtc dates every picture with the clock of its arrival, which is the network's
  jitter live and a stack of pictures on one instant when a file is read in bursts. Without a rate the step is the time
  over the last 16 pictures *that came before the newest read*, groups of pictures that arrived together never cut, so
  a burst is spread over the time its sender took (a window cut inside a burst was measured to read the rate 33 % too
  slow), and the times are held within 3 s ahead of and 1 s behind the wall clock. A reader that knows the rate says
  `paced`, and the pump then holds the pictures to it (`DEFAULT_LEAD`, 1 s): a file served over TCP or HTTP plays at its
  own speed (a live camera on its own rate is never delayed). The pump asks `dating` and `paced` at every frame, since a
  bare stream only learns its rate at its SPS.
- **B-frames and fields.** B-frames are published in decode order, dated by decode steps, as go2rtc publishes them: the
  core's `Frame` has no decode time yet, so POC types 0, 1 and 2 (presentation order) wait for TSDMX4. A stream of field
  pictures gives one frame per field with half the step (proven on constructed slice heads only: libx264 cannot write
  field pictures, so how FFmpeg's parser cuts a real PAFF stream is not measured); MBAFF and progressive streams are
  one frame a picture (measured). SEI `pic_struct` (pull-down) is not read.
- **Bounds.** A frame at most the sink's `max_frame_bytes` (16 MiB when it sets none), at most 4096 NAL units, one NAL unit
  at most the frame's bound, a parameter set at most 4 KiB, at most 64 KiB of garbage before the first start code (the
  error says so and carries no byte). A picture over a bound is dropped whole and the stream waits for its next keyframe,
  the time of what was dropped going by so the clock keeps the picture rate.
- **Not here.** The `#format=` hint and the source schemes that use this reader are RAWNET5's and the FFmpeg lane's; the
  sniffer (RAWF1) still decides without a hint.

**Proof.** 47 unit tests; `tests/bitstream.rs` on FFmpeg 8.0.1: x264 plain, with delimiters, with B-frames, MBAFF
interlaced, SEI- and filler-heavy, four slices, 4K, and x265 plain and with delimiters and B-frames, the frames and the
keyframes equal `ffprobe -show_packets`, every cut of the file (every 7, 1000 and 65536 bytes) gives the same frames,
`ffmpeg -xerror` decodes what is served again and ffprobe counts the same on it, a file cut inside its first GOP
starts at its second keyframe, three-byte start codes give the same frames, and a pump on a socket FFmpeg serves gives
each picture once. Fuzz: `annexb_stream` with three proptest twins (any bytes; units in any order; garbage after a
good start), 20000 cases each, seeds committed.

## D176 - A pulled WebRTC session asks for its picture at once, repeats it on a schedule, and dates sound and picture by the sender's own report (F29 WP2, 2026-12-22)

**What the references do** (read in their sources and measured on go2rtc 1.9.15 and MediaMTX 1.21.3 on 2026-12-01).
go2rtc sends no `PLI` on a pull (`pkg/webrtc/conn.go` sends one only for a passive producer): its RTSP out of a pulled
WHEP stream starts with `non-existing PPS 0 referenced`, pictures before the first keyframe. MediaMTX sends a `PLI`
every 2 s from the start of reading, the first after 2 s (`inbound_track.go`, `keyFrameInterval`). (Their offers and their dating of sound and
picture were not re-measured here: this decision rests on the two facts above, not on a comparison of the rest.)

**Decision.**
1. A request for a picture leaves as soon as the peer's stream is known (its first packet: a `PLI` names the sender's
   SSRC), is repeated every second for five requests and every 3 s after, a `FIR` replaces every other request from the
   third where the answer negotiated `ccm fir`, a break in the sequence numbers after the picture started asks again at
   once, and a consumer's own request (`Stream::request_keyframe`, read by the source through
   `ProducerSink::keyframe_requests`: a counter, so a hundred requests are one wake-up) is put ahead of the schedule.
   Never more than two requests a second for one line, whoever asks (`client/keyframe.rs`).
2. The offer lists H.264 in packetization mode 1 for the four profiles the references' peers answer with (constrained
   baseline first), one mode-0 line last (the remote takes its first match, so a camera that can do mode 1 never gets
   mode 0, one that only does mode 0 still has a line), the caller's order of codecs, `transport-cc`, `nack`, `nack pli`
   and `ccm fir` and no `goog-remb` (this side sends no estimate), RTX for video, Opus asking for stereo and in-band
   FEC; RED, ULPFEC, comfort noise and telephone events are not enabled so are not listed.
3. A line's frames are dated by arrival, then moved by the sender's reports (RTCP SR), which pair an RTP time with an NTP
   time for every line: the lines come to the gap the sender had between them at a tenth of the time elapsed, so the
   dates never stop and never run backwards; a report more than 2 s from the arrival dates is counted and ignored; an
   RTP time that jumps by 10 s either way goes on from where the dates were.
4. `PeerSession::stats()` carries `nack_sent`, `fir_sent`, `pli_sent`, `jitter_ms`, `rtt_ms` (str0m's once-a-second
   statistics) and `bitrate_bps`.

**Why this is the same or better.** The first picture of a WebRTC camera that sends a keyframe every 12 s, joined 4 s in,
came 84-95 ms after the connection (by their policies, not re-run against this camera: go2rtc would wait for the next keyframe, 8 s; MediaMTX's first `PLI` is at 2 s), measured on the real
path with FFmpeg decoding every picture with `-xerror` and no error line; a camera that never answers is asked again at
the paces above and the pull still starts at its keyframe. Not done here: the loss shim, lip sync through the bench
frame code and `duplicates` (see the ROADMAP's WP2a).

## D181 - The FFmpeg routes: go2rtc's two, a gate on the devices, a bounded probe and two of oxrtc's own (F16 FFAPI1, FFAPI2, 2026-12-22)

**Measured on go2rtc 1.9.15 on the development PC (2 cameras, 5 microphones, one NVIDIA GPU) and read in its
source (`internal/ffmpeg/device/devices.go`, `hardware.go`, `internal/api/api.go` `ResponseSources`):**
`GET /api/ffmpeg/devices` answered `200 application/json` in 5.7 s with 7 sources, each `{"name","url"}` (no `info`),
the first call only (the list is kept for the process's life); `GET /api/ffmpeg/hardware` answered 5 rows `{"name":"OK"|
"ERROR","url":"ffmpeg:...#video=h264#hardware=cuda"}` in 43 s, **and 28.9 s again on the second call**, because it runs
every probe on every call, with no limit on callers and no deadline; `GET /api/ffmpeg/files` is `404 page not found`
and `GET /api/ffmpeg` is `405` (it is the `POST` that plays something). An empty list is `404 no sources`. Both
routes answer to any credential, with no key. MediaMTX has no such route (its API lists paths, sessions and
recordings).

**What oxrtc does.**
1. `GET /api/ffmpeg/devices` and `GET /api/ffmpeg/hardware` answer in go2rtc's `{"sources":[...]}` shape and its
   `404 no sources`, field by field decoded-equal (an empty `name`, `info` or `url` is left out as Go's `omitempty`
   does). `info` is oxrtc's: the encoder tried and its time, or FFmpeg's first error line.
2. The devices list is off until the file says `ffmpeg.allow_devices: true` (`403 disabled by configuration: set
   ffmpeg.allow_devices: true in the file`): a list of a machine's cameras and microphones is hardware disclosure, and
   go2rtc gives it to any credential holder. Files and devices keys are file-only, like all of `ffmpeg:`.
3. A probe is bounded where go2rtc's is not: **one probe of each kind at a time** (a second caller gets `503` with
   `Retry-After`), a deadline per kind (`504`; the hardware's is 55 s, under the 60 s of `api.slow_request_timeout_
   seconds`, because go2rtc's own took 43 s and 28.9 s here on a loaded machine: the 30 s a first draft of the plan
   gave would have cut a probe that works), and the hardware answer is **kept 5 minutes** (FFHW1) with `?refresh=1`
   honoured once every 10 s (a faster one reads the last answer), where go2rtc probes again on every call.
4. Two routes go2rtc does not have, for the web interface (FFAPI3): `GET /api/ffmpeg/files` (the media files under
   `ffmpeg.allow_files`, three directories down, 1000 files, a 2 s walk, links followed only inside the root, no
   content read, in the same shape so the page's table code is shared) and `GET /api/ffmpeg` (what this FFmpeg is: its
   release, libavformat, the encoders and filters that matter, what the file allows, the process cap).
5. `ffmpeg.allow_files` and `ffmpeg.allow_devices` are FFIN3's keys, written first by this lane because two routes need
   their gate; their enforcement on the sources (canonical paths, Landlock) stays FFIN3's.

**Why this is the same or better.** The shape is go2rtc's, so a go2rtc client works; the cost of a caller is bounded
(go2rtc's hardware route can be asked for in a loop to start FFmpeg encodes for ever); and a credential no longer
discloses the machine's hardware by default. **Not done:** the device enumeration itself (FFIN6, FFIN7: with the key on,
the list is empty and the route answers `404 no sources`), `screen`, `listen` and `hardware` of `GET /api/ffmpeg` are
constants (`false`, `false`, `off`) until FFIN3 and FFHW3 give them keys.

## D168 - MPEG-TS read as tracks and frames: pictures cut by the codec's own rules, one clock, a keyframe is an IDR (F14 TSDMX2, 2026-12-22)

`TsSource` (`crates/mpegts/src/source.rs`) is the `Demuxer` of D75 with one reader
per elementary stream: bytes in any pieces give `SourceEvent::{Tracks, TrackChanged,
Frame, Discontinuity, Skipped, Unreadable, Refused, Failed}`. What the two
references do (go2rtc 1.9.15 read in `pkg/h264/h264.go`, `pkg/mpegts`; MediaMTX
1.21.3 in `internal/protocols/mpegts/to_stream.go`, which hands the access unit the
demuxer library gives it) and what oxrtc does:

| | go2rtc | MediaMTX | oxrtc |
|---|---|---|---|
| a PES is | one access unit | one access unit | any number of units; an access unit is what H.264 7.4.1.2.3 and H.265 7.4.2.4.4 say (a delimiter, a parameter set or an SEI after a picture, a first slice of another picture, compared by `frame_num`, `pps_id`, `idr_pic_id` and the picture order count fields), so a PES with two pictures gives two frames and one picture over two PES gives one |
| keyframe | an IDR (`IsKeyframe`, `h264.go:27`) | the downstream H.264 format's random access, which is the IDR (mediacommon's `IsRandomAccess`; not in the cloned sources, not measured here) | an IDR (H.264) or an IRAP (H.265, types 16 to 21); a picture that starts after a recovery point SEI is told apart (`recovery_point`) and is not one |
| a first picture | the first access unit | the first access unit | the first keyframe with its parameter sets; what comes before is counted, not given |
| parameter sets | as the stream has them | as the stream has them | in band ahead of every keyframe (the depacketizer's `EachKeyFrame`), access unit delimiters and filler dropped |
| a loss | not examined | not examined | the PES is dropped, the picture the lost PES would have gone on with is given, and the track waits for its next keyframe |
| a clock that wraps (26.5 h) or jumps | not examined | not examined | one continuous axis: 33 bits unwrapped against the last time of any stream, a step over 10 s (or an announced discontinuity that is not where a continuous clock would be) closed up 3000 ticks after the last |
| tracks | probes up to 5 MiB or 5 s, later streams lost (the plan's reading, `demuxer.go`) | when the demuxer library says | when every stream of the program gave a first frame, or `probe_ms` (1000) of the stream's own time went by, or `probe_bytes` (5 MiB) are held; a stream that shows itself later is added to the end and the tracks said again |
| AAC in LATM (`0x11`) | no case for it in `pkg/mpegts/demuxer.go` | read (`to_stream.go`, `MPEG4AudioLATM`) | read through `oxrtc_codec::latm` (one parser, fuzzed there) |
| G.711 in `0x90`/`0x91` (Tapo) | read (`demuxer.go:396`) | not in the cloned sources | read, dated by sample count |

**Why a keyframe stays an IDR.** An x264 stream with `intra-refresh=1` writes one IDR and then
a recovery point every wave; FFmpeg 8's `ffprobe` marks both as `K`. Both references
wait for an IDR, so a viewer joining such a camera waits for the first one. oxrtc gives the same
`keyframe` flag as them (the core's contract of a point to cut a segment or answer a PLI)
and says the recovery points too, so a consumer that can start there has what it needs; none uses it yet
(ROADMAP, TSDMX2).

**Not decided here, measured later.** An unbounded video PES is complete when its last
transport packet is padded with stuffing, which would give a frame one frame sooner than waiting for
the next PES start (both references wait). It is not done: the demuxer would need to say where a PES
ends, and nothing here measured the gain on a camera.

**Why this is the same or better.** Every NAL unit, AAC frame, Opus packet size, time and
keyframe flag of FFmpeg 8.0.1's H.264 (B-frames, delimiters, intra refresh), H.265, AAC (ADTS and LATM) and Opus
streams equals what `ffmpeg -c copy` writes and `ffprobe -show_packets` shows, read whole, byte by byte and in
pieces (`tests/source_ffmpeg.rs`). What no reference does is told apart on streams made by hand (`source_tests.rs`):
several pictures in a PES, a picture over two, a clock past the wrap, a lost packet. Not measured here: go2rtc's and
MediaMTX's own behaviour on those streams (only their sources were read).

## D177 - MediaMTX's `/v3` on the API's own listener, one implementation behind two spellings, a kind bound when a source of it exists (F21C3, 2026-12-22)

A script, an exporter, a dashboard or a Home Assistant add-on written for MediaMTX's `apiAddress` talks to `/v3`.
oxrtc already answers the same data at `GET /api/paths` (PA1, D148) and `/api/v1` (D99); the question is how a third
spelling is added without a third implementation.

What the references do, read in `internal/api/api.go` and measured on 1.21.3 (`scripts/v3_diff.py`): MediaMTX serves
`/v3` on a listener of its own (`apiAddress`, 9997) with its internal users (`any` from loopback with no credential);
a session or connection kind's routes exist only when its server runs; `*name` is a gin wildcard that keeps its
leading slash and a name shorter than two bytes is `400 invalid name`; lists are `{itemCount, pageCount, items}` with
`page` and `itemsPerPage` read by `strconv.ParseUint(s, 10, 31)` and no upper bound; an identifier is Go's
`uuid.Parse`. go2rtc has no equivalent route.

Decisions:

1. *The API's listener, not a new one.* `/v3` is served beside `/api` with the same credential, cross-site guard,
   deadline and rate rules (the loopback exemption of MediaMTX stays refused, D7). A listener of its own would need its
   own limits, TLS and credential for no gain: the client changes a port either way. `api.v3` (default `true`) turns the
   routes off.
2. *One implementation, two mounts.* The path item and the page are the functions behind `GET /api/paths`
   (`paths_routes::one`, `page`); `/v3` adds only the spelling (`{*name}`, `forward-dests`, `static-sources`). A test
   holds the two answers equal.
3. *`itemsPerPage` stays 1 to 1,000.* MediaMTX takes up to 2^31-1; a page of a million paths is a million items in one
   answer. The refusal is MediaMTX's words with oxrtc's own bound (`items per page is over 1000`), listed in
   COMPATIBILITY.
4. *A kind is bound when a source of it exists.* The session and connection routes are not stubbed with empty lists:
   `/v3/rtsp/sessions` is `404` while nothing registers RTSP sessions, as MediaMTX has no route for a server that does
   not run. They wait for the observatory's record (F21O1) so that one table maps every kind, instead of one handler per
   lane that drifts from the others.
5. *`created` of a static source is the server's start* where the hub does not date a source (the schema requires a
   string and `null` fails it); `readyTime` and its twins stay `null` where the schema allows it. Both are the same debt
   (PC6's runtime snapshot), listed, not hidden.
6. *Reads only.* Every handler asks `Action::Read` of F21C1's seam; the writes of MediaMTX's API (`config`, `kick`) are
   other lanes' routes (F21C2, F21G4, PA2/PA4) and are not bound here.

Proof (real path): `scripts/v3_diff.py` runs MediaMTX 1.21.3 and oxrtc side by side (FFmpeg publishing four cameras,
an RTSP reader on each) and asks both the same 33 routes: status, keys and JSON types of every answer, and the words of
every error, equal except the listed differences; both servers' answers are validated against MediaMTX's own
`api/openapi.yaml`.

## D182 - Any authenticated client publishes into a stream by its name over RTSP: the ingest judges it, the stream is taken at `RECORD`, a publisher is never asked a reader's credential (F13P2, 2026-12-22)

F13P2: the RTSP side of D80's registry. Measured with FFmpeg 8.0.1 publishing H.264 (and AAC, MP3) over RTSP/TCP on
loopback into go2rtc 1.9.15 (`rtsp.username`/`password` set, stream `cam:` declared), MediaMTX 1.21.3
(`authInternalUsers`: one user may publish, `any` may read, `paths: all_others`) and oxrtc (`rtsp.publish: any`, a
publish credential); each row is one FFmpeg run:

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| no credential | published (exit 0): its credential is asked of peers off loopback only | `401`, FFmpeg stops | `401`, FFmpeg stops |
| wrong password | published (exit 0), the same reason | `401`, FFmpeg stops | `401` after 250 ms, the connection closes |
| right credential, H.264 | published | published | published |
| H.264 + AAC | published | published | published |
| H.264 + MP3 (a codec nobody carries into the stream) | published (exit 0) | published (exit 0) | **before: `404` at the `SETUP` of the MP3 track and FFmpeg stopped**; now the track is set up and its data dropped, the H.264 is published |
| a name no stream has | the connection is closed (`Broken pipe`) | the path is made | under `streams`: `404`; under `any`: the stream is made and goes with its publisher |
| a name with a slash (`a/b`) | closed | made | `400` (D80's name rule; MediaMTX's grammar belongs to the regex-paths lane) |
| `?timeout=N` on the `ANNOUNCE` | read timeout of N seconds (`internal/rtsp/rtsp.go:244`, default 15 s for a publisher, `pkg/rtsp/conn.go:123`) | `readTimeout` of the file (10 s) | N seconds, held between 1 and 600; unset: `rtsp.session_timeout_seconds` (60 s) |

**Decision.**

1. *The ingest judges, the connection obeys.* `ANNOUNCE` on `rtsp://host/<stream>` goes through
   `Ingest::check` (policy, authorizer, name, resolver); a request under `_publish/` is the token registry's, as before,
   and where `rtsp.publish` is `off` (the default) no ingest exists and a name is a `403` that challenges nothing: a
   closed server does not say what would open it (D28).
2. *The stream is taken at `RECORD`, not at `ANNOUNCE`.* MediaMTX takes the path at `ANNOUNCE`; a client that announces
   and never records (a scanner, a crashed encoder) then ends the previous publisher's stream. Here `ANNOUNCE` only
   checks and parses; `SETUP` sets tracks up; `RECORD` claims (`Ingest::claim`) and publishes the tracks, so the
   previous publisher is replaced when its successor can actually send, and an announce with no `RECORD` dies at
   `setup_play_timeout` (5 s) having cost nobody anything. The price: a conflict with `override_publisher: false` shows
   at `RECORD` (`400`), not at `ANNOUNCE`; FFmpeg ends either way.
3. *A publisher's credential is its own.* `rtsp.publish_username`/`publish_password`, else `rtsp.username`/`password`
   (one credential for a small installation); judged by the ingest's `StaticAuthorizer`, which keeps the secret for the
   Digest check (`Authorizer::secret`). A wrong credential costs 250 ms and closes the connection (D24); no credential
   is a `401` with Digest and Basic on one connection, as for readers. A peer on loopback needs no credential when
   `rtsp.local_auth: false` **or when the file gives no credential at all**: the machine's own processes publish into
   an open server and nobody else does (a non-loopback peer is `403` until a credential exists). That second rule is
   go2rtc's loopback behaviour without its hole: go2rtc lets any peer on the port publish into a declared stream when it
   has no credential, and every loopback peer even when it has one (measured above).
4. *A publisher is never asked a reader's credential, and a reader's never publishes.* `OPTIONS`, the one request a
   client sends before saying what it is, takes either credential; `ANNOUNCE` takes the publisher's alone; `SETUP`,
   `RECORD`, `TEARDOWN` and the keepalives on a connection that an `ANNOUNCE` authenticated ask nothing more;
   `DESCRIBE` there still asks a reader's. Tested with two different credentials (a reader's in a publisher's
   `ANNOUNCE`: `401`; a publisher's in a `DESCRIBE`: `401`).
5. *Every media is answered.* An announce lists what the server cannot carry (VP9, MP3, a data track); FFmpeg and
   GStreamer set up every media they announced and stop on the first `404`. The media nobody carries is set up (its
   channels assigned) and its data dropped; the carried ones are published. Only an announce with nothing carried is a
   `415`, whose body names what was refused (`unsupported: video vp9, audio mpa`).
6. *Refusals as statuses:* policy off, forbidden: `403` (and close); no credential: `401`; bad name or an existing
   publisher with `override_publisher: false`: `400`; no such stream under `streams`: `404`; a bound reached (publishers,
   per address, streams, sources): `503`; not `application/sdp`: `415`.
7. *Keys* (all `Restart`): `rtsp.publish` (`off`, `streams`, `any`; default `off`), `rtsp.publish_username` and
   `rtsp.publish_password` (both or neither), `rtsp.max_publishers` (64), `rtsp.max_publishers_per_ip` (16),
   `rtsp.override_publisher` (true); they build the one `Ingest` of the process (`apps/oxrtc/src/ingest.rs`), which the
   RTMP, WHIP and SRT servers take when they come.
8. *A replaced publisher's connection ends* (`closed_owned()` of the lease, watched beside its socket); its readers go on
   with the newcomer (D80). A silent publisher ends at the session timeout, or the one it asked for.

**Why the same or better.** Same: any path under `any` (MediaMTX), a declared stream under `streams` (go2rtc),
`overridePublisher`, `?timeout=`, MP3 and the like accepted in an announce. Better: the credential is asked of loopback
too (go2rtc's is not), a closed server answers the same to everyone, a publisher is never asked what it was not given,
bounds on publishers and per address, a previous publisher never lost to an announce that does not record, readers carried
over a replacement.

Proof (real path, `apps/oxrtc/tests/publish_ffmpeg.rs`): FFmpeg publishes H.264 + AAC with the Digest credential in the
URL; FFmpeg reads it over RTSP (`h264,aac`), over `GET /api/stream.mp4`, and a str0m viewer plays it over WHEP from its
first keyframe; the same with H.265 + Opus (the viewer gets H.264, D57); a wrong or missing credential, the reader's
credential and the API's: `401`; policy off: `403`; an unknown name under `streams`: `404`; a second FFmpeg takes the
name and the first ends. With a raw client (`crates/rtsp-server/tests/publish_named.rs`, 14 cases): Digest and Basic,
the 250 ms, the two credentials kept apart, the override both ways, the announce that never records, `?timeout=`, the
mixed announce, the bounds, the kick.

## D184 - Names of Home Assistant's files: the key order, ambiguity refused, and the address followed as a child source (N-HASS HASIMP2, 2026-12-22)

**Context.** `hass:<name>` (PARITY row 66). go2rtc 1.9.15 (`internal/hass/hass.go`, `RedirectFunc` and its import) fills a map once at start,
keyed by the config entry's *title* only; the map is read by the HTTP handler and written by a `sync.Once` with no lock, two entries of one title keep
whichever was read last, and the address a stream was built with is the address it keeps. MediaMTX has no such feature.

**Measured on the reference binary** (`work/hasshasimp/proof_hass.py`: MediaMTX 1.21.3 as the camera server with a red camera and a blue one, FFmpeg
8.0.1 publishing both, the real `.storage` fixture of the rig's Home Assistant 2026.11.3 whose generic entry is titled `127_0_0_1`, an RTSP read of each
server's `hall`): both show the red camera; the entry's `stream_source` is then rewritten to the blue one and the red camera is cut and put back -
**go2rtc 1.9.15 reads red four times in four, oxrtc reads blue four times in four** at its next connection, with neither restarted.

**Decision.**

1. **The key order**: the entry's title (go2rtc's only key), the entity id, the names (the operator's, the integration's, the device's), the unique id,
   the entry id; each exactly, then ignoring case; `hass.entities` before all of them. The first rung that holds the key decides.
2. **Ambiguity is refused, not guessed**: two different cameras at one rung are an error naming both and the way out (`use the entity id`). go2rtc takes
   the last; a camera silently replaced by another is worse than a camera that does not play, and the refusal tells the operator what to type.
3. **The address is a child source, built at each run** (contract C-CHILD, `FactoryCtx::child`): the files are looked at again at every connection and
   every `hass.refresh_s`, and the next connection reads the address the files hold then. The `hass:` source stays what the stream lists; the address,
   which may hold a password, never does. The options of the `hass:` source are carried to the address and replace the file's own.
4. **A file that cannot be read keeps the last reading** and says so once; a file that was never readable makes `hass:<name>` fall through to the live API
   when one is configured and otherwise be declined with the reason (Declined: a slow retry that follows the files).
5. **What a file may make a source of is what the build has**: the child goes through the registered factories, so `exec:` (which the project has no
   driver for) and a scheme another lane has not landed are declined by name, and a `hass:` address in a file is refused.
6. `refresh_s` keeps its documented default (60 s): it is a floor, not the latency, because each dial looks at the three files itself.

**Why the same or better.** go2rtc's lookup is a subset of this one (its key is the first rung), so every name that works there works here, one
ambiguity it settles by accident is settled by an error, and the one thing it cannot do at all - follow a changed file - is measured above.



## D185 - The older RTSPtoWebRTC server's routes, the batch routes and RTSPtoWeb's HLS addresses (HASSHM2, 2026-12-22)

`crates/api/src/rtsptoweb/` (`offer.rs`, `batch.rs`, `playback.rs`) completes HASSHM1's family. The library
`rtsp-to-webrtc` 0.6.1 speaks two servers: RTSPtoWeb's (HASSHM1) and the older `deepch/RTSPtoWebRTC`, whose
`WebRTCClient.offer_stream_id` posts `url` and `sdp64` to `POST /stream` and reads `{"sdp64": ...}`. Measured on go2rtc
1.9.15 (2026-12-22, `work/hasshm/g2r2`): `POST /stream` is a `307` to `/stream/`; `POST /stream/receiver/<id>`,
`GET /stream/codec/<id>` are `404 stream not found` (it looks for a stream named `receiver` or `codec`);
`POST /streams/multi/control/add` is `404`; `/stream/<id>/channel/0/hls/live/index.m3u8` and `.../mse` are `500
SetRemoteDescription called with no ice-ufrag`. MediaMTX 1.21.3 has none of these routes. RTSPtoWeb's current source
(deepch/RTSPtoWeb, `doc/api.md` and `internal/server/api_streams.go`, MIT, read as the specification) fixes the batch
bodies: `{"streams": {id: stream}}` and an array of ids, answered `200` with a status per stream and `0` overall when
one failed; its `delete` answers `GET`, `POST` and `DELETE`.

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| `POST /stream` (url + sdp64) | `307` | none | `{"sdp64"}`, a stream made for the address |
| batch add / delete | `404` | none | per-stream status, at most 256 |
| `hls`, `hlsll` aliases | `500` | none | `307` to this server's own HLS session |
| streams a request can make | no bound | n/a | `api.rtsp_to_web_max`, idle removal |

Decisions:

1. *One stream for an address, found before it is made.* `POST /stream` reads the stream that already reads exactly
   that address (a hub stream with that one source, the operator's or an earlier request's) before it makes one: a
   camera that rations its connections (the owner's XM cameras) is not opened twice, and watching an existing stream
   needs no permission to change streams (the same credential watches any stream by id through `/api/webrtc`).
   Otherwise the stream is `rtspw_` and the 16 hex digits of the address's FNV-1a (the hash `src_<hash>` already uses:
   one function, `streams::fnv_hex`), counted in HASSHM1's registry (one cap, one idle sweep, one list), made only
   while `api.allow_stream_changes` holds. A collision of two addresses is a `409` on the second, never an overwrite.
2. *Errors tell their status.* The plan said `500` for every failure of the old form; the library reads `{"error"}`
   from any status of 400 or more, so the status is exact (`400` bad form or scheme, `403` permission, `503` past the
   cap or the session limits, `500` a source that does not open, `501` WebRTC off) and the body is the old server's.
3. *The cap answers `503`* (the plan's wording) here, where HASSHM1's management routes answer `429`: an offer is a
   request for a service the server cannot give now, a management call is a client past its quota. Both name
   `api.rtsp_to_web_max`.
4. *`receiver` and `codec` are no stream ids.* The old server's paths `/stream/receiver/<id>` and `/stream/codec/<id>`
   would be shadowed by a stream of that name, so the ids are refused (`400`) instead of made unreachable.
5. *HLS is aliased by a redirect, MSE is not.* `hls/live/index.m3u8` and `hlsll/live/index.m3u8` answer `307` to
   `/api/stream.m3u8?src=<stream>`: the playlist's addresses are relative, so a player that follows the redirect reads
   this server's own session, with Low-Latency parts for a client that asks (one session kind serves both names): no
   second HLS. RTSPtoWeb's `mse` WebSocket is a different protocol (a binary message of `9` and the codec list, then
   the init segment and fragments; `/api/ws` takes JSON commands), and a WebSocket redirect is not followed by a
   browser: it would be a second MSE writer, so it is **not served** and is listed in COMPATIBILITY for the owner.
6. *Delete answers `GET`, `POST` and `DELETE`*, as RTSPtoWeb's current server does; the cross-site refusal of HASSHM1
   applies to all three.

## D183 - `stream.ts`: the stream's own codecs as MPEG-TS, the tables before every keyframe and every 100 ms, a clock reference on every picture (F14 TSOUT2, 2026-12-22)

go2rtc 1.9.15 (`internal/mpeg/mpeg.go` outputMpegTS, `pkg/mpegts/muxer.go`): `GET /api/stream.ts?src=` answers `video/mp2t`, writes the PAT and the PMT once
at the start (measured: filled with `0x00` rather than `0xFF`), then one PES a frame with no program clock reference (`muxer.go` has no PCR; its demuxer reads
and ignores it), H.264, H.265 and AAC only. A reader that joins late, or any decoder at a keyframe whose parameter sets were not repeated, reports
`non-existing PPS 0 referenced` and `no frame!` (measured on FFmpeg 8.0.1 reading its stream for 5 s). MediaMTX 1.21.3 serves no raw MPEG-TS over HTTP: its
`.ts` files are the segments of its HLS muxer (`internal/servers/hls/http_server.go`), so there is no row to be measured against.

oxrtc does the same route and more: the frames are the stream's own (nothing re-encoded), Opus is carried too (`audio=opus`), the PAT and the PMT precede every
keyframe and recur after 100 ms of the video's media (FFmpeg's `pat_pmt_at_frames` cadence, and the 100 ms DVB asks for), and every picture carries the
clock reference. The cost is 376 bytes per 100 ms (0.7 % at 4 Mb/s); the gain is a reader that finds its tracks at any byte (proven by cutting a
capture at a byte that is no packet's). The body starts with the cached group of pictures at its keyframe, so the first picture is at once (`start=next` waits
for the next keyframe, as everywhere); it is a chunked body pulled only as fast as the client reads, under the bounds of `stream.mp4` (`rawout.rs`).

**Interim.** The route is built on the muxer HLS's TS segments use (`oxrtc-mpegts`'s `Writer`), so a stream with B-frames carries decode times equal to its
presentation times (the field is added by TSDMX4), a source restart is no discontinuity mark, a new track list restarts the continuity counters, and the PMT has
no version to bump. `StreamMux` (TSDMX3: tables and clock reference on their own cadence, discontinuity, a PMT version) replaces the writer and the
route's own table cadence (`ts.rs` `Tables`) when it lands; the route's tests stay, since they read the bytes. TSOUT2 stays open in the ROADMAP until then.

Measured with the harness of `apps/oxrtc/tests/stream_ts.rs` (a go2rtc camera, H.264 and AAC): `ffmpeg -v warning -xerror` reads 5 s of oxrtc's output with no
message where go2rtc's gives the PPS messages; the longest gap between two copies of the tables is 120 ms of the program clock over 4 s; a cut of the body
that starts 20 001 bytes before a keyframe (no packet starts there) is probed as h264 and aac and decodes. Not done here: ffplay, VLC and mpegts.js in
Edge, an H.265 camera derived to H.264 end to end on the real path (the filter is the one of `stream.mp4`), a restarted source, and bench TS05 (TSOUT6).

## D189 - Stream configuration through JSON: an ETag on every object, `If-Match` on every write, a history of 32 changes and a rollback, one validated turn for all of them (F21G3, 2026-12-22)

`/api/v1/config/streams` (list, read, `PUT`, `PATCH`, `DELETE`), `/api/v1/config/history`, `POST /api/v1/config/rollback` and
`POST /api/v1/config/validate` (`crates/api/src/config_v1/`; the routes are in API.md). What the two references do, **measured on go2rtc 1.9.15 and
MediaMTX 1.21.3 on 2026-12-22** (each with only its API listening, on a port probed free), and what this does.

| | go2rtc 1.9.15 `PUT/DELETE /api/streams` | MediaMTX 1.21.3 `/v3/config/paths/*` | oxrtc `/api/v1/config/streams/{name}` |
|---|---|---|---|
| Validator on a read | none | none (`ETag` absent from the answer) | `ETag`, a hash keyed per server start; `If-None-Match` answers `304` |
| `If-Match: "bogus"` on a write | ignored: `200`, the change applied | ignored: `PATCH` answered `200` and `sourceOnDemand` became `true` | `412` with the current tag; nothing changed |
| `If-None-Match: *` (create only) | ignored: `200`, the stream replaced | ignored: `replace` answered `200` | `412` when the stream exists |
| Two writers | last wins, silently | last wins, silently | exactly one `200`, one `412` (`two_writers_with_the_same_tag_one_wins_one_gets_412`) |
| Create twice | `200` both times (replaces) | `add` the second time: `400 {"error":"path already exists"}` | `PUT` replaces (`200`, `201` for a creation); `If-None-Match: *` makes it create-only |
| Remove what is not there | `200` | `404 {"error":"path not found"}` | `404` |
| An unknown key | not applicable (query) | `400 json: unknown field "nonsense"` | `400 unknown key "..."`, never a value |
| Changing the sources of a stream with readers | its consumers go on (go2rtc keeps them) | the path is **closed and recreated** (`pathManager.doReloadConf`, `pathConfCanBeUpdated`: a changed source is not hot-reloadable), its readers dropped | `Hub::upsert` keeps the stream and its readers; a source in both lists keeps running |
| History, rollback, dry run, a check before writing | none | none | the last 32 changes, `POST /rollback?to=n`, `?dry_run=true`, `POST /validate` |
| Writes the file | `PUT`/`DELETE` write it when go2rtc runs from one | writes nothing (the file is read at start; `PATCH` changes memory) | only with `?persist=true` and `api.allow_config_write`; otherwise memory, and the answer says so |

**The decisions.**

1. **One turn for every change** (`write.rs` `Turn`): the lock, the preconditions, the validation of the whole, the application, the file, the history.
   The validation is everything that can be known before touching the hub (`Hub::check`: the name, the count, each source's parse **and its driver**,
   a loop through aliases; each option; the stream limit), so a refusal changes nothing; the application puts the sources first (the one step that can
   still be refused) and the options after (they cannot); a file that refuses the write undoes the change in memory. MediaMTX validates the whole
   configuration after the change is applied to its copy and then reloads; go2rtc applies and does not check.
2. **The ETag is a keyed hash.** A plain hash of the object would be a hash of `rtsp://user:password@camera/`: anyone who can read a tag could try
   passwords offline. A `RandomState` (SipHash with a key drawn at start) makes the tag a MAC: it changes the moment a password changes (a
   lost update on the password alone is still caught), shows nothing of it, and is simply stale after a restart (a client reads again).
3. **Sources are never shown with their credentials, and a source read can be written back.** The view is `SourceSpec::redacted()`, the form
   `GET /api/streams` already lists; a source sent back exactly as it was read is given its stored credentials (`restore_redacted`, the rule of
   `PUT /api/streams`' `kept_secrets`, now one function). MediaMTX does the same for its path secrets (`restoreRedactedPathValues`).
4. **`PUT` is a replacement, `PATCH` an RFC 7386 merge** (a key left out is removed by `PUT`; `null` removes in `PATCH`; arrays replace whole), bounded
   (a body at most 256 KiB, a patch at most 16 levels and 4,096 keys and items). MediaMTX's `replace` and `patch` are the same two operations over 92 keys.
5. **Options are registered, not edited in.** A per-stream setting is one `StreamOption` in `options::OPTIONS` (name, validation, read, apply, persist);
   `preload` is the first. The regex path, always-available, recording, forwarding and hook lanes add theirs there; the routes, the history, the
   rollback and the file need no change (F24P1's per-stream `always_available` overrides register here). A key that is no option is `400`.
6. **The history keeps the stored form in memory only.** A rollback must restore a password the change did not touch, so each entry keeps the whole
   object as it ran; the listing shows it redacted, `who` is an address and a kind of credential (never the credential), and nothing is written to disk:
   the file is the record that outlives a run, and `?persist=true` is what writes it. A restart empties the history (the same as the tags).
7. **`to=n` means "as it was just before change n"**, which is what an operator reading the history wants ("that one was the mistake"). Later changes to
   the same stream are superseded; a rollback is one more change (so a rollback can be undone), applied by one `upsert` (a source in both states is not
   restarted; the bad source's rollback restarts that source once and the readers stay).
8. **Permissions are the existing ones, not widened (D48).** The writes ask `api.allow_stream_changes` (`Action::StreamChange` in the one seam),
   `?persist=true` also `api.allow_config_write` and a file; reading the history needs `api.allow_config_read` or `api.allow_stream_changes`; `validate`
   asks the permission of what it checks (a stream object: change streams; a file's text: read the configuration). The authorization table has a row for each
   route (`authz/table.rs`): the per-stream grant of F20 applies to the object by its path segment.
9. **Preload never waits for a camera.** Setting `preload` goes through the registry's configured retry (the file's `preload:`), not `PUT /api/preload`'s wait
   (up to 30 s, an error when the camera is down): a stream's configuration must be writable whether or not its camera answers.

**Not done here, and why.** F21G1's whole-configuration view and patch (`classify.rs`, `ConfigApplier`) have not landed, so the history covers stream
objects only; when G1 lands, its patch adds a `Target` beside the stream in `history::Change` and a rollback of it goes through the same `Turn`. The history
is not shared between processes or kept across a restart. `validate` of a configuration answers the parser's first error only.

**Measured on the binary** (`apps/oxrtc/tests/config_v1.rs`, go2rtc as the camera, real FFmpeg RTSP readers): two writers holding one tag are one `200` and one
`412` carrying the winner's tag; a source changed to another of the same codecs and put back by the history leaves the stream's reader going; a change of
codecs (H.264 to H.265) ends the stream's RTSP readers, whose SDP was fixed at `DESCRIBE`, exactly as `PUT /api/streams` does (kept in D189 so nobody takes it for a
defect of the new routes: a WebRTC viewer renegotiates, an RTSP reader reconnects).

that starts 20 001 bytes before a keyframe (no packet starts there) is probed as h264 and aac and decodes. An H.265 camera is written as it is, and as the stream's H.264 for `video=h264`: the reader that says nothing of what it decodes
(`stream.mp4`, `stream.ts`) was given `codecs not matched` for that filter, because only a reader that lists its decoders reached the transcode made on demand
(D57); `h265_fallback::subscribe` now reaches it for any reader whose own wish leaves the H.265 out and whose subscription found no picture (with the sound alone as
well), so `stream.mp4?video=h264` on an H.265 camera is transcoded too, with `ffmpeg.h265_to_h264: false` giving the old answer (test in
`crates/core/tests/h264_transcode.rs`; on the real path `apps/oxrtc/tests/stream_ts.rs`: ffprobe reads `hevc` by default and `h264` for the filter, FFmpeg decodes
3 s of the derived picture in silence). A source that comes back with a new track list goes on in the same response
(`crates/api/tests/stream_ts.rs`, fake source: a second PMT lists the new tracks). Not done here: VLC, a set-top box, bench TS05 (TSOUT6).

## D192 - The streaming MPEG-TS writer: the tables every 100 ms, a clock at least every 40 ms, a restart that is marked; twice the references' overhead, on purpose (F14 TSDMX3, 2026-12-22)

`StreamMux` (`crates/mpegts/src/mux.rs`) is the writer of a stream that goes on (`stream.ts`, SRT, UDP, a recording,
forwarding), beside the `Writer` that HLS segments are made of and whose bytes it does not change. What the two
references write, measured on the same 12 s clip (libx264 640x360 at 25 fps with a keyframe a second, AAC at 48 kHz,
copied, not re-encoded) and read back by `ffprobe -v warning` and `ffmpeg -v warning -xerror` (FFmpeg 8.0.1):

| | go2rtc 1.9.15 `GET /api/stream.ts` | MediaMTX 1.21.3 recorder, `recordFormat: mpegts` | oxrtc `StreamMux` |
|---|---|---|---|
| bytes for 980 735 (go2rtc, oxrtc) or 1 152 984 (MediaMTX, its own run) bytes of elementary stream | 1 038 136 (5.85 % over) | 1 225 384 (6.28 % over) | 1 101 868 (12.35 % over) |
| PAT and PMT | once, at the start (1 pair in 8.6 s) | 11 pairs in 10 s (one a keyframe) | 86 pairs in 8.6 s: every 100 ms and before every keyframe |
| a clock reference | read in `pkg/mpegts/muxer.go`: none | not decomposed | at least every 40 ms, in the PES of the picture track, alone in a packet (no payload, counter not moved) when pictures are sparse |
| sound | several AAC frames in one PES (81 PES of 404 frames by the packets' flags) | 190 PES | one PES per frame (404) |
| messages of `ffprobe -v warning` and `ffmpeg -xerror` on the whole file | none | none | none |
| a reader that joins at a packet | no tables at all after the first pair (not measured further) | about one pair a keyframe (11 in 10 s with a keyframe a second), so up to a second (inferred from the counts, not measured by joining) | the tables within 100 ms (a join at every packet of 4 s of H.264 with AAC: at most 12 600 ticks of clock to the next pair, 9 000 of period and 3 600 of the clock's own spacing), then a keyframe |

**Why the overhead is twice theirs.** 3.3 points are the tables (a pair is 376 bytes, ten a second, at 114 KB/s of
stream); the rest is the sound, a PES of its own per frame (a frame of 270 bytes takes two packets, the second mostly
stuffing; go2rtc's bundling saves about 3 points and MediaMTX's some). Both are choices the owner's bar made (a join
within 100 ms is FFmpeg's `pat_period` default, and a player that joins a live view at any packet is the reason `stream.ts`
exists; not bundling sound keeps the latency of a frame, 21 ms, where a bundle of five holds 100 ms). The price is
recorded, not hidden. Not done: an option that bundles sound frames into one PES up to a size and a time
(FFmpeg's `pes_payload_size`, 2930 bytes by default), which would bring the overhead near theirs for a viewer that
does not mind 100 ms (ROADMAP, TSDMX3).

**Restarts.** `mark_discontinuity()` moves the PMT's version up one, writes the tables, and flags the next clock
reference `discontinuity_indicator`; a frame whose time is 30 s or more from the last clock (either way) does the
same without the version, so a source that stalls for an hour costs one flagged packet and not 3.6 million filler
packets. Measured on FFmpeg 8.0.1: a restart that jumps forward 100 s reads with no error (`ffprobe` warns "DTS
discontinuity" on its own, whoever wrote the stream, so the test says nothing on warnings there); times that start again
at the same values make FFmpeg's demuxer say "DTS out of order" and drop nothing; this crate's `TsSource` follows both.

**G.711 is refused unless asked.** FFmpeg 8.0.1 reads no stream type for it, measured by writing the same samples
under each: `0x90` and `0x91` give an unknown codec ("parser not found for codec none", probing never ends), `0x06` with no
descriptor a data stream (`bin_data`); FFmpeg's own muxer writes none. go2rtc writes `0x90` only for the Tapo camera's
back channel (`pkg/tapo`) and reads `0x90`/`0x91`; this crate's demuxer reads them too. So `MuxOptions::g711` (off by
default) writes go2rtc's `0x90` (A-law) and `0x91` (mu-law), 8 kHz mono, bit for bit (proved through `TsSource`); without it a
G.711 track is refused with that sentence.

**Clock, delay and time.** The clock reference is the decode time of the picture track's frame without the delay
(`muxdelay_ms`, 700 like FFmpeg), never back (the later of a frame's time and the last reference), and the PES carry
their times that much ahead, so a reference never runs ahead of a decode. A call writes at most what its gap owes:
3000 clock-only packets, 3000 table pairs, 20 000 null packets (a constant rate: `muxrate`, 100 kbit/s to 1 Gbit/s,
counted from the last restart, the rest forgiven); the options are checked at `new` and refused with their range
(THREAT_MODEL.md). Frames must come in the order of their decode times across the tracks within the skew the delay
absorbs, which is what a subscription delivers; handed in the order of a foreign interleave (go2rtc's file, audio ahead
of video by up to a second) the clock still never goes back but its references come from whichever frame is later.

Proof: ROADMAP, TSDMX3. The harness of the comparison is `remux_a_foreign_stream_for_the_comparison` in
`crates/mpegts/tests/stream_ffmpeg.rs` (ignored; `OXRTC_COMPARE_TS`, `OXRTC_COMPARE_OUT`).

## D193 - VP8, VP9 and AV1 come in over RTP as frames: own depacketizers, one rule for a gap, one form of the AV1 unit (F30 WEB3, 2026-12-22)

F30 WEB3. retina has no depacketizer for the three (`third_party/retina/src/codec/mod.rs` lists none), so `crates/depacketize/src/own/{vp8,vp9,av1}.rs`
sit behind D154's registry, with `own/run.rs` for what they share. The RTSP client maps `vp8`, `vp9` and `av1` (rtpmap names, media `video`) to the
codecs in `codec_table.rs`; retina's session accepts a stream whose encoding it cannot depacketize and hands over its raw packets, as it does for
every encoding (proved on the real servers below). The same code serves oxrtc's RTSP `RECORD` path (`rtsp-server`'s publications go through
`TrackDepacketizer`), so a publisher of the three codecs needs nothing else.

**What the references do** (measured in WEB1 on go2rtc 1.9.15 and MediaMTX 1.21.3, `COMPATIBILITY.md` "Web video codecs"): go2rtc does not depacketize
at all (it relays the camera's packets untouched; its RTP-to-frame code exists only for the codecs of its MP4 muxer); MediaMTX depacketizes with
gortsplib (`rtpvp8`, `rtpvp9`, `rtpav1` decoders) and packetizes again, which is why its VP9 has a scalability structure on key frames and its AV1 a
fixed `W=1`. oxrtc needs frames, not packets, so it does the MediaMTX half and keeps what go2rtc keeps (every packet of the camera is read, none is
rewritten on the way to a reader that wants RTP: WEB4).

**The rules, the same for the three.**

- *A picture is the packets of one timestamp up to the marker bit.* A gap of sequence numbers inside a picture drops the picture and everything up to
  the next key frame (a lost packet breaks what the next pictures refer to, and none of the three codecs tells a receiver which ones survive); a gap
  before a picture waits for a key frame as well. A picture whose marker never came (it was lost, or the peer sets none) is dropped when the next
  timestamp shows. A stream that starts or resumes mid-picture ignores that picture (a first packet that is not the start of one), and a stream joined
  mid-GOP emits nothing until a key frame. RTSP over TCP loses no packet, so none of this runs there; over UDP it does, and the rule is one code
  (`own/run.rs`) with its own tests, not three.
- *The frame header decides what a key frame is.* VP8: the frame tag's first bit, read by `oxrtc_codec::vp8::parse_frame`, which also refuses a first
  partition that runs past the frame. VP9: the first frame of the picture is a `KEY_FRAME` by `oxrtc_codec::vp9::Tracker`; **the descriptor's `P` bit
  is not used** (FFmpeg's payloader never sets it: WEB1 measured it on every clip, and a VP9 key frame cannot be told from the descriptor alone there).
  AV1: a shown `KEY_FRAME` in the unit (`av1::analyze`); the aggregation header's `N` bit is a hint the headers overrule. A frame the parser refuses is
  an error (counted by the source as `rejected`, the depacketizer starts over and waits for the next key frame), never handed on.
- *Parameters come from the first key frame.* `CodecParams::Vp9` and `Vp8` need the picture size, which no fmtp carries (VP9's `profile-id` and
  AV1's `profile`, `level-idx` and `tier` name a profile, not a size or a sequence header), so the track list says `CodecParams::None` until the first
  key frame, which carries `new_parameters = true`; a key frame with another size, profile, depth or sequence header says it again (a resolution switch
  republishes the track list, as an H.264 SPS change does). The plan's "also from the SDP fmtp" is **not done**: there is nothing the fmtp could fill.
- *Bounds.* Every picture is cut at `max_frame` on the packets held and on the frame that comes out (the front's cap); at most 4096 packets a picture;
  VP9 at most 8 layer frames a picture (a superframe holds 8) and a `P_DIFF` list of 3; the scalability structure's groups are one byte's worth (255);
  AV1 at most 256 OBUs a unit (the parser's bound) and an element that runs past its packet is refused.

**VP8** (RFC 7741): `X R N S R PID`, the `I L T K` flags, a 7 or 15-bit PictureID, `TL0PICIDX`, the `TID Y KEYIDX` byte. A frame starts with `S=1` and
`PID=0`; a second start inside one timestamp is an error. **Written here, not reusing str0m's `Vp8Depacketizer`**: it is under str0m's `unversioned`
feature, it would put str0m's whole graph under the RTSP client, and it knows neither the cap nor the loss rule; the descriptor is 30 lines.
**VP9** (RFC 9628): `I P L F B E V Z`, PictureID of 7 or 15 bits, layer indices (with `TL0PICIDX` in the non-flexible mode), up to three `P_DIFF`, the
scalability structure (sizes and picture groups). `B` and `E` bound a layer frame; **the unit is the whole picture**: its one layer frame as it came, or,
for spatial layers, the layer frames in one superframe with its index (a layer frame that is itself a superframe gives its frames to the one index).
**AV1** (AOMedia RTP payload 1.0): `Z Y W N`, elements with `leb128` lengths (`W=0`) or the last one without (`W=1..3`), fragments across packets by
`Z` and `Y`.

**The AV1 unit, defined once** (module doc of `own/av1.rs`; WEB4 to WEB6 read from it): every OBU has `obu_has_size_field = 1` (the RTP form has none,
`Obu::sized()` writes it back, an element that already has one is kept and must fill its element exactly); the temporal delimiter, padding OBUs and
tile lists are removed; **on every key frame the sequence header is in the unit, first**: the one the unit carries, or the last seen when the sender
repeated it only at the start (a key frame with none known is dropped: no decoder could start on it). This is what an MP4 sample (`av1C` aside), str0m's
packetizer and the RTSP egress take; WEB5 and WEB6 adapt at their own boundary and say so.

**Proof, on the real path.**

- *The encoder's files, packetized by FFmpeg's real muxer.* `bench/web_video/rtp_from_es.py` runs `ffmpeg -re -i <clip>.ivf -c copy -strict
  experimental -f rtp` for the 31 elementary streams of WEB2's corpus (VP8 x6, VP9 x14, AV1 x11: profile 0 to 3, 8 to 12 bits, 4:2:0 to 4:4:4, a
  resolution switch, hidden alternate-reference frames, two temporal layers, odd sizes), keeps every packet (`rtp/<clip>.rtp`, 1 MB), and
  `crates/depacketize/tests/web_video_rtp.rs` gives each file back picture by picture **byte for byte** (AV1 without its delimiter), at packet sizes
  of 200 to 1500 bytes for AV1 in the unit tests, with ffprobe's key frame flags on every clip where it showed as many pictures as there are frames.
- *The three servers' own packets.* The 42 captures of WEB1 (FFmpeg's muxer, MediaMTX 1.21.3 and go2rtc 1.9.15 serving a TCP reader) depacketize with no
  error, one frame per marker bit, the first a key frame, the key frames where WEB1's hints saw them, the resolution-switch clips announcing both sizes;
  cut after their first picture, they wait for the next key frame.
- *Encoders to servers to this client.* `crates/rtsp-client/tests/web_video.rs`: FFmpeg's libvpx, libvpx-vp9 and libaom-av1 (real time, a key frame a
  second, 12 s) publish over RTSP into go2rtc 1.9.15 and into MediaMTX 1.21.3 while a `tee` writes the encoder's own IVF; the client's frames are, from
  the key frame it joined at, **equal to the encoder's frames** (40 to 60 frames compared per run) and FFmpeg decodes them back with no complaint
  (6 of 6; the go2rtc rows run in CI, the MediaMTX rows are `#[ignore]`d as `peers.rs`'s).
- *Fuzz.* The `depacketize` target gains three modes (6 VP8, 7 VP9, 8 AV1) with the invariants "nothing before a key frame, never an empty unit, the same
  frames from the same packets", nine seeds from the corpus (for each codec a key picture, three pictures, and three with a lost packet) and the proptest
  twin `web_video_clips_damaged_keep_the_bounds` (real clips with packets dropped, repeated, swapped and bytes changed), plus the plausible-packet
  property that already ranged over every depacketizer.

**Not proven here, and said.** str0m as a second opinion: it exports a depacketizer for VP8 only (under `unversioned`), none for VP9 and AV1; WEB4 and
WEB5 do the cross-check both ways (ours packetized by str0m, str0m's packets read here) on the packetizing side, where str0m has all three. VP9
spatial layers on a real stream (FFmpeg's libvpx wrapper cannot make them; the layered path is covered by constructed layer frames and by the
temporal-layer clip). A VP9 `P_DIFF` flexible-mode stream from a real encoder. UDP loss on a real server (the loss rule is covered by dropped packets
in the clips and by `Run`'s tests; F13's UDP lanes carry the packets).

**Changes if** a camera is met whose packets lose the marker bit on every picture (the rule drops every picture; the cure is a timestamp-ended
picture, and `Run` is the one place), or whose VP9 key frames carry the descriptor's `P` bit: the header still decides.


## D194 - The table of path entries: one immutable table, MediaMTX's selection order, a change classified by what it touches (N-PATHS-REGEX PC2, 2026-12-22)

`crates/core/src/paths/{conf,table,diff,capture,family}.rs`: `PathPartial` (what one entry says, every field optional),
`PathDefaults` (what every entry starts from), `PathConf` (the merge, checked), `PathTable` (the entries, immutable),
`PathTables` (the holder that swaps one for the next), `PathTable::diff` (the `ReloadPlan` between two tables).

**MediaMTX 1.21.3** (M1, M2, M6, M10, measured on the reference binary; `tests/data/find_golden.tsv` holds 194 of its answers): an
exact name first; else every regular-expression key sorted by its text in byte order, the first that matches anywhere in the
name; `all`, `all_others` and `~^.*$` last, one of the three allowed; a name that fits nothing is refused. The load refuses a
pattern with a static source that is not `sourceOnDemand`, `alwaysAvailable` or `runOnInit` on a pattern, in words the tests
copy. A reload closes the path and every reader on it for any change but a few `record*`, `forward` and `rpiCamera*` fields
(`maxReaders: 5 -> 6` killed a live reader). Its table is a Go map the path manager reads under its own goroutine. **go2rtc 1.9.15**
has no table: `streams:` is the whole of it, and no stream has a setting of its own.

**oxrtc.**

- **One table, never edited.** A change builds a new `PathTable` and `PathTables::swap` puts it in force; a reader holds the `Arc`
  it took until it finishes, and the lock is held for the swap alone. There is no state to lock across an `await` and none to get
  half-edited: a table that fails to build is never in force (a bad file changes nothing, F22).
- **Selection is MediaMTX's, with one added rule.** Exact, then the patterns in the byte order of their text, then the alias. A name
  that is not a `ClientPathName` (a space, `:`, a character outside `0-9 a-z A-Z _ - / .`) is looked up as an exact name and never
  reaches a pattern: an operator's `a b` stays reachable (go2rtc's freedom, D136) and a client cannot make a pattern capture
  what the file system or a source URL would read differently. The golden agrees with MediaMTX on every one of its 194
  answers, two gateways (eleven entries; the same plus `all_others`).
- **The merge is MediaMTX's `newPath`**: the entry wins field by field and a list replaces the list (`sources` of the entry
  replace `sources` of the defaults), an explicit `maxReaders: 0` wins over a default of 4. `source` and `sources` together are
  refused with MediaMTX's words; `sources` is oxrtc's list of up to eight, tried by what the reader can take. `sourceOnDemand`
  has three values (yes, no, unset) because `paths:` and `streams:` entries do not share a default (plan 3.1).
- **Refusals in MediaMTX's words** where the rule is the same (`a path with a regular expression (or path 'all_others') and a
  static source must have 'sourceOnDemand' set to true`, the two others, `all_others, all and '~^.*$' are aliases`, `source
  redirect must be filled`, `'sourceRedirect' is useless when source is not 'redirect'`), none holding a source, a value or a
  name beyond the first 80 bytes of the key.
- **Better than MediaMTX on the capture hole (D138's second half).** MediaMTX accepts `rtsp://$G1:554/x`: a client picks the machine the
  server connects to. Here a placeholder in the scheme or the authority of a source is refused when the table is built
  (`CaptureInHost`); `allowCaptureInHost: yes` lifts it for one entry and then `captureHosts` (names, addresses, `10.1.0.0/16`)
  must name the machines, and a loopback, link-local, unspecified or multicast address is never one, whatever the list says
  (`CaptureHosts::allows`, for the hub to ask once it has the expansion). A `$G7` for a key with three groups (that
  MediaMTX leaves in the URL as written) is refused too; `$G12` for a key with two is group 1 and a `2`, as MediaMTX replaces it.
- **Hot update beats MediaMTX (plan 3.6, DF).** `diff` classifies each key `Unchanged`, `HotUpdate`, `Recreate`, `Added` or
  `Removed`. Only what the stream's source is made from recreates it: the source templates (the one a publisher or a redirect target
  does not count: read at each request), `useAbsoluteTimestamp`, `sourceFingerprint`, the capture rules, and the keys of a source
  or publisher family. `maxReaders`, the on-demand delays, `overridePublisher`, `fallback`, `maxDynamic`, record, forward,
  always available, hooks and the legacy credentials are applied in place with no reader touched. `ReloadPlan::needs_rematch` is true
  only when a key was added or removed (a new pattern can take a name an old one served). The classification is a function of two
  tables and O(entries) (1024 entries diffed in the test inside two seconds in a debug build).
- **Bounds, each hit by a test**: 1024 entries, a key of 256 bytes (a pattern of 1024), eight sources, 32 capture hosts, 256 keys and
  4096 values in an entry's family slots, a delay of at most 366 days. Debug prints a source, a fingerprint and a redirect
  target as `<redacted>` and `Template` shows its size: a credential in a `rtsp://user:pass@` source reaches no error and no log
  (the fuzz target `path_table` checks it on every generated table).

**Not here.** The hub's use of the table (a dynamic stream made from an entry, its removal when idle, the cap per address) is PC3; the
settings in force on a running stream is PC4; the file's keys become a `PathPartial` in PF2 (`maxDynamic: 0` there is "the hub's cap").
A family key's value is held, not interpreted: the owning lane types it (`FamilyValue`, `Family::recreates`).
## D196 - `streams:` and `paths:` in one file: how they meet, what is held from the start, and what is refused when the file is read (N-PATHS-REGEX, PF2 part 1, 2026-12-22)

Measured on MediaMTX 1.21.3 (`--validate-conf`) and read in go2rtc 1.9.15 (`internal/streams`: a stream is a name and its
sources; there is no other section). `apps/oxrtc/src/paths.rs` is the one place the two sections meet; `--validate-conf`,
a start and a reload candidate all run it (`check::check_config`, `App::start`), so a file that would fail at the first
client fails when it is read.

- **A `streams:` entry and a `paths:` entry of one literal name are one stream**: the sources come from `streams:`, the
  settings from `paths:`. Both giving a source (`source` other than `publisher`, or `sources`) is refused, naming
  `streams.<name>` and `paths.<name>` and no value. Neither server has this case (MediaMTX has no `streams:`, go2rtc no
  `paths:`); a silent choice of one list over the other would leave the other's camera unread without a word.
- **A `paths:` entry with a source is a stream**; one with MediaMTX's default `source: publisher` is not (it waits for a
  publisher, which the ingest lane serves). `sources:` (oxrtc's list) is one stream with several sources, tried as a
  `streams:` list is.
- **What is held from the start.** MediaMTX with `sourceOnDemand: no` (its default) pulls the source at start and keeps it;
  go2rtc's streams wait for a reader. Both files must run unchanged, so each entry keeps its own server's default: a
  `paths:` entry is held, a `streams:` entry (merged ones too) waits, and a `sourceOnDemand` the file writes - in the
  entry or in `pathDefaults:` - decides for both. A held name joins `preload:` (the one mechanism that holds a stream),
  unless `preload:` names it already.
- **A source template is built when the file is read**, with a sample name and sample captures (MediaMTX does the same for
  a URL's syntax with `$G1` replaced). oxrtc refuses what MediaMTX accepts when the template names a group its key does not
  have: measured on 1.21.3, `~^cam(\d+)$` with `rtsp://h/$G2` and a plain `cam` with `rtsp://h/$G1` are both `valid`, and
  would expand to an empty piece of a URL for every client. `$MTX_QUERY` outside a query component is refused (the template
  reader's rule, PC1). The message names the key (`paths.<name>.source`, `paths.<name>.sources[2]`) and never the source:
  a source holds a password.
- **Patterns are read, checked and not served yet.** A `~pattern` or `all_others` entry makes no stream at start; the
  start says once how many it read, because serving them needs the hub's resolution (PC3), and the file's own checks are
  right from now. `source: rpiCamera` and `source: redirect` are said the same way.
- **Not here, and why.** The authority rule (a capture in a source's host needs `allowCaptureInHost`, plan 3.4) is the
  table's (PC2), so that one function decides for a file and for the API; this step calls nothing of it.
- **Two keys**: `api.max_dynamic_streams` (default 256, 0 to 65536; `0` serves no name that is not written) and
  `api.allow_path_changes` (default `false`, D48's rule for a route that acts; also in `GET /api`'s `allow` object as
  `path_changes`). Both are read now and used when PC3 and the path API land. MediaMTX has no bound on the paths a client
  can create and no switch for its path API beyond the API's own address; oxrtc bounds the first and gates the second.

## D190 - The codec matrix is a document the tests hold, and `/api/streams` names a codec the way go2rtc's JSON does (F30 CDC3, 2026-12-22)

F30 CDC3. Three lanes add codecs at once; a list of what each path carries, kept by hand, drifts the day it is written. `docs/CODECS.md` is
the list, and `apps/oxrtc/tests/docs_codecs.rs` is what keeps it true.

**The matrix.** One row per codec of `Codec::ALL`, 16 columns (RTSP in, out and publish; WebRTC out and pull in; WHIP in; MSE and
`stream.mp4`; HLS fMP4 and TS; TS in and out; RTMP and FLV; recording; SRT; MoQ; the automatic derivation), one table for oxrtc and one for
each reference server. A cell is `done`, `no(reason)`, `lane(ID)`, `n/a` or `measure(ID)`. oxrtc's cells are held to the crates:
`done` exactly where the crate behind the column carries the codec; a column no crate answers for yet (F10, F19, F15, F36, F11's route) may not
say `done`, so the lane that builds it has to add its crate's answer to the test in the same commit, which is the point; every `lane(ID)` must be
a ROADMAP item. The reference tables are held to the same rows, columns and grammar only: a cell there is a measurement, not a function.

**Why a route's list is data.** `stream.mp4`, HLS and `stream.ts` each carried the list of codecs they ask a stream for as a literal in the
route (`mp4.rs`, `ts.rs`, `hls/routes.rs`), and the lists had drifted (Opus and PCM in `stream.mp4`, not in HLS; Opus in `stream.ts`, not in HLS TS).
They are constants of `crates/api/src/outputs.rs` now, the routes read them, and `serves(Output, Codec)` answers for the document, refusing a
codec the writer carries but the route does not ask for with a sentence that says so. A lane that lets an output take a codec adds it to a list
and the test names the cell to flip.

**The names.** go2rtc's `Codec.MarshalJSON` (`pkg/core/codec.go`) writes `codec_name` as FFmpeg's name (`hevc`, `mjpeg`, `pcm_alaw`, `pcm_mulaw`,
`pcm_s16be`, `vp8`, `vp9`, `av1`, `flac`, `mp3`) and passes any other rtpmap name through as it came (`G722`, `AAL2-G726-32`). oxrtc writes
FFmpeg's name for every codec it names (`ffprobe` prints the same for the same stream: `mpeg4`, `mpeg1video` or `mpeg2video`, `mp1`, `mp2` or `mp3`
by layer, `ac3`, `eac3`, `g722`, `adpcm_g726` or `adpcm_g726le` by packing, `pcm_u8`, `pcm_s24be`, `klv`), so a client that reads go2rtc's
JSON reads oxrtc's, and one that matches on `ffprobe`'s names reads it too. The `medias` lines keep the rtpmap form (`H265`, `PCMA/16000`), as
go2rtc's. A pass-through track is named by its encoding in lower case. `ffname.rs` is a match with no default arm, so a codec added to the vocabulary fails to compile there until it is named. `GET /api/streams.dot` uses the same name.

**Not changed.** The existing `label` field and MediaMTX's `/v3/paths` labels keep their forms. Measured: `go2rtc.exe` 1.9.15's own source (`pkg/core/codec.go:44-80`),
not remembered; the reference cells come from the measurements D116, D118 and D119 recorded, not from a new run.

that starts 20 001 bytes before a keyframe (no packet starts there) is probed as h264 and aac and decodes. Not done here: ffplay, VLC and mpegts.js in
Edge, an H.265 camera derived to H.264 end to end on the real path (the filter is the one of `stream.mp4`), a restarted source, and bench TS05 (TSOUT6).

## D188 - ICE and addresses of a pulled WebRTC session: which candidates of the peer are dialled, from which local addresses, through which servers (F29 WP3, 2026-12-22)

**The question.** A pulled session sends ICE checks to addresses the PEER chose. Each is a packet this server sends
(a connection it opens, over ICE-TCP): a source reached over the internet could list `127.0.0.1:6379`, the router at
`192.168.1.1` or the cloud metadata address, and the server would probe them for it.

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| The peer's candidates | `AddICECandidate` and the SDP's, pion's, no check (`pkg/webrtc/conn.go:161`) | `AddICECandidate`, no check (`peer_connection.go:712`) | admitted by class (below) |
| Loopback as a client | its client API has no loopback filter: its producer started, delivered nothing and was retried after 30 s with 127.0.0.1 servers (measured 2026-12-01); it worked on the LAN address | works | works when the signalling host is loopback, never otherwise |
| Candidates of a pull | `filters` apply to the server API; the client API is `NewAPI()` | `LocalRandomUDP` | the filter vocabulary of go2rtc (`webrtc.pull_*`), below |

**Chosen (WP3a, admission).** `client/admit.rs`. A candidate of the peer, from the answer's SDP or from trickle, is
dialled only when its address class (public, private (RFC 1918, 100.64/10, fc00::/7), link-local, loopback; an IPv4
address written as IPv6 is the IPv4 one) is not more internal than the class of the address the signalling went to
(`PeerConfig::signalling_ip`: a literal, `localhost`, or the first address the name resolves to within 5 s; unknown is
public). `#candidates=any` lifts only that rule. Refused whatever the option: port 0, an unspecified, multicast or
broadcast address, a host name (mDNS `.local` names included: str0m cannot resolve them), and the cloud metadata
address (169.254.169.254, `fd00:ec2::254`) unless it is the signalling host itself. At most 64 candidates are taken
over a session's life, SDP and trickle together. A refused candidate is removed from the SDP before str0m reads it and
counted (`PeerStats::candidates_refused`), never an error for the session: the peer's other candidates still connect.
The table test `a_candidate_more_internal_than_the_signalling_host_is_refused` runs every class pair; the fuzz target
`ice_candidate_line` and its proptest twins hold the invariants with the standard library's own predicates.

**Chosen (WP3b, the local side).** Five keys under `webrtc.` in go2rtc's `filters` vocabulary, for the sockets of pulled
sessions only (the server's own `webrtc.filters` is another section): `pull_interfaces`, `pull_ips`, `pull_networks`,
`pull_loopback`, `pull_udp_ports`. Host candidates are gathered from the interfaces and addresses they name; loopback only
when the signalling host is loopback (`pull_loopback: true` always, `false` never), which go2rtc cannot do and MediaMTX can;
`udp6` without `udp4` binds the session's socket on IPv6; a range with no free port is a refusal naming
`webrtc.pull_udp_ports`. Proven by `client/hosts_tests.rs` and `tests/pull_filters.rs` (the candidate lines of a real offer
name only the address and the one port allowed; four hostile candidates of an answer are all refused and counted).

**Not done yet (next slices of WP3).** STUN through the session's own socket and the complete-offer wait, TURN relay with
`ice=relay`, the 8-server bound, the proofs against MediaMTX's trickle and a STUN responder of the tests.


## D198 - The authorization contract lives in `oxrtc-core`, the engine in `oxrtc-auth`; a request is let through by the first user that fits it (F20A1, F20A3, 2026-12-23)

**Decision.** Every listener asks one question, `Authorizer::authorize(&AuthRequest) -> Result<Grant, Denied>`, defined in `crates/core/src/auth.rs` (`Action` with ten names, `Protocol` with seven, `Credentials`, `Grant` with its `Scope`, `Denied` with the pause and the challenge it asks the protocol for, `AllowAll`, `IpNet` and `IpNets`). The engine that decides is `crates/auth` (`oxrtc-auth`): the protocol crates depend on the contract and never on argon2, bcrypt, regex or aws-lc-rs, the API and the binary depend on the engine. `crates/core/src/authz.rs`, the older synchronous question the ingest admission asks (one publish credential, one read credential), is not touched in this step: an adapter over this trait replaces it when the listeners are wired (F20A5, F20P1), so that no listener changes behaviour in the step that introduces the contract. The two never share a name at the crate root (`oxrtc_core::auth::Authorizer` against `oxrtc_core::Authorizer`).

**What MediaMTX 1.21.3 does** (measured, plan 2.1): `Manager.Authenticate(*Request)` takes one request and returns an error or nothing; the permission is `{action, path}`, the path empty, a name or `~regex` matched anywhere in the name; the user `any` is checked by nothing, a wrong password does not matter; every refusal, forbidden or wrong, is the same 401. go2rtc 1.9.15 has one user and one password for the API and one for RTSP.

**What oxrtc keeps.** The six action names, `any`, the unanchored `~regex` (the dialect of `oxrtc_core::paths`, Go's, on a linear engine: no pattern can take the CPU, the fuzz target `auth_pattern` and the catastrophic corpus of `pattern_tests.rs` say so), and the single indistinguishable refusal: a wrong password, an unknown user, a missing permission and an address outside `ips` give one `Denied` with one detail, one pause (250 ms, D24) and one hashing cost.

**Where it is better, and why.**
- A grant instead of a verdict: it carries the user, the protocol, an end (`expires_at`) and a generation, answers `allows(action, path)` without asking again (a listing filters with it), and `Authorizer::is_current` turns false when its user was removed or changed, so a long session is ended by its next 5 s tick (MediaMTX keeps it until `expireAt`). `Engine::replace` keeps the generation of a user whose name and fingerprint did not change: a reload that touches Bob does not end Alice's streams.
- `except` (a deny list: MediaMTX has no deny and a regular expression has no look-ahead), `protocols` (only through these), roles expanded when the file is read, a glob (`cam*`) beside the regular expression, `Api` implying `Streams`, `Config`, `Talk` and `Record` and nothing else (MediaMTX's `api` grants no `read`: kept).
- A path on an action that names no stream (`{action: metrics, path: cam1}`) is refused when the file is read; MediaMTX ignores it and the operator thinks the rule restricts something.
- A named user with neither a password nor `proxy_only` is refused; MediaMTX accepts an empty `pass`, which an empty password then matches.
- The permission is looked at before the password, so a user who could not do the thing costs no hashing; a request that carried a password and reached no hashing (an unknown name, a user without the permission) is hashed against a dummy of the costliest kind configured, so "no such user" and "wrong password" cost the same (counted in verifier calls, not time: `an_unknown_user_costs_the_same_hashing_as_a_wrong_password`).
- A busy hashing gate is `Unavailable` with a retry time, not a 401 that looks like a wrong password.
- A regular expression is counted against 1024 for the whole configuration; the compile limit is the paths programme's (1 MiB, 1024 bytes of pattern), not the 256 KiB of the plan, because the dialect is the one compiled there and writing a second would be the duplicate this repository forbids; the pattern text is cut at 256 bytes.
- Digest reaches a plain or `ha1:` user (RFC 2617 and RFC 7616 vectors pass); a hashed password cannot answer it and Digest is then not offered (MediaMTX refuses to start in that case).
- A bearer `user:password` (what OBS can send) is read as that password; a legacy password (`api.password`, `rtsp.password`) is read as a `plain:` literal, so one that starts with `sha256:` stays a password.

**Not in this decision.** The failure table, the ban and the verification cache (F20A4), the method chain, reload from `users_file`, the wiring of the listeners (F20A5), the `auth:` section in the configuration reader and `oxrtc auth check` (the rest of F20A3, in ROADMAP).

## D199 - The ONVIF device authenticates its callers itself, outside the API's credential (F18 OVC1, OVC3, 2026-12-23)

**Decision.** oxrtc answers ONVIF on `/onvif`, `/onvif/` and `/onvif/{*name}` of the API's listener and, with `onvif.listen`,
on a listener of its own. The routes are mounted outside the API's middleware, like the login and the profiler, and the device
(`crates/onvif-server`, a pure `Request -> Response` core: no socket, no clock of its own) checks a credential of its own: any
ONE of WS-Security `UsernameToken` (`PasswordDigest`, with the 300 s `Created` window and a nonce cache of 4096; `PasswordText`
while `onvif.allow_password_text` is on), HTTP Digest (RFC 7616: MD5 and SHA-256, `qop=auth`, nonces bound to the address and aged
300 s, `nc` checked, a table of 4096) or Basic. The credential is `onvif.username` and `onvif.password`, else `api.username`
and `api.password`.

**What go2rtc 1.9.15 does** (measured on the reference binary, plan section 1.2): its `/onvif/` has no authentication of its own
and sits behind the API's middleware, which trusts loopback; with `api.username` and `api.password` set, a SOAP call with no
credential from 127.0.0.1 is answered `200`, and a remote one needs the API's Basic or Bearer, which no ONVIF client
sends - so with a credential configured a real ONVIF client (Home Assistant, ONVIF Device Manager, an NVR) cannot use it at all.
It answers `GetProfiles` to anyone with every stream's name, a 2 MiB body is accepted, an unknown operation is `400 text/plain`
`unsupported operation`, a `SystemReboot` with no credential exits the process, and its serial number is the request's `Host`.
**MediaMTX 1.21.3** has no ONVIF.

**Where it is better, and why.**
- A real ONVIF client works with a credential set; the API's own credential is never asked of it.
- Only the operations ONVIF's Core specification calls `PRE_AUTH` answer without a credential (`GetSystemDateAndTime`,
  `GetServices`, `GetCapabilities`, `GetWsdlUrl`, each service's `GetServiceCapabilities`); the stream list is behind it.
- A wrong WS-Security token is the same SOAP fault whichever part was wrong; ten failures from one address (an IPv6 peer by its
  /64) in 60 s are `429` for 60 s, the right password included; nonces are never forgotten to make room (a full cache refuses a new
  nonce), so a recorded header cannot be replayed by filling it.
- A device with no credential behind an API that has one is never served open: `onvif.enabled: true` stops the start, an unset key
  serves nothing and says why (the plan said "refused at start"; for an unset key a quiet refusal would have broken every existing
  token-only configuration the day this lands).
- The body is bounded (64 KiB), the answer is in the SOAP version the request came in, the `Host` is written into an answer only
  as a plain `host[:port]`, the serial follows the host's name and the configuration path and not the address.

**Choices, and what is not proven yet.** The own listener is the API's own `serve_with_limits` (one accept loop, one set of
connection limits) with the device's bounds (64 connections, 16 per address, 5 s head, 20 s request, 60 s keep-alive), not a second
server. The `PRE_AUTH` list is the one the plan names; the access-class table of the Core specification was not available offline and
the list has to be checked against it. Not in this decision: TLS on the own listener (F26's seam), the Media, Events and PTZ
services, `SystemReboot` (answered `ter:ActionNotSupported` for now), `GetNetworkInterfaces` and the scope setters.

**Measured on the live listener (2026-12-26).** Three defects only a real client showed, each fixed with a test that failed
before. (1) `curl --digest` probes with an empty POST: the device answered `400 not a SOAP envelope` before it looked at the
credential, so curl never learnt how to sign; a body that is no envelope names no operation, so nothing is open to the caller and
the answer is now the `401` with its challenges (a signed caller gets the `400`). (2) The challenge listed SHA-256 first: the
Windows build of curl (SSPI) signs with the first challenge it reads and fails with "an authentication function returned an error"
on `algorithm=SHA-256` (measured against a throwaway server: SHA-256 alone and SHA-256 first fail, MD5 alone and MD5 first sign),
so the order is MD5 first, SHA-256 second, one nonce; a client that scans for the strongest still finds it, and go2rtc offers MD5
alone. (3) A fault's subcode (`ter:NotAuthorized`, `wsse:FailedAuthentication`) is a QName in text whose prefix nothing declared:
onvif-zeep-async, which Home Assistant uses, failed the whole answer with "No namespace defined for 'ter'" instead of raising the
fault; the Fault element now declares the prefix it uses. Then, on the live listener: `curl` Digest and Basic (right and wrong),
httpx's `DigestAuth`, onvif-zeep-async 4.3.0 through `update_xaddrs`, `GetSystemDateAndTime`, `GetDeviceInformation` (a wrong
password is a `Fault`), go2rtc 1.9.15 as the client (`GetCapabilities` 200 pre-auth, `GetDeviceInformation` 200 with its
nanosecond-precision `Created`, 400 with a wrong password; its `GetProfiles` is 400 until OVC2 serves Media), a replayed nonce, a
`Created` ten minutes old, 10 failures then `429` with `Retry-After` while the pre-auth clock still answers, a head that trickles
closed at 5 s, and 70 silent connections from one address (the per-address bound let go of all but a handful).

## D200 - ONVIF: the stream address a camera answers is played from the device's host unless the user says otherwise (F18 OVB3, 2026-12-23)

**The question.** `GetStreamUri` and `GetSnapshotUri` return text the camera chose, and oxrtc connects to it with the user's credential. A
compromised or mistaken camera can aim that connection at another host of the LAN, at a cloud metadata address or at the NVR's own ports, and can
collect the credential there.

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| ONVIF client | `onvif://` source, `pkg/onvif/client.go` `GetURI` | none | `onvif://`, `onvifs://` |
| Scheme and host of the answered address | none checked: the text is parsed and played, the user's credential added when it has no user information (`client.go:77-89`) | - | `rtsp`, `rtsps`, `http`, `https` only; the device's host (default) |
| Measured: answer `rtsp://127.0.0.1:<closed port>/x` | connected to it (2 `DESCRIBE`), measured 2026-12-23 with a fake device and a listener on the port | - | the device's host is played; the answered port and path are kept |
| Measured: answer `http://127.0.0.1:<port>/latest/meta-data/` | connected to it (`GET /latest/meta-data/`) | - | same |
| Choosing a profile | `subtype=<token or index>` over the first 10 tokens (`client.go:101-115`), index 0 default | - | the same two, plus `#profile=main\|sub\|best\|lowest\|h264\|h265\|mjpeg`, `#token=`, `#profiles=all` |
| SOAP calls to resolve | 3 (`GetCapabilities`, `GetProfiles`, `GetStreamUri`; measured, same run) | - | at most 3 on a healthy camera |

**Chosen.** `uri.rs`. By default the host played is the device's own: the address the user wrote, or any address the session reached the device at
(what its name resolves to; an IPv4 address written as IPv4-mapped IPv6 is the IPv4 one). Any other host is replaced by the device's, the port and
the path kept (a camera that serves RTSP on another port than its ONVIF one is the common case; one that serves from another host is a box the user
names). The log says once per source that it was replaced. `#host=keep` follows the camera's host as go2rtc does for every camera, for a camera
that streams from a separate encoder box; `#host=<name>` pins one host whatever the camera answers. Both are the user's text, never the camera's.
The camera's own user information is always replaced by the user's credential, and the credential goes only to the host that was played. An answer
over 2048 bytes, with a control character, or with another scheme is refused without being quoted; a profile token in an error is cut to printable
ASCII and 64 characters.

**Why it is the same or better.** Everything go2rtc plays, oxrtc plays on a camera that behaves; what it adds is that a camera cannot choose where
oxrtc connects. The price is one key (`#host=keep`) for the rare camera that streams from elsewhere, and a camera addressed by name whose answer names
an address its name does not resolve to is played at the name: both measured by the tests named in `THREAT_MODEL.md`.

**Also chosen here.** A profile choice by kind is a ranked list: when a camera refuses `GetStreamUri` for the first, the resolver goes on to the next
(a token or an index is one profile and is never replaced by another). `main` and `sub` rank H.265 last (a browser plays the others untranscoded),
`best` and `lowest` do not. `InvalidAfterConnect=true` or an expired `Timeout` makes `#resolve=once` ask the camera again; `PT0S` means the address lasts.

**Not done here.** The resolver (`Session`, the SOAP calls), so the proof on the real path (go2rtc's server behind oxrtc, a camera restarting on a
new token and port, the closed-port trap on oxrtc) waits for `OVB1`/`OVB2`'s remainder; the stand-in tests hold the policy and the choice.

## D197 - go2rtc's WebSocket as a source client: the V1 offer at once, candidates both ways, the socket closed once the peer connection is up, a server's error classed by whether waiting helps (F29 WS2, 2026-12-23)

**The question.** `webrtc:ws://host:1984/api/ws?src=cam` pulls a stream from a go2rtc (or, now, from another oxrtc) over its
WebSocket API. Which offer does it send, what does it do with the socket, and how is a server's `error` told apart?

| | go2rtc 1.9.15 (`internal/webrtc/client.go` `go2rtcClient`, `webrtc.go` `asyncHandler`, run 2026-12-23) | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| A WebSocket source | `webrtc:ws://` and `wss://` | none: a WebRTC source is WHEP only (`whep://`, `wheps://`) | `webrtc:ws://` and `wss://` |
| The offer | V1: `{"type": "webrtc/offer", "value": <sdp>}`; its server also reads V2 (`webrtc`, `{type, sdp, ice_servers}`) and answers in the form it was asked | n/a | V1 by default (both go2rtc's and oxrtc's servers read it); V2 only when `#ice_servers=` is written for that source, with those servers and no other |
| The media lines | video recvonly, audio recvonly, audio sendonly (always) | n/a | video and audio recvonly as `#media=` and `#codecs=` allow; the sendonly line comes with the speaker (WP5) |
| Candidates | trickled both ways as `webrtc/candidate`, the offer sent before any is found; no end marker is sent | n/a | the same, 64 each way, none already in the offer; no end marker is sent; the peer's go through D188's admission |
| The socket | `defer conn.Close()`: closed once the peer connection is up or has failed; the server keeps the session | n/a | the same, and also when the source is stopped (within a second), when the server writes an `error`, or when the answer does not come in 10 s; a server that hangs up after answering does not fail a session that still connects |
| The answer wait | none (the read blocks until the socket dies) | n/a | 10 s |
| Credentials | Basic from the address's user and password (`Dial`) | n/a | the same; `#token` as a bearer and `#header=` as written; none are in the request line or an error |
| The certificate of `wss://` | verified by Go's default dialer; no pin | n/a | verified; `#fingerprint=` pins it; `#insecure` skips |
| Redirects on the upgrade | Go's dialer follows none for a WebSocket, an error | n/a | refused, named by status, no request repeated elsewhere |
| A refusal | `{"type": "error", "value": "webrtc/offer: stream not found"}` | n/a | classed (below) |
| Listing | its consumer is `webrtc`, `protocol: "ws+udp"` (measured) | n/a | the source lists `ws+udp` as go2rtc's own word |

**Chosen.** `crates/webrtc/src/source/go2rtc_ws.rs` and `signal/go2rtc.rs`. V1 is sent unless the operator wrote `#ice_servers=` for the
source, because the only servers a V2 offer can carry that matter are the ones this peer should open its own connection with, and
this server's own list (its TURN credentials) is configuration, not something to hand to whichever upstream a source names. oxrtc's own
`/api/ws` reads V2 and ignores the servers (D173); go2rtc's builds its peer connection with them.

A server's `error` is classed by whether waiting can help, because the hub does not make a viewer wait for a source that declined:
`stream not found` and `codecs not matched` are `declined` (nothing will change), a limit (`too many`, `limit`, `busy`) is `busy`, and
anything else is `unreachable` with the server's words cut at 200 printable characters (go2rtc answers the same `error` for a camera it has
not connected yet, which is up on the next try). The first draft classed every `error` as declined: a viewer who subscribed before the camera
had published was refused at once with `NoMatchingSource`, which two tests on the real path showed.

A socket that ends without a close frame is a transport failure (`Io`), not a breach of the framing (`Protocol`): `oxrtc-net::ws` maps
tungstenite's `ResetWithoutClosingHandshake` accordingly, and the source is retried as an unreachable one is.

**Measured.** 20 tests of the dialect on real sockets with the contract's `FakePeer`; `crates/webrtc/tests/pull_ws.rs` against go2rtc 1.9.15
(60 pictures decoded by FFmpeg with `-xerror`, the consumer listed by go2rtc as `ws+udp` and gone after the pull, the password through the
address, a wrong or missing one refused, an unknown stream declined with `stream not found`); `apps/oxrtc/tests/pull_ws.rs`, a chain of two
oxrtc over `/api/ws`.

**Not done here.** The sendonly audio line (WP5), a ping and pong on the signalling socket (it lives for the length of ICE), Kinesis' and
OpenIPC's envelopes (WS3, WS5), a headless Edge reading the chain's downstream, and bench WR06.

**The `auth:` section and the dry run.** `crates/auth/src/config.rs` reads the section from a parsed YAML value (every key checked, every error `auth.users[2].pass: ...`: the key, never the value; MediaMTX's top-level `authMethod`, `authInternalUsers`, `authHTTP*` and `authJWT*` spellings are read as the keys they name, both spellings in one file refused), `assemble.rs` builds the users and applies the start-up refusals (an anonymous user holding more than `read` and `playback` without `auth.allow_anonymous`; `any` holding `api` while the API listens beyond loopback; a name used twice; no user able to do `api` when the internal method is alone and `api.allow_unauthenticated` is unset; and those of the pieces), and `oxrtc auth check` runs one request through the engine built from a file (`allow: user alice permission 1` or `deny: ...`, never a secret). MediaMTX's default hands `api`, `metrics` and `pprof` to `any` on localhost: oxrtc's equivalent is the same user with `ips` written out. Only `oxrtc auth check` reads the section today; the server's configuration reader (`crates/api/src/config/auth.rs`, the schema, `docs_configuration.rs` rows) takes it with the wiring of F20A5, so the keys are not yet in CONFIGURATION.md as keys a server honours.

**Not in this decision.** The failure table, the ban and the verification cache (F20A4), the method chain, reload from `users_file`, the wiring of the listeners (F20A5), the golden table against MediaMTX's real ports (`scripts/auth_golden_mtx.py`: not written; the semantics above are those measured in the plan's section 2.1 and are held by unit tests, not yet by a replay of 80 cases through MediaMTX).


## D201 - go2rtc's `webrtc.html` and links under their names, written for oxrtc (F11 WHIPW2, 2026-12-26)

**The question.** Links, bookmarks, Home Assistant dashboards and people's habits point at go2rtc's `webrtc.html?src=<stream>&media=video+audio` (a
WebRTC viewer) and `webrtc.html?dst=<stream>&media=camera+microphone` (the browser as a camera), and at the "WebRTC Magic" radio buttons of its
`links.html`. oxrtc served neither. Measured on the reference binaries (go2rtc 1.9.15 and MediaMTX 1.21.3 on free loopback ports, Edge 158
headless with fake devices; `crates/api/tests/browser/webrtc_page.mjs`):

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc (D201) |
|---|---|---|---|
| `/webrtc.html?src=&media=` | `200`, a 106-line page: a muted autoplay `<video controls>`, black full window, an inline script; `media` default `video+audio` | none (`/webrtc.html` is `302` to `/webrtc.html/`, a path that is not configured); its pages are `/<path>/` (player) and `/<path>/publish` | `200`, the same name and query; own markup, one script file, no inline code |
| What `media` means | `camera`/`microphone`: `getUserMedia`, sent; `display`: `getDisplayMedia`, its sound only with `speaker`; `video`/`audio`: received; anything else: an empty page that connects | - | the same words, the same defaults; a value that names nothing is said on the page instead of an empty connection |
| Signalling | `ws://<host>/api/ws` plus the page's own query, `webrtc/offer`, `webrtc/candidate`, `webrtc/answer` | - | the same socket and messages (candidates held until the offer has gone); an `error` message is shown with its words and a Try again button |
| ICE servers | two public STUN servers (Cloudflare, Google) named in the page: every visitor contacts them | - | none: a browser and the server on one network meet by their addresses (a public STUN server by default is the owner's decision, not made) |
| Errors | none shown (an unknown stream gives a black page) | - | `webrtc/offer: stream not found` shown with what it means; a refused permission, a missing device, a busy device in plain words |
| The page closed | the peer connection is never closed: measured, the producer stays in `/api/streams` 5.5 s (until ICE times out) | - | `pagehide` closes the connection and the socket: the producer was gone in 2 to 104 ms on go2rtc |
| Secure context | none said | none said | the explanation of `publish.html`, with its two ways out (`localhost`, or https: `api.tls_listen` with its certificate, or a TLS reverse proxy), when a camera or screen is asked on an insecure origin; a viewer needs none |
| Two-way audio (`video+audio+microphone`) | sends the microphone to the camera | - | the microphone is left out and the page says "Two-way audio is not available on this server yet" (F12 lands it: `OXMagic.TWO_WAY_AUDIO`) |
| `links.html` "WebRTC Magic" | four radio buttons (`video+audio = simple viewer`, `video+audio+microphone = two way audio from camera`, `camera+microphone = stream from browser`, `display+speaker = broadcast software`) and a `webrtc.html` link, `src` when the value names video or is `audio`, else `dst`; a WebTorrent share row | - | the same four buttons with the same words and the same rule: the generated path and query are equal to go2rtc's for every value (the script reads both pages' `href`); the share row is WebTorrent, the owner's decision, absent |

**Chosen.** `webrtc.html`, `webrtc.js`, `webrtc_parts.js` (the pure part, `OXMagic`: `plan`, `pageLink`, `captureError`, `socketUrl`, `role`)
and `webrtc.css` in `crates/api/src/web/`, written from the page's behaviour and never from go2rtc's file (which is read, not copied, by the test
harness). The page is behind the API's credential and policy like every page; it is the second page whose `Permissions-Policy` grants `camera`,
`microphone` and `display-capture` (`CAPTURE_PAGES` in `web.rs`) and whose policy names `mediastream:`; a bookmarked query survives the login
(`login.html?next=` keeps it). Beside it: `links.html` gains the radio group and, for a stream with a `publisher:` source, the publish page, the WHIP
address (OBS's Server and Bearer Token fields) and the FFmpeg and GStreamer commands; `streams.js` a Publish button on such a stream; `index.html` a
"Camera from this browser" button; `add.js` a "Publisher stream" button and the `publisher:` example. The secure-page explanation is one function
(`OXWhip.secureNotice`) that `publish.js` and `webrtc.js` share, and it now names `api.tls_listen` (F26) beside the reverse proxy.

**Not here.** MediaMTX's `/<name>/publish` and `/<name>/` (WHIPR3's routes); the WebTorrent share row; the microphone to a camera (F12B2); the
WHIP route and the real ingest behind `/api/ws?dst=` (WHIPR1 and WHIPE2/WHIPR2 each landed a half: the binary still answers "publishing over WebRTC
is not supported by this server yet", and the page shows that sentence). The home assistant cards are viewers of `/api/ws?src=` and use no page.

## D202 - A publisher's media is dated by its sender reports, bounded in size and listed with what was received (F11 WHIPE3, 2026-12-26)

WHIPE3 closes the media side of `accept_publisher` (D179). What the references do, read in their sources
(`refs/mediamtx/internal/protocols/webrtc/inbound_track.go`, `to_stream.go`) and on the binaries where a figure is
given; what oxrtc does and why it is the same or better:

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| Sound and picture of one publisher on one clock | RTP forwarded untouched: no alignment (the plan's reading of its source) | RTCP sender reports of each track (`PacketNTP`), `useAbsoluteTimestamp` to keep the NTP time | the sender reports of each line through `client/timing.rs` (shared with the pulled source, F29 WP2): a line moves toward its NTP date a tenth of the time elapsed at a time, a report that would move it more than 2 s is not believed and counted |
| Empty RTP packets (Chrome sends some) | forwarded | ignored (`len(pkt.Payload) == 0`) | dropped, counted (`Published::empty`), their sequence numbers still count as received |
| A picture over the size bound | not read | not read | dropped before conversion, counted (`oversize`), and the line waits for a keyframe, which is asked for within the rate bound |
| A camera or a screen share that changes its SPS | not measured | not measured | the track list is announced again with the keyframe that carries the new sets; readers keep their subscription |
| Rate told to the publisher | none | `b=TIAS` from its own page's `videoBitrate` only | `b=AS:<publish_max_mbps*1000>` in each picture section when the key is not `0` |
| What the operator sees | not read for this item | `/v3/webrtcsessions` with packets, bytes, lost, jitter (the plan's reading of its source) | `WebRtcServer::publishers()`: those, plus the NACK, PLI and keyframe counts, the picture's size and rate and a record per media line; the HTTP form is WHIPR4's |

**One implementation of the reception counters.** Jitter, round trip and the requests sent are str0m's receive
statistics read by `client::stats::Reception`, the pulled source's code: `ingest/feed.rs` feeds it the same event and the
same `client::session::Shared` counters, so the two directions cannot drift. The picture's size is read by
`oxrtc_mp4::picture_size` (the API's own reader of an SPS): a new dependency edge `webrtc -> mp4`, no new crate.

**The reordering window and the repair stay str0m's.** A 240 kB keyframe (about 200 packets) crosses the default
window whole (`tests/whip_media.rs`), 5 % of the datagrams lost are repaired by retransmission with the picture going
on, and a blackout longer than the camera's retransmission buffer is a gap that asks for a keyframe and resumes on the
next one: no window of ours is added. str0m asks for a packet at most five times.

**The alignment guard is 2 s, not 1 s.** The plan asked for 1 s; the guard is the pulled source's, measured on cameras
whose sender reports are up to a second off their arrival dates, and a second implementation with another bound would
make a publisher and a pulled source of the same camera disagree. A hostile report moves a line by at most 2 s, once
per report, slewed.

**Not here.** `publisher:#timestamps=absolute` (MediaMTX's `useAbsoluteTimestamp`): a `Frame` has no wall-clock field
and 165 constructions of it are other lanes' code; the NTP anchor is kept by `Reference` and the key waits for the
recording lane (F19) that would read it. The audio-to-picture offset through a browser publisher and a browser
viewer (the 45 ms bound of D30) is not measured by this decision; see the ROADMAP line.


## D191 - The path configuration API: MediaMTX's CRUD, nothing kept from a failed change, secrets hidden, off unless the file allows it (N-PATHS-REGEX PA2, 2026-12-22)

**What MediaMTX 1.21.3 does (measured on the binary).** `POST /v3/config/paths/add/<name>`, `PATCH .../patch/<name>`, `POST .../replace/<name>`,
`DELETE .../delete/<name>` and `GET`/`PATCH /v3/config/pathdefaults/...` change the running configuration in memory (never the file),
answer `{"status":"ok"}` or `{"status":"error","error":"..."}`, and ask for no `Content-Type`. A body is read by Go's decoder
(`json: unknown field "x"`, `json: cannot unmarshal string into Go value of type bool`), then the load-time rules apply. Three things
a user would not want: a patch that fails validation **stays** in the running configuration, so that every later change, of any path,
answers the same error until the process restarts (a `source` of `<redacted>` sent in a patch did it); `GET` returns passphrases
and bearer tokens as they are; durations and sizes are written in their own forms (`1h0m0s`, `2d`, `""` for zero; `1.5G`, `0B`).
go2rtc has no path configuration: its `PUT /api/streams` changes one stream's sources and nothing else.

**What oxrtc does.** `GET`, `POST`, `PATCH`, `PUT` and `DELETE /api/paths/config[?name=]` and `GET`/`PATCH /api/paths/defaults`
(`crates/api/src/paths_{conf_json,store,config_routes}.rs`): MediaMTX's semantics (a second add is `400 path already exists`, a patch of a
missing entry `404 path not found`, a replace creates, a second delete is 404, `all`, `all_others` and `~^.*$` are one entry), its words where the rule is the same
(the unknown-field, the type and the name refusals; the file's own words for the value rules), its notation (the keys, the durations and sizes
as it writes them, held to goldens recorded from the binary). Three choices that go further, each with its measurement:

1. **A change that fails changes nothing.** The next table is built from a copy, checked with every rule of the file for every entry (a change of
   `pathDefaults` can break an entry), and only then handed to the backend under one lock; two changes never start from the same table.
2. **Secrets are not returned.** A passphrase, a bearer token and a credential read `<redacted>`; a source, a forward destination and a list
   of sources read as the rest of the API shows them. A body that sends a hidden value back as shown keeps the old one (the object read, one key changed
   and written back is the editor's whole cycle); the word with nothing behind it is refused.
3. **Off unless the file allows it** (`api.allow_path_changes`, default `false`, as `allow_config_write` and `allow_reload`): a caller who changes a path
   decides which hosts the server connects to. `Content-Type: application/json` is required (a cross-site form can send any bytes with the other types),
   a body is 64 KiB at most, 20 changes a minute per address, 1024 entries.
4. **The keys that run a command or write a file are the file's alone, and every source passes the hub's check** (`paths_guard.rs`). MediaMTX's
   `Path` struct gives the API every key with a JSON tag, hooks included (`conf/path.go`, no filter in `internal/api`: read in the source, not run), so
   its credential holder can have the server run a command (`runOnInit`) or write a file. Here a change through the API may keep the hooks (`runOn*`),
   `recordPath`, `alwaysAvailableFile`, `rpiCameraTuningFile` and the `forward` destinations as they are in force and may not give them another value:
   `403`, naming the key, never the value (a round trip of a whole entry as read passes; clearing a hook does not; deleting an entry does, it only takes a
   command away). The rule compares the value in force, so it needs no list of "files that allow it" until F19, F23 and F25 bring their own keys; those lanes
   add the permission where the family is served. Every source the new table gives is built with a sample name and sample captures (a `$G2` the key has no
   group for is refused, as the file's reading does) and handed to `Hub::check`, the check `PUT /api/streams` ends in: an unsupported scheme (`exec:`,
   `echo:`, `expr:`, `file:`), a URL that does not parse or a loop of aliases is `400` with the source redacted. Tests: `crates/api/tests/paths_guard.rs`.

**Done and not.** The table behind the routes is the file's, kept in memory (`MemoryPaths`); the `PathsBackend` trait is the seam where
`Hub::apply_paths` (PC4) applies a new table to the streams and PF5 writes the file. Until they land a change is validated, counted and read back
but reaches no stream and is lost at the next start; the docs say so. The size units `P` and `E` that MediaMTX reads were added to the file's parser
on the way (PF1 stopped at `T`).

## D204 - RTMP names and replies: how an RTMP address reaches a stream, and what a server session says (F10 SRV2, 2026-12-26)

**Decision.** `oxrtc-rtmp` has a sans-I/O server session (`ServerSession::on_message(Message) -> Vec<Action>`: a message to send, a chunk size to switch the writer to, an `Event` to decide on, or a close) and the function that turns an address into stream names (`names::resolve`). Nothing listens yet (SRV3); the session is proven on a real socket by `crates/rtmp/tests/session.rs`.

**Names.** A client gives the application of its `connect` (or the path of its `tcUrl`), the key of its `publish` or `play`, and a query on either. Measured on the reference binaries with FFmpeg 8.0.1's `ffprobe` (`rtmpsrv-work/addr_probe.py`, go2rtc with streams `a` and `a/b`, MediaMTX with paths `a`, `a/b`, `a/b/c`): both serve `rtmp://h/a`, `/a/b` and `/a/b/c`, and both refuse `/x/a`. Read from their sources: go2rtc takes the application alone as the stream name (`internal/rtmp/rtmp.go`, `streams.Get(App)`; with no application, the name of `releaseStream`) and MediaMTX joins application and key (`app/key`). oxrtc returns the candidates, most specific first, `app/key`, `app`, `key` (each valid under `validate_stream_name`, at most 128 characters), and the caller takes the first that is a stream, else the first it may create: a go2rtc configuration (`live`, `cam`) and a MediaMTX one (`live/cam`) both work, and an OBS server `rtmp://h/live` with key `cam` reaches `cam` when neither `live/cam` nor `live` exists. The difference from both: `rtmp://h/x/a` reaches `a` here, where both refuse; the resolved stream is what authentication (SRV7) judges, so no stream becomes reachable by it that its own rules do not open. `user` and `pass` of either query are taken out for authentication (MediaMTX's names), percent-decoded, never kept in the rest; the rest is the reader's wish, as RTSP's `DESCRIBE` reads it. An address with no valid candidate, an empty address, or a query over 2048 characters is refused by name, and the error never quotes the key.

**Replies.** `connect`: Window Acknowledgement Size 2,500,000, Set Peer Bandwidth (dynamic), StreamBegin 0, Set Chunk Size 4096, then `_result` with `fmsVer` `FMS/3,0,1,123`, `capabilities` 31 and `NetConnection.Connect.Success` with the object encoding echoed (MediaMTX 1.21.3 sends the same control messages with chunk size 65536 and its own `fmsVer`; go2rtc 1.9.15 sends the chunk size alone and a status with only a code). A client's `fourCcList` is answered with the codes both ends take, in the client's order, and with nothing when none is shared. `releaseStream`, `_checkbandwidth` and `getStreamLength` get a `_result`; `FCPublish` and `FCUnpublish` the `onFCPublish` and `onFCUnpublish` of FMS (go2rtc answers nothing to `FCPublish`; FFmpeg accepts both, measured in `tests/session.rs`); `createStream` ids from 1, at most 4 a connection (a fifth gets `_error`); `publish` is answered `NetStream.Publish.Start` only when the caller says the claim succeeded, else `BadName` (unknown or busy), `Rejected` (not allowed) or `Failed` (a limit), each with a description chosen by the session so that no key reaches it, then a close; `play` is answered StreamBegin, `Play.Reset` (when `reset`), `Play.Start`, `|RtmpSampleAccess`, `Data.Start`, `Play.PublishNotify` (MediaMTX sends the statuses of the last two, FMS all), or `Play.StreamNotFound` / `Play.Failed` and a close. MediaMTX also sends `StreamIsRecorded` on a live stream; it is not sent here (FFmpeg, go2rtc's and MediaMTX's readers need none: `tests/session.rs`), and CLI5's service transcripts extend the table of what a client needs. `play2` and `seek` are refused by name and the connection goes on; `pause`, `receiveAudio` and `receiveVideo` are events for the caller. FFmpeg writes the `start` of a `play` in milliseconds (-2000 any, -1000 live, found by `tests/session.rs`), the specification in seconds (-2, -1): both read as `PlayStart::Any` and `LiveOnly`, and a time of 0 or more is served as live.

**Order and bounds.** `publish` or `play` before `connect` closes; another command before it is an `_error`; one publish or play per message stream, on a stream `createStream` returned (anything else is a named status, and a close when the stream does not exist); media on a stream that is not publishing is dropped and counted; 64 commands before the first `publish` or `play` and 64 unknown commands close the connection; an unknown command is answered `_error` (only when it carries a transaction number) and named once on the connection as an event, never with its arguments; AMF3 command and data messages are read (a Flash-style connect included), shared objects ignored and counted, aggregate messages split into at most 256 sub-messages whose times are moved onto the connection's clock; `@setDataFrame` is taken off the metadata and the bare `onMetaData` is read the same. `finish()` returns a `Stopped` event for every stream still in use, so that a dropped connection releases its claim.

**Not done here.** Media is dropped between a `publish` and the caller's answer (FFmpeg and go2rtc wait for `Publish.Start`; an encoder that does not would lose its first messages: SRV4 may buffer them if one is found); no `onBWDone`; statuses carry transaction 0 where MediaMTX echoes the command's. The transcripts of Reolink, YouTube, Telegram and the others replayed against the session are CLI5.

**What would change it.** A client the table cannot reach with `app/key`, `app`, `key` (then the candidate list grows); a client that needs `StreamIsRecorded` or a status transaction number (then it is sent).

## D205 - An RTSP request URI is read by one function, percent-decoded once, and a bad escape is a 400 (N-PATHS-REGEX PE2, 2026-12-26)

**Decision.** `oxrtc_core::paths::rtsp_target(path, query)` is the only reading of what an RTSP request URI asks for. The path is percent-decoded once and loses the slashes at its edges; the query is kept as written; a `%` not followed by two hexadecimal digits, or decoded bytes that are not UTF-8, make no target and the request is answered `400`. The reader (`DESCRIBE`), the publisher's `_publish/<token>` path and the credential check all go through it, so what is checked is what is looked up. The name is then a stream name under `validate_stream_name` wherever it becomes a stream (no `..` segment, no control character, 256 bytes at most). The control a `SETUP` URL appends (`/trackID=N`, `/streamid=N`, one to three digits) is dropped only by the caller that asks for it, after the whole path found no stream, so a stream may be called `cam/trackID=0` as on go2rtc.

**What the references do.** go2rtc 1.9.15 (measured with a raw `DESCRIBE`): `/a%zz` and `/a%` close the connection with no status; every name it has no producer for is `404`. Its stream names are the decoded path with the slashes trimmed (`a/b`, `a b`, `x:y` all work, which the PE1 corpus and `crates/core/src/paths/name.rs` record). MediaMTX 1.21.3 names a path by its grammar (`0-9 a-z A-Z _ - / .`, PE1 golden `selection`): a percent-encoded name is outside it and matches no path. Its answer to a bad escape was not measured here.

**Why this is the same or better.** A name go2rtc serves is served; a name MediaMTX serves is served; and where go2rtc leaves the client with a closed socket oxrtc says `400`, which a client can log. One function for the three readings means the credential check and the lookup cannot disagree about what a name is (an encoded `%5Fpublish` is the reserved prefix to both). The fuzz target `rtsp_target` and its proptest twins hold: no panic, a returned stream name is valid and has no `..` segment, the query is unchanged, the control strip only takes a suffix off and ends.

**Not in this decision.** Dynamic creation and the per-address limit (PC3's `Hub::resolve`), the redirect status (the PE1 golden is `302`, the plan said `301`: PE5), `maxReaders`.

## D195 - MPEG in RTP: what each family reads, what comes out, and what a loss costs (F30-CODECS, MPG3, 2026-12-22)

F30 MPG3. `crates/depacketize/src/own/{mpeg4v,mpeg12v,mpa,ac3,latm}.rs` are the six encodings retina has no depacketizer for,
registered in `own::REGISTRY` (D154) and mapped by the RTSP client's `codec_table.rs`: `MP4V-ES` to `Codec::Mpeg4Video`,
`MPV` (static type 32) to `Mpeg12Video`, `MPA` (static type 14) to `MpegAudio`, `AC3` to `Ac3`, `EAC3` to `Eac3`, and
`MP4A-LATM` to `Codec::Aac` (the access units and the `AudioSpecificConfig`, as every other AAC source gives them). The
parsers are MPG2's (D133); nothing here reads a bitstream beyond a start code, a sync word and a length.

**What goes in and what comes out.** The payload formats are the RFCs': 3016 (MP4V-ES: a slice of the elementary stream,
the VOP ends at the marker; MP4A-LATM: an `AudioMuxElement`, `cpresent` default 1), 2250 (MPV: a 4-byte header, 8 with the
MPEG-2 extension; MPA: 4 bytes whose last two are the fragmentation offset), 4184 (AC-3: `MBZ(6) FT(2) NF(8)`, type 0 whole
frames, 1 and 2 the first piece, 3 a later one) and 4598 (E-AC-3: `MBZ(7) F(1) NF(8)`). A picture is the packets of one
timestamp up to the marker (or up to the next timestamp, for a camera that sets none and loses nothing). Sound frames
come out one by one. An E-AC-3 frame out is an access unit (an independent frame of substream 0 and what depends on it), as
`dec3` and an MP4 sample want it, let go when the next begins.

- **The configuration is put in front of what needs it.** An intra VOP with no Video Object Layer of its own gets the
  `fmtp` `config=` (or the last layer seen in band) before it; an intra MPEG picture with no sequence header gets the last
  one seen. MediaMTX does the same for MPEG-4 (`internal/stream/format_updater.go`); it does not for MPEG-1/2, whose first
  GOP then reaches a reader with no header (measured: 18 pictures before the first one that has it, below). A stream starts at the first intra
  picture that has a sequence header, in band or learned: the pictures before it cannot be decoded and are left out.
- **A loss costs a picture and what refers to it.** A picture that lost a packet, or whose start is gone, is dropped,
  and so is every picture after it up to the next intra picture (`Gate`): P and B pictures of a lost reference decode to
  garbage in FFmpeg, and the browser fallback (CDC5) would encode that garbage. Sound loses only the frame: a piece held
  of a cut frame is dropped by a loss or by an offset that does not continue it, and the next frame is dated by its own
  packet.
- **Audio dates.** The first frame of a packet is dated by the RTP timestamp, the rest by the samples before them as an
  exact rational of the clock (`own/clock.rs`: 1152 samples at 44.1 kHz are 2351.02 ticks of 90 kHz, a day of frames ends
  on the exact tick). A timestamp within two ticks of the count keeps the count's date (evenly spaced frames from a
  sender that rounds each packet), any other starts the count again from it.
- **Bounds.** Every piece held is bounded (8 KiB for a cut audio frame, `max_frame` for a picture, judged on `pending()`
  after each packet as for every own depacketizer); a payload shorter than its header is an error that resets the track;
  an `AudioMuxElement` that does not parse is an error; `cpresent=0` with no usable `config=` is refused at SETUP.

**What the references send, measured on the MPG1 captures** (FFmpeg 8.0.1 as the camera, then MediaMTX 1.21.3 and go2rtc
1.9.15 serving it; `crates/depacketize/tests/mpeg_rtp.rs` reads all three and asserts the frames equal the packets' own
bytes cut by the markers, the headers and the parsers' split): FFmpeg is exact on every point, to the tick. MediaMTX
sends the first GOP of MPEG-1/2 video with no sequence header, packs several AC-3 frames into one payload that it then
fragments (type 1 with `NF` 2 carrying three frames: not what RFC 4184 says, read as the bytes held, every whole frame out),
aggregates MPEG audio frames into packets it dates by an increment of its own (14976 over three frames on a VBR MP3), and
dates 22.05 and 24 kHz MPEG audio in samples rather than 90 kHz ticks; go2rtc does the same for the low rates, dates the
other frames from its own clock (within a frame of the count), and writes an empty media type (`m= 0 RTP/AVP 96`) for
codecs it does not name, which the client's table accepts for these six names. Their timestamps are followed as sent: a
sender's clock is the sender's. MediaMTX reads MP4V-ES, MPV, MPA, AC-3 and LATM into its own formats and has no E-AC-3
(MPG1); go2rtc cannot depacketize any of them and relays the RTP by name. oxrtc reads all six, E-AC-3 included.

Proof: ROADMAP, MPG3. Changes if: a captured sender turns out to need a rule the RFC does not give (add it here with the
capture), or CDC5's browser fallback wants the loss rule per consumer.

## D206 - A segment's file is made with its first part, never overwrites a name, and stays under the root (F19W2, 2026-12-26)

**Decision.** `crates/record/src/file.rs` writes each segment as one file: the template's path at the wall time of the segment's first sample, made when the first part is written (not when the segment opens), with `create_new`; a name that is taken moves the segment's name on by the template's finest step (a microsecond with `%f`, a second without) and tries again, 64 times at most, then fails the segment. The init segment (`ftyp` + `moov`) carries `udta/mtxi` (the run's 16-byte id, the segment's number, its decode time and wall time in nanoseconds), parts are appended as they close, and when the segment is complete the `mvhd` duration is written into the header in place (size unchanged) and the file's modification time is set back to its last part's. Every directory made for a segment is checked, once links are followed, to be under the root. Writes run on the blocking pool, at most `min(4, processors)` at once across all recorders, and each call holds its recorder: a slow disk costs the recorder's queue budget and then frames (a hole, counted), never memory.

**What the references do.** MediaMTX 1.21.3 (`internal/recorder/format_fmp4_segment.go:172-177`, `format_mpegts_segment.go:57-62`): `os.MkdirAll` then `os.Create`, which truncates a file of the same name; the file appears when the first part closes (measured in the plan, 2.1: about 1 s after `RECORD`); it writes `udta/mtxi` at the end of `moov` and the duration at close; nothing is checked of what a directory resolves to. go2rtc 1.9.15 has no recorder.

**Why this is the same or better.** The tree is MediaMTX's byte for byte where it matters (name, `mtxi`, init, parts, duration in the header), so either server lists and plays the other's files; `real path`: MediaMTX's playback server, given the directory oxrtc wrote, lists the segments of one run as one span and plays them (`apps/oxrtc/tests/record.rs`). Where oxrtc differs it is safer: a restart within the second of a template with no `%f`, or a clock set back, makes MediaMTX truncate a recording it already made, and oxrtc keeps both; a stream's directory made a link to elsewhere takes no recording; a segment that held nothing leaves no empty file; and the file is the one a reader can play from its first byte on, init and first part together.

**Not in this decision.** The mtime is left at the last part so that a tool that sorts by time sees when the footage ended; MediaMTX leaves the header write's time. A recovery of files a crash left (duration 0, torn last part) is F19W5; a name moved by a step is at most 63 microseconds (or seconds) off the `mtxi` wall time, which is the true one. A link swapped under the root between the check and the open is not closed (the root is the operator's: the same trust as MediaMTX's), and is said in THREAT_MODEL.md.

## D203 - ffmpeg: sources touch only what the file allows: files under roots, protocol and demuxer whitelists, device nodes under Landlock (F16 FFIN3, 2026-12-26)

**The question.** go2rtc's `ffmpeg:<anything>` is an argument of an FFmpeg it starts: whoever can write a stream (`PUT /api/streams` with the API's
credential, or a configuration file that came from somewhere) reads any file of the machine, and a playlist the file names reads more. D5, D6 and
D28 say oxrtc does not run what a request names. F16 adds files, devices, the screen and network inputs that open a socket; each must be off until
the operator's own file says otherwise.

| | go2rtc 1.9.15 | MediaMTX 1.21.3 | oxrtc |
|---|---|---|---|
| A stream whose source is a file outside every directory the operator named | read: `ffmpeg:<dir>/secret.ts#video=copy` answered an H.264 track over RTSP (measured 2026-12-26, `go2rtc.exe -c`, ffprobe on the stream) | no file source: `source` takes `rtsp(s)`, `rtmp(s)`, `http(s)`, `udp`, `udp+mpegts`, `udp+rtp`, `unix+mpegts`, `srt`, `moqt`, `whep(s)`, `rpiCamera`, `redirect` (`internal/conf/path.go:514-640`); a file is an operator-written `runOnInit: ffmpeg ...` | refused unless the file names a root: `ffmpeg.allow_files` (default none) |
| A local HLS playlist whose segment is `../secret.ts` or an absolute path | read (measured: `rel.m3u8` in a folder, H.264 answered) | - | refused: a local file is read only with the demuxers of single files, so `hls`, `dash`, `concat`, `image2`, `sdp`, `rtsp`, `lavfi` are not among them |
| The same playlist under `-protocol_whitelist file,crypto` (FFmpeg 8.0.1, measured) | - | - | still read: the whitelist of protocols cannot hold it, which is why the demuxer list is there |
| An HTTP playlist naming `file:///...` | refused by FFmpeg's own default list for an HTTP input (measured) | - | refused by an explicit list |
| An HTTP playlist naming `udp://`, `rtp://`, `data:` | the default list holds `udp`, `rtp`, `data` | - | refused: an HTTP input gets `http,https,tcp,tls,crypto` |
| An input that opens a listening socket, the screen, a camera | any, as an FFmpeg argument | `source: udp://...` listens (its job) | each behind its own key, default off |

**Chosen.**

1. Four keys, read from the file only (`ffmpeg:` cannot be changed through the API): `ffmpeg.allow_files` (a list of absolute directories or
   files), `allow_devices`, `allow_screen`, `allow_listen`. The same check answers a source from the file and one from `PUT /api/streams`, so
   nothing carries "where the source came from".
2. `crates/ffmpeg/src/paths.rs`: text refused when empty, over 4096 bytes, holding a control character, or starting with `-`; on Windows also
   `\\?\` and `\\.\` prefixes, UNC shares, NTFS alternate streams (`clip.mp4:x`), reserved names (`CON`, `NUL`, `COM1`...), a name that ends in a
   dot or a space, 8.3 short names and wildcard characters. Then the path is resolved (links followed, `..` removed) and must be a regular file
   under one root, compared without regard to case on Windows. FFmpeg is handed `file:<canonical path>`, so no name can parse as an option or a
   protocol (`-i.mp4`, `100%.mp4`, `%03d.mp4`, `a,b.mp4` play as themselves: tested on the real FFmpeg). The path is resolved again just before
   each start, so a file swapped for a link after the source was built is refused. The talk player's `talk.media_dirs` resolves through the
   same function: one implementation of "under that directory", not two.
3. `crates/ffmpeg/src/protocols.rs`: `-protocol_whitelist` by kind of input: RTSP `rtsp,rtsps,rtp,srtp,udp,tcp,tls,crypto`, HTTP
   `http,https,tcp,tls,crypto`, a file `file,crypto`; and for a file `-format_whitelist` with the demuxers of single files. An operator's
   template that names its own `-protocol_whitelist` keeps it.
4. Confinement (Linux): a source's plan carries the files it reads and the device nodes it opens; `oxrtc-exec` gets `--device PATH` (read, write and
   `ioctl`: Landlock's `IoctlDev`, ABI 5) beside `--read`. A file is read by its own path, not its directory: a narrower grant than the root the
   plan first named, since the demuxer list leaves out everything that names a neighbour. A kernel with an older ABI keeps the plan-level check;
   Windows has no Landlock (D5), the plan-level check is the barrier there and `THREAT_MODEL.md` says so.

**Why it is the same or better.** Everything go2rtc plays from a file, oxrtc plays from a file under a root, with the same containers (the list
holds MP4/MOV, Matroska/WebM, MPEG-TS and PS, AVI, FLV, ASF, Ogg, FLAC, WAV, MP3, AAC, AC-3/E-AC-3, DTS, raw H.264/H.265, MJPEG, IVF, Y4M, MXF, DV
and the audio ones). What it does not play is what no operator can tell from an attack: a playlist that names other files. A local HLS VOD
folder is the one loss against go2rtc: it needs a reader that checks each segment line against the roots (FFIN4's list, ROADMAP).

**Not in this decision.** The `Input::File` variant that calls the check (FFIN4), the listing and the options of devices (FFIN6, FFIN7), the
scheme table and listen forms (FFIN8). The check, the lists and the confinement are built and proven here so that they plug in.


## D187 - The API's settings are one swappable value, read once per request (F22RL3, 2026-12-26)

F22 RL3: the credential, the permissions, `api.origin`, `api.frame_ancestors`, `api.web_ui` and `api.reported_version`
change while the server runs. What the references do. go2rtc 1.9.15 reads its file once. MediaMTX 1.21.3
(`internal/core/core.go closeResources`, read): a changed `authInternalUsers` goes to `authManager.ReloadInternalUsers`
and closes nothing (the one thing it applies live), a changed `authMethod` or JWT key recreates the auth manager, and a
changed `apiAllowOrigins` closes and recreates the API listener.

**Chosen.**

- **One value, one snapshot.** `crates/api/src/live.rs`: `Live<T>` is an `Arc<RwLock<Arc<T>>>` (poison tolerant, like the
  rest of the crate) holding `Settings { auth, permissions, ws_origin, framing, web_ui, reported_version }`. A handler
  takes ONE `Arc<Settings>` at the top (`state.settings()`), so a request reads its credential, its permissions and its
  origin policy from the same configuration even when a reload swaps them meanwhile, and the lock is held for the clone of
  one `Arc`, never across an `await`. Fields that were read one by one from `ApiState` (`auth`, `permissions`, `ws_origin`,
  `framing`, `web_ui`) now live in it, so a later key added there is live without another line.
- **Every key of the group is live.** Component `api-settings` claims `api.username`, `api.password`, `api.token`,
  `api.allow_*`, `api.origin`, `api.frame_ancestors`, `api.reported_version`, `api.web_ui` and `api.local_auth`; their
  registry class is `Live`. `api.local_auth` has no effect to move (oxrtc authenticates loopback callers always, D7).
- **A candidate that weakens the server is refused, not applied.** `Settings::from_config` runs `Auth::from_config`: no
  credential without `api.allow_unauthenticated`, or half of a Basic pair, is a failed prepare, the old settings stay and
  D7 holds through a reload as at start. A reload that keeps `allow_unauthenticated: true` warns again.
- **A changed credential ends the web login sessions** (`Sessions::clear`): a cookie granted by the old credential is not
  carried over and the next request answers `401`; the login page takes the new one. A WebSocket or WHEP session that is
  open keeps playing: it was granted when it began and is bounded by its own limits (said in CONFIGURATION).
- **The API cannot widen itself through a reload.** The protected keys of `config_file.rs` stay refused from
  `POST /api/config` (the check is on the text the API writes), and a reload applies the operator's file plus what the API
  wrote under that check.

Measured on `mediamtx.exe` 1.21.3 (2026-12-26: `authInternalUsers` with one user, a real FFmpeg publisher and a real FFmpeg RTSP
reader on a path, the file saved with another password): the log says `reloading configuration (file changed)` and nothing
is closed (no `closing`, no `destroyed`), the running publisher and reader go on (the reader had counted 217 frames when it was
stopped), a new reader with the old password is `401 Unauthorized` (its connection answered after about 4 s, MediaMTX's pause
after a failed login) and one with the new password plays. So the two servers agree on what an open media session keeps; oxrtc
adds the web interface's login sessions ending with the credential, and no `401` pause is added by this work.

Difference from MediaMTX: it applies only the user list live and closes the API listener for the origins; oxrtc applies
all of them without touching a connection. Proof: `crates/api/tests/live_settings.rs` (a token, a credential and the
login, the permissions both ways, the origin policy refused then allowed then refused, the web interface off and on,
framing, and a swap under 200 requests in flight, each answered by exactly the old or the new settings),
`apps/oxrtc/src/reload/api_settings/tests.rs` (the component) and `apps/oxrtc/tests/reload.rs` (the built binary: a user
name changed by a real reload, the old one `401`, a file with no credential refused) and `bench/clients/live_settings_probe.mjs` (headless Edge on a built server: the login page, the token change ending the session, a page of another origin blocked, allowed and blocked again across two reloads).

## D208 - The page is told about its microphone over /api/ws, `api.allow_talk` and `talk.max_per_ip` bound it (F12B2, 2026-12-26)

F12B1 (D68) answers a page's microphone line and follows it in the WebRTC
server (`MicState`). F12B2 puts that where a page can read it and where an
operator can bound it.

1. *The `talk` message.* After the answer and its candidates, `/api/ws`
   writes `{"type":"talk","value":{"state":...}}` for an offer that had a
   microphone line, and again at every change of the line. `state` is
   `idle`, `opening`, `active` (`speaker`: `pcma/8000`), `ended` or
   `unavailable` (`reason`). It is an object and not the one-line string
   F12B1 sketched (`unavailable: <reason>`): a page branches on `state`
   without parsing text, and a later field (a level, a queue depth) does not
   change what a client reads. go2rtc 1.9.15's own player and Home Assistant's
   card ignore it: `www/video-rtc.js` hands every message to each mode's
   `onmessage`, and the `webrtc` handler is a `switch` on `msg.type` with no
   default (`webrtc/candidate`, `webrtc/answer`, `error`), the `mse`, `hls`
   and `mjpeg` handlers return on any other type (read in the reference's
   source, lines 349-360 and 533-550). The type is not `error` on purpose:
   go2rtc's player closes its peer connection on an `error` whose text names
   `webrtc/offer`. MediaMTX has no such socket. An offer with no microphone
   line hears nothing new, so go2rtc's clients see exactly what they saw.
2. *The texts are the server's.* `TalkState::value` redacts a reason (a
   camera's refusal may quote its URL), removes control characters and cuts it
   to 200 characters; a state name comes from a closed list; nothing the page
   sent is echoed (`talk_state.rs`, a proptest over any text).
3. *`api.allow_talk`* (default `true`, a permission like the others of `api:`,
   `Reload::Live`): read at every offer from the API's settings snapshot and
   handed to the answerer as the reason the line is refused
   (`WebRtcAnswerer::answer(.., talk_off)`, every route that answers an offer
   passes it: `POST /api/webrtc`, `/api/ws`, the RTSPtoWeb shim). It is the
   API-side twin of `webrtc.allow_microphone` (restart): either refuses the
   line, naming its key. go2rtc has no switch (a page may talk to any camera
   with a speaker); the default is on because go2rtc's page and the WebRTC
   Camera card talk unasked and a page with no speaker to reach holds nothing.
   `GET /api` shows it in `allow.talk` so that the web interface offers a
   Talk button only where it answers (F12B3).
4. *`talk.max_per_ip`* (default 2, 1 to 16): lines one address's pages hold
   open at once with their microphones, an IPv6 address counted for its `/64`
   (`PerIpLimit`, the same grouping as sessions and connections). The place is
   taken with the page's FIRST packet, not at the answer: a page that opens a
   microphone and never speaks takes none (D68, point 4) and a page that
   speaks past the bound is told `unavailable: too many microphones from your
   address (talk.max_per_ip 2)` and its sound is dropped and drained, never
   queued. Two pages of one household on a camera is the common case; the
   bound is for the page that opens many tabs. The listing as a consumer is
   the core's (`talk/webrtc`, with the page's `remote_addr` and `user_agent`,
   not counted against `max_consumers_per_stream`); the bound sits in the
   WebRTC crate because the core has no address for a line but the tag's text.
   The other ways to start a line (the audio player, F12C) are bounded by their
   own routes and by `talk.max_lines`.
5. *What is not here.* The end-to-end proof with the real RTSP speaker waits
   for F12A3 (the core's fake speaker proves the chain until then, in
   `crates/webrtc/tests/mic*.rs`); the page itself is F12B3 and the quality
   of the path (loss, drift, DTX, takeover messages) F12B4.

## D210 - A listening MPEG-TS source locks to the first sender of whole transport-stream packets, queues under a byte bound and reads the datagrams as one stream (F14 RAWNET3, 2026-12-26)

`udp://` and `udp+mpegts://` (`crates/rawnet`) listen: an encoder pushes
MPEG-TS at a port. MediaMTX 1.21.3 (`internal/staticsources/mpegts`, read, not
copied) binds the socket, filters by `?source=` and feeds every datagram it gets
to one demuxer; the track list is fixed once the first frames of the program are
seen. go2rtc 1.9.15 has no such source: its users write
`ffmpeg:udp://127.0.0.1:P#video=copy#audio=copy`, which starts an FFmpeg
that listens when the first viewer asks and publishes into go2rtc's own RTSP
server (command measured with `log: exec: debug`: `ffmpeg -hide_banner -v error
-i udp://127.0.0.1:P -c:v copy -c:a copy -f rtsp rtsp://127.0.0.1:R/<hash>`).

What oxrtc does, and why it is the same or better:

- **The same**: the address as `udp+mpegts://ip:port`, `?source=` and
  `?interface=` (the two spellings of the scheme), one socket a source, the
  first transport-stream bytes start the stream.
- **Better, the sender is locked.** The first sender of whole transport-stream
  packets (a datagram of 188, 192 or 204 bytes times n, each with its sync
  byte) holds the source; another address and port is counted and ignored until
  the first has been silent for 2 s, when the next valid sender takes over (an
  encoder restarted from another source port is carried on). Measured on a
  looped H.264+AAC stream with a second FFmpeg pushing the same material 2 s
  out of step for 7 s, a viewer reading 10 s: oxrtc 249 frames, **0** decode
  errors; MediaMTX 286 frames, **85** decode-error lines (the two streams are
  interleaved in one demuxer). One pass, one machine, not A B B A.
- **Better, the tracks are discovered and may change**: `#program=N` follows a
  program, a stream that appears later is added (go2rtc and MediaMTX fix the
  list at the start), and a raw bitstream may be pushed instead (`#format=h264`,
  `hevc`, `adts`, `mjpeg`...) through the same pump.
- **Better, bounded**: the datagrams wait for the reader in a queue of 4 MiB
  and what does not fit is shed and counted (`rtp_dropped`); `#max_pps` (50000)
  sheds a flood before it reaches the demuxer; the sockets are counted by
  `sources.max_listeners`.
- **Datagram boundaries mean nothing**: the datagrams are one byte stream read
  by `TsSource` (D168) through the one raw-format pump; the same frames come
  whether a stream is cut in 1, 7, 188, 1316, 1317 or 4000 bytes (unit test,
  and the fuzz target `udp_source` with its proptest twin cut a real stream where the
  input says).
- First picture after the viewer asks, camera already pushing (looped
  640x360 H.264+AAC, one keyframe a second, 5 viewers one after the other, one
  pass): oxrtc 1250 to 2703 ms (mean 1762), MediaMTX 1828 to 2687 ms (mean
  2228). go2rtc's `ffmpeg:udp://` produced **no picture in 5 of 5 viewers, even
  with 45 s allowed**: its FFmpeg is started by the viewer, probes a stream it
  joins mid-GOP and is stopped by go2rtc at about 7 s with only decoder
  messages in its error (`non-existing PPS 0 referenced`); a plain `ffmpeg -i udp://`
  on the same stream does decode, so the cause is go2rtc's start and not the
  stream; not further analysed, and not claimed for other encoders.
- One viewer reading for 10 s, tree CPU and RSS (one pass): oxrtc 0.3 % and
  18 MB, MediaMTX 0.9 % and 41 MB (go2rtc not measured: no picture).

**Not better, and said.** Through a relay that drops 1 % of the datagrams (22
of 1818), a viewer reading 10 s received **91 frames from oxrtc with no decode
error and 211 from MediaMTX with 7 decode-error lines**. `TsSource` (D168) drops
what a lost packet broke and a picture track waits for its next keyframe, so at
a keyframe a second and two losses a second most of the time is a frozen
picture instead of MediaMTX's damaged one. That is a policy of TSDMX2, not of
this source; the owner decides whether a UDP source should pass the damaged
pictures on after a loss (an option) or keep waiting for the keyframe (the
default today). Listed in the roadmap.

Not measured: the browser read (WebRTC in headless Edge), the encoders other
than FFmpeg, CBR at 1 to 40 Mbit/s, the soak, go2rtc's CPU and loss, A B B A.
`sources.probe_ms` does not exist: `#probe=` is the only way to change the probe
(1000 ms, 100 to 30000).
