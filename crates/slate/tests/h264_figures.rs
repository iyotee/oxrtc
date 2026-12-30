//! The figures of the H.264 slate (F24 G3): bytes a second and the generator's CPU for a
//! simulated minute at 10 pictures a second, 360p and 1080p, clock on and off.
//!
//! Run with `cargo test --release -p oxrtc-slate --test h264_figures -- --ignored --nocapture`;
//! the debug build's CPU figure means nothing. The first test also holds the bound in debug.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use oxrtc_core::{Codec, GapCause, GapConfig, GapRequest, GapRun, TrackInfo};
use oxrtc_slate::h264::H264Slate;

fn open(width: u32, height: u32, clock: bool) -> H264Slate {
    let mut config = GapConfig::default();
    (config.width, config.height) = (width, height);
    config.clock = clock;
    H264Slate::open(&GapRequest {
        stream: "porch".to_owned(),
        cause: GapCause::Away,
        shape: vec![TrackInfo::video(Codec::H264)],
        since: SystemTime::now() - Duration::from_secs(5),
        config: Arc::new(config),
    })
    .unwrap()
}

/// (bytes a second, CPU fraction of one core, IDR bytes, largest group) for `seconds` of 10 pictures a second.
fn figures(width: u32, height: u32, clock: bool, seconds: u64) -> (f64, f64, usize, usize) {
    let mut slate = open(width, height, clock);
    let mut frames = Vec::new();
    let started = Instant::now();
    for n in 0..seconds * 10 {
        slate.poll(Duration::from_millis(n * 100), &mut frames);
    }
    let cpu = started.elapsed().as_secs_f64() / seconds as f64;
    let total: usize = frames.iter().map(|f| f.data.len()).sum();
    let idr = frames.first().map_or(0, |f| f.data.len());
    let (mut group, mut worst) = (0, 0);
    for frame in &frames {
        if frame.keyframe {
            group = 0;
        }
        group += frame.data.len();
        worst = worst.max(group);
    }
    (total as f64 / seconds as f64, cpu, idr, worst)
}

#[test]
fn a_minute_of_the_slate_stays_in_its_bounds() {
    for (w, h) in [(640, 360), (1920, 1080)] {
        let (_, _, _, worst) = figures(w, h, true, 12);
        assert!(worst < 256 * 1024, "{w}x{h}: a group of {worst} bytes");
    }
}

#[test]
#[ignore = "a measurement: run in release, see the header"]
fn figures_of_a_simulated_minute() {
    for (w, h) in [(640, 360), (1280, 720), (1920, 1080), (3840, 2160)] {
        for clock in [true, false] {
            let runs: Vec<_> = (0..3).map(|_| figures(w, h, clock, 60)).collect();
            let best = runs.iter().map(|r| r.1).fold(f64::MAX, f64::min);
            let (bytes, _, idr, worst) = runs[0];
            println!(
                "FIGURES {w}x{h} clock={clock}: {bytes:.0} bytes/s, generator CPU {:.4} % of a core (best of 3), IDR {idr} bytes, largest group {worst} bytes",
                best * 100.0
            );
        }
    }
}

/// MediaMTX 1.21.3's offline slate is 147 kbit/s (18 KB a second), 1920x1080 whatever the
/// camera; oxrtc's, clock ticking and at the camera's own size, must cost less up to 1440p
/// and stay within a kilobyte and a half of it at 4K, four times the picture.
#[test]
fn the_slate_costs_fewer_bytes_than_mediamtx_s() {
    for (w, h, most) in [
        (640, 360, 18_000.0),
        (1280, 720, 18_000.0),
        (1920, 1080, 18_000.0),
        (2560, 1440, 18_000.0),
        (3840, 2160, 19_500.0),
    ] {
        let (bytes, _, idr, _) = figures(w, h, true, 12);
        assert!(bytes < most, "{w}x{h}: {bytes:.0} bytes a second, IDR {idr} bytes");
    }
}
