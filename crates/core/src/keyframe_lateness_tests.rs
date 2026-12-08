#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

/// 90 kHz, 25 pictures a second.
const CLOCK: u32 = 90_000;
const STEP_TICKS: i64 = 3600;
const FRAME: Duration = Duration::from_millis(40);

/// A camera of 25 pictures a second and a keyframe every `group` pictures:
/// `stall` is how long each keyframe is held up by the camera, the pictures
/// behind it coming at once as a link catching up delivers them, `jitter`
/// how far a picture's arrival strays from its time.
struct Camera {
    lateness: KeyframeLateness,
    start: Instant,
    group: i64,
    stall: Duration,
    jitter: Duration,
    next: i64,
    /// Until when the pictures that came in a burst are held up.
    backlog: Duration,
}

impl Camera {
    fn new(group: i64, stall: Duration, jitter: Duration) -> Self {
        Self {
            lateness: KeyframeLateness::new(CLOCK),
            start: Instant::now(),
            group,
            stall,
            jitter,
            next: 0,
            backlog: Duration::ZERO,
        }
    }

    /// The next picture's arrival.
    fn picture(&mut self) -> Instant {
        let n = self.next;
        self.next += 1;
        let key = n % self.group == 0;
        let time = FRAME * u32::try_from(n).unwrap();
        if key && n > 0 {
            self.backlog = time + self.stall;
        }
        let wiggle = if n % 2 == 0 { self.jitter } else { Duration::ZERO };
        let arrived = (time + wiggle).max(self.backlog);
        let at = self.start + arrived;
        self.lateness.saw(n * STEP_TICKS, at, key);
        at
    }

    /// Pictures up to and including the next `n` keyframes' settling.
    fn run(&mut self, keyframes: i64) -> Instant {
        let mut at = self.start;
        for _ in 0..(keyframes * self.group) {
            at = self.picture();
        }
        at
    }
}

fn ms(duration: Duration) -> u128 {
    duration.as_millis()
}

#[test]
fn a_regular_source_reads_no_more_than_its_jitter() {
    // L01's camera: a keyframe a second, pictures a little uneven.
    let mut camera = Camera::new(25, Duration::ZERO, Duration::from_millis(20));
    for _ in 0..200 {
        let at = camera.picture();
        assert!(ms(camera.lateness.worst(at)) <= 20, "{:?}", camera.lateness.worst(at));
    }
}

#[test]
fn a_late_keyframe_reads_as_late_as_it_was() {
    let mut camera = Camera::new(160, Duration::from_millis(440), Duration::ZERO);
    let at = camera.run(3);
    assert_eq!(ms(camera.lateness.worst(at)), 440);
}

#[test]
fn the_first_late_keyframe_is_read_without_waiting_for_the_next() {
    let mut camera = Camera::new(160, Duration::from_millis(600), Duration::ZERO);
    let mut first = None;
    for n in 0..320 {
        let at = camera.picture();
        if first.is_none() && ms(camera.lateness.worst(at)) > 300 {
            first = Some(n);
        }
    }
    // The keyframe of picture 160 comes with its burst: seen within it.
    assert!(first.is_some_and(|n| (160..185).contains(&n)), "{first:?}");
}

#[test]
fn a_stall_is_forgotten_after_the_keyframes_that_came_on_time() {
    let mut camera = Camera::new(50, Duration::from_millis(600), Duration::ZERO);
    let at = camera.run(3);
    assert_eq!(ms(camera.lateness.worst(at)), 600);
    camera.stall = Duration::ZERO;
    let at = camera.run(i64::try_from(RECENT).unwrap() + 1);
    assert_eq!(ms(camera.lateness.worst(at)), 0);
}

#[test]
fn what_is_remembered_is_bounded_in_number_and_in_time() {
    let mut camera = Camera::new(50, Duration::from_millis(600), Duration::ZERO);
    let at = camera.run(40);
    assert_eq!(camera.lateness.measured.len(), RECENT);
    assert_eq!(ms(camera.lateness.worst(at)), 600);
    assert_eq!(camera.lateness.worst(at + MEMORY + Duration::from_secs(1)), Duration::ZERO);
}

#[test]
fn a_source_that_restarted_is_not_read_as_a_stall() {
    // A camera reconnected: every picture from then on a second later than
    // its time says. The first keyframe after it is not "late" against the
    // pictures that follow it.
    let start = Instant::now();
    let mut late = KeyframeLateness::new(CLOCK);
    for n in 0..300i64 {
        let gap = if n >= 100 { Duration::from_secs(1) } else { Duration::ZERO };
        let at = start + FRAME * u32::try_from(n).unwrap() + gap;
        late.saw(n * STEP_TICKS, at, n % 50 == 0);
        assert_eq!(late.worst(at), Duration::ZERO, "picture {n}");
    }
}

#[test]
fn what_is_sent_at_once_on_connection_is_not_a_stall() {
    // The owner's cameras, and FFmpeg, on a new connection: seconds of
    // pictures sent several times faster than real time, so that each one is
    // less late than the one before. Read against the pictures after it
    // alone, a keyframe of that burst was a second and a half late and every
    // viewer was held at every start (bench RC5, 2026-12-08).
    let start = Instant::now();
    let mut late = KeyframeLateness::new(CLOCK);
    for n in 0..600u32 {
        // Two seconds of pictures at four times real time, then real time.
        let arrived = if n < 50 { FRAME * n / 4 } else { FRAME * n - FRAME * 150 / 4 };
        let at = start + arrived;
        late.saw(i64::from(n) * STEP_TICKS, at, n % 25 == 0);
        assert!(ms(late.worst(at)) < 1, "picture {n}: {:?}", late.worst(at));
    }
}

#[test]
fn a_keyframe_that_goes_back_in_time_is_ignored_and_odd_times_do_not_overflow() {
    let start = Instant::now();
    let mut late = KeyframeLateness::new(0);
    late.saw(i64::MAX, start, true);
    late.saw(i64::MIN, start, false);
    late.saw(0, start + FRAME, true);
    late.saw(i64::MAX, start, true);
    let _ = late.worst(start);
    late.saw(i64::MIN, start, true);
}
