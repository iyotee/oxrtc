#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! The WHEP dialect against scripted servers on real sockets, with the
//! contract's own `FakePeer` underneath: the request sequence, the headers,
//! the trickle, the `DELETE`, and every refusal of the matrix.

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::peer_testing::{FakeCall, FakePeer, FakePeerScript};
use oxrtc_core::{CancellationToken, PeerConfig, PeerError, SourceSpec};

use super::*;
use crate::source::dialect::{DialectKey, DialectRegistry, DialectSession, Signalling};
use crate::source::spec;
use crate::source::testing::sink;
use crate::source::whep_fake::{Reply, Seen, Server, serve};

const HELD: &str = "candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host";
const OFFER: &str = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\n\
    a=ice-ufrag:abcd\r\na=ice-pwd:secretpwd0123456789ab\r\na=candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host\r\n";

fn fresh(n: usize) -> String {
    format!("candidate:{} 1 udp 1694498815 203.0.113.{n} {} typ srflx raddr 192.0.2.1 rport 50000", n + 1, 50100 + n)
}

fn peer(extra_candidates: usize) -> FakePeer {
    let mut local = vec![HELD.to_owned()];
    local.extend((0..extra_candidates).map(fresh));
    FakePeer::with_script(FakePeerScript {
        offer_sdp: OFFER.to_owned(),
        local_candidates: local,
        ..FakePeerScript::default()
    })
}

/// What the dialect gave, and what it was asked.
struct Run {
    result: Result<Arc<dyn DialectSession>, PeerError>,
    peer: FakePeer,
}

async fn connect_to(source: &str, peer: FakePeer) -> Run {
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::plain(Signalling::Http), Arc::new(Whep));
    let parsed = spec::parse(&SourceSpec::parse(source).unwrap(), &registry).unwrap();
    let (sink, _hub, _held) = sink().await;
    let request = DialectRequest {
        url: parsed.url,
        options: parsed.options,
        config: PeerConfig::default(),
        sink,
        cancel: CancellationToken::new(),
    };
    let result = Whep.connect(request, Arc::new(peer.clone())).await;
    Run { result, peer }
}

fn server_url(server: &Server, fragments: &str) -> String {
    format!("whep://127.0.0.1:{}/cam/whep{fragments}", server.addr.port())
}

/// A MediaMTX-like server: trickle, a Link header, a resource.
fn mediamtx_like() -> impl Fn(&Seen) -> Reply {
    |seen| match seen.method.as_str() {
        "OPTIONS" => Reply::status(204).with("Access-Control-Allow-Methods", "OPTIONS, GET, POST, PATCH, DELETE").with(
            "Link",
            r#"<turn:turn.example:3478>; rel="ice-server"; username="u"; credential="pw"; credential-type="password""#,
        ),
        "POST" => Reply::answer("/cam/whep/abc", Some("\"tag-1\"")),
        "PATCH" => Reply::status(204),
        _ => Reply::status(200),
    }
}

