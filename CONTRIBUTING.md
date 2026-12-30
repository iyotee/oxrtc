# Contributing to oxrtc

Reports and pull requests are welcome. A camera that does not work is as useful
a contribution as code: the issue templates ask for what is needed to
reproduce it.

**A vulnerability is not reported in a public issue**: see
[docs/SECURITY.md](docs/SECURITY.md#reporting-a-vulnerability).

## Before writing code

Read [ARCHITECTURE.md](docs/ARCHITECTURE.md),
[COMPATIBILITY.md](docs/COMPATIBILITY.md) and
[DECISIONS.md](docs/DECISIONS.md). They are the contract: a change that goes
against one of them changes the document too, and says why. For anything large,
open an issue first. [ROADMAP.md](docs/ROADMAP.md) says what is planned.

## Building and testing

The toolchain is the one `rust-toolchain.toml` pins; `rustup` installs it on
the first `cargo` command. A C compiler and CMake are needed besides Rust.

```sh
cargo build --release            # target/release/oxrtc
cargo test --workspace
```

Some tests run other programs. Each is named by a variable:

| Program | Variable | Without it |
|---|---|---|
| FFmpeg, ffprobe | `OXRTC_FFMPEG`, `OXRTC_FFPROBE` | Chocolatey's folder on Windows; on Linux set the two variables |
| go2rtc 1.9.15 | `OXRTC_GO2RTC` | the `go2rtc` on `PATH` |

A test whose program is missing prints a `SKIP` line and passes. CI sets
`OXRTC_NO_SKIP=1`, which turns every such skip into a failure; set it too to be
sure that nothing was left out. A new test that may skip does so through its
harness's `skip` function, never with its own message
(`scripts/tests/test_workflows.py` checks this).

## Rules

- **English** for code, comments, documents and commit messages.
- **`crates/core` has no network I/O and no protocol knowledge.** Protocol
  crates depend on it, never on each other; the binary wires them together. The
  exceptions are the helper crates both sides use, such as `crates/net`,
  `crates/depacketize` and `crates/codec` (pure bitstream parsers over bytes).
- **No panic on input.** The workspace denies `unwrap`, `expect`, `panic`,
  indexing and slicing outside tests: use `get()`, `split_at_checked`,
  `split_first_chunk` and `?`.
- **Everything is bounded.** Every queue, buffer, map and connection count has a
  limit, and a test that reaches it.
- **Never log a source as written.** A camera's URL holds its password:
  `SourceSpec` displays redacted, and `expose()` is only for handing it to a
  driver.
- **No shell, no `exec:`.** FFmpeg runs from an argument vector.
- **Search before writing a helper**, in `core` and in the dependencies:
  retina already has depacketizers, str0m already has packetizers.
- **Every behaviour has a test.** A test that listens binds `127.0.0.1:0`.
- **A new parser of network input** gets a harness in its crate's `fuzzing`
  module, a target in `fuzz/` ([fuzz/README.md](fuzz/README.md)) and a property
  test over the same harness.
- **Files stay under about 400 lines**, split by responsibility.
- **The documents follow the code in the same change**:
  [CONFIGURATION.md](docs/CONFIGURATION.md) for a key,
  [API.md](docs/API.md) and `crates/api/src/openapi.yaml` for a route,
  [SOURCES.md](docs/SOURCES.md) or [OUTPUTS.md](docs/OUTPUTS.md) for a scheme
  or a format, [THREAT_MODEL.md](docs/THREAT_MODEL.md) for anything that reads
  the network or holds a credential.
- A claim of speed or of parity with go2rtc or MediaMTX comes with a
  measurement ([BENCHMARKS.md](docs/BENCHMARKS.md),
  [bench/README.md](bench/README.md)).

## Before opening a pull request

```sh
python3 scripts/fmt.py --check   # every crate and fuzz/; cargo fmt --all fails on Windows (os error 206)
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
python3 -m unittest discover -s scripts/tests
```

A dependency added or upgraded also passes `cargo deny check` (`deny.toml` is
the policy). A patched dependency lives in `third_party/` and its change is
described in [third_party/README.md](third_party/README.md).

CI runs these on Linux (x86-64 and arm64) and on Windows, with three FFmpeg
releases.

## Commits

One change per commit, with a message that says what changed and why, and how
it was verified. Commit messages carry no attribution trailers
(`Co-Authored-By` and the like). [CHANGELOG.md](CHANGELOG.md) is written when a
release is published, not by each change.

## Licence

oxrtc is dual-licensed under [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE). Unless you state otherwise, a contribution you
submit for inclusion, as defined in the Apache-2.0 licence, is dual-licensed
the same way, without any additional terms.
