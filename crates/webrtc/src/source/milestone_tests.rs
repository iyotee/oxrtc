#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! The Milestone dialect against a scripted XProtect gateway on a real socket,
//! with the contract's own `FakePeer` underneath: the login, the session, the
//! answer given to the server's offer, the 401 rule, the playback fields, the
//! candidates, the end of the session, and every refusal of the grammar.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oxrtc_core::peer_testing::{FakeCall, FakePeer, FakePeerScript};
use oxrtc_core::{CancellationToken, PeerConfig, PeerError, SourceSpec};
use serde_json::{Value, json};

use super::*;
use crate::source::dialect::{DialectKey, DialectRegistry, Signalling};
use crate::source::spec;
use crate::source::testing::sink;
use crate::source::whep_fake::{Reply, Seen, Server, serve};

const SERVER_OFFER: &str =
    "v=0\r\no=- 1 2 IN IP4 10.0.0.9\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:video0\r\n";
const LOCAL: &str = "candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host";
const REMOTE: &str = "candidate:7 1 udp 2130706431 192.0.2.9 51000 typ host";

fn token_reply(access: &str, expires_in: u64) -> Reply {
    Reply::status(200).body(json!({ "access_token": access, "expires_in": expires_in }).to_string().as_bytes())
}

fn session_reply() -> Reply {
    let offer = json!({ "type": "offer", "sdp": SERVER_OFFER }).to_string();
    Reply::status(200).body(json!({ "sessionId": "sess-1", "offerSDP": offer }).to_string().as_bytes())
}

/// A well-behaved gateway: login, session, PATCH, candidates, DELETE.
fn gateway() -> impl Fn(&Seen) -> Reply {
    |seen| match (seen.method.as_str(), seen.path.as_str()) {
        ("POST", "/api/IDP/connect/token") => token_reply("tok-1", 3600),
        ("POST", "/api/REST/v1/WebRTC/Session") => session_reply(),
        ("PATCH", "/api/REST/v1/WebRTC/Session/sess-1") => Reply::status(200).body(b"{}"),
        ("GET", "/api/REST/v1/WebRTC/IceCandidates/sess-1") => Reply::status(200).body(
            json!({ "candidates": [json!({ "candidate": REMOTE, "sdpMid": "video0" }).to_string()] })
                .to_string()
                .as_bytes(),
        ),
        ("POST", "/api/REST/v1/WebRTC/IceCandidates/sess-1") => Reply::status(200),
        ("DELETE", "/api/REST/v1/WebRTC/Session/sess-1") => Reply::status(204),
        _ => Reply::status(404),
    }
}

fn peer() -> FakePeer {
    FakePeer::with_script(FakePeerScript {
        answer_sdp: "v=0\r\ns=ours\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:video0\r\n".to_owned(),
        local_candidates: vec![LOCAL.to_owned()],
        ..FakePeerScript::default()
    })
}

struct Run {
    result: Result<Arc<dyn DialectSession>, PeerError>,
    peer: FakePeer,
}

fn registry() -> DialectRegistry {
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::vendor(Signalling::Http, "milestone"), Arc::new(Milestone));
    registry
}

async fn connect_to(source: &str) -> Run {
    let parsed = spec::parse(&SourceSpec::parse(source).unwrap(), &registry()).unwrap();
    let (sink, _hub, _held) = sink().await;
    let peer = peer();
    let request = DialectRequest {
        url: parsed.url,
        options: parsed.options,
        config: PeerConfig::default(),
        sink,
        cancel: CancellationToken::new(),
    };
    let result = Milestone.connect(request, Arc::new(peer.clone())).await;
    Run { result, peer }
}

fn url(server: &Server, fragments: &str) -> String {
    format!(
        "webrtc:http://127.0.0.1:{}/api#format=milestone#username=op#password=pw%23x#cameraId=cam-7{fragments}",
        server.addr.port()
    )
}

