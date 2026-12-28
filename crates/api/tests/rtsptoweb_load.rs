//! The RTSPtoWeb shim's registry under load (HASRIG3, N-HASS): a full registry of 200 streams refuses the next one and
//! lists exactly its own, and a thousand add-and-delete cycles leave neither a registered stream nor a stream of
//! the hub behind. The same two checks run on the real binary, with its RSS and handles, by the bench scenario HA02K.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_api::RtspToWebSettings;
use oxrtc_core::{Codec, Drivers, Hub, Limits};
use serde_json::json;

fn api_of(max: usize) -> Api {
    let factory = std::sync::Arc::new(FakeFactory::default());
    factory.add("cam1", Script::video(Codec::H264, 0));
    let mut drivers = Drivers::new();
    drivers.register(factory.clone());
    // The hub's own cap is above the registry's, so that the registry's is the one that answers.
    let hub = Hub::new(drivers, Limits { max_streams: 512, ..limits() });
    let state = oxrtc_api::ApiState::new(hub.clone(), "v", auth()).with_rtsp_to_web(RtspToWebSettings {
        enabled: true,
        max_streams: max,
        idle: Duration::from_secs(120),
    });
    Api { router: oxrtc_api::router(state), hub, factory }
}

async fn add(api: &Api, id: &str) -> Reply {
    let body =
        serde_json::to_vec(&json!({"name": id, "channels": {"0": {"name": "ch1", "url": "fake:cam1"}}})).unwrap();
    api.send(Method::POST, &format!("/stream/{id}/add"), body, Some(&basic(USER, PASS))).await
}

async fn listed(api: &Api) -> usize {
    let reply = api.call(Method::GET, "/streams").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    reply.json()["payload"].as_object().unwrap().len()
}

#[tokio::test]
async fn two_hundred_streams_fill_the_registry_and_the_next_is_refused() {
    let api = api_of(200);
    for i in 0..200 {
        let reply = add(&api, &format!("cap_{i:04}")).await;
        assert_eq!(reply.status, StatusCode::OK, "stream {i}: {}", reply.text());
    }
    let over = add(&api, "cap_over").await;
    assert_eq!(over.status, StatusCode::TOO_MANY_REQUESTS, "{}", over.text());
    assert!(over.text().contains("rtsp_to_web_max"), "{}", over.text());
    assert!(api.hub.get("cap_over").is_none());
    assert_eq!(listed(&api).await, 200);
    assert_eq!(api.hub.len(), 200);
    // Every deletion makes room for exactly one more.
    for i in 0..200 {
        let reply = api.call(Method::GET, &format!("/stream/cap_{i:04}/delete")).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    }
    assert_eq!(listed(&api).await, 0);
    assert!(api.hub.is_empty());
    assert_eq!(add(&api, "cap_over").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_thousand_add_and_delete_cycles_leave_nothing_behind() {
    let api = api_of(16);
    for i in 0..1000 {
        let reply = add(&api, "cycle").await;
        assert_eq!(reply.status, StatusCode::OK, "cycle {i}: {}", reply.text());
        let reply = api.call(Method::GET, "/stream/cycle/delete").await;
        assert_eq!(reply.status, StatusCode::OK, "cycle {i}: {}", reply.text());
    }
    assert_eq!(listed(&api).await, 0);
    assert!(api.hub.is_empty(), "{} streams left in the hub", api.hub.len());
    // The registry still has all its room.
    for i in 0..16 {
        assert_eq!(add(&api, &format!("again_{i}")).await.status, StatusCode::OK);
    }
}
