//! The checks on what a page's microphone sends.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::time::{Duration, Instant};

use oxrtc_core::Codec;

use super::*;

const A_LAW_20_MS: [u8; 160] = [0xd5; 160];

/// An Opus packet whose table of contents is `toc`, and a byte of body.
fn opus(toc: u8) -> Vec<u8> {
    vec![toc, 0xfc]
}

#[test]
fn the_table_of_contents_gives_the_packets_duration() {
    // CELT fullband 20 ms (config 31), one frame: what a browser sends.
    assert_eq!(opus_ms(&opus(31 << 3)), Some(20));
    // SILK wideband 10, 20, 40 and 60 ms.
    assert_eq!(opus_ms(&opus(8 << 3)), Some(10));
    assert_eq!(opus_ms(&opus(9 << 3)), Some(20));
    assert_eq!(opus_ms(&opus(10 << 3)), Some(40));
    assert_eq!(opus_ms(&opus(11 << 3)), Some(60));
    // Two frames of 20 ms (code 1 and 2).
    assert_eq!(opus_ms(&opus((31 << 3) | 1)), Some(40));
    assert_eq!(opus_ms(&opus((31 << 3) | 2)), Some(40));
    // Code 3 says its frame count in the next byte: 6 x 20 ms is the bound.
    assert_eq!(opus_ms(&[(31 << 3) | 3, 6]), Some(120));
    assert_eq!(opus_ms(&[(31 << 3) | 3, 7]), None, "more than 120 ms");
    assert_eq!(opus_ms(&[(31 << 3) | 3, 0]), None, "no frame");
    assert_eq!(opus_ms(&[(31 << 3) | 3]), None, "the count byte is missing");
    // 2.5 ms frames are rounded up.
    assert_eq!(opus_ms(&opus(28 << 3)), Some(3));
    assert_eq!(opus_ms(&[]), None);
}

#[test]
fn g711_lasts_one_millisecond_per_eight_bytes() {
    assert_eq!(packet_ms(Codec::Pcma, &A_LAW_20_MS), Some(20));
    assert_eq!(packet_ms(Codec::Pcmu, &[0; 80]), Some(10));
    assert_eq!(packet_ms(Codec::Pcma, &[0; 7]), None);
    assert_eq!(packet_ms(Codec::Aac, &[0; 100]), None, "a codec this server does not receive");
}

#[test]
fn a_packet_is_empty_or_too_long_or_malformed_and_is_dropped_and_counted() {
    let mut ingest = Ingest::new();
    let now = Instant::now();
    assert_eq!(ingest.check(now, Codec::Pcma, 8000, 0, &[]), Err(Dropped::Size));
    assert_eq!(ingest.check(now, Codec::Pcma, 8000, 0, &vec![0; MAX_PAYLOAD + 1]), Err(Dropped::Size));
    assert_eq!(ingest.check(now, Codec::Opus, 48000, 0, &[(31 << 3) | 3]), Err(Dropped::Malformed));
    // 1200 bytes of A-law last 150 ms: within the line's credit, taken.
    assert!(ingest.check(now, Codec::Pcma, 8000, 0, &vec![0; MAX_PAYLOAD]).is_ok());
    let stats = ingest.stats();
    assert_eq!((stats.oversize, stats.malformed), (2, 1));
}

/// The bound is on the line, not on the page's clock: 2 x real time with a
/// burst of a second, whatever the packets' own timestamps say.
#[test]
fn a_page_cannot_send_more_than_twice_real_time() {
    let mut ingest = Ingest::new();
    let start = Instant::now();
    let mut taken = 0u32;
    // 10 s of sound, 20 ms at a time, all in the same instant.
    for n in 0..500u64 {
        if ingest.check(start, Codec::Pcma, 8000, n * 160, &A_LAW_20_MS).is_ok() {
            taken += 1;
        }
    }
    assert_eq!(taken, 50, "the burst: one second of sound");
    assert_eq!(ingest.stats().too_fast, 450);
    // A second later the line has earned two more seconds, kept to the burst.
    let later = start + Duration::from_secs(1);
    let mut more = 0;
    for n in 500..700u64 {
        if ingest.check(later, Codec::Pcma, 8000, n * 160, &A_LAW_20_MS).is_ok() {
            more += 1;
        }
    }
    assert_eq!(more, 50, "two seconds earned, a second kept");
}

#[test]
fn real_time_is_never_refused() {
    let mut ingest = Ingest::new();
    let start = Instant::now();
    for n in 0..3000u64 {
        let at = start + Duration::from_millis(20 * n);
        assert!(ingest.check(at, Codec::Opus, 48000, n * 960, &opus(31 << 3)).is_ok(), "packet {n}");
    }
    assert_eq!(ingest.stats().taken, 3000);
}

#[test]
fn the_clock_counts_from_the_first_packet() {
    let mut ingest = Ingest::new();
    let now = Instant::now();
    let first = 4_000_000_000u64;
    let pts: Vec<i64> = (0..3u64)
        .map(|n| ingest.check(now, Codec::Opus, 48000, first + n * 960, &opus(31 << 3)).unwrap().pts)
        .collect();
    assert_eq!(pts, vec![0, 960, 1920]);
}

#[test]
fn silence_between_packets_keeps_its_place_on_the_clock() {
    let mut ingest = Ingest::new();
    let now = Instant::now();
    ingest.check(now, Codec::Opus, 48000, 1000, &opus(31 << 3)).unwrap();
    // 3 s of DTX: the timestamp advances, no packet was sent.
    let taken = ingest.check(now, Codec::Opus, 48000, 1000 + 3 * 48000, &opus(31 << 3)).unwrap();
    assert_eq!(taken.pts, 3 * 48000);
    assert_eq!(ingest.stats().rebased, 0);
}

/// A page that replaced its track starts a new RTP clock: the line goes on
/// from the end of the last packet, never backwards and never by a leap.
#[test]
fn a_clock_that_jumps_or_steps_back_continues_from_the_last_packets_end() {
    let mut ingest = Ingest::new();
    let now = Instant::now();
    ingest.check(now, Codec::Opus, 48000, 5_000_000, &opus(31 << 3)).unwrap();
    let back = ingest.check(now, Codec::Opus, 48000, 100, &opus(31 << 3)).unwrap();
    assert_eq!(back.pts, 960, "the end of the first packet");
    let on = ingest.check(now, Codec::Opus, 48000, 100 + 960, &opus(31 << 3)).unwrap();
    assert_eq!(on.pts, 1920);
    let leap = ingest.check(now, Codec::Opus, 48000, 100 + 960 + 60 * 48000, &opus(31 << 3)).unwrap();
    assert_eq!(leap.pts, 2880, "a minute of silence in the clock is not a minute on the line");
    assert_eq!(ingest.stats().rebased, 2);
}
