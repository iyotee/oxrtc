//! A reader and the sources of its stream being replaced ([`Hub::upsert`]): it
//! stays while the new ones are not reachable yet, follows a second change
//! made while it was still choosing, and is ended only when what the new ones
//! hold is not what it reads.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::{Codec, ConsumerTag, Event, Hub, MediaWant, SubEnd, Subscription, Want};

fn h264() -> Want {
    Want { video: MediaWant::OneOf(vec![Codec::H264]), audio: MediaWant::Skip, data: MediaWant::Skip }
}

/// A camera, a second one that never answers, and a third of another codec.
fn setup() -> Arc<Hub> {
    let factory = Arc::new(FakeFactory::default());
    factory.add("camera", Script::video(Codec::H264, Script::gop(5_000)));
    factory.add("dead", Script::video(Codec::H264, Script::gop(5_000))).set_down(true);
    factory.add("h265", Script::video(Codec::H265, Script::gop(5_000)));
    hub_with(factory, limits())
}

/// Reads for `span`: how many frames came, and how the subscription ended if
/// it did.
async fn read_for(sub: &mut Subscription, span: Duration) -> (usize, Option<SubEnd>) {
    let until = tokio::time::Instant::now() + span;
    let mut frames = 0;
    loop {
        match tokio::time::timeout_at(until, sub.recv()).await {
            Err(_) => return (frames, None),
            Ok(Ok(Event::Frame { .. })) => frames += 1,
            Ok(Ok(_)) => {}
            Ok(Err(end)) => return (frames, Some(end)),
        }
    }
}

async fn reading(hub: &Arc<Hub>) -> Subscription {
    let stream = hub.upsert("cam", &["fake:camera"]).unwrap();
    let mut sub = stream.subscribe(&h264(), ConsumerTag::new("test")).await.unwrap();
    let (frames, end) = read_for(&mut sub, Duration::from_secs(1)).await;
    assert!(frames > 0 && end.is_none(), "{frames} {end:?}");
    sub
}

#[tokio::test(start_paused = true)]
async fn a_reader_waits_out_unreachable_sources_and_goes_on_with_the_next() {
    let hub = setup();
    let mut sub = reading(&hub).await;
    hub.upsert("cam", &["fake:dead"]).unwrap();
    // Far past the probe deadline and several retries.
    let (_, end) = read_for(&mut sub, Duration::from_secs(60)).await;
    assert_eq!(end, None, "a source that cannot be reached is retried, not a reason to end a reader");
    hub.upsert("cam", &["fake:camera"]).unwrap();
    let (frames, end) = read_for(&mut sub, Duration::from_secs(20)).await;
    assert!(frames > 0 && end.is_none(), "{frames} {end:?}");
}

#[tokio::test(start_paused = true)]
async fn a_change_made_while_a_reader_is_still_choosing_is_followed() {
    let hub = setup();
    let mut sub = reading(&hub).await;
    hub.upsert("cam", &["fake:dead"]).unwrap();
    let (_, end) = read_for(&mut sub, Duration::from_millis(100)).await;
    assert_eq!(end, None);
    hub.upsert("cam", &["fake:camera"]).unwrap();
    let (frames, end) = read_for(&mut sub, Duration::from_secs(20)).await;
    assert!(frames > 0 && end.is_none(), "{frames} {end:?}");
}

#[tokio::test(start_paused = true)]
async fn sources_of_another_codec_still_end_the_reader() {
    let hub = setup();
    let mut sub = reading(&hub).await;
    hub.upsert("cam", &["fake:h265"]).unwrap();
    let (_, end) = read_for(&mut sub, Duration::from_secs(60)).await;
    assert_eq!(end, Some(SubEnd::Closed), "what it was told it reads is gone for good");
}

#[tokio::test(start_paused = true)]
async fn removing_the_stream_ends_a_reader_that_waits() {
    let hub = setup();
    let mut sub = reading(&hub).await;
    hub.upsert("cam", &["fake:dead"]).unwrap();
    let (_, end) = read_for(&mut sub, Duration::from_secs(10)).await;
    assert_eq!(end, None);
    assert!(hub.remove("cam"));
    let (_, end) = read_for(&mut sub, Duration::from_secs(10)).await;
    assert_eq!(end, Some(SubEnd::Closed));
}
