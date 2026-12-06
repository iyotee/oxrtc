//! A client publishes into a named stream: claim, replace, leave, policy, bounds, names.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use common::{DELTA, FakeFactory, KEY, Script, hub_with, limits};
use oxrtc_core::{
    CloseReason, Codec, ConsumerTag, Credential, Credentials, Event, Frame, Hub, Ingest, IngestConfig, NameRefusal,
    PathResolver, PublishLease, PublishPolicy, PublishRefusal, PublishRequest, Resolved, SourceState, StaticAuthorizer,
    SubEnd, SubscribeError, Subscription, TrackInfo, Want,
};

const LAN: &str = "192.168.1.20:40000";

fn tag() -> ConsumerTag {
    ConsumerTag::new("test")
}

fn request<'a>(protocol: &'static str, path: &'a str, peer: &str) -> PublishRequest<'a> {
    PublishRequest { protocol, path, peer: peer.parse().unwrap(), credentials: None }
}

/// `n` groups of 25 pictures, a keyframe each, 40 ms apart.
fn groups(n: usize) -> Vec<(u8, bool)> {
    (0..n).flat_map(|_| Script::gop(25)).collect()
}

fn open_hub() -> Arc<Hub> {
    hub_with(Arc::new(FakeFactory::default()), limits())
}

fn anyone() -> StaticAuthorizer {
    StaticAuthorizer::new().loopback_free(true)
}

fn ingest(hub: &Arc<Hub>, policy: PublishPolicy) -> Arc<Ingest> {
    Ingest::builder(hub.clone())
        .config(IngestConfig::default().with_policy("rtsp", policy))
        .authorizer(Arc::new(anyone()))
        .build()
}

const LOOPBACK: &str = "127.0.0.1:40000";

fn lease(ingest: &Arc<Ingest>, path: &str) -> PublishLease {
    ingest.open(&request("rtsp", path, LOOPBACK)).unwrap()
}

/// The client's tracks and its first group of pictures.
fn publish_group(lease: &PublishLease, first_pts: i64) {
    lease.sink().set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
    publish_more(lease, first_pts, 5);
}

fn publish_more(lease: &PublishLease, first_pts: i64, frames: i64) {
    for n in 0..frames {
        let key = n == 0;
        let data = Bytes::from_static(if key { KEY } else { DELTA });
        lease.sink().publish(Frame::new(0, first_pts + n * 3600, key, data)).unwrap();
    }
}

/// The next frame's `pts`, skipping track lists.
async fn next_pts(sub: &mut Subscription) -> i64 {
    loop {
        match tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.expect("timeout").expect("ended") {
            Event::Frame { frame, .. } => return frame.pts,
            Event::Tracks(_) | Event::Discontinuity => {}
        }
    }
}

async fn ended(sub: &mut Subscription) -> SubEnd {
    loop {
        match tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.expect("timeout") {
            Ok(_) => {}
            Err(end) => return end,
        }
    }
}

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

#[tokio::test(start_paused = true)]
async fn the_number_of_publishers_is_bounded_and_a_release_frees_a_place() {
    let hub = open_hub();
    for n in 0..4 {
        hub.upsert(&format!("c{n}"), &["publisher:"]).unwrap();
    }
    let config = IngestConfig { max_publishers: 3, max_per_address: 100, ..IngestConfig::default() }
        .with_policy("rtsp", PublishPolicy::Streams);
    let ingest = Ingest::builder(hub.clone()).config(config).authorizer(Arc::new(anyone())).build();
    let held: Vec<PublishLease> = (0..3).map(|n| lease(&ingest, &format!("c{n}"))).collect();
    assert_eq!(ingest.open(&request("rtsp", "c3", LOOPBACK)).err(), Some(PublishRefusal::TooManyPublishers));
    // A stream that has a publisher is replaced, not refused: it adds none.
    assert!(ingest.open(&request("rtsp", "c0", LOOPBACK)).is_ok());
    drop(held);
    assert!(ingest.open(&request("rtsp", "c3", LOOPBACK)).is_ok());
}

#[tokio::test(start_paused = true)]
async fn one_address_cannot_take_every_place() {
    let hub = open_hub();
    for n in 0..5 {
        hub.upsert(&format!("c{n}"), &["publisher:"]).unwrap();
    }
    let config =
        IngestConfig { max_per_address: 2, ..IngestConfig::default() }.with_policy("rtsp", PublishPolicy::Streams);
    let ingest = Ingest::builder(hub.clone()).config(config).authorizer(Arc::new(anyone())).build();
    let a = ingest.open(&request("rtsp", "c0", "127.0.0.1:1")).unwrap();
    let _b = ingest.open(&request("rtsp", "c1", "127.0.0.1:2")).unwrap();
    let third = ingest.open(&request("rtsp", "c2", "127.0.0.1:3"));
    assert_eq!(third.err(), Some(PublishRefusal::TooManyFromAddress));
    assert!(ingest.open(&request("rtsp", "c2", "127.0.0.2:3")).is_ok(), "another address has its own bound");
    drop(a);
    assert!(ingest.open(&request("rtsp", "c4", "127.0.0.1:4")).is_ok());
}

