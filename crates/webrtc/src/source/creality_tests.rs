#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! The Creality dialect against a scripted printer on a real socket, with the
//! contract's own `FakePeer` underneath: the one request, its headers and
//! body, the repair of the answer before the engine sees it, and every
//! refusal.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use oxrtc_core::peer_testing::{FakeCall, FakePeer, FakePeerScript};
use oxrtc_core::{CancellationToken, MediaKind, PeerConfig, PeerDirection, PeerError, SourceSpec};

use super::*;
use crate::source::dialect::{DialectKey, DialectRegistry, Signalling};
use crate::source::spec;
use crate::source::testing::sink;
use crate::source::whep_fake::{Reply, Seen, serve};

const OFFER: &str = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\n\
    a=ice-ufrag:abcd\r\na=ice-pwd:secretpwd0123456789ab\r\n";
const LOCAL: &str = "candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host";
const PRINTER_ANSWER: &str = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 96 97\r\na=mid:0\r\na=rtpmap:96 VP8/90000\r\na=fmtp:96 x-google-start-bitrate=800\r\n\
a=rtpmap:97 H264/90000\r\na=fmtp:97 profile-level-id=42e01f\r\na=fmtp:97 x-google-min-bitrate=300\r\n";

fn envelope(sdp: &str) -> Vec<u8> {
    let json = serde_json::json!({ "type": "answer", "sdp": sdp }).to_string();
    base64::engine::general_purpose::STANDARD.encode(json).into_bytes()
}

fn printer() -> impl Fn(&Seen) -> Reply {
    |_| Reply::status(200).body(&envelope(PRINTER_ANSWER))
}

fn peer() -> FakePeer {
    FakePeer::with_script(FakePeerScript {
        offer_sdp: OFFER.to_owned(),
        local_candidates: vec![LOCAL.to_owned()],
        ..FakePeerScript::default()
    })
}

struct Run {
    result: Result<Arc<dyn DialectSession>, PeerError>,
    peer: FakePeer,
}

async fn connect_with(source: &str, peer: FakePeer, config: PeerConfig) -> Run {
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::vendor(Signalling::Http, "creality"), Arc::new(Creality));
    let parsed = spec::parse(&SourceSpec::parse(source).unwrap(), &registry).unwrap();
    let (sink, _hub, _held) = sink().await;
    let request =
        DialectRequest { url: parsed.url, options: parsed.options, config, sink, cancel: CancellationToken::new() };
    let result = Creality.connect(request, Arc::new(peer.clone())).await;
    Run { result, peer }
}

async fn connect_to(source: &str) -> Run {
    connect_with(source, peer(), PeerConfig::default()).await
}

fn url(port: u16, fragments: &str) -> String {
    format!("webrtc:http://127.0.0.1:{port}/call/webrtc_local#format=creality{fragments}")
}

#[tokio::test]
async fn one_post_of_the_enveloped_offer_and_the_repaired_answer_reaches_the_engine() {
    let server = serve(printer()).await;
    let run = connect_to(&url(server.addr.port(), "")).await;
    let session = run.result.unwrap();
    let seen = server.requests();
    assert_eq!(seen.len(), 1, "no OPTIONS, no PATCH: {seen:?}");
    let post = &seen[0];
    assert_eq!((post.method.as_str(), post.path.as_str()), ("POST", "/call/webrtc_local"));
    assert_eq!(post.headers.get("content-type").map(String::as_str), Some("plain/text"));
    let json = base64::engine::general_purpose::STANDARD.decode(&post.body).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
    assert_eq!(value["type"], "offer");
    let sdp = value["sdp"].as_str().unwrap();
    assert!(sdp.contains("a=mid:0") && sdp.contains(LOCAL), "a complete offer: {sdp}");
    let calls = run.peer.calls();
    let FakeCall::Offer(lines) = calls.iter().find(|c| matches!(c, FakeCall::Offer(_))).unwrap() else { panic!() };
    assert_eq!(lines.len(), 1, "video only");
    assert_eq!((lines[0].kind, lines[0].direction), (MediaKind::Video, PeerDirection::RecvOnly));
    let answer = calls
        .iter()
        .find_map(|c| if let FakeCall::AcceptAnswer(a) = c { Some(a.clone()) } else { None })
        .expect("the answer was applied");
    assert!(answer.contains("m=video 9 UDP/TLS/RTP/SAVPF 97\r\n"), "{answer}");
    assert!(!answer.contains("x-google") && !answer.contains("VP8"), "{answer}");
    assert!(answer.contains("a=fmtp:97 profile-level-id=42e01f"));
    session.close().await;
    assert_eq!(server.requests().len(), 1, "a printer has no session to end at its side");
}

#[tokio::test]
async fn audio_is_never_offered_even_when_the_operator_allows_it() {
    let server = serve(printer()).await;
    let run = connect_to(&url(server.addr.port(), "#media=video,audio")).await;
    run.result.unwrap();
    let calls = run.peer.calls();
    let FakeCall::Offer(lines) = calls.iter().find(|c| matches!(c, FakeCall::Offer(_))).unwrap() else { panic!() };
    assert!(lines.iter().all(|m| m.kind == MediaKind::Video), "{lines:?}");
}

