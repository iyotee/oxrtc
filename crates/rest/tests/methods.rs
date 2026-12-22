//! What F29's WHEP client needs of the bounded client (WH2): the other HTTP
//! methods, the trust of a certificate chosen per client (`#insecure`,
//! `#fingerprint=`), a redirect policy that stays on the host the operator
//! wrote, and the address that finally answered.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod support;

use http::HeaderValue;
use http::header::IF_MATCH;
use oxrtc_rest::{Method, RedirectPolicy, RedirectScope, RestError, TlsMode};
use support::{Reply, cert, client_for, ok, redirect, serve, with_header};

#[tokio::test]
async fn options_patch_and_delete_reach_the_server_with_their_headers_and_body() {
    let id = cert();
    let server = serve(&id, |seen| match seen.method.as_str() {
        "OPTIONS" => with_header(204, "Access-Control-Allow-Methods", "OPTIONS, POST, PATCH, DELETE"),
        "PATCH" => Reply::Full { status: 204, headers: Vec::new(), body: Vec::new() },
        _ => ok("deleted"),
    })
    .await;
    let client = client_for(&id, |_| {});
    let options = client.options(&server.url("/cam/whep")).unwrap().send().await.unwrap();
    assert_eq!(options.status, 204);
    assert_eq!(options.header("access-control-allow-methods"), Some("OPTIONS, POST, PATCH, DELETE"));
    let patch = client
        .patch(&server.url("/cam/whep/1"))
        .unwrap()
        .header(IF_MATCH, HeaderValue::from_static("\"tag\""))
        .raw_body("application/trickle-ice-sdpfrag", b"a=candidate:1".to_vec())
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(patch.status, 204);
    assert_eq!(client.delete(&server.url("/cam/whep/1")).unwrap().send().await.unwrap().status, 200);
    let seen = server.requests();
    let methods: Vec<&str> = seen.iter().map(|s| s.method.as_str()).collect();
    assert_eq!(methods, ["OPTIONS", "PATCH", "DELETE"]);
    assert_eq!(seen[1].headers.get("if-match").map(String::as_str), Some("\"tag\""));
    assert_eq!(seen[1].headers.get("content-type").map(String::as_str), Some("application/trickle-ice-sdpfrag"));
    assert_eq!(seen[1].body, b"a=candidate:1");
    assert!(client.request(Method::PUT, "ftp://x/y").is_err());
}

#[tokio::test]
async fn a_certificate_nobody_trusts_is_refused_unless_the_client_is_insecure_or_pins_it() {
    let id = cert();
    let server = serve(&id, |_| ok("hello")).await;
    // No extra root: the system does not know this certificate.
    let strict = oxrtc_rest::Client::new(oxrtc_rest::ClientConfig::default());
    assert!(matches!(strict.get(&server.url("/")).unwrap().send().await, Err(RestError::Unreachable(_))));
    let lax = oxrtc_rest::Client::new(oxrtc_rest::ClientConfig { tls: TlsMode::Insecure, ..Default::default() });
    assert_eq!(lax.get(&server.url("/")).unwrap().send().await.unwrap().body.as_ref(), b"hello");
    // A wrong pin is refused and the error names the digest the server showed.
    let wrong =
        oxrtc_rest::Client::new(oxrtc_rest::ClientConfig { tls: TlsMode::Pinned([7; 32]), ..Default::default() });
    let Err(RestError::Unreachable(why)) = wrong.get(&server.url("/")).unwrap().send().await else {
        panic!("a wrong pin is refused");
    };
    let seen = why.split("sha256:").nth(1).expect("the error names the digest it saw");
    let digest: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&seen[i * 2..i * 2 + 2], 16).unwrap()).collect();
    let mut pin = [0u8; 32];
    pin.copy_from_slice(&digest);
    let pinned = oxrtc_rest::Client::new(oxrtc_rest::ClientConfig { tls: TlsMode::Pinned(pin), ..Default::default() });
    assert_eq!(pinned.get(&server.url("/")).unwrap().send().await.unwrap().body.as_ref(), b"hello");
}

fn policy(max: u8, scope: RedirectScope) -> impl FnOnce(&mut oxrtc_rest::ClientConfig) {
    move |config| config.redirects = RedirectPolicy { max, scope }
}

#[tokio::test]
async fn a_same_host_redirect_repeats_the_post_with_its_body_and_its_credentials() {
    let id = cert();
    let landing = serve(&id, |_| Reply::Full { status: 201, headers: Vec::new(), body: b"answer".to_vec() }).await;
    let target = landing.url("/final");
    let front = serve(&id, move |_| Reply::Full {
        status: 307,
        headers: vec![("Location".into(), target.clone())],
        body: Vec::new(),
    })
    .await;
    let client = client_for(&id, policy(3, RedirectScope::SameHost));
    let reply = client
        .post(&front.url("/start"))
        .unwrap()
        .bearer("tok-1")
        .unwrap()
        .raw_body("application/sdp", b"v=0".to_vec())
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(reply.status, 201);
    assert_eq!(reply.url, landing.url("/final"), "the address that answered");
    let seen = landing.requests();
    assert_eq!(seen[0].method, "POST", "a 307 repeats the method");
    assert_eq!(seen[0].body, b"v=0");
    assert_eq!(seen[0].headers.get("authorization").map(String::as_str), Some("Bearer tok-1"));
}

#[tokio::test]
async fn a_redirect_to_another_host_is_refused_unless_the_operator_allowed_any() {
    let id = cert();
    let elsewhere = serve(&id, |_| ok("landed")).await;
    let target = elsewhere.url("/x").replace("127.0.0.1", "localhost");
    let front = serve(&id, move |_| redirect(&target)).await;
    let strict = client_for(&id, policy(3, RedirectScope::SameHost));
    let refused = strict.get(&front.url("/a")).unwrap().send().await;
    assert_eq!(refused.err(), Some(RestError::RedirectRefused("another host")));
    assert!(elsewhere.requests().is_empty(), "nothing was sent to the other host");

    let any = client_for(&id, |c| {
        c.redirects = RedirectPolicy { max: 3, scope: RedirectScope::AnyHost };
        c.tls = TlsMode::Insecure;
    });
    let reply = any.get(&front.url("/a")).unwrap().bearer("tok-2").unwrap().send().await.unwrap();
    assert_eq!(reply.body.as_ref(), b"landed");
    assert_eq!(elsewhere.requests()[0].headers.get("authorization"), None, "the credential stays with its host");
}

#[tokio::test]
async fn the_fourth_redirect_is_the_one_refused_when_three_are_allowed() {
    let id = cert();
    let server = serve(&id, |seen| {
        let hop: u32 = seen.path.trim_start_matches("/hop").parse().unwrap_or(0);
        redirect(&format!("/hop{}", hop + 1))
    })
    .await;
    let client = client_for(&id, policy(3, RedirectScope::SameHost));
    let result = client.get(&server.url("/hop0")).unwrap().send().await;
    assert_eq!(result.err(), Some(RestError::TooManyRedirects));
    assert_eq!(server.requests().len(), 4, "the original and three followed");
}
