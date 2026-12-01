//! The client behind a trusted proxy (`api.trusted_proxies`, D62): a peer in
//! the list names its client in `X-Forwarded-For` and every limit, log and
//! listing counts that client; a peer outside it is never believed.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use common::*;
use oxrtc_api::{ApiState, Auth, LoginLimits};
use oxrtc_core::Codec;
use oxrtc_net::TrustedProxies;
use tower::ServiceExt;

fn list(entries: &[&str]) -> TrustedProxies {
    TrustedProxies::parse(entries).unwrap()
}

fn api(answerer: &Arc<FakeAnswerer>, trusted: TrustedProxies) -> Router {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, 0));
    let hub = hub(factory);
    hub.upsert("cam", &["fake:cam"]).unwrap();
    let auth = Auth::Credentials { basic: None, bearer: Some(TOKEN.into()) };
    let limits = LoginLimits { max_failures_per_address: 2, ..LoginLimits::default() };
    oxrtc_api::router(
        ApiState::new(hub, "1.2.3-test", auth)
            .with_webrtc(answerer.clone())
            .with_login_limits(limits)
            .with_trusted_proxies(trusted),
    )
}

async fn offer(router: &Router, peer: &str, headers: &[(&str, &str)]) -> StatusCode {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/webrtc?src=cam")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(header::CONTENT_TYPE, "application/sdp");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut request = request.body(Body::from("v=0\r\n")).unwrap();
    request.extensions_mut().insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    router.clone().oneshot(request).await.unwrap().status()
}

async fn bad_login(router: &Router, peer: &str, headers: &[(&str, &str)]) -> StatusCode {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/login")
        .header(header::HOST, "127.0.0.1:1984")
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let body = serde_json::json!({ "token": "wrong" }).to_string();
    let mut request = request.body(Body::from(body)).unwrap();
    request.extensions_mut().insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    router.clone().oneshot(request).await.unwrap().status()
}

fn remotes(answerer: &FakeAnswerer) -> Vec<Option<SocketAddr>> {
    answerer.seen.lock().unwrap().iter().map(|(_, _, remote)| *remote).collect()
}

fn addr(text: &str) -> Option<SocketAddr> {
    Some(text.parse().unwrap())
}

#[tokio::test]
async fn a_trusted_proxy_names_the_client_its_offers_are_counted_under() {
    let answerer = FakeAnswerer::new(Ok("v=0".into()));
    let router = api(&answerer, list(&["10.0.0.0/8"]));
    assert_eq!(offer(&router, "10.0.0.2:5000", &[("x-forwarded-for", "203.0.113.7")]).await, StatusCode::CREATED);
    assert_eq!(
        offer(&router, "10.0.0.2:5001", &[("x-forwarded-for", "198.51.100.9, 10.0.0.3")]).await,
        StatusCode::CREATED
    );
    assert_eq!(
        offer(&router, "10.0.0.2:5002", &[("forwarded", "for=\"[2001:db8::1]:4711\";proto=https")]).await,
        StatusCode::CREATED
    );
    assert_eq!(offer(&router, "10.0.0.2:5003", &[("x-real-ip", "203.0.113.50")]).await, StatusCode::CREATED);
    // Nothing said: the proxy itself, with its port.
    assert_eq!(offer(&router, "10.0.0.2:5004", &[]).await, StatusCode::CREATED);
    assert_eq!(
        remotes(&answerer),
        [
            addr("203.0.113.7:0"),
            addr("198.51.100.9:0"),
            addr("[2001:db8::1]:0"),
            addr("203.0.113.50:0"),
            addr("10.0.0.2:5004")
        ]
    );
}

#[tokio::test]
async fn a_forged_header_from_a_peer_that_is_not_listed_is_ignored() {
    let answerer = FakeAnswerer::new(Ok("v=0".into()));
    let router = api(&answerer, list(&["10.0.0.0/8"]));
    let forged = [("x-forwarded-for", "203.0.113.7"), ("forwarded", "for=1.1.1.1"), ("x-real-ip", "2.2.2.2")];
    assert_eq!(offer(&router, "192.168.1.9:4000", &forged).await, StatusCode::CREATED);
    // With no list at all, not even loopback is believed.
    let open = FakeAnswerer::new(Ok("v=0".into()));
    let router = api(&open, TrustedProxies::default());
    assert_eq!(offer(&router, "127.0.0.1:4000", &forged).await, StatusCode::CREATED);
    assert_eq!(remotes(&answerer), [addr("192.168.1.9:4000")]);
    assert_eq!(remotes(&open), [addr("127.0.0.1:4000")]);
}

#[tokio::test]
async fn what_a_client_wrote_to_the_left_of_the_chain_is_never_read() {
    let answerer = FakeAnswerer::new(Ok("v=0".into()));
    let router = api(&answerer, list(&["10.0.0.0/8"]));
    // The client says it is 1.2.3.4; the proxy that met it wrote the real address after.
    offer(&router, "10.0.0.2:1", &[("x-forwarded-for", "1.2.3.4, 203.0.113.7, 10.0.0.9")]).await;
    // A client that names a trusted address does not become one.
    offer(&router, "10.0.0.2:2", &[("x-forwarded-for", "10.0.0.77")]).await;
    // A hop that is no address ends the walk at the proxy.
    offer(&router, "10.0.0.2:3", &[("x-forwarded-for", "1.2.3.4, unknown")]).await;
    assert_eq!(remotes(&answerer), [addr("203.0.113.7:0"), addr("10.0.0.77:0"), addr("10.0.0.2:3")]);
}

#[tokio::test]
async fn the_failed_login_limit_counts_each_client_behind_a_proxy_on_its_own() {
    let answerer = FakeAnswerer::new(Ok("v=0".into()));
    let router = api(&answerer, list(&["10.0.0.1"]));
    let a = [("x-forwarded-for", "203.0.113.1")];
    let b = [("x-forwarded-for", "203.0.113.2")];
    assert_eq!(bad_login(&router, "10.0.0.1:1", &a).await, StatusCode::UNAUTHORIZED);
    assert_eq!(bad_login(&router, "10.0.0.1:2", &a).await, StatusCode::UNAUTHORIZED);
    assert_eq!(bad_login(&router, "10.0.0.1:3", &a).await, StatusCode::TOO_MANY_REQUESTS, "A is at its limit");
    assert_eq!(bad_login(&router, "10.0.0.1:4", &b).await, StatusCode::UNAUTHORIZED, "B is another client");
}

#[tokio::test]
async fn behind_no_trusted_proxy_the_clients_share_the_proxys_limit() {
    // The collapse D9 names: without the list every client counts as the proxy.
    let answerer = FakeAnswerer::new(Ok("v=0".into()));
    let router = api(&answerer, TrustedProxies::default());
    let a = [("x-forwarded-for", "203.0.113.1")];
    let b = [("x-forwarded-for", "203.0.113.2")];
    assert_eq!(bad_login(&router, "10.0.0.1:1", &a).await, StatusCode::UNAUTHORIZED);
    assert_eq!(bad_login(&router, "10.0.0.1:2", &a).await, StatusCode::UNAUTHORIZED);
    assert_eq!(bad_login(&router, "10.0.0.1:3", &b).await, StatusCode::TOO_MANY_REQUESTS);
}
