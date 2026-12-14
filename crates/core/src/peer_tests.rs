#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::time::Duration;

use tokio::time::Instant;

use bytes::Bytes;

use super::*;
use crate::channel::Channel;
use crate::frame::Frame;
use crate::limits::Limits;
use crate::media::TrackInfo;
use crate::peer_testing::{FakeCall, FakePeer, FakePeerScript};

fn sink() -> ProducerSink {
    ProducerSink::new(Channel::new(&Limits::default(), Instant::now(), "pull".into()))
}

/// One H.264 keyframe in the core's length-prefixed form.
fn keyframe(n: i64) -> Frame {
    Frame::new(0, n * 3600, true, Bytes::from_static(&[0, 0, 0, 2, 0x65, 0x88]))
}

fn scripted(frames: usize) -> FakePeerScript {
    FakePeerScript {
        tracks: vec![TrackInfo::video(Codec::H264)],
        frames: (0..frames as i64).map(keyframe).collect(),
        ..FakePeerScript::default()
    }
}

fn recv_video() -> Vec<PeerMedia> {
    vec![PeerMedia::recv(MediaKind::Video, vec![Codec::H264, Codec::H265])]
}

async fn until(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("{what}");
}

#[tokio::test]
async fn an_offered_session_connects_and_publishes_what_the_script_says() {
    let peer = FakePeer::with_script(scripted(3));
    let sink = sink();
    let session = peer.open(PeerConfig::default(), sink.clone(), CancellationToken::new()).unwrap();
    let offer = session.offer(&recv_video()).await.unwrap();
    assert!(offer.contains("fake offer"));
    session.accept_answer("v=0\r\n").await.unwrap();
    session.connected().await.unwrap();
    until("three frames published", || session.stats().packets == 3).await;
    assert_eq!(sink.tracks().unwrap().len(), 1, "the tracks came with the negotiation");
    assert_eq!(
        peer.calls(),
        vec![FakeCall::Open, FakeCall::Offer(recv_video()), FakeCall::AcceptAnswer("v=0\r\n".into())]
    );
}

#[tokio::test]
async fn an_answering_session_returns_its_answer_and_connects() {
    let peer = FakePeer::with_script(scripted(1));
    let session = peer.open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap();
    let answer = session.accept_offer("v=0\r\ns=theirs\r\n").await.unwrap();
    assert!(answer.contains("fake answer"));
    session.connected().await.unwrap();
    until("one frame published", || session.stats().packets == 1).await;
}

#[tokio::test]
async fn a_session_takes_one_role_and_an_answer_needs_an_offer() {
    let peer = FakePeer::new();
    let session = peer.open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap();
    assert!(matches!(session.accept_answer("v=0\r\n").await, Err(PeerError::Protocol(_))));
    session.offer(&recv_video()).await.unwrap();
    assert!(matches!(session.accept_offer("v=0\r\n").await, Err(PeerError::Protocol(_))));
}

#[tokio::test]
async fn the_seventeenth_session_is_refused_naming_the_key_and_a_dropped_one_frees_its_place() {
    let peer = FakePeer::new();
    let mut open = Vec::new();
    for _ in 0..DEFAULT_MAX_PULL_SESSIONS {
        open.push(peer.open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap());
    }
    assert_eq!(peer.live(), 16);
    let Err(PeerError::Busy(why)) = peer.open(PeerConfig::default(), sink(), CancellationToken::new()) else {
        panic!("the 17th session must be Busy");
    };
    assert!(why.contains("webrtc.max_pull_sessions"), "{why}");
    drop(open.pop());
    assert_eq!(peer.live(), 15, "a place is free the moment its session is dropped");
    peer.open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap();
}

#[tokio::test]
async fn an_sdp_past_64_kib_is_refused_on_both_sides_of_the_exchange() {
    let peer = FakePeer::new();
    let big = "a".repeat(MAX_SDP_BYTES + 1);
    let answerer = peer.open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap();
    assert!(matches!(answerer.accept_offer(&big).await, Err(PeerError::Protocol(_))));
    let offerer = peer.open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap();
    offerer.offer(&recv_video()).await.unwrap();
    assert!(matches!(offerer.accept_answer(&big).await, Err(PeerError::Protocol(_))));
    let edge = "a".repeat(MAX_SDP_BYTES);
    answerer.accept_offer(&edge).await.unwrap();
}

