# Profiling oxrtc

Where the CPU and the memory of a running oxrtc go, with what ships in the
binary and with the tools of each system. Four things answer, each for a
different question; none of them is on by default.

| Question | Answer | On |
|---|---|---|
| Which part of the server spends the CPU? | the **span profile**: busy time per `prof_span!` site (`hub_publish`, `hub_fan_out`, `queue_push`, `api_request:<route>`...) | every platform, every build, `profiling.enabled` |
| Which function, including code with no span, spends it? | the **native sampler**: a signal-based sampler of every thread's stack | Linux and macOS, a build with `--features profiling-sampler`, `profiling.sampler: native` |
| Which budget holds the memory? | the **heap profile**: `inuse_space` by owner (the output memory budget, each stream's group of pictures, the readers' queues, the log ring, the stills cache) and the process's resident memory | every platform, `profiling.enabled` |
| Which function does the machine run, seen by the operating system? | the system's own profiler on a `profiling` build: `perf`, ETW (WPA), Instruments | outside oxrtc, see below |

## Turning it on

```yaml
profiling:
  enabled: true
  listen: "127.0.0.1:9999"   # its own listener, MediaMTX's pprofAddress
  token: ${PROFILER_TOKEN}   # a credential of its own; there is no default that opens it
  # sampler: native          # needs the build below; spans is the default
  # hz: 99                   # the native sampler's rate, 1 to 1,000
```

The keys are in [CONFIGURATION.md](CONFIGURATION.md) (`profiling:`), the routes
in [API.md](API.md) ("The profiler"), and why the section is off and has a
credential of its own in D152.

```
go tool pprof -top  -seconds 30 http://127.0.0.1:9999/debug/pprof/profile
go tool pprof -http=: http://127.0.0.1:9999/debug/pprof/heap
curl -H "Authorization: Bearer $PROFILER_TOKEN" \
     "http://127.0.0.1:9999/api/v1/profile?seconds=30&format=folded" > stacks.folded   # flamegraph.pl, speedscope
curl -H "Authorization: Bearer $PROFILER_TOKEN" \
     "http://127.0.0.1:9999/api/v1/profile?seconds=10&format=top"                       # a table, no other tool
```

One capture runs at a time (a second asks `429` and `Retry-After`) and none
lasts longer than `profiling.max_seconds`.

## The span profile

The default. Time is counted where the source says so: a span opens at a
`prof_span!` site and its busy time (the time its task was running, not
waiting) is added to the site's path (`hub_publish;hub_fan_out;queue_push`).
Nothing records until a capture starts, and with no capture a site costs
`tracing`'s cached "never" (4 to 9 ns, measured by `crates/diag/tests/cost.rs`).

