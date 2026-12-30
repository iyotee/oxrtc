use std::time::{Duration, SystemTime};

use super::*;

const V: TrackKey = (MediaKind::Video, 0);
const A: TrackKey = (MediaKind::Audio, 0);

/// A picture at `ms` milliseconds of the container's clock.
fn v(ms: i64) -> Source {
    Source { key: V, rate: 90_000, dts: ms * 90, pts: ms * 90 }
}

/// A sound at `ms` milliseconds.
fn a(ms: i64) -> Source {
    Source { key: A, rate: 48_000, dts: ms * 48, pts: ms * 48 }
}

/// The decode times given, in milliseconds.
fn place(clock: &mut MediaClock, msn: u64, frames: &[Source]) -> Vec<u128> {
    clock.place(frames, msn, None).iter().map(|p| p.at.as_millis()).collect()
}

fn breaks(clock: &mut MediaClock, msn: u64, frames: &[Source]) -> Vec<bool> {
    clock.place(frames, msn, None).iter().map(|p| p.restarts).collect()
}

#[test]
fn the_run_starts_at_zero_and_the_tracks_keep_their_offset() {
    let mut c = MediaClock::default();
    // The picture comes first but the sound started 300 ms after it.
    let got = place(&mut c, 0, &[v(10_000), a(10_300), v(10_040), a(10_321)]);
    assert_eq!(got, [0, 300, 40, 321]);
    assert_eq!(place(&mut c, 1, &[v(10_080), a(10_342)]), [80, 342]);
}

#[test]
fn a_track_that_starts_earlier_but_comes_later_does_not_step_back() {
    let mut c = MediaClock::default();
    assert_eq!(place(&mut c, 0, &[v(5_000), a(4_700)]), [300, 0]);
}

#[test]
fn an_announced_discontinuity_continues_after_the_last_frame_and_keeps_the_offset() {
    let mut c = MediaClock::default();
    place(&mut c, 0, &[v(100_000), a(100_000), v(100_040), a(100_040)]);
    c.announce(1);
    // Another clock: the sound is 300 ms behind the picture in it.
    let got = place(&mut c, 1, &[v(2_000), a(2_300), v(2_040)]);
    assert_eq!(got, [80, 380, 120]);
    // Its parts repeat the announcement: once is enough.
    c.announce(1);
    assert_eq!(place(&mut c, 1, &[v(2_080)]), [160]);
}

#[test]
fn a_discontinuity_is_told_even_when_the_times_run_on() {
    let mut c = MediaClock::default();
    assert_eq!(breaks(&mut c, 0, &[v(0), v(40)]), [false, false]);
    c.announce(1);
    assert_eq!(breaks(&mut c, 1, &[v(80), v(120)]), [true, false]);
}

#[test]
fn an_origin_restarted_at_the_same_url_is_a_discontinuity_nobody_announced() {
    let mut c = MediaClock::default();
    place(&mut c, 40, &[v(160_000), a(160_000), v(160_040), a(160_040)]);
    let got = c.place(&[v(0), a(0), v(40), a(40)], 0, None);
    assert_eq!(got.iter().map(|p| p.restarts).collect::<Vec<_>>(), [true, false, false, false]);
    assert_eq!(got.iter().map(|p| p.at.as_millis()).collect::<Vec<_>>(), [80, 80, 120, 120]);
}

#[test]
fn a_step_back_under_the_bound_is_held_and_a_jump_beyond_it_is_a_restart() {
    let mut c = MediaClock::default();
    assert_eq!(place(&mut c, 0, &[v(1_000), v(2_000)]), [0, 1_000]);
    // Segments that overlap by half a second: no break, never back.
    let got = c.place(&[v(1_500)], 1, None);
    assert!(!got[0].restarts && got[0].dts == 90_001, "{got:?}");
    // Nine seconds of segments were skipped: the gap stays.
    assert_eq!(breaks(&mut c, 2, &[v(11_000)]), [false]);
    assert_eq!(breaks(&mut c, 3, &[v(60_000)]), [true]);
}

