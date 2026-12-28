#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use oxrtc_core::peer_testing::FakePeer;

use super::*;
use crate::source::testing::Scripted;

#[test]
fn the_standard_registry_has_the_two_plain_dialects_and_the_vendors_that_are_built() {
    let registry = DialectRegistry::standard();
    assert_eq!(registry.get(DialectKey::plain(Signalling::Http)).unwrap().name(), "whep");
    assert_eq!(registry.get(DialectKey::plain(Signalling::Ws)).unwrap().name(), "go2rtc-ws");
    for (format, signalling, step) in FORMATS {
        let built = registry.get(DialectKey::vendor(signalling, format));
        assert_eq!(built.is_some(), step == "WH3" || step == "WS3", "{format} is built by {step}");
    }
    assert_eq!(registry.get(DialectKey::vendor(Signalling::Ws, "kinesis")).unwrap().name(), "kinesis");
}

#[test]
fn a_registered_dialect_replaces_the_one_before_it() {
    let mut registry = DialectRegistry::standard();
    registry.register(DialectKey::plain(Signalling::Http), Arc::new(Scripted::new()));
    assert_eq!(registry.get(DialectKey::plain(Signalling::Http)).unwrap().name(), "scripted");
    assert_eq!(registry.get(DialectKey::plain(Signalling::Ws)).unwrap().name(), "go2rtc-ws");
}

#[test]
fn the_fragments_of_every_dialect_are_listed_once_and_sorted() {
    let mut registry = DialectRegistry::empty();
    registry.register(
        DialectKey::plain(Signalling::Http),
        Arc::new(Scripted { fragments: &["zebra", "apple"], ..Scripted::new() }),
    );
    registry.register(
        DialectKey::plain(Signalling::Ws),
        Arc::new(Scripted { fragments: &["apple", "mango"], ..Scripted::new() }),
    );
    assert_eq!(registry.fragments(), vec!["apple", "mango", "zebra"]);
}

#[test]
fn every_known_format_belongs_to_one_transport_and_names_a_step() {
    let mut names: Vec<&str> = FORMATS.iter().map(|(name, _, _)| *name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), FORMATS.len(), "a format is listed twice");
    assert!(FORMATS.iter().all(|(_, _, step)| step.starts_with('W')));
}

#[test]
fn the_keys_read_as_go2rtc_writes_them() {
    assert_eq!(DialectKey::plain(Signalling::Http).to_string(), "http");
    assert_eq!(DialectKey::vendor(Signalling::Ws, "kinesis").to_string(), "ws#format=kinesis");
}

#[tokio::test]
async fn a_pending_dialect_refuses_to_connect_naming_its_step() {
    let (sink, _hub, _held) = crate::source::testing::sink().await;
    let mut registry = DialectRegistry::standard();
    registry.register(DialectKey::plain(Signalling::Ws), Arc::new(Pending::new("go2rtc-ws", "WS2")));
    let parsed = crate::source::spec::parse(
        &oxrtc_core::SourceSpec::parse("webrtc:ws://user:secret@cam.local/api/ws?src=a").unwrap(),
        &registry,
    )
    .unwrap();
    let request = DialectRequest {
        url: parsed.url.clone(),
        options: parsed.options.clone(),
        config: PeerConfig::default(),
        sink,
        cancel: CancellationToken::new(),
    };
    assert!(!format!("{request:?}").contains("secret"), "a request never shows a credential");
    let Err(error) = parsed.dialect.connect(request, Arc::new(FakePeer::new())).await else {
        panic!("a placeholder connected")
    };
    let PeerError::Unsupported(message) = error else { panic!("{error:?}") };
    assert!(message.contains("WS2") && message.contains("go2rtc-ws"), "{message}");
}

#[tokio::test]
async fn a_signalled_session_closes_once_however_often_it_is_asked() {
    let (sink, _hub, _held) = crate::source::testing::sink().await;
    let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = ran.clone();
    let peer = FakePeer::new().open(PeerConfig::default(), sink, CancellationToken::new()).unwrap();
    let session = Signalled::new(peer, async move {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    session.close().await;
    session.close().await;
    assert_eq!(ran.load(std::sync::atomic::Ordering::SeqCst), 1);
}
