//! The native sampler's profile read by `go tool pprof` (F21D3): a capture of a
//! busy function that has no span, encoded as pprof's `profile.proto`, then
//! `go tool pprof -top` naming the function. `#[ignore]`d like
//! `pprof_readers.rs` (not every machine has Go) and run by the Linux job of
//! the CI with `OXRTC_REQUIRE_PPROF_TOOLS=1`; by hand, on Linux or macOS:
//! `cargo test -p oxrtc-diag --features sampler --test pprof_native -- --ignored`.
#![cfg(all(unix, feature = "sampler"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::hint::black_box;
use std::process::Command;
use std::time::{Duration, Instant};

/// A plain function with no span in it: only a sampler can see it.
#[inline(never)]
fn busy_loop_with_no_span(until: Instant) -> u64 {
    let mut acc = 0_u64;
    while Instant::now() < until {
        for i in 0..10_000_u64 {
            acc = black_box(acc.wrapping_add(i.wrapping_mul(2_654_435_761)));
        }
    }
    acc
}

#[test]
#[ignore = "needs `go`: run by the Linux job of the CI and by hand, see the module documentation"]
fn go_tool_pprof_names_a_function_that_has_no_span() {
    let capture = oxrtc_diag::start_native(499).expect("the native sampler starts");
    let workers: Vec<_> = (0..2)
        .map(|i| {
            std::thread::Builder::new()
                .name(format!("native-busy-{i}"))
                .spawn(|| busy_loop_with_no_span(Instant::now() + Duration::from_millis(1500)))
                .unwrap()
        })
        .collect();
    for worker in workers {
        black_box(worker.join().unwrap());
    }
    let (table, elapsed) = capture.stop().expect("the capture ends");
    let nanos = i64::try_from(elapsed.as_nanos()).unwrap();
    let bytes = oxrtc_diag::pprof::encode(&table, 1_700_000_000_000_000_000, nanos);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("native.pb");
    // The profile kept for a machine whose `go` is somewhere else (WSL with the
    // Go of Windows): `OXRTC_NATIVE_PROFILE_OUT=<file>`.
    if let Some(out) = std::env::var_os("OXRTC_NATIVE_PROFILE_OUT") {
        std::fs::write(out, &bytes).unwrap();
    }
    std::fs::write(&path, bytes).unwrap();

    let top = Command::new("go").args(["tool", "pprof", "-top", "-nodecount=30"]).arg(&path).output();
    let top = match top {
        Ok(top) => top,
        Err(error) => {
            assert!(
                std::env::var_os("OXRTC_REQUIRE_PPROF_TOOLS").is_none(),
                "go tool pprof is required and is not runnable: {error}"
            );
            eprintln!("not run: go is not runnable here ({error})");
            return;
        }
    };
    let text = String::from_utf8_lossy(&top.stdout).into_owned();
    assert!(top.status.success(), "go tool pprof -top failed: {}\n{text}", String::from_utf8_lossy(&top.stderr));
    let line = text
        .lines()
        .find(|l| l.trim_end().ends_with("busy_loop_with_no_span"))
        .unwrap_or_else(|| panic!("the busy function is in the top:\n{text}"));
    // Two threads of about 1.5 s each, own time: well over a second in all.
    let flat = line.split_whitespace().next().unwrap_or_default();
    assert!(flat.ends_with("ms") || flat.ends_with('s'), "a time in the flat column: {line}");
}
