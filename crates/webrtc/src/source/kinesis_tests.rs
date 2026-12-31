#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! Amazon Kinesis' viewer against a scripted master on a real socket, with the
//! contract's own `FakePeer` underneath: the frames sent and read, the order
//! of the offer and the candidates, the quirks of the service (a message cut
//! short, candidates before and after the answer, a message type nobody
//! knows), every refusal, the bounds, the signed URL's secrecy and the socket
//! that outlives the connection by its linger.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use oxrtc_core::peer_testing::{FakeCall, FakePeer, FakePeerScript};
use oxrtc_core::{CancellationToken, PeerConfig, PeerError, SourceSpec};
use serde_json::{Value, json};

use super::*;
use crate::source::dialect::{DialectKey, DialectRegistry, Signalling};
use crate::source::go2rtc_ws_fake::{Script, Server, serve};
use crate::source::spec;
use crate::source::testing::sink;
use crate::source::ws_exchange::MAX_CANDIDATES;

const OFFER: &str = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\n\
    a=ice-ufrag:uf12\r\na=ice-pwd:0123456789012345678901\r\na=candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host\r\n";
const HELD: &str = "candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host";
const SIGNATURE: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
const ANSWER_SDP: &str = "v=0\r\ns=answer\r\n";

fn fresh(n: usize) -> String {
    format!(
        "candidate:{} 1 udp 1694498815 203.0.113.{} {} typ srflx raddr 192.0.2.1 rport 50000",
        n + 2,
        n % 250,
        50100 + n
    )
}

fn b64(value: &Value) -> String {
    base64::engine::general_purpose::STANDARD.encode(value.to_string())
}

fn answer_frame() -> String {
    json!({"messageType": "SDP_ANSWER", "messagePayload": b64(&json!({"type": "answer", "sdp": ANSWER_SDP}))})
        .to_string()
}

fn candidate_frame(line: &str) -> String {
    json!({"messageType": "ICE_CANDIDATE", "messagePayload": b64(&json!({"candidate": line, "sdpMid": "0"}))})
        .to_string()
}

/// A master that answers the offer.
fn master() -> Script {
    Script { answer: Some(answer_frame()), ..Script::answers() }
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

fn registry() -> DialectRegistry {
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::vendor(Signalling::Ws, "kinesis"), Arc::new(KinesisViewer));
    registry
}

async fn connect_with(
    source: &str,
    peer: FakePeer,
    waits: Duration,
    linger: Duration,
    cancel: CancellationToken,
) -> Run {
    let parsed = spec::parse(&SourceSpec::parse(source).unwrap(), &registry()).unwrap();
    let (sink, _hub, _held) = sink().await;
    let request =
        DialectRequest { url: parsed.url, options: parsed.options, config: PeerConfig::default(), sink, cancel };
    let result = establish_with(request, Arc::new(peer.clone()), waits, linger).await;
    Run { result, peer }
}

async fn connect_to(source: &str, peer: FakePeer) -> Run {
    connect_with(source, peer, ANSWER_TIMEOUT, Duration::from_millis(100), CancellationToken::new()).await
}

/// A signed URL of the shape the service hands out, pointing at `server`.
fn url(server: &Server, fragments: &str) -> String {
    format!(
        "webrtc:ws://127.0.0.1:{}/?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-ChannelARN=arn%3Aaws%3Akinesisvideo&\
         X-Amz-ClientId=viewer-1&X-Amz-Signature={SIGNATURE}{fragments}#format=kinesis",
        server.port
    )
}

