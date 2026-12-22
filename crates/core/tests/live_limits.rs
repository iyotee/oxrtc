//! F21G2: the limits `Hub::set_limits` moves while the hub runs. A change is
//! read by what asks next; nothing running is cut by it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::{Codec, ConsumerTag, Event, HubError, LIVE_LIMITS, Limits, SubscribeError, Want};

fn tag() -> ConsumerTag {
    ConsumerTag::new("test")
}

async fn a_frame(sub: &mut oxrtc_core::Subscription) {
    loop {
        match tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.expect("timeout").expect("ended") {
            Event::Frame { .. } => return,
            Event::Tracks(_) | Event::Discontinuity => {}
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_consumer_limit_moves_both_ways_and_lowering_it_cuts_nobody() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, Script::gop(500)));
    let hub = hub_with(factory, Limits { max_consumers_per_stream: 2, ..limits() });
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut a = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let mut b = stream.subscribe(&Want::all(), tag()).await.unwrap();
    assert_eq!(stream.subscribe(&Want::all(), tag()).await.unwrap_err(), SubscribeError::TooManyConsumers);

    assert_eq!(
        hub.set_limits(&Limits { max_consumers_per_stream: 3, ..hub.limits().as_ref().clone() }),
        ["max_consumers_per_stream"]
    );
    let mut c = stream.subscribe(&Want::all(), tag()).await.expect("the raised limit admits a third");

    // Lowered under what is held: the three go on, the fourth is refused.
    hub.set_limits(&Limits { max_consumers_per_stream: 1, ..hub.limits().as_ref().clone() });
    assert_eq!(stream.snapshot().consumers.len(), 3);
    for sub in [&mut a, &mut b, &mut c] {
        a_frame(sub).await;
        assert!(!sub.eviction().is_cancelled(), "a lowered limit let a consumer go");
    }
    assert_eq!(stream.subscribe(&Want::all(), tag()).await.unwrap_err(), SubscribeError::TooManyConsumers);
}

#[tokio::test(start_paused = true)]
async fn the_stream_limit_refuses_the_next_stream_and_leaves_the_ones_held() {
    let factory = Arc::new(FakeFactory::default());
    for name in ["a", "b", "c"] {
        factory.add(name, Script::video(Codec::H264, Script::gop(5)));
    }
    let hub = hub_with(factory, Limits { max_streams: 2, ..limits() });
    hub.upsert("a", &["fake:a"]).unwrap();
    hub.upsert("b", &["fake:b"]).unwrap();
    assert_eq!(hub.upsert("c", &["fake:c"]).err(), Some(HubError::TooManyStreams));
    hub.set_limits(&Limits { max_streams: 3, ..hub.limits().as_ref().clone() });
    hub.upsert("c", &["fake:c"]).expect("the raised limit admits a third stream");
    hub.set_limits(&Limits { max_streams: 1, ..hub.limits().as_ref().clone() });
    assert_eq!(hub.len(), 3, "a lowered limit removed a stream");
    // Replacing one that exists is not a new stream.
    hub.upsert("a", &["fake:a"]).expect("replacing a stream is not creating one");
    assert_eq!(hub.upsert("d", &["fake:a"]).err(), Some(HubError::TooManyStreams));
}

#[tokio::test(start_paused = true)]
async fn a_changed_idle_grace_is_read_when_the_last_consumer_leaves() {
    let factory = Arc::new(FakeFactory::default());
    let fake = factory.add("cam", Script::video(Codec::H264, Script::gop(5_000)));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let preload = stream.preload(&Want::all()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(fake.active(), 1);

    let longer = Limits { idle_grace: Duration::from_secs(20), ..hub.limits().as_ref().clone() };
    assert_eq!(hub.set_limits(&longer), ["idle_grace"]);
    drop(preload);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(fake.active(), 1, "the source stopped before the grace that was set");
    tokio::time::sleep(Duration::from_secs(15)).await;
    assert_eq!(fake.active(), 0, "the source outlived the grace that was set");
}

#[tokio::test(start_paused = true)]
async fn only_the_live_limits_move_and_the_answer_names_them() {
    let hub = hub_with(Arc::new(FakeFactory::default()), limits());
    let before = hub.limits();
    let wanted = Limits {
        connect_timeout: Duration::from_secs(99),
        max_frame_bytes: 1,
        max_consumers_per_stream: 5,
        gop_cache_bytes: 123,
        ..before.as_ref().clone()
    };
    assert_eq!(hub.set_limits(&wanted), ["max_consumers_per_stream", "gop_cache_bytes"]);
    let after = hub.limits();
    assert_eq!((after.connect_timeout, after.max_frame_bytes), (before.connect_timeout, before.max_frame_bytes));
    assert_eq!((after.max_consumers_per_stream, after.gop_cache_bytes), (5, 123));
    assert!(hub.set_limits(&wanted).is_empty(), "the same limits twice changed something");
    // The snapshot taken before is the old one.
    assert_eq!(before.max_consumers_per_stream, limits().max_consumers_per_stream);
    // The list of names is the list the diff reports: one name per live field.
    let everything = Limits {
        max_streams: 7,
        max_consumers_per_stream: 7,
        idle_grace: Duration::from_secs(7),
        transcode_idle_grace: Duration::from_secs(7),
        live_queue: oxrtc_core::QueueBudget { max_bytes: 7, max_age: Duration::from_secs(7) },
        recorder_queue: oxrtc_core::QueueBudget { max_bytes: 8, max_age: Duration::from_secs(8) },
        gop_cache_bytes: 7,
        ..Limits::default()
    };
    assert_eq!(Limits::default().live_changes(&everything), LIVE_LIMITS);
}
