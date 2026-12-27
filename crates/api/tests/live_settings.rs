//! The API's settings that a reload moves while the server serves (F22RL3,
//! D187): the credential, the permissions, `api.origin`, `api.frame_ancestors`,
//! `api.web_ui` and `api.reported_version`, applied through the handle the
//! binary's reload component holds, against the router that is serving.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use common::*;
use oxrtc_api::config::parse;
use oxrtc_api::{ApiState, Settings, SettingsHandle};
use tower::ServiceExt;

const PAGE: (&str, &str) = ("sec-fetch-site", "same-origin");
const JSON: (&str, &str) = ("content-type", "application/json");

struct Sent {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Sent {
    fn header(&self, name: &str) -> String {
        self.headers.get(name).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default()
    }
}

fn settings(yaml: &str) -> Settings {
    Settings::from_config(&parse(yaml).expect("valid yaml").0.api).expect("settings")
}

/// A router and the handle a reload applies through, started on `yaml`.
fn serving(yaml: &str) -> (Router, SettingsHandle) {
    let factory = Arc::new(FakeFactory::default());
    factory.add("x", Script::video(oxrtc_core::Codec::H264, 0));
    let state = ApiState::new(hub(factory), "1.2.3-test", oxrtc_api::Auth::Unauthenticated);
    let handle = state.settings_handle();
    handle.apply(settings(yaml));
    (oxrtc_api::router(state), handle)
}

async fn send(router: &Router, method: Method, uri: &str, headers: &[(&str, &str)], body: &str) -> Sent {
    let mut request = Request::builder().method(method).uri(uri).header(header::HOST, "127.0.0.1:1984");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = router.clone().oneshot(request.body(Body::from(body.to_owned())).unwrap()).await.unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    Sent { status, headers, body: String::from_utf8_lossy(&body).into_owned() }
}

fn bearer(token: &str) -> [(&'static str, String); 1] {
    [("authorization", format!("Bearer {token}"))]
}

async fn get_with(router: &Router, uri: &str, token: &str) -> Sent {
    let auth = bearer(token);
    send(router, Method::GET, uri, &[(auth[0].0, auth[0].1.as_str())], "").await
}

#[tokio::test]
async fn a_changed_token_is_the_next_requests_and_the_old_one_is_refused() {
    let (api, handle) = serving("api:\n  token: one\n");
    assert_eq!(get_with(&api, "/api", "one").await.status, StatusCode::OK);
    assert_eq!(get_with(&api, "/api", "two").await.status, StatusCode::UNAUTHORIZED);
    let moved = handle.apply(settings("api:\n  token: two\n"));
    assert!(moved.credential);
    assert_eq!(get_with(&api, "/api", "one").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(get_with(&api, "/api", "two").await.status, StatusCode::OK);
    // Basic arrives with a user name and a password; the token stays beside it.
    handle.apply(settings("api:\n  token: two\n  username: u\n  password: p\n"));
    let basic = ["authorization", "Basic dTpw"]; // u:p
    assert_eq!(send(&api, Method::GET, "/api", &[(basic[0], basic[1])], "").await.status, StatusCode::OK);
    assert_eq!(get_with(&api, "/api", "two").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_changed_credential_ends_the_web_sessions_and_the_login_takes_the_new_one() {
    let (api, handle) = serving("api:\n  token: one\n");
    let login = |token: &str| serde_json::json!({ "token": token }).to_string();
    let opened = send(&api, Method::POST, "/api/login", &[PAGE, JSON], &login("one")).await;
    assert_eq!(opened.status, StatusCode::NO_CONTENT, "{}", opened.body);
    let cookie = opened.header("set-cookie").split(';').next().unwrap().to_owned();
    let page = |cookie: &str| {
        let (api, cookie) = (api.clone(), cookie.to_owned());
        async move { send(&api, Method::GET, "/api/streams", &[("cookie", &cookie), PAGE], "").await.status }
    };
    assert_eq!(page(&cookie).await, StatusCode::OK);
    // A change that is not the credential keeps the session.
    handle.apply(settings("api:\n  token: one\n  web_ui: false\n"));
    assert_eq!(page(&cookie).await, StatusCode::OK);
    handle.apply(settings("api:\n  token: two\n"));
    assert_eq!(page(&cookie).await, StatusCode::UNAUTHORIZED, "the cookie of the old credential");
    assert_eq!(
        send(&api, Method::POST, "/api/login", &[PAGE, JSON], &login("one")).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&api, Method::POST, "/api/login", &[PAGE, JSON], &login("two")).await.status,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn the_permissions_move_both_ways_and_get_api_says_so() {
    let (api, handle) = serving("api:\n  token: t\n  allow_stream_changes: false\n");
    let put = || send(&api, Method::PUT, "/api/streams?name=x&src=fake:x", &[("authorization", "Bearer t")], "");
    assert_eq!(put().await.status, StatusCode::FORBIDDEN);
    let info = get_with(&api, "/api", "t").await;
    assert!(info.body.contains("\"stream_changes\":false"), "{}", info.body);
    handle.apply(settings("api:\n  token: t\n  allow_stream_changes: true\n"));
    assert_eq!(put().await.status, StatusCode::OK);
    assert!(get_with(&api, "/api", "t").await.body.contains("\"stream_changes\":true"));
    handle.apply(settings("api:\n  token: t\n  allow_stream_changes: false\n"));
    assert_eq!(put().await.status, StatusCode::FORBIDDEN);
    // The configuration file's routes read the same cell (`410`: the test API has no file).
    assert_eq!(get_with(&api, "/api/config", "t").await.status, StatusCode::FORBIDDEN);
    handle.apply(settings("api:\n  token: t\n  allow_config_read: true\n"));
    assert_ne!(get_with(&api, "/api/config", "t").await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_origin_policy_moves_and_a_page_of_another_site_is_refused_then_allowed_then_refused() {
    let (api, handle) = serving("api:\n  token: t\n");
    let foreign =
        [("authorization", "Bearer t"), ("origin", "http://nvr.example:8123"), ("sec-fetch-site", "cross-site")];
    let put = || send(&api, Method::PUT, "/api/streams?name=x&src=fake:x", &foreign, "");
    assert_eq!(put().await.status, StatusCode::FORBIDDEN, "a page of another site changes nothing");
    let read = send(&api, Method::GET, "/api", &foreign, "").await;
    assert!(read.header("access-control-allow-origin").is_empty());
    handle.apply(settings("api:\n  token: t\n  origin: ['http://nvr.example:8123']\n"));
    assert_eq!(put().await.status, StatusCode::OK);
    let read = send(&api, Method::GET, "/api", &foreign, "").await;
    assert_eq!(read.header("access-control-allow-origin"), "http://nvr.example:8123");
    assert_eq!(read.header("vary"), "Origin");
    handle.apply(settings("api:\n  token: t\n"));
    assert_eq!(put().await.status, StatusCode::FORBIDDEN);
    assert!(send(&api, Method::GET, "/api", &foreign, "").await.header("access-control-allow-origin").is_empty());
    handle.apply(settings("api:\n  token: t\n  origin: '*'\n"));
    assert_eq!(send(&api, Method::GET, "/api", &foreign, "").await.header("access-control-allow-origin"), "*");
}

#[tokio::test]
async fn the_web_interface_is_switched_off_and_on_with_the_credential_rule_of_a_path_that_is_not_a_page() {
    let (api, handle) = serving("api:\n  token: t\n");
    let page = |token: Option<&'static str>, uri: &'static str| {
        let api = api.clone();
        async move {
            let auth = token.map(bearer);
            let headers: Vec<(&str, &str)> =
                auth.iter().flatten().map(|(name, value)| (*name, value.as_str())).collect();
            send(&api, Method::GET, uri, &headers, "").await.status
        }
    };
    assert_eq!(page(Some("t"), "/index.html").await, StatusCode::OK);
    assert_eq!(page(None, "/login.html").await, StatusCode::OK);
    handle.apply(settings("api:\n  token: t\n  web_ui: false\n"));
    assert_eq!(page(Some("t"), "/index.html").await, StatusCode::NOT_FOUND);
    assert_eq!(page(None, "/index.html").await, StatusCode::UNAUTHORIZED);
    assert_eq!(page(None, "/login.html").await, StatusCode::UNAUTHORIZED, "no login page without the interface");
    assert_eq!(page(Some("t"), "/login.html").await, StatusCode::NOT_FOUND);
    assert!(get_with(&api, "/api", "t").await.body.contains("\"web_ui\":false"));
    handle.apply(settings("api:\n  token: t\n"));
    assert_eq!(page(Some("t"), "/index.html").await, StatusCode::OK);
    assert_eq!(page(None, "/login.html").await, StatusCode::OK);
}

#[tokio::test]
async fn the_framing_policy_reaches_the_next_page_served() {
    let (api, handle) = serving("api:\n  token: t\n");
    let policy = || async { get_with(&api, "/index.html", "t").await.header("content-security-policy") };
    assert!(policy().await.contains("frame-ancestors 'self'"), "{}", policy().await);
    handle.apply(settings("api:\n  token: t\n  frame_ancestors: ['https://dash.example.org']\n"));
    let moved = policy().await;
    assert!(moved.contains("frame-ancestors 'self' https://dash.example.org"), "{moved}");
    handle.apply(settings("api:\n  token: t\n"));
    assert!(policy().await.contains("frame-ancestors 'self'"));
}

/// 200 requests in flight across thousands of swaps between two whole
/// configurations: each answer of `GET /api` is entirely one of them (its
/// reported version, its permission and its web switch agree), none is a
/// server error, and nothing deadlocks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_swap_under_200_requests_in_flight_is_never_half_seen() {
    let (api, handle) = serving("api:\n  token: t\n");
    let x = settings("api:\n  token: t\n  allow_stream_changes: true\n  web_ui: true\n  reported_version: go2rtc\n");
    let y = settings("api:\n  token: t\n  allow_stream_changes: false\n  web_ui: false\n  reported_version: oxrtc\n");
    handle.apply(x.clone());
    let swapper = {
        let handle = handle.clone();
        tokio::task::spawn_blocking(move || {
            for i in 0..4000 {
                handle.apply(if i % 2 == 0 { y.clone() } else { x.clone() });
            }
        })
    };
    let mut requests = Vec::new();
    for _ in 0..200 {
        let api = api.clone();
        requests.push(tokio::spawn(async move {
            let mut seen = (0, 0);
            for _ in 0..20 {
                let sent = get_with(&api, "/api", "t").await;
                assert_eq!(sent.status, StatusCode::OK, "{}", sent.body);
                let json: serde_json::Value = serde_json::from_str(&sent.body).unwrap();
                let reported_go2rtc = json["version"].as_str().unwrap().starts_with("1.9.15");
                let (changes, web) =
                    (json["allow"]["stream_changes"].as_bool().unwrap(), json["web_ui"].as_bool().unwrap());
                assert_eq!(changes, web, "half a configuration: {}", sent.body);
                assert_eq!(reported_go2rtc, web, "half a configuration: {}", sent.body);
                if web { seen.0 += 1 } else { seen.1 += 1 }
            }
            seen
        }));
    }
    let (mut x_seen, mut y_seen) = (0, 0);
    for request in requests {
        let (a, b) = request.await.unwrap();
        (x_seen, y_seen) = (x_seen + a, y_seen + b);
    }
    swapper.await.unwrap();
    assert_eq!(x_seen + y_seen, 4000);
}

/// The vendor drivers' token store is the server's own: whether it may write
/// the file is `api.allow_config_write` as it is NOW, not as it was when the
/// store was handed out.
#[tokio::test]
async fn the_token_store_follows_allow_config_write_across_a_reload() {
    use oxrtc_core::TokenStore;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("oxrtc.yaml");
    std::fs::write(&path, "api:\n  token: t\n").unwrap();
    let state = ApiState::new(hub(Arc::new(FakeFactory::default())), "1.2.3-test", oxrtc_api::Auth::Unauthenticated)
        .with_config_path(path.clone());
    let handle = state.settings_handle();
    handle.apply(settings("api:\n  token: t\n  allow_config_write: true\n"));
    let store = state.token_store();
    assert!(store.put("ring", "refresh_token", "r-1".into()).await.is_ok());
    assert!(std::fs::read_to_string(&path).unwrap().contains("r-1"), "writable: it reached the file");
    handle.apply(settings("api:\n  token: t\n"));
    assert!(store.put("ring", "refresh_token", "r-2".into()).await.is_err(), "turned off by a reload: not persisted");
    assert!(!std::fs::read_to_string(&path).unwrap().contains("r-2"));
}
