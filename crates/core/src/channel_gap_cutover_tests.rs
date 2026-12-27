//! The switch from the slate to the source and back (F24A3): the last picture
//! of the slate runs its course, the tracks of one run share an origin, a
//! shape that changes is told once, and a consumer that joins or falls behind
//! during a slate is served as it is during a live run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::time::Duration;

use super::tests::{LIVE, SLATE, Seen, attach, channel, live_frame, marks, read, slate_frame, sound, video};
use super::*;
use crate::media::Codec;
use crate::queue::{ITEM_OVERHEAD, QueueBudget};

fn times(seen: &[Seen], mark: u8) -> Vec<i64> {
    seen.iter()
        .filter_map(|s| match s {
            Seen::Frame(_, _, m, time) if *m == mark => Some(*time),
            _ => None,
        })
        .collect()
}

async fn wait(ms: u64) {
    tokio::time::advance(Duration::from_millis(ms)).await;
}

#[tokio::test(start_paused = true)]
async fn the_slates_last_picture_runs_its_course_before_the_source_takes_over() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin(vec![video()]).unwrap();
    for n in 0..3 {
        channel.gap_publish(slate_frame(0, n * 9000, n == 0)).unwrap();
        if n < 2 {
            wait(100).await;
        }
    }
    // The source's keyframe comes 30 ms after the slate's last picture, which lasts 100 ms.
    wait(30).await;
    channel.set_tracks(vec![video()]).unwrap();
    channel.publish(live_frame(0, 777, true)).unwrap();
    let seen = read(&queue).await;
    assert_eq!(times(&seen, SLATE), vec![0, 9000, 18000]);
    assert_eq!(times(&seen, LIVE), vec![27_000], "the last picture ran to 300 ms: {seen:?}");
}

#[tokio::test(start_paused = true)]
async fn a_source_that_comes_after_the_picture_is_over_is_not_put_off() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin(vec![video()]).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    wait(100).await;
    channel.gap_publish(slate_frame(0, 9000, false)).unwrap();
    wait(400).await;
    channel.set_tracks(vec![video()]).unwrap();
    channel.publish(live_frame(0, 5, true)).unwrap();
    assert_eq!(times(&read(&queue).await, LIVE), vec![500 * 90]);
}

#[tokio::test(start_paused = true)]
async fn a_slow_slate_is_waited_for_by_no_more_than_the_bound() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin(vec![video()]).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    wait(1000).await;
    channel.gap_publish(slate_frame(0, 90_000, true)).unwrap();
    wait(100).await;
    channel.set_tracks(vec![video()]).unwrap();
    channel.publish(live_frame(0, 5, true)).unwrap();
    // The picture lasts a second, the source is put off by 250 ms at most.
    assert_eq!(times(&read(&queue).await, LIVE), vec![1350 * 90]);
}

#[tokio::test(start_paused = true)]
async fn every_track_of_the_slate_shares_one_origin_whatever_the_moment_it_was_polled() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin(vec![video(), sound()]).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    wait(7).await;
    channel.gap_publish(slate_frame(1, 0, true)).unwrap();
    wait(93).await;
    channel.gap_publish(slate_frame(0, 9000, false)).unwrap();
    channel.gap_publish(slate_frame(1, 4800, true)).unwrap();
    let seen = read(&queue).await;
    let at = |track: u8, nth: usize| {
        seen.iter()
            .filter_map(|s| match s {
                Seen::Frame(t, _, _, time) if *t == track => Some(*time),
                _ => None,
            })
            .nth(nth)
            .unwrap()
    };
    assert_eq!((at(0, 0), at(1, 0)), (0, 0), "the sound and the picture start together");
    assert_eq!((at(0, 1), at(1, 1)), (9000, 4800), "and keep their pace: 100 ms each");
}

#[tokio::test(start_paused = true)]
async fn the_sound_that_came_before_the_keyframe_keeps_its_offset_across_the_cutover() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin(vec![video()]).unwrap();
    for n in 0..3 {
        channel.gap_publish(slate_frame(0, n * 9000, n == 0)).unwrap();
        wait(100).await;
    }
    // t = 300 ms: the picture's last frame (at 200 ms) ran to 300 ms. The
    // sound arrives now, its picture's keyframe 20 ms later.
    channel.set_tracks(vec![video(), sound()]).unwrap();
    channel.publish(live_frame(1, 0, true)).unwrap();
    wait(20).await;
    channel.publish(live_frame(0, 0, true)).unwrap();
    let seen = read(&queue).await;
    let sound_at = seen.iter().find(|s| matches!(s, Seen::Frame(1, ..))).map(time_of).unwrap();
    let video_at = seen.iter().find(|s| matches!(s, Seen::Frame(0, _, LIVE, _))).map(time_of).unwrap();
    // Already at 300 ms: no shift, and the 20 ms between them are theirs.
    assert_eq!(sound_at, 300 * 48);
    assert_eq!(video_at, 320 * 90);
}