#[tokio::test]
async fn a_trickling_server_gets_options_a_partial_offer_the_candidates_after_it_and_a_delete_on_close() {
    let server = serve(mediamtx_like()).await;
    let run = connect_to(&server_url(&server, "#token=sekrit"), peer(2)).await;
    let session = run.result.unwrap();
    // The ICE servers of the Link header are the session's.
    let configs = run.peer.configs();
    assert_eq!(configs[0].ice_servers.len(), 1);
    assert_eq!(configs[0].ice_servers[0].urls, ["turn:turn.example:3478"]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let seen = server.requests();
    let order: Vec<&str> = seen.iter().map(|s| s.method.as_str()).collect();
    assert_eq!(&order[..2], ["OPTIONS", "POST"], "{order:?}");
    for request in &seen {
        assert_eq!(request.headers.get("authorization").map(String::as_str), Some("Bearer sekrit"), "{request:?}");
    }
    let post = &seen[1];
    assert_eq!(post.path, "/cam/whep");
    assert_eq!(post.headers.get("content-type").map(String::as_str), Some("application/sdp"));
    assert_eq!(post.body, OFFER, "a partial offer: the candidates the engine has not found yet ride the PATCHes");
    let patches = server.of("PATCH");
    assert_eq!(patches.len(), 2, "the two server-reflexive candidates, not the host one the offer holds");
    assert_eq!(patches[0].path, "/cam/whep/abc", "the resource the Location named");
    assert_eq!(patches[0].headers.get("if-match").map(String::as_str), Some("\"tag-1\""));
    assert_eq!(patches[0].headers.get("content-type").map(String::as_str), Some("application/trickle-ice-sdpfrag"));
    assert!(
        patches[0].body.starts_with("m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\na=ice-ufrag:abcd\r\n"),
        "{}",
        patches[0].body
    );
    assert!(patches[0].body.contains(&fresh(0)));
    assert!(run.peer.calls().iter().any(|c| matches!(c, FakeCall::AcceptAnswer(a) if a.contains("s=-"))));
    session.close().await;
    session.close().await;
    let deletes = server.of("DELETE");
    assert_eq!(deletes.len(), 1, "closed once however often it is asked");
    assert_eq!(deletes[0].path, "/cam/whep/abc");
    assert_eq!(deletes[0].headers.get("authorization").map(String::as_str), Some("Bearer sekrit"));
}

#[tokio::test]
async fn a_server_that_cannot_trickle_gets_the_complete_offer_and_no_patch_and_no_delete_without_a_location() {
    // go2rtc's way: OPTIONS answers 204 and nothing else, the answer is a bare 200 SDP.
    let server = serve(|seen| match seen.method.as_str() {
        "OPTIONS" => Reply::status(204),
        _ => Reply::status(200).body(b"v=0\r\ns=-\r\n"),
    })
    .await;
    let run = connect_to(&format!("webrtc:http://127.0.0.1:{}/api/webrtc?src=hall", server.addr.port()), peer(1)).await;
    let session = run.result.unwrap();
    let post = &server.of("POST")[0];
    assert_eq!(post.path, "/api/webrtc?src=hall");
    assert!(
        post.body.contains(&format!("a={}", fresh(0))),
        "the gathered candidate is written into the offer: {}",
        post.body
    );
    assert!(post.body.contains("a=end-of-candidates"));
    session.close().await;
    assert!(server.of("PATCH").is_empty() && server.of("DELETE").is_empty());
}

#[tokio::test]
async fn trickle_zero_sends_the_complete_offer_even_to_a_server_that_takes_patch() {
    let server = serve(mediamtx_like()).await;
    let run = connect_to(&server_url(&server, "#trickle=0"), peer(1)).await;
    run.result.unwrap();
    assert!(server.of("POST")[0].body.contains("a=end-of-candidates"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(server.of("PATCH").is_empty());
}

#[tokio::test]
async fn a_server_that_answers_405_to_patch_is_not_asked_again() {
    let server = serve(|seen| match seen.method.as_str() {
        "OPTIONS" => Reply::status(204).with("Access-Control-Allow-Methods", "PATCH"),
        "POST" => Reply::answer("/r/1", Some("\"t\"")),
        "PATCH" => Reply::status(405),
        _ => Reply::status(204),
    })
    .await;
    let run = connect_to(&server_url(&server, ""), peer(5)).await;
    run.result.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(server.of("PATCH").len(), 1);
}

#[tokio::test]
async fn no_more_than_sixty_four_patches_go_out_in_one_session() {
    let server = serve(mediamtx_like()).await;
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::plain(Signalling::Http), Arc::new(Whep));
    let parsed = spec::parse(&SourceSpec::parse(&server_url(&server, "")).unwrap(), &registry).unwrap();
    let (http, url) = Http::new(&parsed.options, &parsed.url, MAX_ANSWER_BYTES, REQUEST_TIMEOUT).unwrap();
    let resource = Arc::new(Resource { http: Arc::new(http), location: url, credentials: true });
    // The engine's own channel holds 64 lines at most; the bound is the client's, and holds without it.
    let (lines, candidates) = tokio::sync::mpsc::channel(200);
    for n in 0..100 {
        lines.send(LocalCandidate::Line(fresh(n))).await.unwrap();
    }
    drop(lines);
    trickle(resource, "\"t\"".to_owned(), OFFER.to_owned(), candidates, CancellationToken::new()).await;
    assert_eq!(server.of("PATCH").len(), MAX_PATCHES);
}

#[tokio::test]
async fn userinfo_becomes_basic_authorization_and_never_the_request_line() {
    let server = serve(|seen| match seen.method.as_str() {
        "POST" => Reply::answer("/cam/whep/1", None),
        _ => Reply::status(204),
    })
    .await;
    let source = format!("whep://adm%40in:p%3Aw@127.0.0.1:{}/cam/whep", server.addr.port());
    let run = connect_to(&source, peer(0)).await;
    run.result.unwrap();
    let post = &server.of("POST")[0];
    // base64("adm@in:p:w")
    assert_eq!(post.headers.get("authorization").map(String::as_str), Some("Basic YWRtQGluOnA6dw=="));
    assert_eq!(post.path, "/cam/whep");
}

#[tokio::test]
async fn an_operator_header_goes_with_every_request_and_authorization_header_beats_the_userinfo() {
    let server = serve(|seen| match seen.method.as_str() {
        "POST" => Reply::answer("/cam/whep/1", None),
        _ => Reply::status(204),
    })
    .await;
    let source = format!(
        "whep://u:p@127.0.0.1:{}/cam/whep#header=X-Api-Key: k1#header=Authorization: Bearer own",
        server.addr.port()
    );
    let run = connect_to(&source, peer(0)).await;
    run.result.unwrap().close().await;
    for request in server.requests() {
        assert_eq!(request.headers.get("x-api-key").map(String::as_str), Some("k1"), "{}", request.method);
        assert_eq!(request.headers.get("authorization").map(String::as_str), Some("Bearer own"));
    }
}

async fn refused(reply: Reply) -> PeerError {
    let server = serve(move |seen| match seen.method.as_str() {
        "POST" => match &reply {
            Reply::Full { status, headers, body } => {
                Reply::Full { status: *status, headers: headers.clone(), body: body.clone() }
            }
            Reply::Silent(d) => Reply::Silent(*d),
        },
        _ => Reply::status(204),
    })
    .await;
    connect_to(&server_url(&server, ""), peer(0)).await.result.err().expect("the offer is refused")
}

#[tokio::test]
async fn every_status_of_the_matrix_is_the_error_class_of_a_pulled_source() {
    assert_eq!(refused(Reply::status(401)).await, PeerError::Auth);
    assert_eq!(refused(Reply::status(403)).await, PeerError::Auth);
    assert!(matches!(refused(Reply::status(404)).await, PeerError::Declined(_)));
    assert!(matches!(refused(Reply::status(429)).await, PeerError::Busy(_)));
    assert!(matches!(refused(Reply::status(503)).await, PeerError::Busy(_)));
    assert!(matches!(refused(Reply::status(500)).await, PeerError::Unreachable(_)));
    let bad_type = refused(Reply::status(201).with("Content-Type", "text/plain").body(b"v=0\r\n")).await;
    assert!(matches!(&bad_type, PeerError::Protocol(m) if m.contains("application/sdp")), "{bad_type:?}");
}

#[tokio::test]
async fn a_location_on_another_authority_is_refused_and_nothing_is_sent_there() {
    let elsewhere = serve(|_| Reply::status(200)).await;
    let target = elsewhere.url("/steal");
    let error = refused(Reply::answer(&target, Some("\"t\""))).await;
    assert!(matches!(&error, PeerError::Protocol(m) if m.contains("Location")), "{error:?}");
    assert!(!error.to_string().contains(&elsewhere.addr.port().to_string()), "{error}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(elsewhere.requests().is_empty());
}

#[tokio::test]
async fn an_answer_past_128_kib_is_refused() {
    let error =
        refused(Reply::status(201).with("Content-Type", "application/sdp").body(&vec![b'v'; MAX_ANSWER_BYTES + 1]))
            .await;
    assert!(matches!(&error, PeerError::Protocol(m) if m.contains("larger")), "{error:?}");
}

#[tokio::test]
async fn a_redirect_chain_is_followed_three_times_and_the_post_repeats_with_its_body() {
    let server = serve(|seen| match (seen.method.as_str(), seen.path.as_str()) {
        ("POST", "/cam/whep") => Reply::status(307).with("Location", "/hop1"),
        ("POST", "/hop1") => Reply::status(308).with("Location", "/hop2"),
        ("POST", "/hop2") => Reply::status(307).with("Location", "/final"),
        ("POST", "/final") => Reply::answer("/final/session", None),
        _ => Reply::status(204),
    })
    .await;
    let run = connect_to(&server_url(&server, ""), peer(0)).await;
    run.result.unwrap();
    let posts = server.of("POST");
    assert_eq!(posts.len(), 4);
    assert!(posts.iter().all(|p| p.body == OFFER), "every hop carries the offer");
    // A fourth hop is one too many.
    let endless = serve(|seen| match seen.method.as_str() {
        "POST" => Reply::status(307).with("Location", &format!("{}x", seen.path)),
        _ => Reply::status(204),
    })
    .await;
    let error = connect_to(&server_url(&endless, ""), peer(0)).await.result.err().unwrap();
    assert!(matches!(&error, PeerError::Protocol(m) if m.contains("redirects")), "{error:?}");
}

#[tokio::test]
async fn a_server_that_never_answers_is_unreachable_in_five_seconds() {
    let server = serve(|seen| match seen.method.as_str() {
        "POST" => Reply::Silent(Duration::from_secs(60)),
        _ => Reply::status(204),
    })
    .await;
    let started = std::time::Instant::now();
    let error = connect_to(&server_url(&server, ""), peer(0)).await.result.err().unwrap();
    assert!(matches!(error, PeerError::Unreachable(_)), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(9), "{:?}", started.elapsed());
}

#[tokio::test]
async fn an_answer_the_engine_refuses_deletes_the_session_before_the_error_returns() {
    let server = serve(|seen| match seen.method.as_str() {
        // An SDP past the engine's own bound, inside this client's.
        "POST" => Reply::status(201)
            .with("Content-Type", "application/sdp")
            .with("Location", "/cam/whep/zz")
            .body(format!("v=0\r\n{}", "a=x\r\n".repeat(20_000)).as_bytes()),
        _ => Reply::status(204),
    })
    .await;
    let error = connect_to(&server_url(&server, ""), peer(0)).await.result.err().unwrap();
    assert!(matches!(error, PeerError::Protocol(_)), "{error:?}");
    let deletes = server.of("DELETE");
    assert_eq!(deletes.len(), 1, "the resource is not left to the server's own timeout");
    assert_eq!(deletes[0].path, "/cam/whep/zz");
}

#[tokio::test]
async fn options_that_fails_is_tolerated_and_a_bad_redirect_value_is_refused_at_build() {
    let server = serve(|seen| match seen.method.as_str() {
        "OPTIONS" => Reply::status(405),
        "POST" => Reply::answer("/cam/whep/1", None),
        _ => Reply::status(204),
    })
    .await;
    connect_to(&server_url(&server, ""), peer(0)).await.result.unwrap();
    let mut registry = DialectRegistry::empty();
    registry.register(DialectKey::plain(Signalling::Http), Arc::new(Whep));
    let parsed = spec::parse(&SourceSpec::parse("whep://h/p#redirect=any").unwrap(), &registry).unwrap();
    assert!(Whep.validate(&parsed.options).is_ok());
    let bad = spec::parse(&SourceSpec::parse("whep://h/p#redirect=maybe").unwrap(), &registry);
    assert!(bad.is_err());
}

#[tokio::test]
async fn a_session_that_moved_to_another_host_gets_no_credential_on_its_patches_or_its_delete() {
    // `#redirect=any` follows the POST to another host without the credentials: the resource
    // that host names must get none either.
    let elsewhere = serve(mediamtx_like()).await;
    let target = format!("http://localhost:{}/cam/whep", elsewhere.addr.port());
    let first = serve(move |seen| match seen.method.as_str() {
        "OPTIONS" => Reply::status(204).with("Access-Control-Allow-Methods", "OPTIONS, POST, PATCH"),
        _ => Reply::status(307).with("Location", &target),
    })
    .await;
    let source = server_url(&first, "#redirect=any#token=sekrit#header=X-Api-Key: k1");
    let session = connect_to(&source, peer(2)).await.result.unwrap();
    for _ in 0..200 {
        if elsewhere.of("PATCH").len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    session.close().await;
    assert_eq!(elsewhere.of("PATCH").len(), 2);
    assert_eq!(elsewhere.of("DELETE").len(), 1);
    for request in elsewhere.requests() {
        assert!(!request.headers.contains_key("authorization"), "{request:?}");
        assert!(!request.headers.contains_key("x-api-key"), "{request:?}");
    }
}

#[tokio::test]
async fn an_answer_that_is_refused_still_ends_the_session_it_opened() {
    let server = serve(|seen| match seen.method.as_str() {
        "POST" => Reply::status(201).with("Content-Type", "text/plain").with("Location", "/cam/whep/bad").body(b"no"),
        _ => Reply::status(204),
    })
    .await;
    let error = connect_to(&server_url(&server, ""), peer(0)).await.result.err().unwrap();
    assert!(matches!(&error, PeerError::Protocol(m) if m.contains("application/sdp")), "{error:?}");
    let deletes = server.of("DELETE");
    assert_eq!(deletes.len(), 1, "the resource is not left to the server's own timeout");
    assert_eq!(deletes[0].path, "/cam/whep/bad");
}
