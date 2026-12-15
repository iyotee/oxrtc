#![allow(clippy::unwrap_used)]

use super::*;

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn held(lateness: Duration, most: Duration) -> Option<Duration> {
    let mut hold = Hold::default();
    hold.read(lateness);
    hold.next(most)
}

#[test]
fn a_source_on_time_is_never_held() {
    let mut hold = Hold::default();
    assert_eq!(hold.next(MAX_HOLD), None, "nothing read: no hold, no extension");
    hold.read(ms(20));
    assert_eq!(hold.next(MAX_HOLD), None);
    assert_eq!((hold.highest(), hold.latest_keyframe()), (Duration::ZERO, ms(20)));
}

#[test]
fn a_stall_under_the_threshold_is_not_held_for() {
    assert_eq!(held(ms(250), MAX_HOLD), None, "250 ms of a keyframe is the browser's own buffer's");
    assert_eq!(held(THRESHOLD, MAX_HOLD), None);
}

#[test]
fn a_keyframe_late_by_more_than_the_threshold_holds_the_picture_as_long() {
    // A whole number of 50 ms below the 440 read.
    assert_eq!(held(ms(440), MAX_HOLD), Some(ms(400)));
}

#[test]
fn the_hold_never_goes_beyond_the_owners_half_second() {
    assert_eq!(held(ms(900), MAX_HOLD), Some(MAX_HOLD));
    assert_eq!(held(ms(900), Duration::from_secs(60)), Some(MAX_HOLD));
}

#[test]
fn a_hold_ends_when_the_keyframes_are_on_time_and_goes_back_to_zero_not_to_none() {
    let mut hold = Hold::default();
    hold.read(ms(600));
    assert_eq!(hold.next(MAX_HOLD), Some(MAX_HOLD));
    hold.read(Duration::ZERO);
    // The browser keeps the last delay it was sent: it has to be told zero.
    assert_eq!(hold.next(MAX_HOLD), Some(Duration::ZERO));
    assert_eq!((hold.highest(), hold.latest_keyframe()), (MAX_HOLD, ms(600)));
}

#[test]
fn the_sessions_own_bound_lowers_the_hold_and_zero_turns_it_off() {
    assert_eq!(held(ms(600), ms(250)), Some(ms(250)));
    assert_eq!(held(ms(600), Duration::ZERO), None);
}
