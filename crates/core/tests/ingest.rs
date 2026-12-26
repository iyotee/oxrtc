//! A client publishes into a named stream: claim, replace, leave, policy.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
mod ingest_common;

use std::sync::Arc;
use std::time::Duration;

use common::{FakeFactory, Script, hub_with, limits};
use ingest_common::{
    LAN, LOOPBACK, anyone, ended, groups, ingest, lease, next_pts, open_hub, publish_group, publish_more, request, tag,
};
use oxrtc_core::{
    CloseReason, Codec, Ingest, IngestConfig, PublishPolicy, PublishRefusal, SourceState, SubEnd, SubscribeError, Want,
};

#[tokio::test(start_paused = true)]
async fn a_client_publishes_into_the_publisher_source_of_a_stream_and_a_reader_reads_it() {
    let hub = open_hub();
    let stream = hub.upsert("cam", &["publisher:"]).unwrap();
    let ingest = ingest(&hub, PublishPolicy::Streams);
    assert_eq!(stream.snapshot().sources[0].state, SourceState::Idle);
    let refused = ingest.open(&request("rtsp", "cam", LAN));
    assert_eq!(refused.as_ref().err(), Some(&PublishRefusal::Forbidden), "off loopback with no credential configured");
    let lease = lease(&ingest, "cam");
    publish_group(&lease, 0);
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let first = next_pts(&mut sub).await;
    for step in 1..5 {
        assert_eq!(next_pts(&mut sub).await, first + step * 3600, "the cached group, from its keyframe");
    }
    publish_more(&lease, 18_000, 3);
    assert_eq!(next_pts(&mut sub).await, first + 18_000, "then what the client sends");
    let source = &stream.snapshot().sources[0];
    assert_eq!(source.state, SourceState::Publishing);
    assert_eq!(source.url, "publisher:");
    let publisher = source.publisher.as_ref().unwrap();
    assert_eq!((publisher.protocol, publisher.transient), ("rtsp", false));
    assert_eq!(publisher.remote.as_deref(), Some(LOOPBACK));
    assert_eq!(source.frames, 8);
    assert_eq!(ingest.publishers().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_stream_nobody_publishes_into_offers_nothing_and_answers_at_once() {
    let hub = open_hub();
    let stream = hub.upsert("cam", &["publisher:"]).unwrap();
    let start = tokio::time::Instant::now();
    let refused = stream.subscribe(&Want::all(), tag()).await;
    assert_eq!(refused.err(), Some(SubscribeError::NoMatchingSource));
    assert!(start.elapsed() < Duration::from_millis(50), "no probe timeout was waited: {:?}", start.elapsed());
    assert_eq!(stream.snapshot().sources[0].state, SourceState::Idle);
    assert_eq!(stream.snapshot().sources[0].demand, 0, "nothing was started or held");
}

#[tokio::test(start_paused = true)]
async fn a_client_that_leaves_ends_its_readers_and_another_may_come() {
    let hub = open_hub();
    let stream = hub.upsert("cam", &["publisher:"]).unwrap();
    let ingest = ingest(&hub, PublishPolicy::Streams);
    let first = lease(&ingest, "cam");
    publish_group(&first, 0);
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    assert_eq!(next_pts(&mut sub).await, 0);
    drop(first);
    assert_eq!(ended(&mut sub).await, SubEnd::Closed, "the reader is told, not left waiting");
    assert!(ingest.is_empty());
    let source = &stream.snapshot().sources[0];
    assert_eq!((source.state.clone(), source.frames, source.publisher.is_none()), (SourceState::Idle, 0, true));
    assert!(hub.get("cam").is_some(), "the stream's entry stays");
    let second = lease(&ingest, "cam");
    publish_group(&second, 90_000);
    let mut again = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let (before, after) = (next_pts(&mut again).await, next_pts(&mut again).await);
    assert_eq!(after - before, 3600, "the second client's own group");
}

#[tokio::test(start_paused = true)]
async fn a_newcomer_replaces_the_publisher_which_is_closed_and_its_readers_go_on() {
    let hub = open_hub();
    let stream = hub.upsert("cam", &["publisher:"]).unwrap();
    let ingest = ingest(&hub, PublishPolicy::Streams);
    let first = lease(&ingest, "cam");
    publish_group(&first, 0);
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    next_pts(&mut sub).await;
    let second = ingest.open(&request("rtsp", "cam", "127.0.0.2:5000")).unwrap();
    assert_eq!(first.closed().await, CloseReason::Overridden);
    assert!(first.is_closed() && !second.is_closed());
    publish_group(&second, 1_000_000);
    // The reader was not told anything: it reads the newcomer, from its next
    // keyframe, as for any source that is swapped.
    let feeder = async {
        let mut pts = 2_000_000;
        loop {
            publish_more(&second, pts, 5);
            pts += 18_000;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    tokio::select! {
        () = feeder => unreachable!(),
        got = tokio::time::timeout(Duration::from_secs(5), next_pts(&mut sub)) => {
            assert!(got.is_ok(), "the reader of the replaced publisher reads the newcomer");
        }
    }
    // What the replaced client still sends reaches nobody.
    let before = stream.snapshot().sources[0].frames;
    publish_more(&first, 5_000_000, 4);
    assert_eq!(stream.snapshot().sources[0].frames, before);
    let publisher = stream.snapshot().sources[0].publisher.clone().unwrap();
    assert_eq!(publisher.remote.as_deref(), Some("127.0.0.2:5000"));
    // Dropping the replaced lease leaves the newcomer's hold alone.
    drop(first);
    assert_eq!(ingest.len(), 1);
    assert!(!second.is_closed());
    assert_eq!(stream.snapshot().sources[0].state, SourceState::Publishing);
}

#[tokio::test(start_paused = true)]
async fn with_override_off_the_newcomer_is_refused_and_the_publisher_goes_on() {
    let hub = open_hub();
    let stream = hub.upsert("cam", &["publisher:"]).unwrap();
    let config = IngestConfig { override_publisher: false, ..IngestConfig::default() }
        .with_policy("rtsp", PublishPolicy::Streams);
    let ingest = Ingest::builder(hub.clone()).config(config).authorizer(Arc::new(anyone())).build();
    let first = lease(&ingest, "cam");
    publish_group(&first, 0);
    let refused = ingest.open(&request("rtsp", "cam", LOOPBACK));
    assert_eq!(refused.err(), Some(PublishRefusal::AlreadyPublishing));
    assert_eq!(PublishRefusal::AlreadyPublishing.to_string(), "path already has a publisher");
    assert!(!first.is_closed());
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    next_pts(&mut sub).await;
    drop(first);
    assert!(ingest.open(&request("rtsp", "cam", LOOPBACK)).is_ok(), "free again once it left");
}

#[tokio::test(start_paused = true)]
async fn the_policy_decides_what_a_protocol_may_open() {
    let hub = open_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let ingest = Ingest::builder(hub.clone())
        .config(
            IngestConfig::default().with_policy("rtsp", PublishPolicy::Streams).with_policy("rtmp", PublishPolicy::Any),
        )
        .authorizer(Arc::new(anyone()))
        .build();
    // Off by default: whatever protocol the config does not name.
    let off = ingest.open(&request("whip", "cam", LOOPBACK));
    assert_eq!(off.err(), Some(PublishRefusal::Disabled));
    // Streams: the ones that exist.
    assert_eq!(ingest.open(&request("rtsp", "nope", LOOPBACK)).err(), Some(PublishRefusal::NoSuchStream));
    assert!(hub.get("nope").is_none(), "a refused publication made no stream");
    assert!(ingest.open(&request("rtsp", "cam", LOOPBACK)).is_ok());
    // Any: the name is made.
    let made = ingest.open(&request("rtmp", "fresh", "127.0.0.3:1")).unwrap();
    assert!(hub.get("fresh").is_some());
    drop(made);
}

#[tokio::test(start_paused = true)]
async fn under_any_a_stream_is_made_for_the_client_and_goes_with_it() {
    let hub = open_hub();
    let ingest = ingest(&hub, PublishPolicy::Any);
    let lease = lease(&ingest, "live");
    publish_group(&lease, 0);
    let stream = hub.get("live").unwrap();
    assert_eq!(stream.specs().map(|s| s.to_string()).collect::<Vec<_>>(), ["publisher:#ingest"]);
    let source = &stream.snapshot().sources[0];
    assert!(source.publisher.as_ref().unwrap().transient);
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    next_pts(&mut sub).await;
    drop(lease);
    assert_eq!(ended(&mut sub).await, SubEnd::Closed);
    assert!(hub.get("live").is_none(), "no file entry: the stream goes with its publisher");
    assert_eq!(hub.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_file_entry_made_meanwhile_keeps_the_stream_when_the_client_leaves() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("x", Script::video(Codec::H264, groups(20)));
    let hub = hub_with(factory, limits());
    let ingest = ingest(&hub, PublishPolicy::Any);
    let lease = lease(&ingest, "live");
    publish_group(&lease, 0);
    // The operator sets the stream (an API PUT, a reload): the client stays.
    let stream = hub.upsert("live", &["fake:x"]).unwrap();
    assert!(!lease.is_closed(), "setting the stream keeps its client");
    assert_eq!(stream.specs().map(|s| s.to_string()).collect::<Vec<_>>(), ["fake:x", "publisher:#ingest"]);
    drop(lease);
    assert!(hub.get("live").is_some(), "the file entry keeps the stream");
    assert_eq!(stream.specs().map(|s| s.to_string()).collect::<Vec<_>>(), ["fake:x"]);
}

#[tokio::test(start_paused = true)]
async fn a_stream_with_other_sources_gets_a_publisher_of_its_own_while_the_client_stays() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, groups(20)));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let ingest = ingest(&hub, PublishPolicy::Streams);
    let lease = lease(&ingest, "cam");
    publish_group(&lease, 0);
    assert_eq!(stream.specs().map(|s| s.to_string()).collect::<Vec<_>>(), ["fake:cam", "publisher:#ingest"]);
    // The same entry again changes nothing: the client stays.
    hub.upsert("cam", &["fake:cam"]).unwrap();
    assert!(!lease.is_closed());
    assert_eq!(stream.snapshot().sources.len(), 2);
    drop(lease);
    assert_eq!(stream.specs().map(|s| s.to_string()).collect::<Vec<_>>(), ["fake:cam"]);
}

#[tokio::test(start_paused = true)]
async fn the_publisher_is_a_source_among_the_stream_s_and_failover_follows_the_order() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, groups(20)));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["publisher:", "fake:cam"]).unwrap();
    let ingest = ingest(&hub, PublishPolicy::Streams);
    // No client: the reader reads the camera, the next source.
    let mut by_camera = stream.subscribe(&Want::all(), tag()).await.unwrap();
    next_pts(&mut by_camera).await;
    let lease = lease(&ingest, "cam");
    publish_group(&lease, 0);
    let mut by_client = stream.subscribe(&Want::all(), tag()).await.unwrap();
    next_pts(&mut by_client).await;
    let sources = stream.snapshot().sources;
    assert_eq!(sources[0].state, SourceState::Publishing);
    assert!(sources[0].demand >= 1, "the new reader reads the client, first in the order");
    // The client leaves: its reader goes on with the camera, told nothing.
    drop(lease);
    let after = tokio::time::timeout(Duration::from_secs(5), next_pts(&mut by_client)).await;
    assert!(after.is_ok(), "the reader of a client that left reads the next source");
}