Read it as a map of the server's own work: the `self` column (own time, children
excluded) says which site is heavy; the `count` says how often it runs, so a
heavy site with a small count is a slow operation and one with a huge count is
a hot loop. It cannot see code that has no site, and a future that lives for
hours (a source driver's whole run) cannot carry a span: the unit there is the
frame it publishes.

## The native sampler (Linux and macOS)

`profiling.sampler: native` answers `profile` with a sampler of every thread's
call stack instead, at `profiling.hz` samples per second of CPU time (99 by
default: not a multiple of 100, so it does not beat against a 10 ms timer).
Code with no span shows up, and so does the runtime, the allocator and a
library.

* **The build.** `cargo build --release --features profiling-sampler -p oxrtc`
  (or `--profile profiling`, below). It adds the [`pprof`](https://crates.io/crates/pprof)
  crate (Apache-2.0 OR MIT; with its own `backtrace`, `nix` and `symbolic-demangle`
  among about 26 crates, all permissive: `cargo deny check` passes on the three
  platforms' targets). A default or release build has none of it: the test
  `apps/oxrtc/tests/sampler_binary.rs` looks for the backend's strings in the
  built file and fails if they are there without the feature, or missing with it.
* **Asked of a build that cannot do it**, the start is refused with the reason
  (`oxrtc --check` says it too): "this build has no native sampler: build with
  `--features profiling-sampler`, or use `profiling.sampler: spans`", or on
  Windows "the native sampler does not exist on Windows". It never starts a
  profiler that answers `501` to every request.
* **What it costs.** A signal every `1/hz` second of CPU on whichever thread is
  running, which reads its stack and puts it in a fixed buffer; the names of the
  functions are looked up after sampling stopped, on a thread of its own, so that
  the lookup is not counted. A capture is bounded: 16,384 distinct paths, 128
  frames a stack (a deeper one loses its callers, never the running function, and
  says so with a `<truncated callers>` frame), and function names kept once, at most 32,768 of 200 bytes.
* **Why it is a feature.** A sampler reads another thread's stack from a signal
  handler, which is `unsafe`; the workspace forbids it (`unsafe_code = forbid`),
  so the `unsafe` lives in the dependency, behind a trait in `crates/diag`
  that nothing else knows, and a build that does not ask for it does not carry it.
  A signal handler is a risk in a media server, so it is a capture you ask for
  (60 seconds at most, one at a time, behind the profiler's own credential), not
  something always running.
* **Symbols.** The sampler names a function from the binary's symbol table. A
  release build strips debug information (`strip = "debuginfo"`) and keeps the
  names, which is enough to name a function; for lines, build with the
  `profiling` profile. A function the compiler inlined is counted under the one
  it was compiled into, in every build: the `pprof` crate counts the samples of a
  compiled function together and keeps one address of them, so it cannot say how
  they fall between the functions inlined there. `perf` can (below).

## The `profiling` build profile

```
cargo build --profile profiling --features profiling-sampler -p oxrtc
```

`[profile.profiling]` inherits `release` (same `lto`, same optimisations, so
what it measures is what ships) with `debug = 1` (line tables) and
`strip = "none"` (every symbol). Use it for the system profilers below and
when you want lines from the native sampler. The CI builds it on Linux with
the sampler and keeps the binary as an artifact of the `profiling-sampler` job.

## The task census and `GET /api/stack` (F21D4, D221)

`oxrtc_core::tasks::spawn_named(kind, label, future)` is `tokio::spawn` with the task in a bounded census (4,096 listed;
past it a task is counted, not listed); `tasks::track(kind, label, future)` wraps a future that a `TaskTracker` or a
`JoinSet` starts. `GET /api/stack` lists them (by kind, the oldest forty with their age), beside the threads, the
runtime's numbers, every source's state and last-frame age, the FFmpeg processes and the panic counter, and ends
`Total: N tasks, M threads`. The same numbers are `oxrtc_tasks{kind}` and `oxrtc_panics_total` on the metrics page.

A label is a kind, a stream name and an index, never an address; it is redacted and cut at 80 characters anyway.

**Named today:** `source` (a source's run, per stream), `listener` (the API's and the RTSP server's), `session` (an RTSP
connection, a WebRTC session), `worker` (the output-memory refresh), and every FFmpeg process by role in the
`ffmpeg processes` section (`oxrtc_core::children`). **Not yet** (a lane that next touches one of these spawns converts it,
one line): the HLS session tasks (`crates/api/src/hls/open.rs`), the recording manager (`crates/record/src/manager.rs`), the
hooks engine, the ONVIF and WS-Discovery services (`crates/wsd`, `crates/onvif-client`), the push supervisor
(`crates/core/src/push_registry.rs`), the WebRTC server's loops (`crates/webrtc/src/server.rs`), the TURN servers, the
RTSP outbox writers and the Home Assistant clients.

`GET /api/v1/diagnostics` is the same text as one file of a zip a person sends with a bug report (see SECURITY.md).

## The heap profile

Not an allocator's profile: every bound the server keeps has an owner, and the
profile says who holds how much (`api.output_memory > hls > stream cam1 >
session abcd`), with the process's resident memory beside it and what no account
claims shown as `process;unattributed`, so that the total is `top`'s number. A
Go heap profile says which allocation site holds the memory; an oxrtc operator
tunes budgets (`api.output_memory`, `api.gop_cache_mib`, a reader's `queue=`),
so this says which budget holds it.

## Reading them together

1. `heap` first when the question is memory: the biggest owner is the knob to
   turn; a large `unattributed` is memory no budget claims (a library's, or a
   leak: it grows while the owners do not).
2. `profile` with the **span** sampler to see which part of the server is busy:
   a camera's `hub_publish` heavy and its `hub_fan_out` light is the source side;
   `queue_push` heavy with a big `count` is many readers; `api_request:<route>`
   heavy is a client polling.
3. `profile` with the **native** sampler when a span is heavy and does not say
   why, or the spans add up to much less than the process's CPU: the difference
   is code with no site (a codec, the runtime, the kernel's networking).
4. A time `thread:tokio-rt-worker;...` that is mostly `park` or
   `epoll_wait` is a runtime with nothing to do: the CPU is elsewhere.

## On Windows

Windows has no safe sampler (a sampling profiler needs signals or thread
suspension), so `profiling.sampler: native` is refused there and the span profile
and the heap profile are what oxrtc itself gives. For a function-level profile
use Event Tracing for Windows with the `profiling` build above (symbols are
the `.pdb` beside the `.exe`). The Windows Performance Toolkit is in the
Windows SDK (`wpr` is in every Windows 10 and 11):

```
:: an elevated prompt
wpr -start CPU -filemode
:: ... reproduce the load for 30 seconds ...
wpr -stop oxrtc-cpu.etl
:: open oxrtc-cpu.etl in Windows Performance Analyzer (wpa): CPU Usage (Sampled),
:: group by Process > Stack, with the symbol path set to the folder of the .pdb
```

or with `xperf`:

```
xperf -on PROC_THREAD+LOADER+PROFILE -stackwalk Profile -f kernel.etl
xperf -d oxrtc-cpu.etl
```

## On Linux and macOS, with the system's tools

```
# Linux: perf, on the profiling build (-g needs frame pointers or --call-graph dwarf)
perf record -F 99 --call-graph dwarf -p $(pidof oxrtc) -- sleep 30
perf report --no-children            # or: perf script | stackcollapse-perf.pl | flamegraph.pl

# macOS
sample $(pgrep oxrtc) 30 -file oxrtc-sample.txt   # or Instruments > Time Profiler on the process
```
