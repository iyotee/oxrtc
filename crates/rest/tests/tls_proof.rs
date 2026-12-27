//! The client against a real TLS server on a real socket (cld1's PROOF):
//! cookies across requests, redirects (same origin followed with credentials,
//! another origin without them, loops and the sixth redirect refused), the
//! body cap, a body that never ends, the in-flight limit, certificate refusal.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod support;

use std::time::{Duration, Instant};

use http::HeaderValue;
use oxrtc_rest::{Client, ClientConfig, MAX_REDIRECTS, RestError};
use support::{Reply, cert, client_for, ok, redirect, serve, with_header};

#[tokio::test]
async fn a_cookie_set_by_a_login_comes_back_on_the_next_request_and_only_there() {
    let id = cert();
    let cloud = serve(&id, |seen| match seen.path.as_str() {
        "/login" => with_header(200, "Set-Cookie", "sid=abc123; Path=/app; Secure; HttpOnly"),
        _ => ok("whatever"),
    })
    .await;
    let client = client_for(&id, |_| {});
    assert_eq!(client.get(&cloud.url("/login")).unwrap().send().await.unwrap().status, 200);
    client.get(&cloud.url("/app/devices")).unwrap().send().await.unwrap();
    client.get(&cloud.url("/other")).unwrap().send().await.unwrap();
    let seen = cloud.requests();
    assert_eq!(seen[1].headers.get("cookie").map(String::as_str), Some("sid=abc123"));
    assert_eq!(seen[2].headers.get("cookie"), None, "the cookie is scoped to /app");
}

#[tokio::test]
async fn a_redirect_on_the_same_origin_keeps_the_credentials_and_another_origin_gets_none() {
    let id = cert();
    let elsewhere = serve(&id, |_| ok("landed")).await;
    let target = elsewhere.url("/landing");
    let home = serve(&id, move |seen| match seen.path.as_str() {
        "/start" => Reply::Full {
            status: 302,
            headers: vec![
                ("Set-Cookie".into(), "sid=s3cret; Path=/".into()),
                ("Location".into(), "/same-origin".into()),
            ],
            body: Vec::new(),
        },
        "/same-origin" => redirect(&target),
        _ => ok("home"),
    })
    .await;
    let client = client_for(&id, |_| {});
    let reply = client
        .get(&home.url("/start"))
        .unwrap()
        .bearer("tok-123")
        .unwrap()
        .header(http::header::USER_AGENT, HeaderValue::from_static("vendor-ua"))
        .send()
        .await
        .unwrap();
    assert_eq!(reply.body.as_ref(), b"landed");
    let seen = home.requests();
    assert_eq!(seen.len(), 2, "/start then /same-origin");
    assert_eq!(seen[1].headers.get("authorization").map(String::as_str), Some("Bearer tok-123"));
    assert_eq!(seen[1].headers.get("cookie").map(String::as_str), Some("sid=s3cret"));
    let landed = &elsewhere.requests()[0];
    // Same host, another port: a different origin. The jar keys cookies by
    // host alone, so only the chain's own rule keeps this one from leaving.
    assert_eq!(landed.headers.get("authorization"), None);
    assert_eq!(landed.headers.get("cookie"), None);
    assert_ne!(landed.headers.get("user-agent").map(String::as_str), Some("vendor-ua"));
}

#[tokio::test]
async fn a_redirect_loop_and_a_sixth_redirect_are_refused() {
    let id = cert();
    let cloud = serve(&id, |seen| {
        let hop = |prefix: &str| seen.path.strip_prefix(prefix).and_then(|n| n.parse::<u32>().ok());
        match seen.path.as_str() {
            "/a" => redirect("/b"),
            "/b" => redirect("/a"),
            _ => match (hop("/hop/"), hop("/endless/")) {
                (Some(n), _) if n < 5 => redirect(&format!("/hop/{}", n + 1)),
                (Some(_), _) => ok("arrived"),
                (_, Some(n)) => redirect(&format!("/endless/{}", n + 1)),
                _ => ok("home"),
            },
        }
    })
    .await;
    let client = client_for(&id, |_| {});
    let looped = client.get(&cloud.url("/a")).unwrap().send().await;
    assert_eq!(looped.err(), Some(RestError::TooManyRedirects));
    assert_eq!(cloud.requests().len(), 2, "/a, /b and the refused return to /a");
    // Exactly MAX_REDIRECTS redirects are followed: /hop/0 .. /hop/5.
    assert_eq!(MAX_REDIRECTS, 5);
    let arrived = client.get(&cloud.url("/hop/0")).unwrap().send().await.unwrap();
    assert_eq!(arrived.body.as_ref(), b"arrived");
    // One redirect more and it is refused: distinct addresses, never a loop.
    let before = cloud.requests().len();
    let endless = client.get(&cloud.url("/endless/0")).unwrap().send().await;
    assert_eq!(endless.err(), Some(RestError::TooManyRedirects));
    assert_eq!(cloud.requests().len() - before, 6, "the first request and five followed redirects");
}

