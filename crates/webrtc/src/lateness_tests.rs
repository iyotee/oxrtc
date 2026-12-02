#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

/// 90 kHz, 25 pictures a second.
const CLOCK: u32 = 90_000;
const STEP_TICKS: i64 = 3600;
const FRAME: Duration = Duration::from_millis(40);

/// A camera of 25 pictures a second and a keyframe every `group` pictures,
/// seen from the session: `stall` is how long each keyframe is held up by the
/// camera, the pictures behind it coming at once as a link catching up
/// delivers them, `jitter` how far a picture's arrival strays from its
/// time, by turns before and after.
struct Camera {
    lateness: Lateness,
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
            lateness: Lateness::new(CLOCK),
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

#[test]
fn a_regular_source_is_never_held() {
    // L01's camera: a keyframe a second, pictures a little uneven.
    let mut camera = Camera::new(25, Duration::ZERO, Duration::from_millis(20));
    for _ in 0..200 {
        let at = camera.picture();
        assert_eq!(camera.lateness.hold(at, MAX_HOLD), None, "no stall measured: no hold, no extension");
    }
    assert_eq!((camera.lateness.late, camera.lateness.highest()), (0, Duration::ZERO));
}

#[test]
fn a_stall_under_the_threshold_is_not_held_for() {
    let mut camera = Camera::new(160, Duration::from_millis(250), Duration::from_millis(10));
    let at = camera.run(6);
    assert_eq!(camera.lateness.hold(at, MAX_HOLD), None, "250 ms of a keyframe is the browser's own buffer's");
}

#[test]
fn a_keyframe_late_by_more_than_the_threshold_holds_the_picture_as_long() {
    let mut camera = Camera::new(160, Duration::from_millis(420), Duration::ZERO);
    let at = camera.run(4);
    let hold = camera.lateness.hold(at, MAX_HOLD).unwrap();
    assert_eq!(hold, Duration::from_millis(400), "420 ms late, a whole number of 50 ms below it: {hold:?}");
    assert!(camera.lateness.late >= 2);
}

#[test]
fn the_hold_never_goes_beyond_the_owners_half_second() {
    for stall in [510, 900, 5000] {
        let mut camera = Camera::new(160, Duration::from_millis(stall), Duration::ZERO);
        let at = camera.run(4);
        assert_eq!(camera.lateness.hold(at, MAX_HOLD), Some(MAX_HOLD), "a {stall} ms stall");
    }
}

#[test]
fn the_first_late_keyframe_a_session_reads_holds_without_waiting_for_the_next() {
    // A session that comes in the middle of a group reads the cached group:
    // a late keyframe and the pictures behind it. One is enough.
    let mut camera = Camera::new(160, Duration::from_millis(700), Duration::ZERO);
    let mut at = camera.start;
    for _ in 0..190 {
        at = camera.picture();
    }
    assert_eq!(
        camera.lateness.hold(at, MAX_HOLD),
        Some(Duration::from_millis(500)),
        "the burst behind the keyframe is over"
    );
}

#[test]
fn a_hold_ends_when_the_latest_keyframes_are_on_time_and_goes_back_to_zero_not_to_none() {
    let mut camera = Camera::new(25, Duration::from_millis(600), Duration::ZERO);
    let at = camera.run(6);
    assert_eq!(camera.lateness.hold(at, MAX_HOLD), Some(Duration::from_millis(500)), "late: held");
    // The camera recovers: its keyframes come on time.
    camera.stall = Duration::ZERO;
    camera.backlog = Duration::ZERO;
    let mut at = at;
    for _ in 0..(RECENT as i64 * 25) {
        at = camera.picture();
    }
    assert_eq!(
        camera.lateness.hold(at, MAX_HOLD),
        Some(Duration::from_millis(500)),
        "the last of the late ones is still among the latest"
    );
    for _ in 0..50 {
        at = camera.picture();
    }
    assert_eq!(
        camera.lateness.hold(at, MAX_HOLD),
        Some(Duration::ZERO),
        "{RECENT} keyframes on time: zero, sent so that the browser comes down"
    );
    assert_eq!(camera.lateness.highest(), Duration::from_millis(500));
}

#[test]
fn what_is_remembered_is_bounded_in_number_and_in_time() {
    let mut camera = Camera::new(25, Duration::from_millis(600), Duration::ZERO);
    let at = camera.run(500);
    assert_eq!(camera.lateness.hold(at, MAX_HOLD), Some(MAX_HOLD));
    assert_eq!(camera.lateness.measured.len(), RECENT, "{} kept", camera.lateness.measured.len());
    // A minute and more later nothing is held for them any longer.
    let later = camera.start + Duration::from_secs(500 * 25 / 25 + 100);
    assert_eq!(camera.lateness.hold(later, MAX_HOLD), Some(Duration::ZERO));
}

#[test]
fn a_source_that_restarted_is_not_read_as_a_stall() {
    // The hub's timeline anchored again: every picture after the restart is
    // 3 s later than the clock said before, for good.
    let mut camera = Camera::new(25, Duration::ZERO, Duration::ZERO);
    let mut at = camera.run(10);
    let jump = Duration::from_secs(3);
    for n in 250..600i64 {
        at = camera.start + FRAME * u32::try_from(n).unwrap() + jump;
        camera.lateness.saw(n * STEP_TICKS, at, n % 25 == 0);
    }
    assert_eq!(camera.lateness.hold(at, MAX_HOLD), None, "the pictures after the keyframe are as late as it");
}

#[test]
fn a_keyframe_that_goes_back_in_time_is_ignored_and_odd_times_do_not_overflow() {
    let mut lateness = Lateness::new(CLOCK);
    let now = Instant::now();
    lateness.saw(0, now, true);
    lateness.saw(-5, now, true);
    lateness.saw(i64::MAX, now, false);
    lateness.saw(i64::MIN, now - Duration::from_secs(1), true);
    lateness.saw(i64::MAX, now, true);
    let _ = Lateness::new(0).hold(now, MAX_HOLD);
    assert_eq!(lateness.hold(now, MAX_HOLD), None);
}

#[test]
fn the_sessions_own_bound_lowers_the_hold_and_zero_turns_it_off() {
    let mut camera = Camera::new(160, Duration::from_millis(700), Duration::ZERO);
    let at = camera.run(4);
    assert_eq!(camera.lateness.hold(at, Duration::from_millis(200)), Some(Duration::from_millis(200)));
    assert_eq!(camera.lateness.hold(at, MAX_HOLD * 4), Some(MAX_HOLD), "never past the owner's half second");
    let mut off = Camera::new(160, Duration::from_millis(700), Duration::ZERO);
    let at = off.run(4);
    assert_eq!(off.lateness.hold(at, Duration::ZERO), None, "off: nothing asked of the browser, no extension");
}
