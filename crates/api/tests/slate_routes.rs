//! The maintenance slate's routes and the slate in the listings (F24P3, D215):
//! `POST`/`DELETE /api/slate`, `sources[].slate`, `available`/`online`, the
//! graph's mark. The generator is a stand-in of numbered pictures: what is
//! proven here is the API's side; the real generator, FFmpeg and a browser are
//! `apps/oxrtc/tests/always_api.rs` and the page proof.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::http::{Method, StatusCode};
use bytes::Bytes;
use common::*;
use oxrtc_core::{
    Codec, ConsumerTag, Event, GapCause, GapError, GapFrame, GapMaker, GapRequest, GapRun, MediaKind, TrackInfo, Want,
};
use serde_json::Value;

/// Marks a slate's pictures: a camera's end with another byte.
const MARK: u8 = 0xAA;

struct Maker;

impl GapMaker for Maker {
    fn supports(&self, codec: Codec) -> bool {
        codec.kind() == MediaKind::Video
    }

    fn open(&self, request: &GapRequest) -> Result<Box<dyn GapRun>, GapError> {
        Ok(Box::new(Pictures { tracks: request.shape.clone(), next: 0 }))
    }
}

struct Pictures {
    tracks: Vec<TrackInfo>,
    next: u64,
}

impl GapRun for Pictures {
    fn tracks(&self) -> Vec<TrackInfo> {
        self.tracks.clone()
    }

    fn poll(&mut self, elapsed: Duration, out: &mut Vec<GapFrame>) {
        while Duration::from_millis(50) * u32::try_from(self.next).unwrap() <= elapsed {
            let key = self.next.is_multiple_of(10);
            out.push(GapFrame {
                track: 0,
                pts: i64::try_from(self.next).unwrap() * 4_500,
                keyframe: key,
                data: Bytes::from(vec![0, 0, 0, 2, if key { 0x65 } else { 0x41 }, MARK]),
            });
            self.next += 1;
        }
    }

    fn next_due(&self) -> Duration {
        Duration::from_millis(50) * u32::try_from(self.next).unwrap()
    }

    fn update(&mut self, _cause: GapCause, _now: SystemTime) {}
}

fn api_with_maker() -> Api {
    let api = Api::new();
    assert!(api.hub.set_gap_maker(Arc::new(Maker)));
    api.factory.add("cam", Script::video(Codec::H264, 100_000));
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
    api
}

async fn stream(api: &Api) -> Value {
    api.call(Method::GET, "/api/streams?src=cam").await.json()
}

async fn sees_slate(viewer: &mut oxrtc_core::Subscription, wanted: bool) -> bool {
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    while let Ok(Ok(event)) = tokio::time::timeout_at(end, viewer.recv()).await {
        if let Event::Frame { frame, .. } = event
            && (frame.data.last() == Some(&MARK)) == wanted
            && frame.keyframe
        {
            return true;
        }
    }
    false
}

