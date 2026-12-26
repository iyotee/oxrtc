//! A stream at its consumer cap and the consumers whose peer was never heard
//! from (X01), on virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::talk_testing::{FakeSpeaker, frames};
use oxrtc_core::{
    Codec, ConsumerTag, Limits, Stream, SubscribeError, Subscription, TalkFormat, TalkWant, Unheard, Want,
};

const MIN_AGE: Duration = Duration::from_secs(2);

fn stream(places: usize) -> Arc<Stream> {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, Limits { max_consumers_per_stream: places, ..limits() });
    hub.upsert("cam", &["fake:cam"]).unwrap()
}

async fn viewer(stream: &Arc<Stream>) -> (Subscription, Unheard) {
    let unheard = Unheard::new(MIN_AGE);
    let tag = ConsumerTag::new("webrtc").with_remote("10.0.0.2:1").until_heard(unheard.clone());
    (stream.subscribe(&Want::all(), tag).await.unwrap(), unheard)
}

/// A newcomer that takes whatever may be given away, from the same address as
/// the viewers: no address holds more than another.
async fn newcomer(stream: &Arc<Stream>) -> Result<Subscription, SubscribeError> {
    stream.subscribe(&Want::all(), ConsumerTag::new("rtsp").with_remote("10.0.0.2:9")).await
}

#[tokio::test(start_paused = true)]
async fn a_full_stream_gives_away_the_place_waited_for_the_longest_once_it_is_old_enough() {
    let stream = stream(2);
    let (first, first_peer) = viewer(&stream).await;
    let (second, second_peer) = viewer(&stream).await;
    // Neither answered yet: however long that takes, nothing is waited for.
    tokio::time::advance(Duration::from_secs(60)).await;
    assert_eq!(newcomer(&stream).await.unwrap_err(), SubscribeError::TooManyConsumers);
    second_peer.waiting();
    tokio::time::advance(Duration::from_secs(1)).await;
    first_peer.waiting();
    // Answering twice does not start the wait again.
    second_peer.waiting();
    tokio::time::advance(Duration::from_millis(900)).await;
    assert_eq!(newcomer(&stream).await.unwrap_err(), SubscribeError::TooManyConsumers, "both are too young");
    tokio::time::advance(Duration::from_millis(1100)).await;
    // Both are old enough; the second has waited a second longer.
    let taken = newcomer(&stream).await.unwrap();
    assert!(second.eviction().is_cancelled() && !first.eviction().is_cancelled());
    assert_eq!(stream.snapshot().consumers.len(), 2);
    drop(taken);
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_was_heard_is_never_given_away() {
    let stream = stream(1);
    let (held, peer) = viewer(&stream).await;
    peer.waiting();
    peer.heard();
    // Being answered after it was heard does not make it waited for again.
    peer.waiting();
    tokio::time::advance(Duration::from_secs(60)).await;
    assert_eq!(newcomer(&stream).await.unwrap_err(), SubscribeError::TooManyConsumers);
    assert!(!held.eviction().is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn a_talk_line_is_never_taken_for_a_newcomer() {
    let speaker = FakeSpeaker::new(vec![TalkFormat::new(Codec::Pcma, 8000, 1)]);
    let factory = Arc::new(FakeFactory::default());
    factory.add_talker("cam", Script::video(Codec::H264, Script::gop(5)), speaker.clone());
    let hub = hub_with(factory, Limits { max_consumers_per_stream: 1, ..limits() });
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let peer = Unheard::new(MIN_AGE);
    let format = TalkFormat::new(Codec::Pcma, 8000, 1);
    let tag = ConsumerTag::new("webrtc").until_heard(peer.clone());
    let line = stream.open_talk(TalkWant::live(vec![format.clone()]), tag).await.unwrap();
    peer.waiting();
    tokio::time::advance(Duration::from_secs(60)).await;
    // The line fills the one place and is not a place to give away.
    assert_eq!(newcomer(&stream).await.unwrap_err(), SubscribeError::TooManyConsumers);
    assert_eq!(stream.snapshot().consumers.len(), 1);
    line.send(frames(&format, 1).remove(0)).unwrap();
}