fn body_of(seen: &Seen) -> Value {
    serde_json::from_str(&seen.body).unwrap()
}

#[tokio::test]
async fn the_server_offers_the_engine_answers_and_the_answer_goes_to_the_session() {
    let server = serve(gateway()).await;
    let run = connect_to(&url(&server, "")).await;
    let session = run.result.unwrap();
    let seen = server.requests();
    let order: Vec<(&str, &str)> = seen.iter().map(|s| (s.method.as_str(), s.path.as_str())).collect();
    assert_eq!(order[0], ("POST", "/api/IDP/connect/token"), "{order:?}");
    assert_eq!(order[1], ("POST", "/api/REST/v1/WebRTC/Session"));
    assert_eq!(order[2], ("PATCH", "/api/REST/v1/WebRTC/Session/sess-1"));
    let login = &seen[0];
    assert_eq!(login.headers.get("content-type").map(String::as_str), Some("application/x-www-form-urlencoded"));
    for field in ["client_id=GrantValidatorClient", "grant_type=password", "username=op", "password=pw%23x"] {
        assert!(login.body.contains(field), "{field} in {}", login.body);
    }
    assert!(!login.headers.contains_key("authorization"));
    let create = &seen[1];
    assert_eq!(create.headers.get("authorization").map(String::as_str), Some("Bearer tok-1"));
    let body = body_of(create);
    assert_eq!((body["cameraId"].as_str(), body["deviceId"].as_str()), (Some("cam-7"), Some("cam-7")));
    assert_eq!(body["playbackTimeNode"], json!({}));
    assert_eq!(body["includeAudio"], true);
    let calls = run.peer.calls();
    assert!(calls.iter().any(|c| matches!(c, FakeCall::AcceptOffer(o) if o == SERVER_OFFER)), "{calls:?}");
    assert!(!calls.iter().any(|c| matches!(c, FakeCall::Offer(_))), "the server offers: this side never does");
    let patch = &seen[2];
    assert_eq!(patch.headers.get("authorization").map(String::as_str), Some("Bearer tok-1"));
    let inner: Value = serde_json::from_str(body_of(patch)["answerSDP"].as_str().unwrap()).unwrap();
    assert_eq!(inner["type"], "answer");
    let answer = inner["sdp"].as_str().unwrap();
    assert!(answer.contains("s=ours") && answer.contains(LOCAL), "a complete answer: {answer}");
    session.close().await;
    session.close().await;
    let deletes = server.of("DELETE");
    assert_eq!(deletes.len(), 1, "closed once however often it is asked");
    assert_eq!(deletes[0].headers.get("authorization").map(String::as_str), Some("Bearer tok-1"));
}

#[tokio::test]
async fn the_gateways_candidates_reach_the_engine_once_each() {
    let server = serve(gateway()).await;
    let run = connect_to(&url(&server, "")).await;
    let session = run.result.unwrap();
    let wanted = FakeCall::RemoteCandidate(REMOTE.to_owned());
    for _ in 0..40 {
        if run.peer.calls().contains(&wanted) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(700)).await;
    let taken = run.peer.calls().iter().filter(|c| **c == wanted).count();
    assert_eq!(taken, 1, "polled several times, taken once");
    session.close().await;
}

#[tokio::test]
async fn a_gateway_without_the_candidate_endpoint_is_asked_once_and_never_again() {
    let server = serve(|seen: &Seen| match seen.path.as_str() {
        p if p.contains("IceCandidates") => Reply::status(405),
        _ => gateway()(seen),
    })
    .await;
    let session = connect_to(&url(&server, "")).await.result.unwrap();
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(server.of("GET").len(), 1, "a 405 means there is no such endpoint");
    session.close().await;
}

