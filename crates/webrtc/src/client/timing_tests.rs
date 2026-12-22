#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::time::UNIX_EPOCH;

use super::*;

const VIDEO: u32 = 90_000;
const AUDIO: u32 = 48_000;

#[test]
fn the_dates_count_the_rtp_clock_from_the_first_unit() {
    let mut t = Timing::new(VIDEO, 1_000, 3_600);
    assert_eq!(t.date(1_000), 3_600);
    assert_eq!(t.date(4_600), 7_200);
    assert_eq!(t.date(4_000), 6_600, "a B-frame's earlier time is an earlier date");
    assert_eq!(t.restarts, 0);
}

#[test]
fn the_rtp_clock_wrapping_past_32_bits_is_no_break() {
    // str0m extends the time, so the wrap is a number above 2^32.
    let start = u64::from(u32::MAX) - 1_000;
    let mut t = Timing::new(VIDEO, start, 0);
    let mut last = 0;
    for i in 0..10u64 {
        let date = t.date(start + i * 3_600);
        assert_eq!(date, (i * 3_600) as i64);
        assert!(date >= last);
        last = date;
    }
    assert_eq!(t.restarts, 0);
}

#[test]
fn a_jump_of_the_sender_goes_on_from_where_the_dates_were() {
    let mut t = Timing::new(VIDEO, 0, 0);
    t.date(0);
    let before = t.date(3_600);
    // The sender restarts its clock at a place 1 000 s away.
    let after = t.date(90_000_000);
    assert_eq!(t.restarts, 1);
    assert!(after > before && after - before < i64::from(VIDEO) / 100, "the timeline has no hole: {before} -> {after}");
    let next = t.date(90_003_600);
    assert_eq!(next - after, 3_600, "the rate is the sender's again at once");
    // And a jump backwards the same.
    let back = t.date(0);
    assert_eq!(t.restarts, 2);
    assert!(back > next && back - next < i64::from(VIDEO) / 100);
}

#[test]
fn a_gap_of_a_few_seconds_is_kept_as_a_gap() {
    let mut t = Timing::new(AUDIO, 0, 0);
    t.date(0);
    let after = t.date(5 * u64::from(AUDIO));
    assert_eq!(after, 5 * i64::from(AUDIO), "a silence of 5 s is 5 s");
    assert_eq!(t.restarts, 0);
}

fn report(ntp_ms: u64, rtp: u32) -> Report {
    Report { ntp: UNIX_EPOCH + Duration::from_millis(1_000_000_000 + ntp_ms), rtp }
}

#[test]
fn the_reports_of_two_lines_bring_sound_and_picture_to_the_gap_the_sender_had() {
    // By arrival the sound starts 100 ms before the picture; the sender's own
    // clock says they were captured together (the camera's capture time of
    // RTP 0 on both is the same NTP instant).
    let mut reference = Reference::default();
    let mut video = Timing::new(VIDEO, 0, 9_000); // 100 ms at 90 kHz
    let mut audio = Timing::new(AUDIO, 0, 0);
    assert!(reference.align(&mut video, report(0, 0), 0));
    assert!(reference.align(&mut audio, report(0, 0), 0));
    // The audio line's target is the video line's date at that instant:
    // 100 ms, 4800 ticks.
    let mut date = 0;
    for i in 1..=2000u64 {
        date = audio.date(i * 480);
    }
    assert_eq!(date, 2000 * 480 + 4_800, "the sound has moved to where the picture says it is");
}

#[test]
fn the_move_is_slow_and_the_dates_never_run_backwards_while_it_is_taken() {
    let mut reference = Reference::default();
    let mut video = Timing::new(VIDEO, 0, 0);
    let mut audio = Timing::new(AUDIO, 0, 4_800); // 100 ms late by arrival
    assert!(reference.align(&mut video, report(0, 0), 0));
    assert!(reference.align(&mut audio, report(0, 0), 0));
    let mut last = i64::MIN;
    let mut first = None;
    for i in 0..400u64 {
        let date = audio.date(i * 480);
        assert!(date > last, "date {i} went back: {date} after {last}");
        first.get_or_insert(date);
        last = date;
    }
    // 100 ms back at a tenth of the time takes a second: the first 100 units
    // of 10 ms are in the move, the later ones are not.
    let settled = audio.date(400 * 480);
    assert_eq!(settled, 400 * 480, "the audio line is where the picture says it is");
    assert!(first.unwrap() >= 4_800 - 480);
}

#[test]
fn a_report_far_from_the_arrival_dates_is_not_believed() {
    let mut reference = Reference::default();
    let mut video = Timing::new(VIDEO, 0, 0);
    let mut audio = Timing::new(AUDIO, 0, 0);
    assert!(reference.align(&mut video, report(0, 0), 0));
    // The second line's report says it is 1 hour from the first's: refused,
    // the line keeps its arrival dates.
    assert!(!reference.align(&mut audio, report(3_600_000, 0), 0));
    assert_eq!(audio.date(480), 480);
    // A report from before the anchor, the same.
    assert!(!reference.align(&mut audio, Report { ntp: UNIX_EPOCH, rtp: 0 }, 0));
}

#[test]
fn a_report_whose_rtp_time_is_near_the_wrap_is_placed_next_to_the_unit_being_delivered() {
    let mut reference = Reference::default();
    let mut audio = Timing::new(AUDIO, u64::from(u32::MAX) - 100, 0);
    // The unit being delivered is past the 32-bit wrap, the report's RTP time
    // (32 bits, as sent) is just before it.
    let now_time = u64::from(u32::MAX) + 1_000;
    let before_wrap = u32::MAX - 50;
    assert!(reference.align(&mut audio, report(0, before_wrap), now_time));
    let date = audio.date(now_time);
    assert_eq!(date, i64::try_from(now_time - (u64::from(u32::MAX) - 100)).unwrap());
}
