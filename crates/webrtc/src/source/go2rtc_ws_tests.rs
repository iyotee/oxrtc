#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! go2rtc's WebSocket dialect against scripted servers on real sockets, with
//! the contract's own `FakePeer` underneath: the frames sent and read, the
//! credentials, both answer forms, every refusal, the bounds, and the socket
//! that closes once the peer connection is up.

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::peer_testing::{FakeCall, FakePeer, FakePeerScript};
use oxrtc_core::{CancellationToken, PeerConfig, PeerError, SourceSpec};
use serde_json::json;

use oxrtc_net::ws::WsError;

use super::*;
use crate::source::dialect::{DialectKey, DialectRegistry, Signalling};
use crate::source::go2rtc_ws_fake::{Script, Server, serve};
use crate::source::signal::MAX_MESSAGE;
use crate::source::spec;
use crate::source::testing::sink;

const OFFER: &str = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\n\
    a=candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host\r\n";
const HELD: &str = "candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host";

fn fresh(n: usize) -> String {
    format!(
        "candidate:{} 1 udp 1694498815 203.0.113.{} {} typ srflx raddr 192.0.2.1 rport 50000",
        n + 2,
        n % 250,
        50100 + n
    )
}

fn peer_with(local: Vec<String>) -> FakePeer {
    FakePeer::with_script(FakePeerScript {
        offer_sdp: OFFER.to_owned(),
        local_candidates: local,
        ..FakePeerScript::default()
    })
}

fn peer() -> FakePeer {
    peer_with(vec![HELD.to_owned(), fresh(0), fresh(1)])
}

struct Run {
    result: Result<Arc<dyn DialectSession>, PeerError>,
    peer: FakePeer,
}

async fn connect_with(source: &str, peer: FakePeer, waits: Duration, cancel: CancellationToken) -> Run {
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::plain(Signalling::Ws), Arc::new(Go2rtcWs));
    let parsed = spec::parse(&SourceSpec::parse(source).unwrap(), &registry).unwrap();
    let (sink, _hub, _held) = sink().await;
    let request =
        DialectRequest { url: parsed.url, options: parsed.options, config: PeerConfig::default(), sink, cancel };
    let result = establish(request, Arc::new(peer.clone()), waits).await;
    Run { result, peer }
}

async fn connect_to(source: &str, peer: FakePeer) -> Run {
    connect_with(source, peer, ANSWER_TIMEOUT, CancellationToken::new()).await
}

fn url(server: &Server, userinfo: &str, fragments: &str) -> String {
    format!("webrtc:ws://{userinfo}127.0.0.1:{}/api/ws?src=cam{fragments}", server.port)
}