#[tokio::test]
async fn a_maintenance_slate_is_set_listed_and_lifted_and_the_viewer_is_never_dropped() {
    let api = api_with_maker();
    let mut viewer = api.hub.get("cam").unwrap().subscribe(&Want::all(), ConsumerTag::new("mse")).await.unwrap();
    assert!(sees_slate(&mut viewer, false).await, "the camera first");
    // The state follows the first frame by a moment.
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    while stream(&api).await["online"] != true && tokio::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let before = stream(&api).await;
    assert_eq!((before["available"].clone(), before["online"].clone()), (true.into(), true.into()), "{before}");
    assert!(before["sources"][0].get("slate").is_none(), "{before}");

    let reply = api.call(Method::POST, "/api/slate?src=cam&text=BACK%20AT%205&for=600").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let said = reply.json();
    assert_eq!((said["src"].as_str(), said["text"].as_str()), (Some("cam"), Some("BACK AT 5")));
    assert!(said["until"].as_str().unwrap().ends_with('Z'), "{said}");
    assert!(sees_slate(&mut viewer, true).await, "the slate reaches the viewer that was reading");

    let shown = stream(&api).await;
    let slate = &shown["sources"][0]["slate"];
    assert_eq!(slate["active"], true, "{shown}");
    assert_eq!(slate["cause"], "forced");
    assert_eq!(slate["shape"], serde_json::json!(["h264"]));
    assert!(slate["since"].as_str().unwrap().ends_with('Z') && slate["frames"].as_u64().unwrap() > 0);
    assert_eq!(slate["forced"]["text"], "BACK AT 5");
    // The source under it is healthy: online, and a slate is no producer a client may rely on.
    assert_eq!((shown["available"].clone(), shown["online"].clone()), (true.into(), true.into()));
    assert!(shown["producers"][0]["url"].is_string() && shown["producers"][0].get("medias").is_none(), "{shown}");
    assert!(shown["sources"][0]["frames"].as_u64().unwrap() > 0, "the source's own counters go on");
    let dot = api.call(Method::GET, "/api/streams.dot?src=cam").await.text();
    assert!(dot.contains("(slate)") && dot.contains("slate=forced"), "{dot}");

    // Asked again with the same text: still one slate.
    assert_eq!(api.call(Method::POST, "/api/slate?src=cam&text=BACK%20AT%205").await.status, StatusCode::OK);

    assert_eq!(api.call(Method::DELETE, "/api/slate?src=cam").await.status, StatusCode::OK);
    assert!(sees_slate(&mut viewer, false).await, "the camera again, same viewer, from a keyframe");
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    while stream(&api).await["sources"][0].get("slate").is_some() && tokio::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(stream(&api).await["sources"][0].get("slate").is_none());
    // Lifting what is not set is no error.
    assert_eq!(api.call(Method::DELETE, "/api/slate?src=cam").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_slate_set_while_nobody_reads_is_listed_as_set_and_runs_with_the_first_reader() {
    let api = api_with_maker();
    assert_eq!(api.call(Method::POST, "/api/slate?src=cam").await.status, StatusCode::OK);
    let shown = stream(&api).await;
    assert_eq!(shown["sources"][0]["slate"]["active"], false, "{shown}");
    assert_eq!(shown["sources"][0]["slate"]["cause"], "forced");
    assert!(shown["sources"][0]["slate"]["forced"].get("until").is_none());
    let mut viewer = api.hub.get("cam").unwrap().subscribe(&Want::all(), ConsumerTag::new("mse")).await.unwrap();
    assert!(sees_slate(&mut viewer, true).await);
    assert_eq!(stream(&api).await["sources"][0]["slate"]["active"], true);
}

#[tokio::test]
async fn the_routes_say_why_they_refuse() {
    let api = api_with_maker();
    let post = |uri: &'static str| api.call(Method::POST, uri);
    assert_eq!(post("/api/slate").await.status, StatusCode::BAD_REQUEST);
    assert_eq!(post("/api/slate?src=nope").await.status, StatusCode::NOT_FOUND);
    for (uri, why) in [
        ("/api/slate?src=cam&for=0", "for:"),
        ("/api/slate?src=cam&for=86401", "for:"),
        ("/api/slate?src=cam&for=abc", "for:"),
        ("/api/slate?src=cam&for=-5", "for:"),
        ("/api/slate?src=cam&for=1.5", "for:"),
    ] {
        let reply = post(uri).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{uri}");
        assert!(reply.text().contains(why) && reply.text().contains("86400"), "{}", reply.text());
    }
    let long = format!("/api/slate?src=cam&text={}", "x".repeat(257));
    let reply = api.call(Method::POST, &long).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert!(reply.text().contains("256"), "{}", reply.text());
    let reply = post("/api/slate?src=cam&text=a%07b").await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert!(reply.text().contains("control"), "{}", reply.text());
    // The bound itself, and a line break, are allowed.
    let edge = format!("/api/slate?src=cam&text={}", "y".repeat(256));
    assert_eq!(api.call(Method::POST, &edge).await.status, StatusCode::OK);
    assert_eq!(post("/api/slate?src=cam&text=two%0Alines&for=86400").await.status, StatusCode::OK);
    assert_eq!(api.call(Method::DELETE, "/api/slate?src=nope").await.status, StatusCode::NOT_FOUND);
    assert_eq!(api.call(Method::DELETE, "/api/slate").await.status, StatusCode::BAD_REQUEST);
    // Reading is no part of it.
    assert_eq!(api.call(Method::GET, "/api/slate?src=cam").await.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn the_routes_need_the_credential_the_permission_and_a_maker() {
    let api = api_with_maker();
    for method in [Method::POST, Method::DELETE] {
        let reply = api.send(method.clone(), "/api/slate?src=cam", Vec::new(), None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method}");
    }
    assert!(api.hub.forced_gap("cam").is_none());

    let (config, _) = oxrtc_api::config::parse("api:\n  token: t\n  allow_stream_changes: false\n").unwrap();
    let api = Api::build(|s| s.with_permissions(config.api.permissions));
    assert!(api.hub.set_gap_maker(Arc::new(Maker)));
    api.factory.add("cam", Script::video(Codec::H264, 100));
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
    for method in [Method::POST, Method::DELETE] {
        let reply = api.call(method.clone(), "/api/slate?src=cam").await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method}");
        assert!(reply.text().contains("api.allow_stream_changes"), "{}", reply.text());
    }
    assert!(api.hub.forced_gap("cam").is_none());

    let bare = Api::new();
    bare.factory.add("cam", Script::video(Codec::H264, 100));
    bare.hub.upsert("cam", &["fake:cam"]).unwrap();
    assert_eq!(bare.call(Method::POST, "/api/slate?src=cam").await.status, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn a_slate_for_a_camera_that_is_away_makes_the_stream_available_and_not_online() {
    let api = Api::new();
    assert!(api.hub.set_gap_maker(Arc::new(Maker)));
    // A source that cannot start.
    api.factory.add("cam", Script { fails_with: Some("unreachable".into()), ..Script::video(Codec::H264, 0) });
    let stream_of_cam = api.hub.upsert("cam", &["fake:cam"]).unwrap();
    api.hub
        .set_gap(
            "cam",
            Some(oxrtc_core::GapConfig {
                connect: Duration::from_millis(100),
                after: Duration::from_millis(100),
                min_slate: Duration::ZERO,
                ..oxrtc_core::GapConfig::default()
            }),
        )
        .unwrap();
    let mut viewer = stream_of_cam.subscribe(&Want::all(), ConsumerTag::new("mse")).await.unwrap();
    assert!(sees_slate(&mut viewer, true).await);
    let shown = stream(&api).await;
    assert_eq!((shown["available"].clone(), shown["online"].clone()), (true.into(), false.into()), "{shown}");
    let slate = &shown["sources"][0]["slate"];
    assert_eq!(slate["active"], true);
    assert!(matches!(slate["cause"].as_str(), Some("connecting" | "away")), "{slate}");
    assert!(slate.get("forced").is_none());
    // A client that asks which producers deliver finds none, and every producer keeps its `url`.
    let all = api.call(Method::GET, "/api/streams").await.json();
    for (_, stream) in all.as_object().unwrap() {
        for producer in stream["producers"].as_array().unwrap() {
            assert!(producer["url"].is_string() && producer.get("medias").is_none(), "{producer}");
        }
    }
}
