//! The limits on failed logins (D58) under concurrent attempts: a login is
//! counted when it is let in, not once its body is read, so that requests
//! sent at once from one address are not all checked against the same count.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use bytes::Bytes;
use common::*;
use oxrtc_api::{ApiState, Auth, LoginLimits};
use tower::ServiceExt;

fn router(limits: LoginLimits) -> Router {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(oxrtc_core::Codec::H264, 0));
    let auth = Auth::Credentials { basic: None, bearer: Some(TOKEN.into()) };
    oxrtc_api::router(ApiState::new(hub(factory), "1.2.3-test", auth).with_login_limits(limits))
}

/// A login whose body is held until `release` fires: its headers are read,
/// and the limit checked, before any body has come.
fn held_login(
    api: &Router,
    token: &str,
    peer: &str,
    release: tokio::sync::watch::Receiver<bool>,
) -> tokio::task::JoinHandle<StatusCode> {
    let body = Bytes::from(serde_json::json!({ "token": token }).to_string());
    let stream = futures_util::stream::once(async move {
        let mut release = release;
        let _ = release.wait_for(|go| *go).await;
        Ok::<_, Infallible>(body)
    });
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/login")
        .header(header::HOST, "127.0.0.1:1984")
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from_stream(stream))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    let api = api.clone();
    tokio::spawn(async move { api.oneshot(request).await.unwrap().status() })
}

async fn statuses(api: &Router, token: &str, peers: &[&str]) -> Vec<StatusCode> {
    let (go, release) = tokio::sync::watch::channel(false);
    let tasks: Vec<_> = peers.iter().map(|peer| held_login(api, token, peer, release.clone())).collect();
    // Every request is past its headers, waiting for its body.
    tokio::time::sleep(Duration::from_millis(200)).await;
    go.send(true).unwrap();
    let mut out = Vec::new();
    for task in tasks {
        out.push(task.await.unwrap());
    }
    out
}

fn count(statuses: &[StatusCode], wanted: StatusCode) -> usize {
    statuses.iter().filter(|s| **s == wanted).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn logins_sent_at_once_from_one_address_get_no_more_guesses_than_its_limit() {
    let api = router(LoginLimits { max_failures_per_address: 3, max_failures: 1000, ..LoginLimits::default() });
    let peers = vec!["192.168.1.7:5000"; 40];
    let sent = statuses(&api, "wrong", &peers).await;
    assert_eq!(count(&sent, StatusCode::UNAUTHORIZED), 3, "{sent:?}");
    assert_eq!(count(&sent, StatusCode::TOO_MANY_REQUESTS), 37, "{sent:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn logins_sent_at_once_from_many_addresses_get_no_more_guesses_than_the_limit_in_all() {
    let api = router(LoginLimits { max_failures_per_address: 3, max_failures: 5, ..LoginLimits::default() });
    let peers: Vec<String> = (0..40).map(|i| format!("10.0.{i}.1:5000")).collect();
    let peers: Vec<&str> = peers.iter().map(String::as_str).collect();
    let sent = statuses(&api, "wrong", &peers).await;
    assert_eq!(count(&sent, StatusCode::UNAUTHORIZED), 5, "{sent:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn right_logins_sent_at_once_are_not_counted_as_failures() {
    let api = router(LoginLimits { max_failures_per_address: 3, max_failures: 5, ..LoginLimits::default() });
    let peers = vec!["192.168.1.7:5000"; 3];
    let sent = statuses(&api, TOKEN, &peers).await;
    assert_eq!(count(&sent, StatusCode::NO_CONTENT), 3, "{sent:?}");
    // Their attempts were given back: the address still has all its guesses.
    let sent = statuses(&api, "wrong", &peers).await;
    assert_eq!(count(&sent, StatusCode::UNAUTHORIZED), 3, "{sent:?}");
    let sent = statuses(&api, TOKEN, &["192.168.1.7:5001"]).await;
    assert_eq!(sent, [StatusCode::TOO_MANY_REQUESTS]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_malformed_login_is_not_a_guess() {
    let api = router(LoginLimits { max_failures_per_address: 2, max_failures: 1000, ..LoginLimits::default() });
    for _ in 0..5 {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri("/api/login")
            .header(header::HOST, "127.0.0.1:1984")
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{\"nope\": 1}"))
            .unwrap();
        request.extensions_mut().insert(ConnectInfo("192.168.1.9:5000".parse::<SocketAddr>().unwrap()));
        assert_eq!(api.clone().oneshot(request).await.unwrap().status(), StatusCode::BAD_REQUEST);
    }
    let sent = statuses(&api, TOKEN, &["192.168.1.9:5000"]).await;
    assert_eq!(sent, [StatusCode::NO_CONTENT], "a malformed body counts no failure");
}