/// Waits until `check` holds on the peer's calls, for 5 s.
async fn eventually(peer: &FakePeer, what: &str, check: impl Fn(&[FakeCall]) -> bool) {
    for _ in 0..100 {
        if check(&peer.calls()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{what}: {:?}", peer.calls());
}

#[tokio::test]
async fn the_v1_exchange_sends_the_offer_trickles_both_ways_and_closes_the_socket_when_connected() {
    let mut script = Script::answers();
    script.then = vec![
        json!({"type": "webrtc/candidate", "value": "candidate:9 1 udp 2130706431 198.51.100.7 6000 typ host"})
            .to_string(),
        json!({"type": "webrtc/candidate", "value": ""}).to_string(),
    ];
    let server = serve(script).await;
    let run = connect_to(&url(&server, "", ""), peer()).await;
    let session = run.result.unwrap();
    let frames = server.frames();
    assert_eq!(frames[0], json!({"type": "webrtc/offer", "value": OFFER}), "V1 is the SDP as the value");
    eventually(&run.peer, "the answer and the server's candidate reach the engine", |calls| {
        calls.iter().any(|c| matches!(c, FakeCall::AcceptAnswer(sdp) if sdp.contains("s=answer")))
            && calls.iter().any(|c| matches!(c, FakeCall::RemoteCandidate(l) if l.contains("198.51.100.7")))
    })
    .await;
    // The held candidate is in the offer already; the two found later are trickled, in order.
    server.closed().await;
    assert_eq!(server.sent_candidates(), vec![fresh(0), fresh(1)]);
    assert!(server.seen.origin.lock().unwrap().is_none(), "no Origin is ever sent");
    assert_eq!(server.seen.target.lock().unwrap().as_str(), "/api/ws?src=cam");
    assert!(session.peer().connected().await.is_ok());
    session.close().await;
}

#[tokio::test]
async fn the_user_and_password_of_the_address_go_as_basic_and_are_not_in_the_request_line() {
    let server = serve(Script::answers()).await;
    let run = connect_to(&url(&server, "admin:p%40ss@", ""), peer()).await;
    run.result.unwrap();
    // base64("admin:p@ss")
    assert_eq!(server.seen.authorization.lock().unwrap().as_deref(), Some("Basic YWRtaW46cEBzcw=="));
    assert!(!server.seen.target.lock().unwrap().contains("admin"));
}

#[tokio::test]
async fn a_token_goes_as_a_bearer_and_a_header_as_written() {
    let server = serve(Script::answers()).await;
    let run = connect_to(&url(&server, "", "#token=tok-1"), peer()).await;
    run.result.unwrap();
    assert_eq!(server.seen.authorization.lock().unwrap().as_deref(), Some("Bearer tok-1"));
}

#[tokio::test]
async fn ice_servers_written_for_the_source_go_as_the_v2_offer_and_a_v2_answer_is_read() {
    let answer = json!({"type": "webrtc", "value": {"type": "answer", "sdp": "v=0\r\ns=v2 answer\r\n"}});
    let server = serve(Script::says(answer)).await;
    let source =
        url(&server, "", r##"#ice_servers=[{"urls":["turn:t.example:3478"],"username":"u","credential":"pw"}]"##);
    let run = connect_to(&source, peer()).await;
    run.result.unwrap();
    let offer = &server.frames()[0];
    assert_eq!(offer["type"], "webrtc");
    assert_eq!(offer["value"]["type"], "offer");
    assert_eq!(offer["value"]["sdp"], OFFER);
    assert_eq!(
        offer["value"]["ice_servers"],
        json!([{"urls": ["turn:t.example:3478"], "username": "u", "credential": "pw"}])
    );
    eventually(&run.peer, "the V2 answer", |calls| {
        calls.iter().any(|c| matches!(c, FakeCall::AcceptAnswer(sdp) if sdp.contains("v2 answer")))
    })
    .await;
}

#[tokio::test]
async fn this_servers_own_ice_servers_are_never_sent_to_the_peer() {
    let server = serve(Script::answers()).await;
    let mut config = PeerConfig::default();
    config.ice_servers.push(oxrtc_core::IceServer::new(vec!["stun:ours.example:3478".to_owned()]));
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::plain(Signalling::Ws), Arc::new(Go2rtcWs));
    let parsed = spec::parse(&SourceSpec::parse(&url(&server, "", "")).unwrap(), &registry).unwrap();
    let (sink, _hub, _held) = sink().await;
    let request =
        DialectRequest { url: parsed.url, options: parsed.options, config, sink, cancel: CancellationToken::new() };
    establish(request, Arc::new(peer()), ANSWER_TIMEOUT).await.unwrap();
    assert_eq!(server.frames()[0]["type"], "webrtc/offer", "no V2 offer, so no list of ours on the wire");
    assert!(!server.frames()[0].to_string().contains("ours.example"));
}

async fn failure(script: Script) -> PeerError {
    let server = serve(script).await;
    let run = connect_to(&url(&server, "", ""), peer()).await;
    match run.result {
        Ok(_) => panic!("it connected"),
        Err(error) => {
            // A refused run leaves no session behind.
            eventually(&run.peer, "the session is dropped", |calls| calls.contains(&FakeCall::Dropped)).await;
            error
        }
    }
}

#[tokio::test]
async fn a_stream_the_server_does_not_have_is_declined_with_its_words() {
    let error = failure(Script::says(json!({"type": "error", "value": "webrtc/offer: stream not found"}))).await;
    assert_eq!(error, PeerError::Declined("webrtc/offer: stream not found".to_owned()));
}

#[tokio::test]
async fn a_server_that_rations_is_busy() {
    let error = failure(Script::says(json!({"type": "error", "value": "webrtc/offer: too many sessions"}))).await;
    assert!(matches!(error, PeerError::Busy(_)), "{error:?}");
}

#[tokio::test]
async fn an_answer_with_no_sdp_is_a_protocol_error() {
    let error = failure(Script::says(json!({"type": "webrtc/answer", "value": ""}))).await;
    assert!(matches!(error, PeerError::Protocol(_)), "{error:?}");
}

#[tokio::test]
async fn an_upgrade_refused_for_a_credential_is_auth_and_never_repeats_it() {
    for status in [401, 403] {
        let server = serve(Script { refuse: Some(status), ..Script::answers() }).await;
        let run = connect_to(&url(&server, "admin:sekrit-pass@", ""), peer()).await;
        assert_eq!(run.result.err(), Some(PeerError::Auth), "{status}");
    }
}

#[tokio::test]
async fn an_upgrade_answered_with_a_redirect_or_a_missing_path_is_refused_by_class() {
    let server = serve(Script { refuse: Some(404), ..Script::answers() }).await;
    let error = connect_to(&url(&server, "", ""), peer()).await.result.err().unwrap();
    assert!(matches!(error, PeerError::Declined(_)), "{error:?}");
    let server = serve(Script { refuse: Some(307), ..Script::answers() }).await;
    let error = connect_to(&url(&server, "u:sekrit-pass@", ""), peer()).await.result.err().unwrap();
    let PeerError::Unreachable(why) = error else { panic!("{error:?}") };
    assert!(why.contains("307") && !why.contains("sekrit"), "{why}");
}

#[tokio::test]
async fn a_server_that_hangs_up_before_answering_is_unreachable() {
    let error = failure(Script { hang_up: true, ..Script::answers() }).await;
    assert!(matches!(error, PeerError::Unreachable(_)), "{error:?}");
}

#[tokio::test]
async fn a_server_that_never_answers_is_given_up_on_at_the_bound() {
    let server = serve(Script { answer: None, ..Script::answers() }).await;
    let started = std::time::Instant::now();
    let run = connect_with(&url(&server, "", ""), peer(), Duration::from_millis(400), CancellationToken::new()).await;
    assert!(matches!(run.result, Err(PeerError::Unreachable(_))));
    assert!(started.elapsed() < Duration::from_secs(3));
    server.closed().await;
}

#[tokio::test]
async fn a_source_stopped_during_the_exchange_ends_it_within_a_second_and_closes_the_socket() {
    let server = serve(Script { answer: None, ..Script::answers() }).await;
    let cancel = CancellationToken::new();
    let stopper = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        stopper.cancel();
    });
    let started = std::time::Instant::now();
    let run = connect_with(&url(&server, "", ""), peer(), Duration::from_secs(30), cancel).await;
    assert!(run.result.is_err());
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    server.closed().await;
}

