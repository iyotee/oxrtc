//! The profiler on the real path (F21D1, D108): a capture of `oxrtc-diag`
//! over the real core and the real router. A scripted camera publishes
//! frames through the hub into a reader's queue while requests are served,
//! and the capture names the core's hot paths (publish, fan-out, queue,
//! timeline, subscription) and the API's route templates, nested as the code
//! nests them, with no span left out of a path and none invented.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use axum::http::Method;
use common::*;
use oxrtc_core::{Codec, ConsumerTag, Want};
use tracing_subscriber::layer::SubscriberExt;

fn paths(table: &oxrtc_diag::SpanTable) -> Vec<String> {
    table.rows().iter().map(|row| row.path.join(";")).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_capture_names_the_core_s_hot_paths_and_the_api_s_routes() {
    // This test binary has one test: the global subscriber is its own.
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(oxrtc_diag::layer())).unwrap();
    let api = Api::new();
    api.factory.add("cam", Script::video(Codec::H264, 100_000));
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut reader = api.hub.get("cam").unwrap().subscribe(&Want::all(), ConsumerTag::new("prof")).await.unwrap();
    // Frames flow before the capture starts: the call sites were reached
    // while it was off, the case a cached "disabled" answer would lose.
    assert!(eventually(Duration::from_secs(5), || api.hub.get("cam").unwrap().snapshot().sources[0].frames > 10).await);

    let capture = oxrtc_diag::start().unwrap();
    assert!(oxrtc_diag::start().is_err(), "a second capture is refused while one runs");
    for _ in 0..3 {
        let reply = api.send(Method::GET, "/api/streams", Vec::new(), Some(&basic(USER, PASS))).await;
        assert_eq!(reply.status, 200);
    }
    let reply = api.send(Method::GET, "/api/nothing", Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(reply.status, 404);
    let until = tokio::time::Instant::now() + Duration::from_millis(600);
    while tokio::time::Instant::now() < until {
        let _ = tokio::time::timeout(Duration::from_millis(50), reader.recv()).await;
    }
    let (table, elapsed) = capture.stop();
    assert!(elapsed >= Duration::from_millis(600));

    let seen = paths(&table);
    for expected in [
        "api_request:/api/streams",
        "api_request:<unmatched>",
        "hub_publish",
        "hub_publish;timeline_map",
        "hub_publish;hub_fan_out",
        "hub_publish;hub_fan_out;queue_push",
        "subscription_deliver",
    ] {
        assert!(seen.iter().any(|p| p == expected), "{expected} is not in the capture: {seen:#?}");
    }
    let requests = table.rows().iter().find(|r| r.path == ["api_request:/api/streams"]).map(|r| r.count);
    assert_eq!(requests, Some(3), "one span per request, by the route's template");
    let published = table.rows().iter().find(|r| r.path == ["hub_publish"]).map_or(0, |r| r.count);
    assert!(published >= 15, "{published} pictures in 600 ms at one every 20 ms");

    // The profile is written, and a second capture starts clean: the
    // requests of the first are not in it (the camera goes on publishing, so
    // its own spans may be).
    let profile = oxrtc_diag::pprof::encode(&table, 0, 0);
    assert!(!profile.is_empty());
    let (next, _) = oxrtc_diag::start().unwrap().stop();
    assert!(!paths(&next).iter().any(|p| p.starts_with("api_request")), "{:?}", paths(&next));
    assert!(!oxrtc_diag::is_capturing());
}