#[tokio::test]
async fn a_body_past_the_cap_is_refused_and_one_inside_it_is_read_whole() {
    let id = cert();
    let cloud = serve(&id, |seen| ok(&"x".repeat(if seen.path == "/big" { 2000 } else { 900 }))).await;
    let client = client_for(&id, |c| c.body_cap = 1000);
    assert_eq!(client.get(&cloud.url("/small")).unwrap().send().await.unwrap().body.len(), 900);
    assert_eq!(client.get(&cloud.url("/big")).unwrap().send().await.err(), Some(RestError::TooLarge { limit: 1000 }));
}

#[tokio::test]
async fn a_body_that_never_ends_is_a_timeout_and_frees_its_slot() {
    let id = cert();
    let cloud = serve(&id, |seen| match seen.path.as_str() {
        "/drip" => Reply::Stall { sent: 5, promised: 100, silence: Duration::from_secs(30) },
        _ => ok("fine"),
    })
    .await;
    let client = client_for(&id, |c| {
        c.request_timeout = Duration::from_millis(600);
        c.max_in_flight = 1;
    });
    let started = Instant::now();
    let slow = client.get(&cloud.url("/drip")).unwrap().send().await;
    assert!(matches!(slow, Err(RestError::Timeout(_))), "{slow:?}");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    // The one slot of this client is free again.
    assert_eq!(client.get(&cloud.url("/ok")).unwrap().send().await.unwrap().body.as_ref(), b"fine");
}

#[tokio::test]
async fn a_server_that_never_answers_is_a_timeout() {
    let id = cert();
    let cloud = serve(&id, |_| Reply::Silent(Duration::from_secs(30))).await;
    let client = client_for(&id, |c| c.request_timeout = Duration::from_millis(500));
    let slow = client.get(&cloud.url("/")).unwrap().send().await;
    assert!(matches!(slow, Err(RestError::Timeout(_))), "{slow:?}");
}

#[tokio::test]
async fn past_the_in_flight_limit_the_next_request_is_refused_at_once() {
    let id = cert();
    let cloud = serve(&id, |seen| match seen.path.as_str() {
        "/hold" => Reply::Silent(Duration::from_millis(900)),
        _ => ok("quick"),
    })
    .await;
    let client = std::sync::Arc::new(client_for(&id, |c| c.max_in_flight = 1));
    let first = tokio::spawn({
        let (client, url) = (client.clone(), cloud.url("/hold"));
        async move { client.get(&url).unwrap().send().await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(client.get(&cloud.url("/x")).unwrap().send().await.err(), Some(RestError::Busy));
    let _ = first.await;
    assert!(client.get(&cloud.url("/x")).unwrap().send().await.is_ok());
}

#[tokio::test]
async fn a_certificate_the_client_does_not_trust_is_refused_without_naming_the_url() {
    let id = cert();
    let cloud = serve(&id, |_| ok("secret")).await;
    let strict = Client::new(ClientConfig::default());
    let url = format!("{}?token=abc-very-secret", cloud.url("/api"));
    let refused = strict.get(&url).unwrap().send().await.unwrap_err();
    let RestError::Unreachable(why) = &refused else { panic!("{refused:?}") };
    assert!(why.contains("TLS"), "{why}");
    assert!(!refused.to_string().contains("abc-very-secret"), "{refused}");
    assert!(cloud.requests().is_empty(), "the request was never sent on an untrusted connection");
    // The same server, its certificate trusted.
    let trusting = client_for(&id, |_| {});
    assert_eq!(trusting.get(&cloud.url("/api")).unwrap().send().await.unwrap().body.as_ref(), b"secret");
}

#[tokio::test]
async fn the_bodies_a_vendor_sends_arrive_as_json_form_and_raw() {
    let id = cert();
    let cloud = serve(&id, |_| ok(r#"{"access_token":"t","expires_in":3600}"#)).await;
    let client = client_for(&id, |_| {});
    let reply = client
        .post(&cloud.url("/oauth/token"))
        .unwrap()
        .form_body(&[("grant_type", "refresh_token"), ("refresh_token", "r r")])
        .send()
        .await
        .unwrap();
    #[derive(serde::Deserialize)]
    struct Token {
        access_token: String,
        expires_in: u32,
    }
    let token: Token = reply.json().unwrap();
    assert_eq!((token.access_token.as_str(), token.expires_in), ("t", 3600));
    client.put(&cloud.url("/j")).unwrap().json_body(&serde_json::json!({"k": 1})).unwrap().send().await.unwrap();
    client
        .post(&cloud.url("/r"))
        .unwrap()
        .raw_body("application/octet-stream", vec![1, 2, 3])
        .unwrap()
        .send()
        .await
        .unwrap();
    let seen = cloud.requests();
    assert_eq!(seen[0].body, b"grant_type=refresh_token&refresh_token=r+r");
    assert_eq!(seen[0].headers.get("content-type").map(String::as_str), Some("application/x-www-form-urlencoded"));
    assert_eq!((seen[1].method.as_str(), seen[1].body.as_slice()), ("PUT", br#"{"k":1}"#.as_slice()));
    assert_eq!(seen[2].body, [1, 2, 3]);
    assert!(seen[0].headers.get("user-agent").unwrap().starts_with("oxrtc/"));
}