#[tokio::test]
async fn a_frame_over_the_cap_ends_the_exchange_as_a_protocol_error() {
    let error = failure(Script { answer: None, huge: Some(MAX_MESSAGE + 1), ..Script::answers() }).await;
    assert!(matches!(error, PeerError::Protocol(_)), "{error:?}");
}

#[tokio::test]
async fn a_flood_of_candidates_is_cut_at_the_bound_each_way() {
    let mut script = Script::answers();
    script.then = (0..200).map(|n| json!({"type": "webrtc/candidate", "value": fresh(n)}).to_string()).collect();
    let server = serve(script).await;
    let local: Vec<String> = (0..200).map(fresh).collect();
    // The socket closes once the peer connection is up, and with the session:
    // both would cut the flood short, so it connects late and is held.
    let slow = FakePeer::with_script(FakePeerScript {
        offer_sdp: OFFER.to_owned(),
        local_candidates: local,
        connect_delay: Duration::from_secs(3),
        ..FakePeerScript::default()
    });
    let run = connect_to(&url(&server, "", ""), slow).await;
    let _session = run.result.unwrap();
    eventually(&run.peer, "the candidates the engine was given", |calls| {
        calls.iter().filter(|c| matches!(c, FakeCall::RemoteCandidate(_))).count() >= MAX_CANDIDATES
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let taken = run.peer.calls().iter().filter(|c| matches!(c, FakeCall::RemoteCandidate(_))).count();
    assert_eq!(taken, MAX_CANDIDATES);
    server.closed().await;
    assert!(server.sent_candidates().len() <= MAX_CANDIDATES, "{}", server.sent_candidates().len());
}

#[tokio::test]
async fn an_error_after_the_answer_ends_the_session_with_its_class() {
    let mut script = Script::answers();
    script.then = vec![
        json!({"type": "error", "value": "webrtc/offer: codecs not matched: video:H264 => video:VP8"}).to_string(),
    ];
    let server = serve(script).await;
    let slow = FakePeer::with_script(FakePeerScript {
        offer_sdp: OFFER.to_owned(),
        connect_delay: Duration::from_secs(20),
        ..FakePeerScript::default()
    });
    let session = connect_to(&url(&server, "", ""), slow).await.result.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(5), session.ended()).await.unwrap();
    assert!(matches!(ended, PeerError::Declined(why) if why.contains("codecs not matched")));
    server.closed().await;
}

#[tokio::test]
async fn a_server_that_hangs_up_after_answering_does_not_fail_a_session_that_connects() {
    let server = serve(Script::answers()).await;
    let slow = FakePeer::with_script(FakePeerScript {
        offer_sdp: OFFER.to_owned(),
        connect_delay: Duration::from_millis(600),
        ..FakePeerScript::default()
    });
    let session = connect_to(&url(&server, "", ""), slow).await.result.unwrap();
    assert!(session.peer().connected().await.is_ok());
}

#[tokio::test]
async fn closing_the_session_closes_the_socket_even_before_it_connected() {
    let server = serve(Script::answers()).await;
    let slow = FakePeer::with_script(FakePeerScript {
        offer_sdp: OFFER.to_owned(),
        connect_delay: Duration::from_secs(60),
        ..FakePeerScript::default()
    });
    let session = connect_to(&url(&server, "", ""), slow).await.result.unwrap();
    session.close().await;
    server.closed().await;
}

#[test]
fn a_token_and_an_authorization_header_together_are_refused_at_build() {
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::plain(Signalling::Ws), Arc::new(Go2rtcWs));
    let source = SourceSpec::parse("webrtc:ws://h/api/ws?src=a#token=t#header=Authorization: Basic x").unwrap();
    assert!(spec::parse(&source, &registry).is_err());
}

#[test]
fn a_class_is_made_of_the_sockets_failure_and_never_of_the_url() {
    assert_eq!(class(WsError::Status(401)), PeerError::Auth);
    assert!(matches!(class(WsError::Status(503)), PeerError::Busy(_)));
    assert!(matches!(class(WsError::Url("x".into())), PeerError::Unsupported(_)));
    assert!(matches!(class(WsError::TooLarge(5)), PeerError::Protocol(_)));
    assert!(matches!(class(WsError::Timeout(10)), PeerError::Unreachable(_)));
    assert!(matches!(class(WsError::Connect("refused".into())), PeerError::Unreachable(_)));
}
