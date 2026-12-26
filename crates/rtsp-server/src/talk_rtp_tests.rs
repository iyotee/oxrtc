use std::time::{Duration, Instant};

use proptest::prelude::*;

use super::*;

/// A packet: version 2, `extra` flag bits, CSRC count, payload type, timestamp.
fn header(flags: u8, csrc: u8, marker: bool, pt: u8, timestamp: u32) -> Vec<u8> {
    let mut out = vec![0x80 | flags | csrc, pt | if marker { 0x80 } else { 0 }, 0, 1];
    out.extend_from_slice(&timestamp.to_be_bytes());
    out.extend_from_slice(&[0, 0, 0, 7]);
    out
}

#[test]
fn a_plain_packet_is_read() {
    let mut packet = header(0, 0, true, 8, 160);
    packet.extend_from_slice(&[0xd5; 160]);
    let rtp = parse(&packet).unwrap();
    assert_eq!((rtp.payload_type, rtp.marker, rtp.timestamp, rtp.payload.len()), (8, true, 160, 160));
}

#[test]
fn csrc_extension_and_padding_are_skipped() {
    let mut packet = header(0x30, 2, false, 0, 1);
    packet.extend_from_slice(&[0; 8]); // two CSRCs
    packet.extend_from_slice(&[0xbe, 0xde, 0, 1, 9, 9, 9, 9]); // an extension of one word
    packet.extend_from_slice(&[1, 2, 3, 0, 0, 3]); // three payload bytes and three of padding
    let rtp = parse(&packet).unwrap();
    assert_eq!(rtp.payload, &[1, 2, 3]);
}

#[test]
fn what_is_not_rtp_is_refused_without_a_panic() {
    assert_eq!(parse(&[]), Err(Bad::TooShort));
    assert_eq!(parse(&[0x80; 5]), Err(Bad::TooShort));
    let mut v1 = header(0, 0, false, 8, 0);
    v1[0] = 0x40;
    assert_eq!(parse(&v1), Err(Bad::Version));
    // A header extension that runs past the packet.
    let mut cut = header(0x10, 0, false, 8, 0);
    cut.extend_from_slice(&[0xbe, 0xde, 0xff, 0xff]);
    assert!(parse(&cut).is_err());
    // Padding longer than the packet, and padding of zero.
    let mut long = header(0x20, 0, false, 8, 0);
    long.push(200);
    assert_eq!(parse(&long), Err(Bad::Padding));
    let mut zero = header(0x20, 0, false, 8, 0);
    zero.push(0);
    assert_eq!(parse(&zero), Err(Bad::Padding));
    // An extension flagged where the packet ends at the header.
    assert!(parse(&header(0x10, 0, false, 8, 0)).is_err());
    // CSRCs flagged and not there.
    assert!(parse(&header(0, 15, false, 8, 0)).is_err());
}

#[test]
fn a_header_alone_is_an_empty_payload() {
    assert_eq!(parse(&header(0, 0, false, 8, 5)).unwrap().payload, &[] as &[u8]);
}

#[test]
fn the_clock_goes_through_a_wrap_and_back_a_little() {
    let mut clock = Clock::default();
    assert_eq!(clock.extend(u32::MAX - 159), i64::from(u32::MAX - 159));
    let after = clock.extend(0);
    assert_eq!(after, i64::from(u32::MAX) + 1);
    assert_eq!(clock.extend(160), after + 160);
    // A packet that arrives late is dated before the last, not 2^32 after it.
    assert_eq!(clock.extend(0), after);
}

#[test]
fn the_cap_lets_real_time_and_a_head_start_through_and_stops_a_flood() {
    let start = Instant::now();
    let mut cap = Cap::new(8000);
    // A packet every 20 ms in real time.
    for i in 0..50u32 {
        assert!(cap.allows(start + Duration::from_millis(u64::from(i) * 20), i64::from(i) * 160));
    }
    // A client that sends 20 seconds of sound in the first instant, from where it was: stopped past the head start.
    let mut flood = Cap::new(8000);
    let sent: Vec<bool> = (0..1000i64).map(|i| flood.allows(start + Duration::from_millis(5), i * 160)).collect();
    let allowed = sent.iter().filter(|ok| **ok).count();
    // One second of head start and twice the 5 ms: about 51 packets of 20 ms.
    assert!((45..=60).contains(&allowed), "{allowed} packets passed");
    assert!(sent.iter().take(40).all(|ok| *ok));
    assert!(sent.iter().skip(100).all(|ok| !*ok));
}

#[test]
fn a_timestamp_that_goes_back_is_not_a_flood() {
    let start = Instant::now();
    let mut cap = Cap::new(48_000);
    assert!(cap.allows(start, 10_000));
    assert!(cap.allows(start, 0));
    assert!(cap.allows(start, -5));
}

proptest! {
    #[test]
    fn no_bytes_make_the_reader_panic(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
        if let Ok(rtp) = parse(&bytes) {
            prop_assert!(rtp.payload.len() <= bytes.len());
        }
    }

    #[test]
    fn the_clock_never_moves_by_more_than_half_the_range(steps in proptest::collection::vec(any::<u32>(), 1..50)) {
        let mut clock = Clock::default();
        let mut last = clock.extend(steps[0]);
        for t in &steps[1..] {
            let next = clock.extend(*t);
            prop_assert!((next - last).abs() <= i64::from(u32::MAX / 2) + 1);
            last = next;
        }
    }
}
