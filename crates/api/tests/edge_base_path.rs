//! `api.base_path` (D62): every route and page under a prefix, none outside it.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::config::{normalize_base_path, parse};
use oxrtc_core::Codec;

fn api(base: &str) -> (Api, Arc<FakeAnswerer>) {
    let answerer = FakeAnswerer::new(Ok("v=0".into()));
    let api = Api::build(|s| s.with_base_path(base).with_webrtc(answerer.clone()));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    (api, answerer)
}

#[tokio::test]
async fn the_routes_are_under_the_prefix_and_nowhere_else() {
    let (api, _) = api("/rtc");
    for path in ["/rtc/api", "/rtc/api/streams", "/rtc/api/schemes", "/rtc/api/streams?src=cam"] {
        let reply = api.call(Method::GET, path).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}: {}", reply.text());
    }
    for path in
        ["/api", "/api/streams", "/", "/index.html", "/rtcapi", "/rtcx/api", "/rtc2/api/streams", "/other/rtc/api"]
    {
        let reply = api.call(Method::GET, path).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
    // Not even a credential-less probe learns more outside the prefix than a 404.
    let outside = api.send(Method::GET, "/api", Vec::new(), None).await;
    assert_eq!(outside.status, StatusCode::NOT_FOUND);
    let inside = api.send(Method::GET, "/rtc/api", Vec::new(), None).await;
    assert_eq!(inside.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_prefix_alone_is_sent_to_itself_with_a_slash_because_the_pages_links_are_relative() {
    let (api, _) = api("/rtc");
    let reply = api.call(Method::GET, "/rtc").await;
    assert_eq!(reply.status, StatusCode::PERMANENT_REDIRECT);
    assert_eq!(reply.headers[header::LOCATION], "/rtc/");
    let with_query = api.call(Method::GET, "/rtc?src=cam").await;
    assert_eq!(with_query.headers[header::LOCATION], "/rtc/?src=cam");
}

#[tokio::test]
async fn the_web_interface_is_served_under_the_prefix() {
    let (api, _) = api("/rtc");
    let page = api.call(Method::GET, "/rtc/stream.html?src=cam").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text());
    assert!(page.content_type().starts_with("text/html"));
    let script = api.call(Method::GET, "/rtc/ui/common.js").await;
    assert_eq!(script.status, StatusCode::OK);
    let root = api.call(Method::GET, "/rtc/").await;
    assert_eq!(root.status, StatusCode::OK);
    assert_eq!(api.call(Method::GET, "/stream.html").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_whep_answer_names_its_session_under_the_prefix_and_the_proxys() {
    let (api, _) = api("/rtc");
    let sdp = [(header::CONTENT_TYPE, &b"application/sdp"[..])];
    let reply = api
        .send_with(Method::POST, "/rtc/api/webrtc?src=cam", b"v=0\r\n".to_vec(), Some(&basic(USER, PASS)), &sdp)
        .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
    assert_eq!(reply.headers[header::LOCATION], format!("/rtc/api/webrtc/{RESOURCE}"));
    // Behind a proxy that serves it under another path, as well.
    let both = [
        (header::CONTENT_TYPE, &b"application/sdp"[..]),
        (header::HeaderName::from_static("x-forwarded-prefix"), &b"/nvr"[..]),
    ];
    let reply = api
        .send_with(Method::POST, "/rtc/api/webrtc?src=cam", b"v=0\r\n".to_vec(), Some(&basic(USER, PASS)), &both)
        .await;
    assert_eq!(reply.headers[header::LOCATION], format!("/nvr/rtc/api/webrtc/{RESOURCE}"));
    // The resource is under it too.
    let closed = api.call(Method::DELETE, &format!("/rtc/api/webrtc/{RESOURCE}")).await;
    assert_eq!(closed.status, StatusCode::OK, "{}", closed.text());
    assert_eq!(api.call(Method::DELETE, &format!("/api/webrtc/{RESOURCE}")).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn without_a_prefix_nothing_changes() {
    let (api, _) = api("");
    assert_eq!(api.call(Method::GET, "/api").await.status, StatusCode::OK);
    assert_eq!(api.call(Method::GET, "/rtc/api").await.status, StatusCode::NOT_FOUND);
    // "/" is no prefix.
    let (api, _) = self::api("/");
    assert_eq!(api.call(Method::GET, "/api").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_deep_prefix_and_a_trailing_slash() {
    let (api, _) = api("/a/b-c_d.e~f/");
    assert_eq!(api.call(Method::GET, "/a/b-c_d.e~f/api").await.status, StatusCode::OK);
    assert_eq!(api.call(Method::GET, "/a/api").await.status, StatusCode::NOT_FOUND);
}

#[test]
fn the_prefix_is_read_as_go2rtc_writes_it_and_refused_when_it_is_not_a_path() {
    assert_eq!(normalize_base_path("/rtc").unwrap(), "/rtc");
    assert_eq!(normalize_base_path("/rtc/").unwrap(), "/rtc");
    assert_eq!(normalize_base_path(" /rtc ").unwrap(), "/rtc");
    assert_eq!(normalize_base_path("").unwrap(), "");
    assert_eq!(normalize_base_path("/").unwrap(), "");
    for bad in
        ["rtc", "/rtc//x", "/../x", "/./x", "/a b", "/a?b", "/a#b", "/%2e", "/é", &format!("/{}", "a".repeat(200))]
    {
        assert!(normalize_base_path(bad).is_err(), "{bad:?}");
    }
    let (config, warnings) = parse("api:\n  base_path: /rtc/\n").unwrap();
    assert!(warnings.is_empty() && config.api.base_path == "/rtc");
    let error = parse("api:\n  base_path: nope\n").unwrap_err().to_string();
    assert!(error.contains("api.base_path"), "{error}");
}
