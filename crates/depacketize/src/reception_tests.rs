use std::time::Duration;

use super::*;

const HZ: NonZeroU32 = NonZeroU32::new(90_000).unwrap();

fn reception() -> (Reception, Instant) {
    let t0 = Instant::now();
    (Reception::new(HZ, t0), t0)
}

#[test]
fn nothing_lost_in_a_steady_stream() {
    let (mut r, t0) = reception();
    for n in 0..100u32 {
        // 40 ms apart, 3600 units apart.
        assert!(r.packet(n as u16, n * 3600, t0 + Duration::from_millis(u64::from(n) * 40)));
    }
    let block = r.block(t0 + Duration::from_secs(4));
    assert_eq!(block.fraction_lost, 0);
    assert_eq!(block.cumulative_lost, 0);
    assert_eq!(block.highest_seq, 99);
    assert_eq!(block.jitter, 0);
    assert_eq!(block.last_sr, 0);
}

#[test]
fn a_tenth_lost_is_a_fraction_of_25_in_256() {
    let (mut r, t0) = reception();
    for n in 0..100u32 {
        if n % 10 == 5 {
            continue;
        }
        r.packet(n as u16, n * 3600, t0 + Duration::from_millis(u64::from(n) * 40));
    }
    let block = r.block(t0 + Duration::from_secs(4));
    // 10 of the 100 expected (the span ends at the last received, 99): 25/256.
    assert_eq!(block.cumulative_lost, 10);
    assert_eq!(block.fraction_lost, 25);
    // The next interval starts from here: nothing lost in it.
    for n in 100..120u32 {
        r.packet(n as u16, n * 3600, t0 + Duration::from_millis(u64::from(n) * 40));
    }
    let next = r.block(t0 + Duration::from_secs(5));
    assert_eq!(next.fraction_lost, 0);
    assert_eq!(next.cumulative_lost, 10);
}

#[test]
fn a_duplicate_makes_the_cumulative_loss_negative() {
    let (mut r, t0) = reception();
    r.packet(1, 0, t0);
    r.packet(2, 3600, t0);
    r.packet(2, 3600, t0);
    assert_eq!(r.block(t0).cumulative_lost, -1);
}

#[test]
fn the_sequence_wraps_into_a_cycle() {
    let (mut r, t0) = reception();
    for seq in [65534u16, 65535, 0, 1] {
        r.packet(seq, 0, t0);
    }
    let block = r.block(t0);
    assert_eq!(block.highest_seq, 65536 + 1);
    assert_eq!(block.cumulative_lost, 0);
    assert_eq!(r.expected(), 4);
}

#[test]
fn jitter_follows_the_spread_of_arrival_against_timestamp() {
    let (mut r, t0) = reception();
    // 40 ms packets that arrive alternately on time and 8 ms late.
    for n in 0..400u32 {
        let late = if n % 2 == 1 { 8 } else { 0 };
        r.packet(n as u16, n * 3600, t0 + Duration::from_millis(u64::from(n) * 40 + late));
    }
    // 8 ms is 720 units; the running average settles near it.
    let jitter = r.jitter();
    assert!((600..=760).contains(&jitter), "{jitter}");
}

#[test]
fn a_restart_of_the_timestamps_is_not_jitter() {
    let (mut r, t0) = reception();
    r.packet(1, 0, t0);
    r.packet(2, 3600, t0 + Duration::from_millis(40));
    r.packet(3, 4_000_000_000, t0 + Duration::from_millis(80));
    assert_eq!(r.jitter(), 0);
}

#[test]
fn a_stray_packet_is_not_counted_and_a_restart_needs_two() {
    let (mut r, t0) = reception();
    r.packet(10, 0, t0);
    r.packet(11, 0, t0);
    assert!(!r.packet(30000, 0, t0));
    assert_eq!(r.received(), 2);
    assert!(!r.packet(20000, 0, t0));
    // The next of a restart: accepted, and the count starts over.
    assert!(r.packet(20001, 0, t0));
    assert_eq!(r.received(), 1);
}

#[test]
fn the_last_sender_report_comes_back_as_its_middle_word_and_a_delay() {
    let (mut r, t0) = reception();
    r.packet(1, 0, t0);
    r.sender_report_ntp(0x1234_5678, 0x9abc_def0, t0);
    let block = r.block(t0 + Duration::from_millis(500));
    assert_eq!(block.last_sr, 0x5678_9abc);
    // Half a second in 1/65536 s.
    assert_eq!(block.delay_since_sr, 32768);
}
