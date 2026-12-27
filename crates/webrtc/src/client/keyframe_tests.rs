#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

fn mid() -> Mid {
    Mid::from("v")
}

#[test]
fn the_first_request_is_due_at_once_and_repeats_every_second_until_a_picture() {
    let (mut k, t0) = (Keyframes::default(), Instant::now());
    assert!(k.take(mid(), t0, true).is_none(), "nothing wanted yet");
    k.want(mid(), t0);
    assert_eq!(k.take(mid(), t0, true), Some(KeyframeRequestKind::Pli));
    assert!(k.take(mid(), t0 + Duration::from_millis(900), true).is_none());
    assert_eq!(k.next_due(), Some(t0 + FAST_RETRY));
    assert_eq!(k.take(mid(), t0 + FAST_RETRY, true), Some(KeyframeRequestKind::Pli));
}

#[test]
fn a_fir_alternates_with_the_pli_from_the_third_attempt_where_the_answer_has_it() {
    let (mut k, t0) = (Keyframes::default(), Instant::now());
    k.want(mid(), t0);
    let mut kinds = Vec::new();
    let mut now = t0;
    while kinds.len() < 5 {
        if let Some(kind) = k.take(mid(), now, true) {
            kinds.push(kind);
        }
        now = k.next_due().unwrap();
    }
    use KeyframeRequestKind::{Fir, Pli};
    assert_eq!(kinds, vec![Pli, Pli, Fir, Pli, Fir]);

    let mut without = Keyframes::default();
    without.want(mid(), t0);
    let mut now = t0;
    for _ in 0..6 {
        assert_eq!(without.take(mid(), now, false), Some(Pli), "no ccm fir in the answer: only PLI");
        now = without.next_due().unwrap();
    }
}

#[test]
fn a_peer_that_never_answers_is_asked_more_slowly_but_still_asked() {
    let (mut k, t0) = (Keyframes::default(), Instant::now());
    k.want(mid(), t0);
    let mut now = t0;
    let mut gaps = Vec::new();
    for _ in 0..8 {
        assert!(k.take(mid(), now, false).is_some());
        let next = k.next_due().unwrap();
        gaps.push(next - now);
        now = next;
    }
    assert_eq!(gaps[..4], [FAST_RETRY; 4]);
    assert_eq!(gaps[4..], [SLOW_RETRY; 4]);
}

#[test]
fn a_picture_that_started_stops_the_requests_and_a_break_asks_again_at_once() {
    let (mut k, t0) = (Keyframes::default(), Instant::now());
    k.want(mid(), t0);
    assert!(k.take(mid(), t0, true).is_some());
    k.done(mid());
    assert!(k.next_due().is_none());
    // A break 100 ms after the request: the rate bound holds it back to 500 ms.
    let broke = t0 + Duration::from_millis(100);
    k.want(mid(), broke);
    assert!(k.take(mid(), broke, true).is_none());
    assert_eq!(k.take(mid(), t0 + MIN_GAP, true), Some(KeyframeRequestKind::Pli));
    // A break long after is answered at once, from the fast pace again.
    k.done(mid());
    let later = t0 + Duration::from_secs(60);
    k.want(mid(), later);
    assert_eq!(k.take(mid(), later, true), Some(KeyframeRequestKind::Pli));
    assert_eq!(k.next_due(), Some(later + FAST_RETRY));
}

#[test]
fn asking_again_while_waiting_does_not_restart_the_back_off() {
    let (mut k, t0) = (Keyframes::default(), Instant::now());
    k.want(mid(), t0);
    assert!(k.take(mid(), t0, true).is_some());
    let due = k.next_due();
    for i in 1..50 {
        k.want(mid(), t0 + Duration::from_millis(i));
    }
    assert_eq!(k.next_due(), due, "a stream of breaks is one request a second");
}

#[test]
fn a_storm_of_consumers_is_never_more_than_two_requests_a_second() {
    let (mut k, t0) = (Keyframes::default(), Instant::now());
    let mut sent = 0;
    let mut now = t0;
    // 10 s of consumers asking every 5 ms, each time as soon as the line may.
    while now < t0 + Duration::from_secs(10) {
        k.hurry(mid(), now);
        if k.take(mid(), now, true).is_some() {
            sent += 1;
            k.done(mid());
        }
        now += Duration::from_millis(5);
    }
    assert!(sent <= 20, "{sent} requests in 10 s");
    assert!(sent >= 19, "{sent} requests in 10 s: the bound is also a floor for a wanting line");
}

#[test]
fn a_line_with_no_stream_yet_is_tried_again_shortly_without_counting() {
    let (mut k, t0) = (Keyframes::default(), Instant::now());
    k.want(mid(), t0);
    assert!(k.take(mid(), t0, true).is_some());
    k.unsent(mid(), t0);
    assert_eq!(k.next_due(), Some(t0 + NO_STREAM_RETRY));
    for _ in 0..3 {
        let now = k.next_due().unwrap();
        assert_eq!(k.take(mid(), now, true), Some(KeyframeRequestKind::Pli), "still the first attempts");
        k.unsent(mid(), now);
    }
}

#[test]
fn lines_are_independent() {
    let (mut k, t0) = (Keyframes::default(), Instant::now());
    let (a, b) = (Mid::from("a"), Mid::from("b"));
    k.want(a, t0);
    assert!(k.take(b, t0, true).is_none());
    assert!(k.take(a, t0, true).is_some());
    k.want(b, t0);
    assert!(k.take(b, t0, true).is_some());
}
