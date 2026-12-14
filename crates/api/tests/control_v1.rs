//! The native control API v1 (F21C1, D99): `GET /api/v1/info`, `/streams`,
//! `/streams/{name}`, `/listeners`, `/limits` and `POST
//! /api/v1/streams/{name}/restart` and `/kick`, through the router.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::{ApiState, config::Permissions};
use oxrtc_core::{Codec, Drivers, Hub, Limits};
use serde_json::json;

fn video() -> Script {
    Script::video(Codec::H264, 0)
}

#[tokio::test]
async fn info_names_this_build_and_what_it_can_do() {
    let api = Api::new();
    let reply = api.call(Method::GET, "/api/v1/info").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    assert_eq!(reply.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    let info = reply.json();
    assert_eq!(info["oxrtc_version"], "1.2.3-test");
    assert_eq!(info["go2rtc_api_version"], oxrtc_api::GO2RTC_API_VERSION);
    assert!(info["started"].as_str().unwrap().ends_with('Z'), "{info}");
    assert!(info["uptime_seconds"].is_u64());
    assert!(info["build_target"].as_str().unwrap().contains('-'));
    assert_eq!(info["features"]["webrtc"], false, "no answerer wired in the test");
    assert_eq!(info["features"]["web_ui"], true);
}

#[tokio::test]
async fn streams_are_listed_by_name_a_page_at_a_time() {
    let api = Api::new();
    api.factory.add("cam1", video());
    for name in ["delta", "alpha", "charlie", "bravo", "echo"] {
        api.hub.upsert(name, &["fake:cam1"]).unwrap();
    }
    let all = api.call(Method::GET, "/api/v1/streams").await.json();
    assert_eq!((all["item_count"].as_u64(), all["page_count"].as_u64()), (Some(5), Some(1)));
    let names: Vec<&str> = all["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["alpha", "bravo", "charlie", "delta", "echo"]);

    let second = api.call(Method::GET, "/api/v1/streams?page=1&per_page=2").await.json();
    assert_eq!((second["item_count"].as_u64(), second["page_count"].as_u64()), (Some(5), Some(3)));
    let names: Vec<&str> = second["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["charlie", "delta"]);

    let past = api.call(Method::GET, "/api/v1/streams?page=9&per_page=2").await;
    assert_eq!(past.status, StatusCode::OK, "a page past the end is empty, not an error");
    assert_eq!(past.json()["items"], json!([]));
}

#[tokio::test]
async fn a_refused_page_names_the_parameter_and_never_the_value() {
    let api = Api::new();
    for (query, parameter, value) in [
        ("per_page=1001", "per_page", "1001"),
        ("per_page=0", "per_page", "0"),
        ("per_page=zzz-secret", "per_page", "zzz-secret"),
        ("page=-1", "page", "-1"),
        ("page=tok-marker-9", "page", "tok-marker-9"),
    ] {
        let reply = api.call(Method::GET, &format!("/api/v1/streams?{query}")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(reply.json(), json!({"status": "error", "error": format!("{parameter} is invalid")}), "{query}");
        assert!(!reply.text().contains(value) || parameter == value, "the value {value} was echoed: {}", reply.text());
        assert_eq!(reply.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    }
    assert_eq!(api.call(Method::GET, "/api/v1/streams?per_page=1000").await.status, StatusCode::OK);
}

#[tokio::test]
async fn ten_thousand_streams_are_listed_in_pages_in_order() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam1", video());
    let mut drivers = Drivers::new();
    drivers.register(factory.clone());
    let hub = Hub::new(drivers, Limits { max_streams: 10_000, ..limits() });
    for n in 0..10_000 {
        hub.upsert(&format!("s{n:05}"), &["fake:cam1"]).unwrap();
    }
    let router = oxrtc_api::router(ApiState::new(hub.clone(), "v", auth()));
    let api = Api { router, hub, factory };
    let page = api.call(Method::GET, "/api/v1/streams?page=99&per_page=100").await.json();
    assert_eq!((page["item_count"].as_u64(), page["page_count"].as_u64()), (Some(10_000), Some(100)));
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 100);
    assert_eq!(items[0]["name"], "s09900");
    assert_eq!(items[99]["name"], "s09999");
    let wide = api.call(Method::GET, "/api/v1/streams?per_page=1000&page=3").await.json();
    assert_eq!(wide["items"].as_array().unwrap().len(), 1000);
    assert_eq!(wide["items"][0]["name"], "s03000");
    assert_eq!(api.call(Method::GET, "/api/v1/streams?page=100").await.json()["items"], json!([]));
}

#[tokio::test]
async fn one_stream_with_its_sources_tracks_and_a_redacted_url() {
    let api = Api::new();
    api.factory.add("cam1", Script::tracks(vec![oxrtc_core::TrackInfo::video(Codec::H264)], 0));
    api.hub.upsert("cam", &["fake://admin:hunter2@cam1"]).unwrap();
    let reply = api.call(Method::GET, "/api/v1/streams/cam").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(!reply.text().contains("hunter2"), "a source's credential is never shown: {}", reply.text());
    let stream = reply.json();
    assert_eq!(stream["name"], "cam");
    assert_eq!(stream["sources"].as_array().unwrap().len(), 1);
    assert_eq!(stream["sources"][0]["state"], "idle");
    assert_eq!(stream["consumers"], json!({}));
    let missing = api.call(Method::GET, "/api/v1/streams/nope").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json(), json!({"status": "error", "error": "unknown stream"}));
}

#[tokio::test]
async fn listeners_and_limits_say_what_is_bounded_and_used() {
    let api = Api::new();
    api.factory.add("cam1", video());
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    let listeners = api.call(Method::GET, "/api/v1/listeners").await.json();
    let kinds: Vec<&str> = listeners.as_array().unwrap().iter().map(|l| l["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["websocket", "mp4", "hls"]);
    let limits = api.call(Method::GET, "/api/v1/limits").await.json();
    let streams = limits.as_array().unwrap().iter().find(|l| l["name"] == "streams").unwrap();
    assert_eq!(streams["used"], 1);
    assert_eq!(streams["value"], 512);
}

#[tokio::test]
async fn restart_answers_ok_for_a_stream_and_404_for_none() {
    let api = Api::new();
    api.factory.add("cam1", video());
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    let reply = api.call(Method::POST, "/api/v1/streams/cam/restart").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json(), json!({"status": "ok"}));
    assert!(api.hub.get("cam").is_some(), "the stream stays");
    let missing = api.call(Method::POST, "/api/v1/streams/nope/restart").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn restart_and_kick_follow_api_allow_kick() {
    let api = Api::build(|s| s.with_permissions(Permissions { allow_kick: false, ..Permissions::default() }));
    api.factory.add("cam1", video());
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    for path in ["/api/v1/streams/cam/restart", "/api/v1/streams/cam/kick"] {
        let reply = api.call(Method::POST, path).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{path}");
        assert!(reply.json()["error"].as_str().unwrap().contains("api.allow_kick"), "{}", reply.text());
    }
    // Reading stays open: only what ends something is gated.
    assert_eq!(api.call(Method::GET, "/api/v1/streams/cam").await.status, StatusCode::OK);
}

#[tokio::test]
async fn kick_is_not_served_until_the_sessions_registry_lands() {
    let api = Api::new();
    api.factory.add("cam1", video());
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    let reply = api.call(Method::POST, "/api/v1/streams/cam/kick?kind=webrtc").await;
    assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(reply.json()["status"], "error");
    assert_eq!(api.call(Method::POST, "/api/v1/streams/nope/kick").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn at_most_thirty_restarts_a_second_from_one_address() {
    let api = Api::new();
    api.factory.add("cam1", video());
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    let mut refused = 0;
    let started = std::time::Instant::now();
    for _ in 0..35 {
        let reply = api.call(Method::POST, "/api/v1/streams/cam/restart").await;
        match reply.status {
            StatusCode::OK => {}
            StatusCode::TOO_MANY_REQUESTS => refused += 1,
            other => panic!("{other}: {}", reply.text()),
        }
    }
    if started.elapsed() < std::time::Duration::from_millis(900) {
        assert_eq!(refused, 5, "the 31st to the 35th within one second");
    } else {
        assert!(refused <= 5, "the window moved on: {refused}");
    }
}