fn time_of(seen: &Seen) -> i64 {
    match seen {
        Seen::Frame(_, _, _, time) => *time,
        _ => 0,
    }
}

#[tokio::test(start_paused = true)]
async fn the_sound_and_the_picture_are_put_off_by_the_same_amount_when_the_slate_has_not_run_out() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin(vec![video()]).unwrap();
    for n in 0..3 {
        channel.gap_publish(slate_frame(0, n * 9000, n == 0)).unwrap();
        if n < 2 {
            wait(100).await;
        }
    }
    // t = 200 ms, the last picture runs to 300 ms: both are moved by 50 ms.
    wait(50).await;
    channel.set_tracks(vec![video(), sound()]).unwrap();
    channel.publish(live_frame(1, 0, true)).unwrap();
    wait(20).await;
    channel.publish(live_frame(0, 0, true)).unwrap();
    let seen = read(&queue).await;
    let sound_at = seen.iter().find(|s| matches!(s, Seen::Frame(1, ..))).map(time_of).unwrap();
    let video_at = seen.iter().find(|s| matches!(s, Seen::Frame(0, _, LIVE, _))).map(time_of).unwrap();
    assert_eq!(sound_at, 300 * 48);
    assert_eq!(video_at, 320 * 90, "the sound came 20 ms before the keyframe, and still does");
}