#[tokio::test(start_paused = true)]
async fn creating_streams_is_bounded_by_the_hub_and_a_refusal_leaves_nothing_behind() {
    let limits = oxrtc_core::Limits { max_streams: 3, ..limits() };
    let hub = hub_with(Arc::new(FakeFactory::default()), limits);
    let config =
        IngestConfig { max_per_address: 100, ..IngestConfig::default() }.with_policy("rtmp", PublishPolicy::Any);
    let ingest = Ingest::builder(hub.clone()).config(config).authorizer(Arc::new(anyone())).build();
    let held: Vec<PublishLease> =
        (0..3).map(|n| ingest.open(&request("rtmp", &format!("flood{n}"), LOOPBACK)).unwrap()).collect();
    assert_eq!(ingest.open(&request("rtmp", "flood3", LOOPBACK)).err(), Some(PublishRefusal::TooManyStreams));
    assert_eq!(hub.len(), 3);
    drop(held);
    assert_eq!(hub.len(), 0, "every stream a client made went with it");
    assert!(ingest.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_name_a_client_chose_is_checked_before_anything_is_made() {
    let hub = open_hub();
    let ingest = ingest(&hub, PublishPolicy::Any);
    let refused = |path: &str| ingest.open(&request("rtsp", path, LOOPBACK)).err();
    assert_eq!(refused("_publish"), Some(PublishRefusal::BadName(NameRefusal::Reserved)));
    assert_eq!(refused("_publish-9"), Some(PublishRefusal::BadName(NameRefusal::Reserved)));
    assert_eq!(refused("_publish/0123456789abcdef"), Some(PublishRefusal::BadName(NameRefusal::Invalid)));
    assert_eq!(refused(".."), Some(PublishRefusal::BadName(NameRefusal::LeadingDot)));
    assert_eq!(refused(".hidden"), Some(PublishRefusal::BadName(NameRefusal::LeadingDot)));
    assert_eq!(refused("../etc"), Some(PublishRefusal::BadName(NameRefusal::Invalid)));
    assert_eq!(refused("a/b"), Some(PublishRefusal::BadName(NameRefusal::Invalid)));
    assert_eq!(refused("a b"), Some(PublishRefusal::BadName(NameRefusal::Invalid)));
    assert_eq!(refused(""), Some(PublishRefusal::BadName(NameRefusal::Invalid)));
    assert_eq!(refused(&"a".repeat(129)), Some(PublishRefusal::BadName(NameRefusal::Invalid)));
    assert_eq!(hub.len(), 0);
    assert!(ingest.open(&request("rtsp", &"a".repeat(128), LOOPBACK)).is_ok());
}

#[tokio::test(start_paused = true)]
async fn an_existing_stream_under_a_reserved_name_is_not_published_into_either() {
    let hub = open_hub();
    hub.upsert("_publish_it", &["publisher:"]).unwrap();
    let ingest = ingest(&hub, PublishPolicy::Streams);
    assert_eq!(
        ingest.open(&request("rtsp", "_publish_it", LOOPBACK)).err(),
        Some(PublishRefusal::BadName(NameRefusal::Reserved))
    );
}

#[tokio::test(start_paused = true)]
async fn credentials_are_asked_before_anything_is_said_of_the_streams() {
    let hub = open_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let authorizer = StaticAuthorizer::new().with_publish(Credential::new("cam", "s3cret"));
    let ingest = Ingest::builder(hub.clone())
        .config(IngestConfig::default().with_policy("rtsp", PublishPolicy::Any))
        .authorizer(Arc::new(authorizer))
        .build();
    // The same answer for a name that exists and one that does not.
    for path in ["cam", "unknown", "_publish", "a/b"] {
        assert_eq!(ingest.open(&request("rtsp", path, LAN)).err(), Some(PublishRefusal::NeedCredentials), "{path}");
    }
    let wrong = Credentials::new("cam", "nope");
    let mut asked = request("rtsp", "cam", LAN);
    asked.credentials = Some(&wrong);
    assert_eq!(ingest.open(&asked).err(), Some(PublishRefusal::BadCredentials));
    assert!(ingest.is_empty());
    let right = Credentials::new("cam", "s3cret");
    asked.credentials = Some(&right);
    let lease = ingest.open(&asked).unwrap();
    assert_eq!(lease.id().user.as_deref(), Some("cam"));
    assert_eq!(lease.id().protocol, "rtsp");
    assert_eq!(hub.get("cam").unwrap().snapshot().sources[0].publisher.as_ref().unwrap().user.as_deref(), Some("cam"));
}

#[tokio::test(start_paused = true)]
async fn a_check_has_no_side_effect_and_a_claim_follows_it() {
    let hub = open_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let ingest = ingest(&hub, PublishPolicy::Streams);
    let first = lease(&ingest, "cam");
    let admission = ingest.check(&request("rtsp", "cam", "127.0.0.9:7")).unwrap();
    assert_eq!(admission.stream(), "cam");
    assert!(!first.is_closed(), "checking is not claiming: the publisher goes on");
    let second = ingest.claim(admission).unwrap();
    assert_eq!(first.close_reason(), Some(CloseReason::Overridden));
    drop(second);
}

#[tokio::test(start_paused = true)]
async fn an_operator_can_kick_a_publisher_and_a_removed_stream_ends_it() {
    let hub = open_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    hub.upsert("other", &["publisher:"]).unwrap();
    let ingest = ingest(&hub, PublishPolicy::Streams);
    let lease_cam = lease(&ingest, "cam");
    let lease_other = lease(&ingest, "other");
    let listed = ingest.publishers();
    assert_eq!(listed.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(), ["cam", "other"]);
    assert!(ingest.kick("cam"));
    assert!(!ingest.kick("nobody"));
    assert_eq!(lease_cam.closed().await, CloseReason::Kicked);
    assert!(!lease_other.is_closed());
    hub.remove("other");
    assert_eq!(lease_other.closed().await, CloseReason::Removed);
    drop((lease_cam, lease_other));
    assert!(ingest.is_empty());
}

struct Mapped;

impl PathResolver for Mapped {
    fn resolve(&self, requested: &str) -> Option<Resolved> {
        let name = requested.strip_prefix("live/")?;
        Some(Resolved { stream: name.to_owned(), sources: vec!["fake:rec".to_owned()] })
    }
}

#[tokio::test(start_paused = true)]
async fn a_resolver_maps_the_path_and_may_give_the_made_stream_other_sources() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("rec", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, limits());
    let ingest = Ingest::builder(hub.clone())
        .config(IngestConfig::default().with_policy("rtsp", PublishPolicy::Any))
        .authorizer(Arc::new(anyone()))
        .resolver(Arc::new(Mapped))
        .build();
    assert_eq!(ingest.open(&request("rtsp", "other/x", LOOPBACK)).err(), Some(PublishRefusal::NoSuchStream));
    let lease = ingest.open(&request("rtsp", "live/cam1", LOOPBACK)).unwrap();
    assert_eq!(lease.stream_name(), "cam1");
    let stream = hub.get("cam1").unwrap();
    assert_eq!(stream.specs().map(|s| s.to_string()).collect::<Vec<_>>(), ["fake:rec", "publisher:#ingest"]);
    // What a resolver returns is checked as any name is.
    struct Evil;
    impl PathResolver for Evil {
        fn resolve(&self, _: &str) -> Option<Resolved> {
            Some(Resolved::stream("_publish"))
        }
    }
    let evil = Ingest::builder(hub.clone())
        .config(IngestConfig::default().with_policy("rtsp", PublishPolicy::Any))
        .authorizer(Arc::new(anyone()))
        .resolver(Arc::new(Evil))
        .build();
    assert_eq!(evil.open(&request("rtsp", "x", LOOPBACK)).err(), Some(PublishRefusal::BadName(NameRefusal::Reserved)));
}

#[tokio::test(start_paused = true)]
async fn a_stream_full_of_sources_takes_no_publisher_of_its_own() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, Script::gop(5)));
    let limits = oxrtc_core::Limits { max_sources_per_stream: 1, ..limits() };
    let hub = hub_with(factory, limits);
    hub.upsert("cam", &["fake:cam"]).unwrap();
    let ingest = ingest(&hub, PublishPolicy::Streams);
    assert_eq!(ingest.open(&request("rtsp", "cam", LOOPBACK)).err(), Some(PublishRefusal::TooManySources));
    assert!(ingest.is_empty());
}

#[test]
fn a_peer_address_is_what_the_listing_shows() {
    let peer: SocketAddr = "[2001:db8::1]:9".parse().unwrap();
    assert_eq!(oxrtc_core::PublisherId::new("srt").with_remote(peer).remote.as_deref(), Some("[2001:db8::1]:9"));
}
