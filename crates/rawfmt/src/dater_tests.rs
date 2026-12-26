use super::*;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn a_rate_gives_exact_steps_whatever_the_arrival() {
    let now = Instant::now();
    let mut dater = Dater::at_rate(Rate { num: 30000, den: 1001 }, None, true);
    let times: Vec<i64> = (0..4).map(|_| dater.next(now, false)).collect();
    assert_eq!(times, [0, 3003, 6006, 9009]);
    // 30000 pictures later it is exactly 1001 seconds, with no drift.
    let mut dater = Dater::at_rate(Rate { num: 30000, den: 1001 }, None, true);
    let at = (0..=30_000).map(|_| dater.next(now, false)).last().unwrap();
    assert_eq!(at, 90_000 * 1001);
}

#[test]
fn a_field_lasts_half_a_frame_only_when_the_rate_says_frames() {
    let now = Instant::now();
    let mut aware = Dater::at_rate(Rate { num: 25, den: 1 }, None, true);
    let fields: Vec<i64> = (0..4).map(|_| aware.next(now, true)).collect();
    assert_eq!(fields, [0, 1800, 3600, 5400]);
    let mut plain = Dater::at_rate(Rate { num: 25, den: 1 }, None, false);
    let fields: Vec<i64> = (0..3).map(|_| plain.next(now, true)).collect();
    assert_eq!(fields, [0, 3600, 7200]);
}

#[test]
fn a_new_rate_goes_on_from_the_last_picture() {
    let now = Instant::now();
    let mut dater = Dater::at_rate(Rate { num: 25, den: 1 }, None, true);
    let last = (0..3).map(|_| dater.next(now, false)).last().unwrap();
    assert_eq!(last, 7200);
    assert_eq!(dater.last(), Some(7200));
    let mut next = Dater::at_rate(Rate { num: 50, den: 1 }, dater.last(), true);
    // The next picture is a frame of the new rate after the last one.
    assert_eq!(next.next(now, false), 7200 + 1800);
    assert_eq!(next.next(now, false), 7200 + 3600);
    assert!(next.follows_stream());
    assert_eq!(next.rate(), Some(Rate { num: 50, den: 1 }));
}

#[test]
fn pictures_that_arrive_alone_are_dated_as_they_arrive() {
    let start = Instant::now();
    let mut dater = Dater::Unset;
    assert!(!dater.follows_stream());
    let mut times = Vec::new();
    for n in 0..40u64 {
        times.push(dater.next(start + ms(n * 40), false));
    }
    assert_eq!(times[0], 0);
    // Steady 25 pictures a second: the steps settle on 3600 ticks.
    for pair in times[8..].windows(2) {
        let step = pair[1] - pair[0];
        assert!((3500..=3700).contains(&step), "step {step}");
    }
    let drift = times[39] - 39 * 3600;
    assert!(drift.abs() < 3600, "drift {drift}");
}

#[test]
fn a_burst_read_is_spread_over_the_time_it_stands_for_not_stacked_on_one_instant() {
    let start = Instant::now();
    let mut dater = Dater::Unset;
    let mut times = Vec::new();
    // A file read in bursts of eight pictures every 267 ms (30 a second).
    for burst in 0..10u64 {
        for _ in 0..8 {
            times.push(dater.next(start + ms(burst * 267), false));
        }
    }
    assert!(times.windows(2).all(|pair| pair[1] > pair[0]), "not increasing");
    let span = times[79] - times[40];
    let expected = 39 * 3000;
    assert!((expected * 8 / 10..=expected * 12 / 10).contains(&span), "span {span} for 39 steps of 3000");
    // No two pictures closer than a millisecond's worth.
    assert!(times.windows(2).all(|pair| pair[1] - pair[0] >= 90));
}

#[test]
fn a_sender_that_paused_is_put_back_on_the_wall_clock() {
    let start = Instant::now();
    let mut dater = Dater::Unset;
    let mut at = 0;
    for n in 0..20u64 {
        at = dater.next(start + ms(n * 40), false);
    }
    let after = dater.next(start + ms(20 * 40 + 30_000), false);
    assert!(after > at);
    // 30 s of silence is 30 s on the clock, not one more step.
    assert!(after >= 29 * 90_000, "after {after}");
}

#[test]
fn a_clock_that_runs_ahead_is_held_within_three_seconds_of_the_wall() {
    let start = Instant::now();
    let mut dater = Dater::Unset;
    // 600 pictures at one instant: they cannot all be 40 ms apart.
    let last = (0..600).map(|_| dater.next(start, false)).last().unwrap();
    assert!(last <= 3 * 90_000 + 600, "last {last}");
}