/// What a frame of the viewer carries, decoded.
fn payload(frame: &Value) -> Value {
    let bytes = base64::engine::general_purpose::STANDARD.decode(frame["messagePayload"].as_str().unwrap()).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn sent_candidates(server: &Server) -> Vec<String> {
    server
        .frames()
        .iter()
        .filter(|f| f["action"] == "ICE_CANDIDATE")
        .map(|f| payload(f)["candidate"].as_str().unwrap().to_owned())
        .collect()
}

async fn eventually(peer: &FakePeer, what: &str, check: impl Fn(&[FakeCall]) -> bool) {
    for _ in 0..100 {
        if check(&peer.calls()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{what}: {:?}", peer.calls());
}

fn remote_candidates(peer: &FakePeer) -> Vec<String> {
    peer.calls()
        .iter()
        .filter_map(|c| match c {
            FakeCall::RemoteCandidate(line) => Some(line.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_viewer_offers_first_then_trickles_and_reads_the_masters_answer_and_candidates() {
    let mut script = master();
    script.then = vec![candidate_frame("candidate:9 1 udp 2130706431 198.51.100.7 6000 typ host"), candidate_frame("")];
    let server = serve(script).await;
    let run = connect_to(&url(&server, ""), peer()).await;
    let session = run.result.unwrap();
    let frames = server.frames();
    assert_eq!(frames[0]["action"], "SDP_OFFER", "no candidate goes before the offer");
    assert_eq!(frames[0]["recipientClientId"], "viewer-1");
    assert_eq!(payload(&frames[0]), json!({"type": "offer", "sdp": OFFER}));
    eventually(&run.peer, "the answer and the master's candidate reach the engine", |calls| {
        calls.iter().any(|c| matches!(c, FakeCall::AcceptAnswer(sdp) if sdp.contains("s=answer")))
            && calls.iter().any(|c| matches!(c, FakeCall::RemoteCandidate(l) if l.contains("198.51.100.7")))
    })
    .await;
    server.closed().await;
    // The held candidate is in the offer already; the two found later are trickled, in order, named by the offer.
    assert_eq!(sent_candidates(&server), vec![fresh(0), fresh(1)]);
    let first = server.frames().into_iter().find(|f| f["action"] == "ICE_CANDIDATE").unwrap();
    assert_eq!(first["recipientClientId"], "viewer-1");
    assert_eq!(payload(&first)["sdpMid"], "0");
    assert_eq!(payload(&first)["usernameFragment"], "uf12");
    assert!(server.seen.origin.lock().unwrap().is_none(), "no Origin is ever sent");
    assert!(session.peer().connected().await.is_ok());
    session.close().await;
}

#[tokio::test]
async fn the_signed_url_reaches_the_service_whole_and_is_not_changed() {
    let server = serve(master()).await;
    let run = connect_to(&url(&server, ""), peer()).await;
    run.result.unwrap();
    let target = server.seen.target.lock().unwrap().clone();
    assert!(target.starts_with("/?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-ChannelARN=arn%3Aaws%3Akinesisvideo&"));
    assert!(target.contains("X-Amz-ClientId=viewer-1") && target.contains(SIGNATURE), "{target}");
    assert!(server.seen.authorization.lock().unwrap().is_none(), "the URL is the credential, no header is added");
}

#[tokio::test]
async fn candidates_before_the_answer_are_held_and_given_to_the_engine_after_it() {
    let mut script = master();
    script.before = vec![candidate_frame("candidate:7 1 udp 2130706431 198.51.100.7 6000 typ host")];
    let server = serve(script).await;
    let run = connect_to(&url(&server, ""), peer()).await;
    run.result.unwrap();
    eventually(&run.peer, "the early candidate reaches the engine, after the answer", |calls| {
        let answer = calls.iter().position(|c| matches!(c, FakeCall::AcceptAnswer(_)));
        let early = calls.iter().position(|c| matches!(c, FakeCall::RemoteCandidate(l) if l.contains("198.51.100.7")));
        matches!((answer, early), (Some(answer), Some(early)) if answer < early)
    })
    .await;
}

#[tokio::test]
async fn what_the_service_cuts_short_or_the_exchange_does_not_know_is_skipped() {
    let good = answer_frame();
    let mut script = master();
    script.before = vec![
        good[..good.len() / 2].to_owned(),
        json!({"messageType": "SDP_ANSWER", "messagePayload": "!!!"}).to_string(),
        json!({"messageType": "ICE_CANDIDATE", "messagePayload": b64(&json!({"candidate": "candidate:x"}))[..9]})
            .to_string(),
        json!({"messageType": "GO_AWAY"}).to_string(),
        json!({"messageType": "RECONNECT_ICE_SERVER"}).to_string(),
        json!({"messageType": "FROM_THE_FUTURE", "messagePayload": 5}).to_string(),
        "not json at all".to_owned(),
    ];
    let server = serve(script).await;
    let run = connect_to(&url(&server, ""), peer()).await;
    run.result.unwrap();
    eventually(&run.peer, "the real answer is taken", |calls| {
        calls.iter().any(|c| matches!(c, FakeCall::AcceptAnswer(sdp) if sdp.contains("s=answer")))
    })
    .await;
    assert!(remote_candidates(&run.peer).is_empty(), "no broken frame became a candidate");
}

#[tokio::test]
async fn the_socket_outlives_the_connection_by_its_linger_and_then_closes() {
    let server = serve(master()).await;
    let run =
        connect_with(&url(&server, ""), peer(), ANSWER_TIMEOUT, Duration::from_millis(1200), CancellationToken::new())
            .await;
    let session = run.result.unwrap();
    session.peer().connected().await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!server.seen.done.load(std::sync::atomic::Ordering::SeqCst), "the socket is still open");
    server.closed().await;
}

fn parse_error(source: &str) -> String {
    match spec::parse(&SourceSpec::parse(source).unwrap(), &registry()) {
        Ok(_) => panic!("accepted: {source}"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn a_source_with_no_client_id_anywhere_is_refused_naming_it() {
    let refused =
        parse_error("webrtc:wss://v-1.kinesisvideo.eu-west-1.amazonaws.com/?X-Amz-Signature=abc#format=kinesis");
    assert!(refused.contains("#client_id") && !refused.contains("abc"), "{refused}");
    let blank = parse_error("webrtc:wss://v-1.kinesisvideo.eu-west-1.amazonaws.com/?X-Amz-ClientId=#format=kinesis");
    assert!(blank.contains("#client_id"), "{blank}");
}

#[test]
fn the_client_id_is_the_fragments_else_the_one_the_signed_url_names() {
    let parse = |text: &str| spec::parse(&SourceSpec::parse(text).unwrap(), &registry()).unwrap().options;
    let from_url = parse("webrtc:wss://h/?X-Amz-ClientId=ABC%20D&X-Amz-Signature=s#format=kinesis");
    assert_eq!(client_id_of(&from_url).as_deref(), Some("ABC D"));
    let own = parse("webrtc:wss://h/?X-Amz-ClientId=ABC#format=kinesis#client_id=mine");
    assert_eq!(client_id_of(&own).as_deref(), Some("mine"), "the fragment wins");
}

#[test]
fn the_ice_servers_are_the_sources_own_up_to_eight_with_turns_over_tls_and_no_default() {
    let parse = |servers: &str| {
        spec::parse(
            &SourceSpec::parse(&format!("webrtc:wss://h/?X-Amz-ClientId=a#format=kinesis#ice_servers={servers}"))
                .unwrap(),
            &registry(),
        )
    };
    let plain = parse(r#"[{"urls":"stun:stun.kinesisvideo.eu-west-1.amazonaws.com:443"}]"#).unwrap();
    assert_eq!(plain.options.ice_servers.len(), 1);
    let tls = parse(
        r#"[{"urls":["turns:1-2-3-4.t-abc.kinesisvideo.eu-west-1.amazonaws.com:443?transport=tcp"],"username":"u","credential":"c"}]"#,
    )
    .unwrap();
    assert!(tls.options.ice_servers[0].urls[0].starts_with("turns:"));
    let none = spec::parse(&SourceSpec::parse("webrtc:wss://h/?X-Amz-ClientId=a#format=kinesis").unwrap(), &registry())
        .unwrap();
    assert!(none.options.ice_servers.is_empty(), "no public server by default");
    let nine = format!("[{}]", [r#"{"urls":"stun:s.example:3478"}"#; 9].join(","));
    assert!(parse(&nine).is_err(), "at most eight");
}

#[tokio::test]
async fn the_sources_ice_servers_never_go_on_the_wire() {
    let server = serve(master()).await;
    let source =
        url(&server, r#"#ice_servers=[{"urls":["turns:t.example:443"],"username":"user","credential":"turn-secret"}]"#);
    let run = connect_to(&source, peer()).await;
    run.result.unwrap();
    let on_the_wire = server.frames().iter().map(|f| f.to_string() + &payload_text(f)).collect::<String>();
    assert!(!on_the_wire.contains("turn-secret") && !on_the_wire.contains("t.example"), "{on_the_wire}");
}

fn payload_text(frame: &Value) -> String {
    frame.get("messagePayload").map_or_else(String::new, |_| payload(frame).to_string())
}

async fn failure_with(script: Script, source_tail: &str) -> PeerError {
    let refused_at_the_upgrade = script.refuse.is_some();
    let server = serve(script).await;
    let run = connect_to(&url(&server, source_tail), peer()).await;
    match run.result {
        Ok(_) => panic!("it connected"),
        Err(error) => {
            // A refused run leaves no session behind (none is opened before the socket is).
            if !refused_at_the_upgrade {
                eventually(&run.peer, "the session is dropped", |calls| calls.contains(&FakeCall::Dropped)).await;
            }
            error
        }
    }
}

async fn failure(script: Script) -> PeerError {
    failure_with(script, "").await
}

#[tokio::test]
async fn an_expired_or_refused_signed_url_is_an_authentication_refusal_that_never_repeats_it() {
    for status in [401, 403] {
        let error = failure(Script { refuse: Some(status), ..master() }).await;
        assert_eq!(error, PeerError::Auth, "{status}");
        let text = format!("{error} {error:?}");
        assert!(!text.contains(SIGNATURE) && !text.contains("viewer-1"), "{text}");
    }
}

#[tokio::test]
async fn a_channel_that_is_gone_is_declined_and_a_service_that_rations_is_busy() {
    assert!(matches!(failure(Script { refuse: Some(404), ..master() }).await, PeerError::Declined(_)));
    assert!(matches!(failure(Script { refuse: Some(429), ..master() }).await, PeerError::Busy(_)));
}

#[tokio::test]
async fn an_answer_with_no_sdp_is_a_protocol_error() {
    let frame = json!({"messageType": "SDP_ANSWER", "messagePayload": b64(&json!({"type": "answer", "sdp": ""}))});
    let error = failure(Script::says(frame)).await;
    assert!(matches!(error, PeerError::Protocol(_)), "{error:?}");
}

#[tokio::test]
async fn a_master_that_never_answers_is_given_up_on_and_its_failed_status_is_what_the_error_says() {
    let mut script = Script { answer: None, ..Script::answers() };
    script.before = vec![
        json!({"messageType": "STATUS_RESPONSE", "statusResponse": {
            "statusCode": "400", "errorType": "InvalidArgument", "description": "no master is connected"
        }})
        .to_string(),
    ];
    let server = serve(script).await;
    let started = std::time::Instant::now();
    let run = connect_with(
        &url(&server, ""),
        peer(),
        Duration::from_millis(500),
        Duration::from_millis(100),
        CancellationToken::new(),
    )
    .await;
    let Err(PeerError::Unreachable(why)) = run.result else { panic!("unreachable") };
    assert!(why.contains("no answer") && why.contains("status 400") && why.contains("no master is connected"), "{why}");
    assert!(!why.contains(SIGNATURE), "{why}");
    assert!(started.elapsed() < Duration::from_secs(3));
    server.closed().await;
}

#[tokio::test]
async fn a_master_that_hangs_up_before_answering_is_unreachable() {
    let error = failure(Script { hang_up: true, ..master() }).await;
    assert!(matches!(error, PeerError::Unreachable(_)), "{error:?}");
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
    let run =
        connect_with(&url(&server, ""), peer(), Duration::from_secs(30), Duration::from_millis(100), cancel).await;
    assert!(run.result.is_err());
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    server.closed().await;
}

#[tokio::test]
async fn a_frame_over_the_cap_ends_the_exchange_as_a_protocol_error() {
    let error =
        failure(Script { answer: None, huge: Some(crate::source::signal::MAX_MESSAGE + 1), ..Script::answers() }).await;
    assert!(matches!(error, PeerError::Protocol(_)), "{error:?}");
}

#[tokio::test]
async fn a_flood_of_candidates_is_cut_at_the_bound_each_way() {
    let mut script = master();
    script.then = (0..200).map(|n| candidate_frame(&fresh(n))).collect();
    let server = serve(script).await;
    let local: Vec<String> = (0..200).map(fresh).collect();
    // The socket closes its linger after the peer connection is up, and with the
    // session: both would cut the flood short on a loaded machine, so it connects
    // late and is held.
    let slow = FakePeer::with_script(FakePeerScript {
        offer_sdp: OFFER.to_owned(),
        local_candidates: local,
        connect_delay: Duration::from_secs(3),
        ..FakePeerScript::default()
    });
    let run = connect_with(&url(&server, ""), slow, ANSWER_TIMEOUT, Duration::ZERO, CancellationToken::new()).await;
    let _session = run.result.unwrap();
    eventually(&run.peer, "the candidates the engine was given", |calls| {
        calls.iter().filter(|c| matches!(c, FakeCall::RemoteCandidate(_))).count() >= MAX_CANDIDATES
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(remote_candidates(&run.peer).len(), MAX_CANDIDATES);
    server.closed().await;
    assert!(sent_candidates(&server).len() <= MAX_CANDIDATES, "{}", sent_candidates(&server).len());
}

#[tokio::test]
async fn closing_the_session_closes_the_socket_even_before_it_connected() {
    let server = serve(master()).await;
    let slow = FakePeer::with_script(FakePeerScript {
        offer_sdp: OFFER.to_owned(),
        connect_delay: Duration::from_secs(60),
        ..FakePeerScript::default()
    });
    let session = connect_to(&url(&server, ""), slow).await.result.unwrap();
    session.close().await;
    server.closed().await;
}

#[test]
fn a_token_and_an_authorization_header_together_are_refused_at_build() {
    let source =
        SourceSpec::parse("webrtc:wss://h/?X-Amz-ClientId=a#format=kinesis#token=t#header=Authorization: Basic x")
            .unwrap();
    assert!(spec::parse(&source, &registry()).is_err());
}

#[tokio::test]
async fn the_request_a_dialect_is_given_never_prints_the_signed_urls_secrets() {
    let source = SourceSpec::parse(
        "webrtc:wss://v-1.kinesisvideo.eu-west-1.amazonaws.com/?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-ClientId=a&\
         X-Amz-Credential=AKIDSECRET%2F20261230&X-Amz-Security-Token=TOKENSECRET&X-Amz-Signature=SIGSECRET\
         #format=kinesis",
    )
    .unwrap();
    let parsed = spec::parse(&source, &registry()).unwrap();
    let (sink, _hub, _held) = sink().await;
    let request = DialectRequest {
        url: parsed.url,
        options: parsed.options,
        config: PeerConfig::default(),
        sink,
        cancel: CancellationToken::new(),
    };
    let shown = format!("{request:?} {}", request.redacted());
    for secret in ["AKIDSECRET", "TOKENSECRET", "SIGSECRET"] {
        assert!(!shown.contains(secret), "{shown}");
    }
    assert!(shown.contains("wss://v-1.kinesisvideo") && !shown.contains("webrtc:"), "{shown}");
}

#[test]
fn a_client_id_as_long_as_amazon_allows_is_taken() {
    let id = "c".repeat(256);
    let source =
        SourceSpec::parse(&format!("webrtc:wss://h/?X-Amz-Signature=s#format=kinesis#client_id={id}")).unwrap();
    assert_eq!(spec::parse(&source, &registry()).unwrap().options.client_id.as_deref(), Some(id.as_str()));
}

#[test]
fn a_signed_url_with_a_long_session_token_and_the_services_relays_is_taken() {
    // A temporary credential's session token alone runs past a kilobyte, and
    // the service's two relays each have three URLs and a long user name.
    let token = "T".repeat(2000);
    let server = format!(
        r#"{{"urls":["turn:a.kinesisvideo.eu-west-1.amazonaws.com:443?transport=udp","turns:a.kinesisvideo.eu-west-1.amazonaws.com:443?transport=udp","turns:a.kinesisvideo.eu-west-1.amazonaws.com:443?transport=tcp"],"username":"{}","credential":"{}"}}"#,
        "u".repeat(250),
        "p".repeat(44)
    );
    let text = format!(
        "webrtc:wss://v-1.kinesisvideo.eu-west-1.amazonaws.com/?X-Amz-ClientId=a&X-Amz-Security-Token={token}&\
         X-Amz-Signature={SIGNATURE}#format=kinesis#ice_servers=[{server},{server},{server},{server}]"
    );
    assert!(text.len() > 4096, "{}", text.len());
    let source = SourceSpec::parse(&text).unwrap();
    assert_eq!(spec::parse(&source, &registry()).unwrap().options.ice_servers.len(), 4);
}
