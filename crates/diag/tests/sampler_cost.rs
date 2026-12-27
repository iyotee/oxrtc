//! What the native sampler costs the code it samples (F21D3): the work four
//! busy threads get done in the same wall time with no capture, at 99 Hz and at
//! 1,000 Hz. Prints the ratios; run by hand in a release build on Linux:
//! `cargo test --release -p oxrtc-diag --features sampler --test sampler_cost -- --ignored --nocapture`.
//! PRF1 (the closing bench) repeats it on the server with 50 viewers.
#![cfg(all(unix, feature = "sampler"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;
use std::time::{Duration, Instant};

const THREADS: usize = 4;
const WINDOW: Duration = Duration::from_secs(3);

#[inline(never)]
fn work(until: Instant) -> u64 {
    let (mut acc, mut rounds) = (0_u64, 0_u64);
    while Instant::now() < until {
        for i in 0..10_000_u64 {
            acc = black_box(acc.wrapping_add(i.wrapping_mul(2_654_435_761)));
        }
        rounds += 1;
    }
    black_box(acc);
    rounds
}

fn rounds_in_a_window() -> u64 {
    let until = Instant::now() + WINDOW;
    let threads: Vec<_> = (0..THREADS).map(|_| std::thread::spawn(move || work(until))).collect();
    threads.into_iter().map(|t| t.join().unwrap()).sum()
}

#[test]
#[ignore = "a measurement, printed: run by hand, see the module documentation"]
fn the_sampler_costs_the_sampled_code_little() {
    let _warm = rounds_in_a_window();
    // A B B A, twice: the machine drifts.
    let mut plain = Vec::new();
    let mut at_99 = Vec::new();
    let mut at_1000 = Vec::new();
    for _ in 0..2 {
        plain.push(rounds_in_a_window());
        for (hz, into) in [(99, &mut at_99), (1000, &mut at_1000)] {
            let capture = oxrtc_diag::start_native(hz).unwrap();
            into.push(rounds_in_a_window());
            drop(capture.stop().unwrap());
        }
        plain.push(rounds_in_a_window());
    }
    let mean = |v: &[u64]| v.iter().sum::<u64>() as f64 / v.len() as f64;
    let base = mean(&plain);
    println!("no capture : {base:.0} rounds ({plain:?})");
    println!("99 Hz      : {:.0} rounds = {:.2} % of the plain ({at_99:?})", mean(&at_99), 100.0 * mean(&at_99) / base);
    println!(
        "1000 Hz    : {:.0} rounds = {:.2} % of the plain ({at_1000:?})",
        mean(&at_1000),
        100.0 * mean(&at_1000) / base
    );
}
