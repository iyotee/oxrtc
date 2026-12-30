use std::time::Duration;

use super::*;

fn sender(seconds: u32, rtp: u32) -> SenderInfo {
    SenderInfo { ntp_seconds: seconds, ntp_fraction: 0, rtp, at: std::time::Instant::now() }
}

#[tokio::test]
async fn the_first_track_keeps_its_arrival_and_the_second_is_placed_by_the_senders_clock() {
    let mut dating = Dating::default();
    let t0 = Instant::now();
    // Sound: RTP 48000 at NTP 1000 s. Its first frame has RTP time 48000.
    let sound = sender(1000, 48_000);
    assert_eq!(dating.received(0, Some(&sound), 48_000, 48_000, t0), t0);
    // Picture: RTP 90000 at NTP 1000 s; its first frame is at RTP 90000 + 3600,
    // 40 ms later by the sender's clock, though it arrived 300 ms after the sound.
    let picture = sender(1000, 90_000);
    let arrived = t0 + Duration::from_millis(300);
    let placed = dating.received(1, Some(&picture), 93_600, 90_000, arrived);
    assert_eq!(placed, t0 + Duration::from_millis(40));
}

#[tokio::test]
async fn a_picture_the_sender_made_before_the_sound_is_placed_before_it() {
    let mut dating = Dating::default();
    let t0 = Instant::now() + Duration::from_secs(1);
    dating.received(0, Some(&sender(1000, 0)), 0, 48_000, t0);
    // 100 ms earlier by the sender's clock.
    let placed =
        dating.received(1, Some(&sender(1000, 0)), 0u32.wrapping_sub(9000), 90_000, t0 + Duration::from_millis(5));
    assert_eq!(placed, t0 - Duration::from_millis(100));
}

#[tokio::test]
async fn a_track_without_a_report_or_with_an_impossible_distance_keeps_its_arrival() {
    let mut dating = Dating::default();
    let t0 = Instant::now();
    // No report: arrival, and not a reference.
    assert_eq!(dating.received(0, None, 0, 48_000, t0), t0);
    assert_eq!(dating.received(1, Some(&sender(1000, 0)), 0, 90_000, t0), t0);
    // A report an hour away from the reference.
    let later = t0 + Duration::from_millis(50);
    assert_eq!(dating.received(2, Some(&sender(4600, 0)), 0, 90_000, later), later);
}

#[tokio::test]
async fn only_the_first_frame_of_a_track_is_moved_and_never_into_the_future() {
    let mut dating = Dating::default();
    let t0 = Instant::now();
    dating.received(0, Some(&sender(1000, 0)), 0, 48_000, t0);
    let now = t0 + Duration::from_millis(10);
    // The sender's clock puts it 2 s after the sound but it only arrived 10 ms after.
    assert_eq!(dating.received(1, Some(&sender(1000, 0)), 180_000, 90_000, now), now);
    let again = now + Duration::from_millis(40);
    assert_eq!(dating.received(1, Some(&sender(1000, 0)), 183_600, 90_000, again), again);
}
