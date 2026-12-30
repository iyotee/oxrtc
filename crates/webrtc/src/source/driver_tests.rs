#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! The driver on a real hub, a scripted dialect and the contract's own
//! [`FakePeer`]: what a pulled source does that every source of the hub must.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::peer_testing::{FakePeer, FakePeerScript};
use oxrtc_core::{
    Codec, ConsumerTag, Drivers, Frame, Hub, IcePolicy, IceServer, Limits, PeerError, SourceState, Stream, TrackInfo,
    Want,
};

use super::*;
use crate::source::dialect::{DialectKey, DialectRegistry, Signalling};
use crate::source::testing::{Scripted, Seen};
use crate::source::{PullFactory, spec};

fn keyframe(n: i64) -> Frame {
    Frame::new(0, n * 3600, true, Bytes::from_static(&[0, 0, 0, 2, 0x65, 0x88]))
}

fn script(frames: usize) -> FakePeerScript {
    FakePeerScript {
        tracks: vec![TrackInfo::video(Codec::H264)],
        frames: (0..frames as i64).map(keyframe).collect(),
        ..FakePeerScript::default()
    }
}

struct Rig {
    hub: Arc<Hub>,
    peer: FakePeer,
    seen: Arc<Seen>,
}

fn rig(peer: FakePeer, dialect: Scripted) -> Rig {
    let seen = dialect.seen.clone();
    let mut dialects = DialectRegistry::empty();
    dialects.register(DialectKey::plain(Signalling::Http), Arc::new(dialect));
    let factory = PullFactory::new(Arc::new(peer.clone())).with_dialects(dialects);
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(factory));
    let limits = Limits { idle_grace: Duration::from_secs(1), ..Limits::default() };
    Rig { hub: Hub::new(drivers, limits), peer, seen }
}

fn tag() -> ConsumerTag {
    ConsumerTag::new("test")
}