#[test]
fn a_source_that_asks_for_audio_only_is_refused_at_build() {
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::vendor(Signalling::Http, "creality"), Arc::new(Creality));
    let spec = SourceSpec::parse("webrtc:http://127.0.0.1:1/x#format=creality#media=audio").unwrap();
    assert!(spec::parse(&spec, &registry).is_err_and(|e| e.to_string().contains("video")));
}

#[tokio::test]
async fn the_credentials_are_a_bearer_or_basic_and_a_header_as_written() {
    let server = serve(printer()).await;
    connect_to(&url(server.addr.port(), "#token=sekrit#header=X-Printer: 7")).await.result.unwrap();
    let post = &server.requests()[0];
    assert_eq!(post.headers.get("authorization").map(String::as_str), Some("Bearer sekrit"));
    assert_eq!(post.headers.get("x-printer").map(String::as_str), Some("7"));
    let server = serve(printer()).await;
    let with_user =
        format!("webrtc:http://me:p%40ss@127.0.0.1:{}/call/webrtc_local#format=creality", server.addr.port());
    connect_to(&with_user).await.result.unwrap();
    let basic = base64::engine::general_purpose::STANDARD.encode("me:p@ss");
    assert_eq!(server.requests()[0].headers.get("authorization"), Some(&format!("Basic {basic}")));
}

async fn failure_of(reply: Reply) -> PeerError {
    let reply = std::sync::Mutex::new(Some(reply));
    let server = serve(move |_| reply.lock().unwrap().take().unwrap_or_else(|| Reply::status(500))).await;
    connect_to(&url(server.addr.port(), "")).await.result.err().expect("a refusal")
}

#[tokio::test]
async fn every_status_is_classed_as_a_pulled_sources_errors_are() {
    assert!(matches!(failure_of(Reply::status(401)).await, PeerError::Auth));
    assert!(matches!(failure_of(Reply::status(403)).await, PeerError::Auth));
    assert!(matches!(failure_of(Reply::status(404)).await, PeerError::Declined(_)));
    assert!(matches!(failure_of(Reply::status(503)).await, PeerError::Busy(_)));
    assert!(matches!(failure_of(Reply::status(500)).await, PeerError::Unreachable(_)));
}

#[tokio::test]
async fn an_answer_that_is_not_an_envelope_is_a_protocol_error() {
    for body in [b"" as &[u8], b"@@@@", b"{\"sdp\":\"nope\"}", &envelope("v=0\r\ns=-\r\n")] {
        let error = failure_of(Reply::status(200).body(body)).await;
        assert!(matches!(error, PeerError::Protocol(_)), "{error:?} for {body:?}");
    }
}

#[tokio::test]
async fn a_hostile_answer_reaches_the_engine_only_as_repaired_text_and_its_refusal_is_the_engines() {
    let run_peer = FakePeer::with_script(FakePeerScript { offer_sdp: OFFER.to_owned(), ..FakePeerScript::default() });
    let server = serve(|_| Reply::status(200).body(&envelope("v=0\r\nm=video 9 X 1 2 3 4 5 6\r\n"))).await;
    let run = connect_with(&url(server.addr.port(), ""), run_peer, PeerConfig::default()).await;
    run.result.unwrap();
    let answer = run
        .peer
        .calls()
        .into_iter()
        .find_map(|c| if let FakeCall::AcceptAnswer(a) = c { Some(a) } else { None })
        .unwrap();
    assert_eq!(answer, "v=0\r\nm=video 9 X 2 3 4 5 6\r\n");
}

#[tokio::test]
async fn a_printer_that_never_answers_ends_at_the_handshake_bound() {
    let server = serve(|_| Reply::Silent(Duration::from_secs(30))).await;
    let mut config = PeerConfig::default();
    config.timeouts.handshake = Duration::from_millis(400);
    let started = std::time::Instant::now();
    let run = connect_with(&url(server.addr.port(), ""), peer(), config).await;
    assert!(matches!(run.result.err().unwrap(), PeerError::Unreachable(_)));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn a_redirect_to_another_host_is_not_followed_unless_asked() {
    let server = serve(|_| Reply::status(307).with("Location", "http://localhost:9/elsewhere")).await;
    let refused = connect_to(&url(server.addr.port(), "")).await.result.err().unwrap();
    assert!(matches!(refused, PeerError::Protocol(ref m) if m.contains("redirect")), "{refused:?}");
}

#[tokio::test]
async fn the_fragments_a_creality_source_reads_are_listed_and_no_other_is_taken() {
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::vendor(Signalling::Http, "creality"), Arc::new(Creality));
    let spec = SourceSpec::parse("webrtc:http://127.0.0.1:1/x#format=creality#cameraId=1").unwrap();
    assert!(spec::parse(&spec, &registry).is_err_and(|e| e.to_string().contains("unknown option #cameraId")));
}
