#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::time::Duration;

use super::*;
use crate::talk_line::TalkLine;

fn pcma() -> TalkFormat {
    TalkFormat::new(Codec::Pcma, 8000, 1)
}

fn budget(max_bytes: usize, max_age: Duration) -> QueueBudget {
    QueueBudget { max_bytes, max_age }
}

fn frame(pts: i64, len: usize) -> TalkFrame {
    TalkFrame::new(pts, vec![0xd5; len])
}

#[test]
fn a_format_is_named_and_read_back() {
    assert_eq!(pcma().name(), "pcma/8000");
    assert_eq!(TalkFormat::new(Codec::Opus, 48_000, 2).name(), "opus/48000/2");
    assert_eq!(TalkFormat::parse("pcma/8000").unwrap(), pcma());
    assert_eq!(TalkFormat::parse("opus/48000/2").unwrap().channels, 2);
    assert_eq!(TalkFormat::parse(&TalkFormat::new(Codec::Pcmu, 16_000, 1).name()).unwrap().clock_rate, 16_000);
}

#[test]
fn a_format_name_that_is_not_audio_or_not_sane_is_refused() {
    for bad in [
        "",
        "pcma",
        "pcma/",
        "pcma/0",
        "pcma/8000/0",
        "pcma/8000/9",
        "pcma/8000/1/1",
        "pcma/99999999",
        "pcma/-8000",
        "h264/90000",
        "nope/8000",
        "pcma/8000/x",
    ] {
        assert!(TalkFormat::parse(bad).is_none(), "{bad:?}");
    }
    assert!(TalkFormat::parse(&format!("pcma/{}", "1".repeat(MAX_FORMAT_NAME))).is_none());
}

#[test]
fn the_same_sound_ignores_the_packet_duration_and_the_configuration() {
    let a = pcma().with_ptime(20).with_max_ptime(40);
    assert!(a.same_sound(&pcma()));
    assert!(!a.same_sound(&TalkFormat::new(Codec::Pcma, 16_000, 1)));
    assert!(!a.same_sound(&TalkFormat::new(Codec::Pcmu, 8000, 1)));
    assert!(!a.same_sound(&TalkFormat::new(Codec::Pcma, 8000, 2)));
}

#[test]
fn a_takeover_policy_is_named_and_read_back() {
    for policy in [TalkTakeover::Replace, TalkTakeover::Refuse] {
        assert_eq!(TalkTakeover::parse(policy.as_str()), Some(policy));
    }
    assert_eq!(TalkTakeover::parse("both"), None);
    assert_eq!(TalkTakeover::default(), TalkTakeover::Replace);
}

#[test]
fn the_defaults_are_the_plan_s() {
    let limits = TalkLimits::default();
    assert_eq!(limits.max_total, 8);
    assert_eq!(limits.queue.max_bytes, 64 * 1024);
    assert_eq!(limits.queue.max_age, Duration::from_millis(500));
    assert_eq!(limits.max_duration_live, Duration::from_secs(1800));
    assert_eq!(limits.max_duration_play, Duration::from_secs(3600));
    assert_eq!(limits.idle_timeout, Duration::from_secs(20));
    assert_eq!(limits.open_timeout, Duration::from_secs(10));
    assert_eq!(limits.takeover, TalkTakeover::Replace);
}

#[tokio::test(start_paused = true)]
async fn a_line_delivers_in_order_and_ends_when_closed_and_drained() {
    let (line, rx) = TalkLine::channel(budget(64 * 1024, Duration::from_secs(5)));
    for i in 0..5 {
        line.send(frame(i, 160)).unwrap();
    }
    assert_eq!(line.stats().queued_frames, 5);
    drop(line);
    for i in 0..5 {
        assert_eq!(rx.recv().await.unwrap().pts, i);
    }
    assert!(rx.recv().await.is_none());
    assert!(rx.is_drained());
}

#[tokio::test(start_paused = true)]
async fn a_line_over_its_bytes_loses_its_oldest_frames_and_counts_them() {
    let cost = 160 + crate::queue::ITEM_OVERHEAD;
    let (line, rx) = TalkLine::channel(budget(cost * 3, Duration::from_secs(60)));
    for i in 0..10 {
        line.send(frame(i, 160)).unwrap();
    }
    let stats = line.stats();
    assert_eq!(stats.queued_frames, 3);
    assert!(stats.queued_bytes <= cost * 3);
    assert_eq!(stats.dropped, 7);
    assert_eq!(stats.frames, 10);
    assert_eq!(rx.recv().await.unwrap().pts, 7, "the newest three are kept");
}