#[tokio::test]
async fn playback_sends_the_time_the_gap_rule_the_speed_the_stream_and_no_audio_when_not_wanted() {
    let server = serve(gateway()).await;
    let fragments = "#streamId=str-2#playbackTime=2024-02-29T10:15:00.000Z#skipGaps#speed=2#media=video";
    connect_to(&url(&server, fragments)).await.result.unwrap();
    let body = body_of(&server.of("POST")[1]);
    assert_eq!(body["streamId"], "str-2");
    assert_eq!(body["includeAudio"], false);
    assert_eq!(
        body["playbackTimeNode"],
        json!({ "playbackTime": "2024-02-29T10:15:00.000Z", "skipGaps": true, "speed": 2.0 })
    );
}

#[tokio::test]
async fn the_source_s_own_ice_servers_go_in_the_request_and_the_engines_do_not() {
    let server = serve(gateway()).await;
    let servers = r##"#ice_servers=[{"urls":"turn:t.example:3478","username":"u","credential":"c"}]"##;
    connect_to(&url(&server, servers)).await.result.unwrap();
    let body = body_of(&server.of("POST")[1]);
    assert_eq!(body["iceServers"], json!([{ "url": "turn:t.example:3478", "username": "u", "credential": "c" }]));
}

#[tokio::test]
async fn a_401_is_answered_by_one_new_login_and_the_call_is_made_again() {
    let logins = Arc::new(AtomicUsize::new(0));
    let counter = logins.clone();
    let server = serve(move |seen: &Seen| match (seen.method.as_str(), seen.path.as_str()) {
        ("POST", "/api/IDP/connect/token") => {
            let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
            token_reply(&format!("tok-{n}"), 3600)
        }
        ("POST", "/api/REST/v1/WebRTC/Session")
            if seen.headers.get("authorization").is_some_and(|a| a == "Bearer tok-1") =>
        {
            Reply::status(401)
        }
        _ => gateway()(seen),
    })
    .await;
    connect_to(&url(&server, "")).await.result.unwrap();
    assert_eq!(logins.load(Ordering::SeqCst), 2);
    let patch = &server.of("PATCH")[0];
    assert_eq!(patch.headers.get("authorization").map(String::as_str), Some("Bearer tok-2"), "the new token is kept");
}

#[tokio::test]
async fn a_401_that_survives_the_new_login_is_an_authentication_failure_after_exactly_one_retry() {
    let server = serve(|seen: &Seen| match seen.path.as_str() {
        "/api/IDP/connect/token" => token_reply("tok", 3600),
        _ => Reply::status(401),
    })
    .await;
    let error = connect_to(&url(&server, "")).await.result.err().unwrap();
    assert!(matches!(error, PeerError::Auth), "{error:?}");
    assert_eq!(server.of("POST").iter().filter(|s| s.path.ends_with("token")).count(), 2, "login, one new login");
    assert_eq!(server.of("DELETE").len(), 0, "no session was opened");
}