#[test]
fn a_frame_of_the_old_clock_after_the_first_of_the_new_one_stays_on_the_old() {
    let mut c = MediaClock::default();
    place(&mut c, 0, &[v(500_000), a(500_000)]);
    let got = c.place(&[v(0), a(500_021), a(0), v(40)], 1, None);
    assert_eq!(got.iter().map(|p| p.restarts).collect::<Vec<_>>(), [true, false, false, false]);
    assert_eq!(got[1].at.as_millis(), 21);
    assert!(got[2].at >= got[1].at && got[3].at > got[0].at, "{got:?}");
}

#[test]
fn a_looped_playlist_restarts_every_time() {
    let mut c = MediaClock::default();
    let mut last = 0;
    for loops in 0..4 {
        let got = c.place(&[v(0), a(0), v(2_000), a(2_000)], loops * 2, None);
        assert_eq!(got[0].restarts, loops > 0);
        assert!(got[0].at.as_millis() >= last);
        last = got[3].at.as_millis();
    }
}

#[test]
fn composition_offsets_are_kept_and_no_time_is_negative() {
    let mut c = MediaClock::default();
    let b = |dts: i64, cts: i64| Source { key: V, rate: 90_000, dts, pts: dts + cts };
    let got = c.place(&[b(900_000, 6_000), b(903_000, -3_000), b(906_000, -90_000_000)], 0, None);
    assert_eq!(got.iter().map(|p| (p.dts, p.pts)).collect::<Vec<_>>(), [(0, 6_000), (3_000, 0), (6_000, 0)]);
}

#[test]
fn extreme_times_saturate() {
    let mut c = MediaClock::default();
    let top = Source { key: V, rate: 1, dts: i64::MAX, pts: i64::MIN };
    let low = Source { key: A, rate: u32::MAX, dts: i64::MIN, pts: i64::MAX };
    for msn in 0..3 {
        for p in c.place(&[top, low, top], msn, Some(SystemTime::UNIX_EPOCH)) {
            assert!(p.dts >= 0 && p.pts >= 0);
        }
    }
}

#[test]
fn the_program_date_dates_its_segment_and_those_after_it_until_a_discontinuity() {
    let mut c = MediaClock::default();
    let date = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let wall = |p: &Placed| p.wall.map(|w| w.duration_since(date).map(|d| d.as_millis()));
    // The date is that of the earliest first sample, the sound's.
    let got = c.place(&[v(5_300), a(5_000)], 7, Some(date));
    assert_eq!(got[0].wall, Some(date + Duration::from_millis(300)));
    assert_eq!(got[1].wall, Some(date));
    // A second part of the segment repeats it: it is not read again.
    let got = c.place(&[v(5_340)], 7, Some(date));
    assert_eq!(got[0].wall, Some(date + Duration::from_millis(340)));
    let got = c.place(&[v(5_380)], 8, None);
    assert_eq!(wall(&got[0]).map(Result::ok), Some(Some(380)));
    c.announce(9);
    assert_eq!(c.place(&[v(0)], 9, None)[0].wall, None);
    // A break nobody announced forgets it too.
    let mut c = MediaClock::default();
    c.place(&[v(50_000)], 0, Some(date));
    assert_eq!(c.place(&[v(0)], 1, None)[0].wall, None);
}

#[test]
fn skew_is_said_once_until_it_is_back_under_the_bound() {
    let mut c = MediaClock::default();
    assert_eq!(c.skew(&[v(0), a(300)]), None);
    assert_eq!(c.skew(&[v(0), a(1_500)]), Some(1_500));
    assert_eq!(c.skew(&[v(2_000), a(3_500)]), None);
    assert_eq!(c.skew(&[v(4_000)]), None);
    assert_eq!(c.skew(&[v(4_000), a(4_000)]), None);
    assert_eq!(c.skew(&[v(8_000), a(6_000)]), Some(-2_000));
}