#[tokio::test]
async fn remote_candidates_are_bounded_per_session_and_per_message() {
    let peer = FakePeer::new();
    let session = peer.open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap();
    let line = "candidate:1 1 UDP 1 192.0.2.7 4000 typ host";
    for _ in 0..MAX_CANDIDATES_PER_SESSION {
        session.remote_candidate(line).unwrap();
    }
    assert!(matches!(session.remote_candidate(line), Err(PeerError::Protocol(_))), "the 65th");
    let session = peer.open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap();
    let many = vec![line; MAX_CANDIDATES_PER_MESSAGE + 1].join("\n");
    assert!(matches!(session.remote_candidate(&many), Err(PeerError::Protocol(_))));
    session.remote_candidate(&vec![line; MAX_CANDIDATES_PER_MESSAGE].join("\n")).unwrap();
}

#[tokio::test]
async fn local_candidates_end_with_a_marker_and_come_once() {
    let peer = FakePeer::new();
    let session = peer.open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap();
    let mut candidates = session.local_candidates();
    assert!(matches!(candidates.recv().await, Some(LocalCandidate::Line(l)) if l.starts_with("candidate:")));
    assert_eq!(candidates.recv().await, Some(LocalCandidate::End));
    assert!(session.local_candidates().recv().await.is_none(), "a second ask finds nothing");
}

#[tokio::test]
async fn a_failed_connection_reaches_every_waiter_with_the_same_error() {
    let script = FakePeerScript { connect: Err(PeerError::Auth), ..FakePeerScript::default() };
    let peer = FakePeer::with_script(script);
    let session = peer.open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap();
    session.accept_offer("v=0\r\n").await.unwrap();
    assert_eq!(session.connected().await, Err(PeerError::Auth));
    assert_eq!(session.connected().await, Err(PeerError::Auth));
}

#[tokio::test]
async fn a_session_that_failed_or_was_cancelled_says_why_it_ended() {
    let script =
        FakePeerScript { connect: Err(PeerError::Declined("no such stream".into())), ..FakePeerScript::default() };
    let session = FakePeer::with_script(script).open(PeerConfig::default(), sink(), CancellationToken::new()).unwrap();
    session.accept_offer("v=0\r\n").await.unwrap();
    assert_eq!(session.ended().await, PeerError::Declined("no such stream".into()));
    let cancel = CancellationToken::new();
    let session = FakePeer::new().open(PeerConfig::default(), sink(), cancel.clone()).unwrap();
    session.accept_offer("v=0\r\n").await.unwrap();
    session.connected().await.unwrap();
    cancel.cancel();
    assert!(matches!(session.ended().await, PeerError::Unreachable(_)));
}

#[tokio::test]
async fn cancelling_the_source_ends_a_connection_still_in_progress() {
    let script = FakePeerScript { connect_delay: Duration::from_secs(60), ..FakePeerScript::default() };
    let peer = FakePeer::with_script(script);
    let cancel = CancellationToken::new();
    let session = peer.open(PeerConfig::default(), sink(), cancel.clone()).unwrap();
    session.accept_offer("v=0\r\n").await.unwrap();
    cancel.cancel();
    assert!(matches!(session.connected().await, Err(PeerError::Unreachable(_))));
}

#[test]
fn every_error_class_maps_onto_the_source_error_of_the_same_name() {
    use SourceError as S;
    let cases = [
        (PeerError::Unreachable("x".into()), S::Unreachable("x".into())),
        (PeerError::Auth, S::Auth),
        (PeerError::Declined("x".into()), S::Declined("x".into())),
        (PeerError::Busy("x".into()), S::Busy("x".into())),
        (PeerError::Protocol("x".into()), S::Protocol("x".into())),
        (PeerError::Unsupported("x".into()), S::Unsupported("x".into())),
    ];
    for (peer, source) in cases {
        assert_eq!(format!("{:?}", SourceError::from(peer.clone())), format!("{source:?}"), "{peer}");
    }
}

#[test]
fn a_config_names_no_public_server_and_keeps_mediamtxs_timeouts() {
    let config = PeerConfig::default();
    assert!(config.ice_servers.is_empty(), "no public STUN or TURN server by default");
    assert_eq!(config.ice_policy, IcePolicy::All);
    assert_eq!(config.timeouts.stun_gather, Duration::from_secs(5));
    assert_eq!(config.timeouts.handshake, Duration::from_secs(10));
    assert_eq!(config.timeouts.tracks_gather, Duration::from_secs(2));
    assert!(!config.address_filters.allow_loopback, "loopback only when the signalling host is");
}

#[test]
fn an_ice_server_never_shows_its_credential() {
    let server = IceServer::new(vec!["turn:turn.example:3478".into()])
        .with_credential("user", Secret::new("hunter2-the-credential".to_owned()));
    let shown = format!("{server:?}");
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(shown.contains("user"));
}

#[test]
fn the_ice_policy_reads_and_writes_its_two_names() {
    for policy in [IcePolicy::All, IcePolicy::Relay] {
        assert_eq!(IcePolicy::parse(policy.as_str()), Some(policy));
    }
    assert_eq!(IcePolicy::parse("host"), None);
}