#[tokio::test]
async fn a_refused_login_is_authentication_whatever_the_provider_says() {
    for status in [400, 401, 403] {
        let server = serve(move |_| Reply::status(status).body(br#"{"error":"invalid_grant"}"#)).await;
        let error = connect_to(&url(&server, "")).await.result.err().unwrap();
        assert!(matches!(error, PeerError::Auth), "{status}: {error:?}");
        assert_eq!(server.requests().len(), 1);
    }
}

#[tokio::test]
async fn the_statuses_of_the_session_are_classed_and_nothing_is_ended_that_was_not_opened() {
    for (status, class) in [(404, "declined"), (503, "busy"), (500, "unreachable")] {
        let server = serve(move |seen: &Seen| match seen.path.as_str() {
            "/api/IDP/connect/token" => token_reply("tok", 3600),
            _ => Reply::status(status),
        })
        .await;
        let error = connect_to(&url(&server, "")).await.result.err().unwrap();
        let got = match error {
            PeerError::Declined(_) => "declined",
            PeerError::Busy(_) => "busy",
            PeerError::Unreachable(_) => "unreachable",
            other => panic!("{other:?}"),
        };
        assert_eq!(got, class, "{status}");
        assert!(server.of("DELETE").is_empty());
    }
}

#[tokio::test]
async fn a_reply_that_is_not_a_session_is_a_protocol_error() {
    for body in [&b"<html>"[..], b"{}", br#"{"sessionId":"a/b","offerSDP":"v=0"}"#] {
        let server = serve(move |seen: &Seen| match seen.path.as_str() {
            "/api/IDP/connect/token" => token_reply("tok", 3600),
            _ => Reply::status(200).body(body),
        })
        .await;
        let error = connect_to(&url(&server, "")).await.result.err().unwrap();
        assert!(matches!(error, PeerError::Protocol(_)), "{error:?}");
    }
}

#[tokio::test]
async fn a_session_whose_answer_is_refused_is_ended_at_the_gateway() {
    let server = serve(|seen: &Seen| match seen.method.as_str() {
        "PATCH" => Reply::status(500),
        _ => gateway()(seen),
    })
    .await;
    let error = connect_to(&url(&server, "")).await.result.err().unwrap();
    assert!(matches!(error, PeerError::Unreachable(_)), "{error:?}");
    assert_eq!(server.of("DELETE").len(), 1, "the session that was opened is not left behind");
}

#[tokio::test]
async fn the_token_is_replaced_before_it_ends_and_the_session_is_given_the_new_one() {
    let logins = Arc::new(Mutex::new(0u32));
    let counter = logins.clone();
    let server = serve(move |seen: &Seen| match (seen.method.as_str(), seen.path.as_str()) {
        ("POST", "/api/IDP/connect/token") => {
            let mut n = counter.lock().unwrap();
            *n += 1;
            token_reply(&format!("tok-{n}"), 10)
        }
        _ => gateway()(seen),
    })
    .await;
    let session = connect_to(&url(&server, "")).await.result.unwrap();
    // A life of 10 s is renewed 5 s in.
    tokio::time::sleep(Duration::from_millis(6500)).await;
    let patches = server.of("PATCH");
    let renewal = patches.iter().find(|p| body_of(p).get("token").is_some()).expect("a token PATCH");
    assert_eq!(body_of(renewal)["token"], "tok-2");
    assert_eq!(renewal.path, "/api/REST/v1/WebRTC/Session/sess-1");
    session.close().await;
}

#[tokio::test]
async fn a_gateway_that_never_answers_ends_at_the_request_bound() {
    let server = serve(|_| Reply::Silent(Duration::from_secs(30))).await;
    let parsed = spec::parse(&SourceSpec::parse(&url(&server, "")).unwrap(), &registry()).unwrap();
    let (sink, _hub, _held) = sink().await;
    let mut config = PeerConfig::default();
    config.timeouts.handshake = Duration::from_millis(400);
    let request =
        DialectRequest { url: parsed.url, options: parsed.options, config, sink, cancel: CancellationToken::new() };
    let started = std::time::Instant::now();
    let error = Milestone.connect(request, Arc::new(peer())).await.err().unwrap();
    assert!(matches!(error, PeerError::Unreachable(_)), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

fn refused(source: &str) -> String {
    spec::parse(&SourceSpec::parse(source).unwrap(), &registry()).err().expect("refused").to_string()
}

#[test]
fn the_grammar_refuses_what_xprotect_cannot_use_naming_the_option_and_never_its_value() {
    let base = "webrtc:https://xp.example/api#format=milestone#username=op#password=secretvalue#cameraId=c1";
    assert!(spec::parse(&SourceSpec::parse(base).unwrap(), &registry()).is_ok());
    let cases = [
        ("webrtc:https://xp.example/api#format=milestone#password=p#cameraId=c", "#username"),
        ("webrtc:https://xp.example/api#format=milestone#username=u#cameraId=c", "#password"),
        ("webrtc:https://xp.example/api#format=milestone#username=u#password=p", "#cameraId"),
        ("webrtc:https://u:p@xp.example/api#format=milestone#username=u#password=p#cameraId=c", "not in the address"),
        ("webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c#token=t", "#token"),
        (
            "webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c#header=Authorization: x",
            "Authorization",
        ),
        ("webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c#cameraId=d", "given once"),
        (
            "webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c#speed=2",
            "give #playbackTime",
        ),
        (
            "webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c#skipGaps",
            "give #playbackTime",
        ),
        (
            "webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c#playbackTime=yesterday",
            "ISO 8601",
        ),
        (
            "webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c#playbackTime=2024-01-01T00:00:00Z#speed=0",
            "#speed",
        ),
        (
            "webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c#playbackTime=2024-01-01T00:00:00Z#speed=33",
            "#speed",
        ),
        (
            "webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c#playbackTime=2024-01-01T00:00:00Z#speed=nan",
            "#speed",
        ),
        ("webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c#media=audio", "video"),
    ];
    for (source, named) in cases {
        let message = refused(source);
        assert!(message.contains(named), "{source}: {message}");
        assert!(!message.contains("secretvalue"));
    }
}

#[test]
fn a_playback_speed_inside_the_bound_and_a_zoned_time_are_taken() {
    let source = "webrtc:https://xp.example/api#format=milestone#username=u#password=p#cameraId=c\
        #playbackTime=2020-07-10T17:00:00.000+02:00#speed=32#skipGaps=1";
    assert!(spec::parse(&SourceSpec::parse(source).unwrap(), &registry()).is_ok());
}

#[test]
fn the_password_and_the_token_are_hidden_in_every_listing_of_the_source() {
    let listed = oxrtc_core::spec::redact(
        "webrtc:https://xp.example/api#format=milestone#username=op#password=secretvalue#cameraId=c1#token=tok",
    );
    assert!(!listed.contains("secretvalue") && !listed.contains("#token=tok"), "{listed}");
    assert!(listed.contains("cameraId=c1"), "what is not a secret stays: {listed}");
}

#[test]
fn a_milestone_source_takes_no_redirect_to_another_host() {
    // Every request of this dialect carries the password, the token or a TURN credential in its
    // body, which a 307 to another host would repeat there.
    let any = refused("webrtc:http://h/api#format=milestone#username=u#password=p#cameraId=c#redirect=any");
    assert!(any.contains("#redirect=any"), "{any}");
    let same = "webrtc:http://h/api#format=milestone#username=u#password=p#cameraId=c#redirect=same";
    assert!(spec::parse(&SourceSpec::parse(same).unwrap(), &registry()).is_ok());
}

#[tokio::test]
async fn a_renewed_token_the_gateway_could_not_take_is_offered_again_soon() {
    let logins = Arc::new(Mutex::new(0u32));
    let (counter, renewals) = (logins.clone(), Arc::new(Mutex::new(0u32)));
    let server = serve(move |seen: &Seen| match (seen.method.as_str(), seen.path.as_str()) {
        ("POST", "/api/IDP/connect/token") => {
            let mut n = counter.lock().unwrap();
            *n += 1;
            token_reply(&format!("tok-{n}"), 10)
        }
        ("PATCH", "/api/REST/v1/WebRTC/Session/sess-1") if seen.body.contains("token") => {
            let mut n = renewals.lock().unwrap();
            *n += 1;
            Reply::status(if *n == 1 { 503 } else { 200 })
        }
        _ => gateway()(seen),
    })
    .await;
    let session = connect_to(&url(&server, "")).await.result.unwrap();
    // Renewed 5 s in and refused; the next try is a quarter of the token's life later, not at
    // the next renewal (past the end of the token the session holds).
    tokio::time::sleep(Duration::from_millis(9000)).await;
    let tokens = server.of("PATCH").iter().filter(|p| body_of(p).get("token").is_some()).count();
    assert_eq!(tokens, 2);
    session.close().await;
}
