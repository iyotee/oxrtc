//! The operator's maintenance slate (F24A4, `Hub::force_gap`): on a healthy
//! source, with its own text and an end, seen in the snapshot, lifted with no
//! reader dropped; scripted sources, the paused clock, the fake maker of
//! `common::gap`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::gap::{config, first, gap_hub, is_live, is_slate, last, watch};
use common::{FakeFactory, Script, limits};
use oxrtc_core::{Codec, ConsumerTag, GapCause, GapForce, Want};
use tokio::time::Instant;

const MS: Duration = Duration::from_millis(1);

fn ms(n: u64) -> Duration {
    MS * u32::try_from(n).unwrap()
}

fn healthy() -> Arc<FakeFactory> {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, (0..40).flat_map(|_| Script::gop(25)).collect()));
    factory
}

fn force(text: Option<&str>, lasts: Option<u64>) -> Option<GapForce> {
    Some(GapForce { text: text.map(str::to_owned), lasts: lasts.map(Duration::from_secs) })
}

#[tokio::test(start_paused = true)]
async fn a_forced_slate_on_a_healthy_source_is_shown_with_its_text_and_lifted_with_no_reader_dropped() {
    let (hub, maker) = gap_hub(healthy(), limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let start = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    assert!(hub.forced_gap("cam").is_none());
    let before = watch(&mut sub, start, ms(1000)).await;
    assert!(is_live(&before.last().unwrap().1) && first(&before, is_slate).is_none());
    assert!(stream.snapshot().online() && stream.snapshot().sources[0].gap.is_none());

    hub.force_gap("cam", force(Some("BACK AT 5"), None)).unwrap();
    let during = watch(&mut sub, start, ms(1500)).await;
    assert!(first(&during, is_slate).is_some(), "the slate reaches the reader: {during:?}");
    assert_eq!(maker.causes(), vec![GapCause::Forced]);
    assert_eq!(maker.requests.lock().unwrap()[0].config.text.forced.as_deref(), Some("BACK AT 5"));
    let shown = stream.snapshot();
    let gap = shown.sources[0].gap.clone().expect("the listing says so");
    assert!(gap.active && gap.cause == GapCause::Forced && gap.since.is_some());
    assert!(gap.frames > 0 && gap.runs == 1 && gap.forced.is_some_and(|f| f.text.as_deref() == Some("BACK AT 5")));
    // The source is healthy under it: still online, and its own counters are its own.
    assert!(shown.online() && shown.available());
    assert_eq!(hub.gaps_running(), 1);

    hub.force_gap("cam", None).unwrap();
    let after = watch(&mut sub, start, ms(2500)).await;
    let slate_ends = last(&after, is_slate).unwrap();
    let live_back = first(&after.iter().filter(|(at, _)| *at > slate_ends).cloned().collect::<Vec<_>>(), is_live);
    assert!(live_back.is_some(), "the source takes over again, same reader: {after:?}");
    assert!(stream.snapshot().sources[0].gap.is_none() && hub.forced_gap("cam").is_none());
    assert_eq!(hub.gaps_running(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_forced_slate_ends_by_itself_after_its_time_and_a_second_request_replaces_the_timer() {
    let (hub, _) = gap_hub(healthy(), limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let start = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    hub.force_gap("cam", force(None, Some(3))).unwrap();
    let until = hub.forced_gap("cam").and_then(|f| f.until).expect("it has an end");
    assert!(until > std::time::SystemTime::now());
    // Asked again with a longer time before the first is up: the first timer is gone.
    tokio::time::sleep(Duration::from_secs(2)).await;
    hub.force_gap("cam", force(None, Some(5))).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(hub.forced_gap("cam").is_some(), "the first timer would have lifted it by now");
    let events = watch(&mut sub, start, ms(4000)).await;
    assert!(hub.forced_gap("cam").is_none(), "the second timer lifted it");
    assert!(first(&events, is_slate).is_some());
    assert!(last(&events, is_live).unwrap() > last(&events, is_slate).unwrap());
}

#[tokio::test(start_paused = true)]
async fn a_forced_slate_is_refused_with_its_reason_and_changes_nothing() {
    let (hub, _) = gap_hub(healthy(), limits());
    hub.upsert("cam", &["fake:cam"]).unwrap();
    for (bad, why) in [
        (force(Some(&"x".repeat(257)), None), "256"),
        (force(Some("a\u{7}b"), None), "control"),
        (force(None, Some(0)), "1 second"),
        (force(None, Some(24 * 3600 + 1)), "24 hours"),
    ] {
        let error = hub.force_gap("cam", bad).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
        assert!(hub.forced_gap("cam").is_none());
    }
    assert!(hub.force_gap("nope", force(None, None)).unwrap_err().to_string().contains("unknown stream"));
    // Lifting what is not set is no error.
    hub.force_gap("cam", None).unwrap();
    hub.force_gap("nope", None).unwrap();
    // A line break is part of a text; a text of 256 bytes is allowed.
    hub.force_gap("cam", force(Some("two\nlines"), None)).unwrap();
    hub.force_gap("cam", force(Some(&"y".repeat(256)), Some(60))).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_forced_slate_on_a_stream_with_no_section_uses_the_default_and_goes_with_the_stream() {
    let (hub, maker) = gap_hub(healthy(), limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    assert!(hub.gap_config("cam").is_none());
    hub.force_gap("cam", force(None, None)).unwrap();
    assert!(hub.gap_config("cam").is_some(), "the default makes it");
    let start = Instant::now();
    // Set before any reader: nothing runs until one comes; the listing says it is set.
    assert_eq!(maker.opened(), 0);
    let shown = stream.snapshot().sources[0].gap.clone().expect("set, not running");
    assert!(!shown.active && shown.forced.is_some());
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    let events = watch(&mut sub, start, ms(1500)).await;
    assert!(first(&events, is_slate).is_some() && maker.causes() == vec![GapCause::Forced]);
    assert!(hub.remove("cam"));
    assert!(hub.forced_gap("cam").is_none(), "a stream made again under the name is not forced");
    assert!(hub.gap_config("cam").is_none());
}

#[tokio::test(start_paused = true)]
async fn an_away_source_is_not_online_and_its_slate_makes_it_available() {
    let factory = Arc::new(FakeFactory::default());
    let (hub, _) = gap_hub(factory, limits());
    let stream = hub.upsert("cam", &["dead:unreach"]).unwrap();
    hub.set_gap("cam", Some(config(300, 500))).unwrap();
    assert!(!stream.snapshot().online() && !stream.snapshot().available());
    let start = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    let events = watch(&mut sub, start, ms(1000)).await;
    assert!(first(&events, is_slate).is_some());
    let shown = stream.snapshot();
    assert!(!shown.online() && shown.available(), "{shown:?}");
    let gap = shown.sources[0].gap.clone().unwrap();
    assert!(gap.active && gap.cause != GapCause::Forced && gap.forced.is_none());
}

/// The camera was read a moment ago, its source still runs with its cached group: a
/// reader that arrives under a maintenance slate is given none of it.
#[tokio::test(start_paused = true)]
async fn a_reader_that_arrives_under_a_maintenance_slate_is_never_shown_the_camera() {
    let (hub, _) = gap_hub(healthy(), limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let start = Instant::now();
    let mut first_reader = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    let seen = watch(&mut first_reader, start, ms(1500)).await;
    assert!(first(&seen, is_live).is_some());
    drop(first_reader);
    hub.force_gap("cam", force(None, None)).unwrap();
    tokio::time::sleep(ms(300)).await;
    let mut late = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    let seen = watch(&mut late, start, ms(3000)).await;
    assert!(first(&seen, is_slate).is_some(), "{seen:?}");
    assert!(first(&seen, is_live).is_none(), "the camera under its maintenance: {seen:?}");
}

/// A stream whose own slate is a picture (not played yet) still says the
/// operator's words under maintenance: the picture would leave the camera shown.
#[tokio::test(start_paused = true)]
async fn a_maintenance_slate_is_made_of_words_whatever_the_streams_own_slate_is() {
    let (hub, maker) = gap_hub(healthy(), limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut own = config(2000, 500);
    own.image = Some(bytes::Bytes::from_static(b"\x89PNG"));
    hub.set_gap("cam", Some(own)).unwrap();
    hub.force_gap("cam", force(None, None)).unwrap();
    let start = Instant::now();
    let mut reader = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    watch(&mut reader, start, ms(1500)).await;
    let requests = maker.requests.lock().unwrap();
    assert!(requests[0].config.image.is_none() && requests[0].config.file.is_none());
}