#[tokio::test(start_paused = true)]
async fn a_pulled_source_runs_lists_its_detail_and_is_closed_when_the_last_reader_leaves() {
    let rig = rig(FakePeer::with_script(script(3)), Scripted::new());
    let stream = rig.hub.upsert("cam", &["webrtc:http://cam.local:1984/api/webrtc?src=hall"]).unwrap();
    assert_eq!(stream.snapshot().sources[0].detail, None, "no detail while idle");
    let viewer = stream.subscribe(&Want::all(), tag()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let source = stream.snapshot().sources[0].clone();
    assert_eq!(source.state, SourceState::Running);
    assert_eq!(source.frames, 3);
    let detail = source.detail.unwrap();
    assert_eq!(detail.protocol.as_deref(), Some("http"));
    assert_eq!(detail.packets, 3);
    assert_eq!(rig.seen.urls.lock().unwrap().as_slice(), ["http://cam.local:1984/api/webrtc?src=hall"]);
    assert_eq!(rig.peer.live(), 1);
    drop(viewer);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(rig.seen.closed.load(Ordering::SeqCst), 1, "the peer's resource was ended once");
    assert_eq!(rig.peer.live(), 0, "and the engine's session and its place are freed");
    assert_eq!(stream.snapshot().sources[0].detail, None);
}

#[tokio::test(start_paused = true)]
async fn a_credential_in_the_address_is_never_listed() {
    let rig = rig(FakePeer::with_script(script(1)), Scripted::new());
    let stream = rig.hub.upsert("cam", &["whep://user:hunter2@cam.local/hall/whep#token=abcdef"]).unwrap();
    let _viewer = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let listed = format!("{:?}", stream.snapshot());
    assert!(!listed.contains("hunter2") && !listed.contains("abcdef"), "{listed}");
    assert_eq!(
        rig.seen.urls.lock().unwrap()[0],
        "http://user:hunter2@cam.local/hall/whep",
        "the dialect gets it whole"
    );
}

/// What the source says once its first attempt failed. Read as soon as it is
/// said: nobody reads the stream once `subscribe` has given up, so the source
/// goes idle at the end of its first retry delay, which is random.
async fn failure_said(stream: &Arc<Stream>) -> String {
    let _ = stream.subscribe(&Want::all(), tag()).await;
    for _ in 0..200 {
        if let SourceState::Retrying { error, .. } | SourceState::Failed { error } = &stream.snapshot().sources[0].state
        {
            return error.clone();
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("no failure was said: {:?}", stream.snapshot().sources[0].state);
}

async fn failure_of(rig: &Rig, source: &str) -> String {
    failure_said(&rig.hub.upsert("cam", &[source]).unwrap()).await
}

#[tokio::test(start_paused = true)]
async fn the_signallings_failure_is_the_sources_with_the_same_class() {
    for (error, expected) in [
        (PeerError::Auth, "authentication refused"),
        (PeerError::Declined("404".into()), "declined: 404"),
        (PeerError::Busy("503".into()), "busy: 503"),
        (PeerError::Unsupported("a codec".into()), "unsupported: a codec"),
        (PeerError::Unreachable("refused".into()), "unreachable: refused"),
    ] {
        let rig = rig(FakePeer::new(), Scripted { fail: Some(error), ..Scripted::new() });
        assert_eq!(failure_of(&rig, "whep://cam/x").await, expected);
    }
}

#[tokio::test(start_paused = true)]
async fn a_session_that_never_connects_fails_within_the_handshake_timeout() {
    let slow = FakePeerScript { connect_delay: Duration::from_secs(3600), ..script(1) };
    let rig = rig(FakePeer::with_script(slow), Scripted::new());
    let error = failure_of(&rig, "whep://cam/x#handshake_timeout=2").await;
    assert!(error.contains("did not connect within 2000 ms"), "{error}");
    assert_eq!(rig.peer.live(), 0, "the session of a failed attempt is freed");
}

#[tokio::test(start_paused = true)]
async fn the_engines_own_connection_failure_is_the_sources() {
    let broken = FakePeerScript { connect: Err(PeerError::Protocol("bad fingerprint".into())), ..script(1) };
    let rig = rig(FakePeer::with_script(broken), Scripted::new());
    assert_eq!(failure_of(&rig, "whep://cam/x").await, "protocol error: bad fingerprint");
}

#[tokio::test(start_paused = true)]
async fn the_cap_on_pulled_sessions_is_a_busy_source_naming_the_key() {
    let rig = rig(FakePeer::with_script(script(1)).with_max_sessions(1), Scripted::new());
    let first = rig.hub.upsert("one", &["whep://cam/a"]).unwrap();
    let _held = first.subscribe(&Want::all(), tag()).await.unwrap();
    let second = rig.hub.upsert("two", &["whep://cam/b"]).unwrap();
    let error = failure_said(&second).await;
    assert!(error.starts_with("busy:") && error.contains("max_pull_sessions"), "{error}");
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_never_answers_its_delete_does_not_hold_the_stop() {
    let rig =
        rig(FakePeer::with_script(script(1)), Scripted { close_takes: Duration::from_secs(3600), ..Scripted::new() });
    let stream = rig.hub.upsert("cam", &["whep://cam/x"]).unwrap();
    let viewer = stream.subscribe(&Want::all(), tag()).await.unwrap();
    drop(viewer);
    // idle grace (1 s) then the close bound (2 s), no more.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(rig.peer.live(), 0, "the session is gone though its close never finished");
    assert_eq!(stream.snapshot().sources[0].state, SourceState::Idle);
}

#[tokio::test(start_paused = true)]
async fn a_source_that_stalls_is_restarted_and_the_old_session_is_closed() {
    let silent = FakePeerScript { tracks: vec![TrackInfo::video(Codec::H264)], ..FakePeerScript::default() };
    let rig = rig(FakePeer::with_script(silent), Scripted::new());
    let stream = rig.hub.upsert("cam", &["whep://cam/x#timeout=2"]).unwrap();
    let _viewer = stream.subscribe(&Want::all(), tag()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(rig.seen.closed.load(Ordering::SeqCst) >= 1, "a dropped run still ends its session at the peer");
    assert!(rig.peer.live() <= 1, "one session at a time: {}", rig.peer.live());
}

fn driver_of(text: &str, defaults: PeerConfig) -> PullDriver {
    let source = oxrtc_core::SourceSpec::parse(text).unwrap();
    let parsed = spec::parse(&source, &DialectRegistry::standard()).unwrap();
    PullDriver::new(parsed, Arc::new(FakePeer::new()), PullDefaults::new(defaults), source.redacted())
}

#[test]
fn the_sessions_config_is_the_defaults_with_the_sources_own_over_them() {
    let configured = PeerConfig {
        ice_servers: vec![IceServer::new(vec!["stun:configured.example.net".into()])],
        ..PeerConfig::default()
    };
    let plain = driver_of("whep://cam.example.net/x", configured.clone()).peer_config();
    assert_eq!(plain.ice_servers, configured.ice_servers);
    assert_eq!(plain.timeouts, oxrtc_core::PeerTimeouts::default());
    assert_eq!(plain.ice_policy, IcePolicy::All);
    let own = driver_of(
        "whep://cam.example.net/x#ice=relay#stun_timeout=1#handshake_timeout=2#tracks_timeout=3\
         #ice_servers={\"urls\":\"turn:t.example.net\",\"username\":\"u\",\"credential\":\"c\"}",
        configured,
    )
    .peer_config();
    assert_eq!(own.ice_servers.len(), 2, "the source's servers come after the configured ones");
    assert_eq!(own.ice_policy, IcePolicy::Relay);
    assert_eq!(
        (own.timeouts.stun_gather, own.timeouts.handshake, own.timeouts.tracks_gather),
        (Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(3))
    );
}

#[test]
fn servers_replaced_while_the_server_runs_reach_a_source_already_built() {
    let defaults = PullDefaults::new(PeerConfig::default());
    let source = oxrtc_core::SourceSpec::parse("whep://cam.example.net/x").unwrap();
    let parsed = spec::parse(&source, &DialectRegistry::standard()).unwrap();
    let driver = PullDriver::new(parsed, Arc::new(FakePeer::new()), defaults.clone(), source.redacted());
    assert!(driver.peer_config().ice_servers.is_empty());
    defaults.set_ice_servers(vec![IceServer::new(vec!["stun:late.example.net".into()])]);
    assert_eq!(driver.peer_config().ice_servers, vec![IceServer::new(vec!["stun:late.example.net".into()])]);
}

#[test]
fn a_relay_policy_of_the_configuration_is_not_undone_by_a_source() {
    let relay = PeerConfig { ice_policy: IcePolicy::Relay, ..PeerConfig::default() };
    assert_eq!(driver_of("whep://cam.example.net/x#ice=all", relay).peer_config().ice_policy, IcePolicy::Relay);
}

#[test]
fn the_loopback_candidate_is_gathered_only_for_a_loopback_signalling_host() {
    let loopback = |url: &str| driver_of(url, PeerConfig::default()).peer_config().address_filters.allow_loopback;
    for yes in [
        "whep://127.0.0.1:8889/x",
        "whep://localhost/x",
        "whep://LOCALHOST:1/x",
        "whep://[::1]:8889/x",
        "whep://user:pw@127.0.0.1/x",
        "webrtc:ws://127.9.9.9:1984/api/ws?src=a",
    ] {
        assert!(loopback(yes), "{yes}");
    }
    for no in [
        "whep://192.168.1.4/x",
        "whep://cam.example.net/x",
        "whep://127.0.0.1.example.net/x",
        "whep://example.net/x?host=127.0.0.1",
        "whep://[2001:db8::1]:8889/x",
        "whep://localhost.example.net/x",
    ] {
        assert!(!loopback(no), "{no}");
    }
}

#[test]
fn a_pulled_source_declares_nothing_and_asks_for_the_cheap_retry_cadence() {
    let driver = driver_of("whep://cam/x#timeout=40", PeerConfig::default());
    assert!(driver.declared().is_none() && !driver.local() && !driver.transcodes() && driver.alias().is_none());
    assert!(driver.cheap_attempts());
    assert_eq!(driver.stall_timeout(), Some(Duration::from_secs(40)));
    assert_eq!(driver_of("whep://cam/x", PeerConfig::default()).stall_timeout(), Some(Duration::from_secs(15)));
}

#[test]
fn the_admission_rule_starts_from_the_signalling_address_and_the_option() {
    let config = |url: &str| driver_of(url, PeerConfig::default()).peer_config();
    assert_eq!(config("whep://127.0.0.1:8889/a").signalling_ip, Some("127.0.0.1".parse().unwrap()));
    assert_eq!(config("whep://localhost/a").signalling_ip, Some("127.0.0.1".parse().unwrap()));
    assert_eq!(config("wheps://user:pw@[fd00::5]:8443/a").signalling_ip, Some("fd00::5".parse().unwrap()));
    assert_eq!(config("whep://192.168.1.20/a").signalling_ip, Some("192.168.1.20".parse().unwrap()));
    let named = config("whep://cam.example.net:8889/a");
    assert_eq!((named.signalling_ip, named.signalling_name.as_deref()), (None, Some("cam.example.net")));
    assert_eq!(config("whep://127.0.0.1/a").signalling_name, None, "a literal needs no lookup");
    assert!(!config("whep://cam.example.net/a").candidates_any);
    assert!(config("whep://cam.example.net/a#candidates=any").candidates_any);
    assert!(!config("whep://cam.example.net/a#candidates=strict").candidates_any);
}
