//! Who gets a publication: bounds, names, credentials, the resolver.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
mod ingest_common;

use std::net::SocketAddr;
use std::sync::Arc;

use common::{FakeFactory, Script, hub_with, limits};
use ingest_common::{LAN, LOOPBACK, anyone, ingest, lease, open_hub, request};
use oxrtc_core::{
    CloseReason, Codec, Credential, Credentials, Ingest, IngestConfig, NameRefusal, PathResolver, PublishLease,
    PublishPolicy, PublishRefusal, Resolved, StaticAuthorizer,
};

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

/// A camera that reconnects before its dead session is noticed replaces its
/// own publication: that adds none to what its address holds, as it adds none
/// to the total.
#[tokio::test(start_paused = true)]
async fn an_address_at_its_bound_still_replaces_its_own_publisher() {
    let hub = open_hub();
    for n in 0..3 {
        hub.upsert(&format!("c{n}"), &["publisher:"]).unwrap();
    }
    let config =
        IngestConfig { max_per_address: 2, ..IngestConfig::default() }.with_policy("rtsp", PublishPolicy::Streams);
    let ingest = Ingest::builder(hub.clone()).config(config).authorizer(Arc::new(anyone())).build();
    let old = ingest.open(&request("rtsp", "c0", "127.0.0.1:1")).unwrap();
    let other = ingest.open(&request("rtsp", "c1", "127.0.0.1:2")).unwrap();
    let again = ingest.open(&request("rtsp", "c0", "127.0.0.1:3")).unwrap();
    assert_eq!(old.close_reason(), Some(CloseReason::Overridden));
    // The place went to the newcomer: the one it replaced holds none, and
    // dropping it frees none.
    let third = ingest.open(&request("rtsp", "c2", "127.0.0.1:4"));
    assert_eq!(third.err(), Some(PublishRefusal::TooManyFromAddress));
    drop(old);
    let third = ingest.open(&request("rtsp", "c2", "127.0.0.1:5"));
    assert_eq!(third.err(), Some(PublishRefusal::TooManyFromAddress));
    drop(again);
    assert!(ingest.open(&request("rtsp", "c2", "127.0.0.1:6")).is_ok());
    // Another address replacing a publisher takes a place of its own.
    let far = ingest.open(&request("rtsp", "c1", "127.0.0.2:7")).unwrap();
    assert_eq!(other.close_reason(), Some(CloseReason::Overridden));
    drop((other, far));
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
async fn a_stream_made_with_a_templates_sources_goes_with_its_publisher_unless_it_was_set_meanwhile() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("rec", Script::video(Codec::H264, Script::gop(5)));
    factory.add("own", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, limits());
    let ingest = Ingest::builder(hub.clone())
        .config(IngestConfig::default().with_policy("rtsp", PublishPolicy::Any))
        .authorizer(Arc::new(anyone()))
        .resolver(Arc::new(Mapped))
        .build();
    let first = ingest.open(&request("rtsp", "live/cam1", LOOPBACK)).unwrap();
    drop(first);
    assert!(hub.get("cam1").is_none(), "no file and no PUT made it: it goes with its client");

    // The client that replaced the one it was made for is the last to leave.
    let first = ingest.open(&request("rtsp", "live/cam1", LOOPBACK)).unwrap();
    let second = ingest.open(&request("rtsp", "live/cam1", LOOPBACK)).unwrap();
    drop(first);
    assert!(hub.get("cam1").is_some(), "the replaced client takes nothing with it");
    drop(second);
    assert!(hub.get("cam1").is_none());

    // An entry set while the client publishes is the operator's: it stays.
    let lease = ingest.open(&request("rtsp", "live/cam1", LOOPBACK)).unwrap();
    hub.upsert("cam1", &["fake:own"]).unwrap();
    drop(lease);
    let stream = hub.get("cam1").unwrap();
    assert_eq!(stream.specs().map(|s| s.to_string()).collect::<Vec<_>>(), ["fake:own"]);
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

#[tokio::test(start_paused = true)]
async fn a_declared_stream_is_published_into_under_the_name_it_was_given() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, limits());
    let ingest = ingest(&hub, PublishPolicy::Streams);
    for name in ["front door", "yard/sub", "entr\u{e9}e"] {
        hub.upsert(name, &["fake:cam"]).unwrap();
        let opened = ingest.open(&request("rtsp", name, LOOPBACK));
        assert!(opened.is_ok(), "{name}: {:?}", opened.err());
    }
    // A name nobody declared is still the client's own choice, and held to
    // the publisher's rule.
    let chosen = ingest.open(&request("rtsp", "back door", LOOPBACK)).err();
    assert_eq!(chosen, Some(PublishRefusal::BadName(oxrtc_core::NameRefusal::Invalid)));
}

#[test]
fn a_peer_address_is_what_the_listing_shows() {
    let peer: SocketAddr = "[2001:db8::1]:9".parse().unwrap();
    assert_eq!(oxrtc_core::PublisherId::new("srt").with_remote(peer).remote.as_deref(), Some("[2001:db8::1]:9"));
}