#[tokio::test(start_paused = true)]
async fn a_shape_that_changes_is_told_once_and_a_sound_that_is_gone_ends_with_the_list() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin(vec![video(), sound()]).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    channel.gap_publish(slate_frame(1, 0, true)).unwrap();
    wait(100).await;
    channel.set_tracks(vec![TrackInfo::video(Codec::H265)]).unwrap();
    channel.publish(live_frame(0, 0, true)).unwrap();
    wait(40).await;
    channel.publish(live_frame(0, 3600, false)).unwrap();
    let seen = read(&queue).await;
    let lists: Vec<&Seen> = seen.iter().filter(|s| matches!(s, Seen::Tracks(_))).collect();
    assert_eq!(lists, vec![&Seen::Tracks("va".into()), &Seen::Tracks("v".into())]);
    let (tracks, _gop, _queue) = attach(&channel);
    let tracks = tracks.unwrap();
    assert_eq!(tracks[0].codec, Codec::H265);
    assert_eq!(tracks.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_consumer_that_joins_during_a_slate_starts_at_the_slates_keyframe_at_once() {
    let channel = channel();
    channel.gap_begin(vec![video()]).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    wait(100).await;
    channel.gap_publish(slate_frame(0, 9000, false)).unwrap();
    let (tracks, gop, _queue) = attach(&channel);
    assert!(tracks.is_some());
    assert_eq!(gop.len(), 2);
    assert!(gop[0].keyframe && gop.iter().all(|f| f.data.last() == Some(&SLATE)));
}

#[tokio::test(start_paused = true)]
async fn a_consumer_that_joins_after_the_cutover_gets_the_live_keyframe_and_none_of_the_slate() {
    let channel = channel();
    channel.gap_begin(vec![video()]).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    channel.gap_publish(slate_frame(0, 9000, false)).unwrap();
    wait(200).await;
    channel.set_tracks(vec![video()]).unwrap();
    channel.publish(live_frame(0, 0, true)).unwrap();
    let (_, gop, _queue) = attach(&channel);
    assert_eq!(gop.len(), 1);
    assert!(gop[0].keyframe && gop[0].data.last() == Some(&LIVE));
}

#[tokio::test(start_paused = true)]
async fn a_consumer_that_joins_while_the_cutover_is_held_gets_the_slate_and_then_the_live_keyframe_once() {
    let channel = channel();
    channel.gap_begin_for(vec![video()], Duration::from_millis(500)).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    wait(100).await;
    channel.set_tracks(vec![video()]).unwrap();
    channel.publish(live_frame(0, 0, true)).unwrap();
    let (_, gop, queue) = attach(&channel);
    assert!(gop.iter().all(|f| f.data.last() == Some(&SLATE)), "the live keyframe waits for the minimum");
    wait(450).await;
    channel.gap_release();
    let seen = read(&queue).await;
    assert_eq!(marks(&seen), vec![LIVE], "the live keyframe once, after the list that announces it: {seen:?}");
    assert_eq!(seen.iter().filter(|s| matches!(s, Seen::Tracks(_))).count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_slow_consumer_loses_slate_frames_like_live_ones_and_resumes_at_a_slate_keyframe() {
    let channel = channel();
    let budget = QueueBudget { max_bytes: 4 * (8 + ITEM_OVERHEAD), max_age: Duration::from_secs(60) };
    let (_, _, queue) = channel.attach(budget, None);
    channel.gap_begin(vec![video()]).unwrap();
    for n in 0..23 {
        channel.gap_publish(slate_frame(0, n * 9000, n % 5 == 0)).unwrap();
        wait(100).await;
    }
    let seen = read(&queue).await;
    let first = seen.iter().position(|s| matches!(s, Seen::Frame(..))).unwrap();
    assert!(seen[..first].contains(&Seen::Discontinuity), "the loss is told: {seen:?}");
    assert!(matches!(seen[first], Seen::Frame(0, true, SLATE, _)), "it resumes on a keyframe: {seen:?}");
    // And the cutover reaches it all the same.
    channel.set_tracks(vec![video()]).unwrap();
    channel.publish(live_frame(0, 0, true)).unwrap();
    let rest = read(&queue).await;
    assert_eq!(marks(&rest), vec![LIVE]);
}

#[tokio::test(start_paused = true)]
async fn a_source_that_fails_again_within_the_wait_drops_what_was_held_and_the_slate_goes_on() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin_for(vec![video()], Duration::from_millis(500)).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    wait(100).await;
    channel.set_tracks(vec![video()]).unwrap();
    channel.publish(live_frame(0, 0, true)).unwrap();
    wait(40).await;
    channel.publish(live_frame(0, 3600, false)).unwrap();
    // The source drops again: a new attempt.
    channel.reset();
    wait(100).await;
    channel.gap_publish(slate_frame(0, 9000, false)).unwrap();
    wait(500).await;
    channel.gap_release();
    assert!(channel.gap_active(), "nothing waits for the minimum any more");
    channel.gap_publish(slate_frame(0, 18_000, false)).unwrap();
    let seen = read(&queue).await;
    assert!(!marks(&seen).contains(&LIVE), "no frame of the failed return was shown: {seen:?}");
    assert_eq!(marks(&seen), vec![SLATE, SLATE, SLATE]);
    // The next return, after the minimum, takes over at its keyframe.
    channel.set_tracks(vec![video()]).unwrap();
    channel.publish(live_frame(0, 0, true)).unwrap();
    assert!(!channel.gap_active());
    assert_eq!(marks(&read(&queue).await), vec![LIVE]);
}

#[tokio::test(start_paused = true)]
async fn a_source_that_returns_during_the_minimum_takes_over_when_it_has_passed_with_no_frame_twice() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin_for(vec![video()], Duration::from_millis(300)).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    wait(50).await;
    channel.set_tracks(vec![video()]).unwrap();
    channel.publish(live_frame(0, 0, true)).unwrap();
    wait(40).await;
    channel.publish(live_frame(0, 3600, false)).unwrap();
    wait(260).await;
    channel.gap_release();
    let seen = read(&queue).await;
    assert_eq!(marks(&seen), vec![SLATE, LIVE, LIVE]);
    let live = times(&seen, LIVE);
    assert!(live[0] < live[1] && live[0] > times(&seen, SLATE)[0], "{seen:?}");
    assert!(!channel.gap_active());
}

#[tokio::test(start_paused = true)]
async fn the_sound_held_for_two_seconds_does_not_cost_the_keyframe_that_waits_for_the_minimum() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin_for(vec![video(), sound()], Duration::from_secs(3)).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    channel.gap_publish(slate_frame(1, 0, true)).unwrap();
    channel.set_tracks(vec![video(), sound()]).unwrap();
    // The camera joined in the middle of its group: sound for 2.4 s, no keyframe.
    for n in 0..60 {
        channel.publish(live_frame(1, n * 1920, true)).unwrap();
        wait(40).await;
    }
    channel.publish(live_frame(0, 0, true)).unwrap();
    wait(700).await;
    channel.publish(live_frame(0, 3600, false)).unwrap();
    let seen = read(&queue).await;
    assert!(!channel.gap_active(), "the keyframe that waited for the minimum makes the cutover");
    assert!(
        seen.iter().any(|s| matches!(s, Seen::Frame(0, true, LIVE, _))),
        "the live keyframe was lost with the sound that aged beside it: {seen:?}"
    );
}
