//! What a `prof_span!` costs: the promise of F21D1 is that profiling off is
//! one cached atomic load, so a hot path pays nanoseconds, never a call into
//! a subscriber. This binary has its own process and one global subscriber
//! (the layer, as the server installs it), so the figure is the real one.
//! The bound is generous (a debug build, a shared machine); the figures are
//! printed for the decision record (`cargo test --release -p oxrtc-diag
//! --test cost -- --nocapture`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;
use std::time::Instant;

use tracing_subscriber::layer::SubscriberExt;

const ROUNDS: u64 = 2_000_000;

fn hot_path(x: u64) -> u64 {
    let _p = oxrtc_core::prof_span!("cost_hot_path");
    black_box(x).wrapping_mul(31)
}

fn bare_path(x: u64) -> u64 {
    black_box(x).wrapping_mul(31)
}

fn nanos_per_call(f: fn(u64) -> u64) -> f64 {
    let started = Instant::now();
    let mut acc = 0u64;
    for i in 0..ROUNDS {
        acc = acc.wrapping_add(f(i));
    }
    black_box(acc);
    started.elapsed().as_nanos() as f64 / ROUNDS as f64
}

#[test]
fn a_disabled_span_costs_nanoseconds_and_an_enabled_one_is_recorded() {
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(oxrtc_diag::layer())).unwrap();
    // Warm up, then take the best of five: the machine is shared.
    let best = |f: fn(u64) -> u64| (0..5).map(|_| nanos_per_call(f)).fold(f64::MAX, f64::min);
    let bare = best(bare_path);
    let off = best(hot_path);
    println!("bare {bare:.2} ns, span with profiling off {off:.2} ns, difference {:.2} ns per call", off - bare);
    assert!(off - bare < 100.0, "a disabled span cost {} ns per call", off - bare);

    let capture = oxrtc_diag::start().unwrap();
    let on = nanos_per_call(hot_path);
    let (table, _) = capture.stop();
    println!("span while capturing {on:.2} ns per call");
    let recorded = table.rows().iter().find(|r| r.path == ["cost_hot_path"]).map_or(0, |r| r.count);
    assert_eq!(recorded, ROUNDS, "every span of the capture is counted");
    // And off again once it stopped.
    let after = best(hot_path);
    println!("span after the capture {after:.2} ns per call");
    assert!(after - bare < 100.0, "the call sites are switched off again: {} ns", after - bare);
}