#[tokio::test(start_paused = true)]
async fn a_frame_that_waited_past_the_age_bound_is_dropped_not_sent_late() {
    let (line, rx) = TalkLine::channel(budget(64 * 1024, Duration::from_millis(500)));
    line.send(frame(0, 160)).unwrap();
    line.send(frame(1, 160)).unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    line.send(frame(2, 160)).unwrap();
    assert_eq!(line.stats().queued_frames, 1, "the sender sheds what is too old");
    tokio::time::sleep(Duration::from_millis(600)).await;
    // The receiver too: nothing stale is read.
    let late = tokio::time::timeout(Duration::from_millis(10), rx.recv()).await;
    assert!(late.is_err(), "the stale frame is not delivered");
    assert_eq!(line.stats().dropped, 3);
}

#[tokio::test(start_paused = true)]
async fn a_frame_larger_than_the_whole_queue_and_an_empty_one_are_refused() {
    let (line, _rx) = TalkLine::channel(budget(1024, Duration::from_secs(1)));
    assert!(matches!(line.send(frame(0, 2000)), Err(TalkSendError::TooLarge { .. })));
    assert!(matches!(line.send(TalkFrame::new(0, Vec::new())), Err(TalkSendError::Empty)));
    assert_eq!(line.stats().queued_frames, 0);
}

#[tokio::test(start_paused = true)]
async fn a_receiver_that_goes_ends_the_line_for_its_sender() {
    let (line, rx) = TalkLine::channel(budget(1024, Duration::from_secs(1)));
    drop(rx);
    assert_eq!(line.ended().await, TalkError::Stopped);
    assert!(matches!(line.send(frame(0, 10)), Err(TalkSendError::Ended(TalkError::Stopped))));
}

#[tokio::test(start_paused = true)]
async fn the_first_reason_a_line_ended_for_is_kept() {
    let (line, rx) = TalkLine::channel(budget(1024, Duration::from_secs(1)));
    rx.end(TalkError::Auth);
    rx.end(TalkError::Stopped);
    assert_eq!(line.end_reason(), Some(TalkError::Auth));
    assert_eq!(line.ended().await, TalkError::Auth);
}

#[tokio::test(start_paused = true)]
async fn closing_a_line_lets_the_receiver_read_what_was_queued_first() {
    let (line, rx) = TalkLine::channel(budget(64 * 1024, Duration::from_secs(5)));
    line.send(frame(0, 160)).unwrap();
    line.close();
    assert!(matches!(line.send(frame(1, 160)), Err(TalkSendError::Ended(TalkError::Stopped))));
    assert_eq!(rx.recv().await.unwrap().pts, 0);
    assert!(rx.recv().await.is_none());
}

mod props {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        /// Whatever a request or a file puts in a format name, reading it never
        /// panics, and a name that is read names the sound it was read as.
        #[test]
        fn a_format_name_is_read_without_a_panic_and_roundtrips(name in "\\PC{0,80}") {
            if let Some(format) = TalkFormat::parse(&name) {
                prop_assert!(format.channels >= 1 && format.channels <= 8);
                prop_assert!(format.clock_rate >= 1 && format.clock_rate <= 192_000);
                let again = TalkFormat::parse(&format.name()).unwrap();
                prop_assert!(again.same_sound(&format));
            }
        }

        #[test]
        fn every_codec_rate_and_channel_count_in_range_roundtrips(rate in 1u32..=192_000, channels in 1u16..=8) {
            let format = TalkFormat::new(Codec::Opus, rate, channels);
            let read = TalkFormat::parse(&format.name()).unwrap();
            prop_assert_eq!(read, format);
        }

        /// A line never holds more than its bound, whatever is sent and when.
        #[test]
        fn a_line_never_holds_more_than_its_bound(sizes in proptest::collection::vec(1usize..400, 1..200), cap in 600usize..4000) {
            let (line, _rx) = TalkLine::channel(budget(cap, Duration::from_secs(3600)));
            for (i, size) in sizes.into_iter().enumerate() {
                let _ = line.send(frame(i64::try_from(i).unwrap_or(0), size));
                prop_assert!(line.stats().queued_bytes <= cap);
            }
        }
    }
}
