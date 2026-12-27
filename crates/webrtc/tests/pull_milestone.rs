//! Milestone XProtect on the real path (F29 WH3): a real hub, the real engine and `PullFactory`
//! answering the offer of a str0m camera behind a gateway written from Milestone's own sample
//! (`mipsdk-samples-protocol/WebRTC_JavaScript`) and go2rtc's `milestoneClient`: a login, a session
//! whose offer the gateway makes, the answer, the candidate endpoints and a `DELETE`. The camera
//! sends a real FFmpeg clip; the pictures are decoded by FFmpeg with `-xerror`.
//!
//! No XProtect is on this PC. go2rtc 1.9.15's OWN client dials the same gateway as the oracle.
//!
//! The go2rtc binary is `OXRTC_GO2RTC`; a test skips itself without it, and fails where
//! `OXRTC_NO_SKIP` is set.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use common::pull_sources::{eventually, failure, hub, pictures};
use common::refs::{binary, decode, go2rtc};
use common::vendor_fakes::{Xprotect, xprotect};
use common::whipkit::camera_units;
use ffmpeg_free_wait::wait_for_camera;

mod ffmpeg_free_wait {
    use super::*;

    /// Sends the clip once the gateway has been given its answer.
    pub fn wait_for_camera(gateway: &Xprotect) {
        let slot = gateway.camera.clone();
        tokio::spawn(async move {
            for _ in 0..400 {
                let peer = slot.lock().unwrap().clone();
                if let Some(peer) = peer {
                    peer.send(camera_units(12).await).await;
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
    }
}

fn go2rtc_binary() -> Option<std::path::PathBuf> {
    binary("OXRTC_GO2RTC", "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe")
}

fn source(gateway: &Xprotect, fragments: &str) -> String {
    format!(
        "webrtc:http://127.0.0.1:{}/api#format=milestone#username=op#password=pw%20d#cameraId=cam-7{fragments}",
        gateway.server.addr.port()
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oxrtc_answers_the_gateways_offer_and_ends_the_session() {
    let gateway = xprotect("op", "pw d", 3600).await;
    wait_for_camera(&gateway);
    let hub = hub();
    let stream =
        hub.upsert("xp", &[&source(&gateway, "#playbackTime=2024-02-29T10:15:00.000Z#skipGaps#speed=2")]).unwrap();
    let (subscription, annex_b) = pictures(&stream).await;
    assert_eq!(decode(&annex_b).await, 60);
    let create = &gateway.server.of("POST").into_iter().find(|s| s.path.ends_with("/Session")).unwrap();
    let body: serde_json::Value = serde_json::from_str(&create.body).unwrap();
    assert_eq!(body["cameraId"], "cam-7");
    assert_eq!(
        body["playbackTimeNode"],
        serde_json::json!({ "playbackTime": "2024-02-29T10:15:00.000Z", "skipGaps": true, "speed": 2.0 })
    );
    drop(subscription);
    eventually("the DELETE of the session reached the gateway", async || !gateway.server.of("DELETE").is_empty()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_password_is_an_authentication_failure_and_opens_no_session() {
    let gateway = xprotect("op", "right", 3600).await;
    let hub = hub();
    let error = failure(&hub, &source(&gateway, "")).await;
    assert!(error.contains("authentication"), "{error}");
    assert!(gateway.server.of("POST").iter().all(|s| s.path.ends_with("/token")), "no session was asked for");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go2rtcs_own_milestone_client_runs_the_whole_dialect_against_the_same_gateway() {
    let Some(go2rtc_binary) = go2rtc_binary() else { return };
    let gateway = xprotect("op", "pw d", 3600).await;
    wait_for_camera(&gateway);
    let client = format!(
        "webrtc:http://127.0.0.1:{}/api#format=milestone#username=op#password=pw d#cameraId=cam-7",
        gateway.server.addr.port()
    );
    let (_client, api) = go2rtc(go2rtc_binary, &client).await;
    // Asking for the stream makes go2rtc dial it; what the fake sees of go2rtc's own client is the oracle of the dialect.
    let mut ask = tokio::net::TcpStream::connect(("127.0.0.1", api)).await.unwrap();
    tokio::io::AsyncWriteExt::write_all(
        &mut ask,
        format!("GET /api/stream.mp4?src=cam HTTP/1.0\r\nHost: 127.0.0.1:{api}\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    eventually("go2rtc's client gave the gateway its answer", async || {
        gateway.server.of("PATCH").iter().any(|p| p.body.contains("answerSDP"))
    })
    .await;
    let seen: Vec<String> = gateway.server.requests().iter().map(|r| format!("{} {}", r.method, r.path)).collect();
    assert_eq!(
        seen[..3],
        ["POST /api/IDP/connect/token", "POST /api/REST/v1/WebRTC/Session", "PATCH /api/REST/v1/WebRTC/Session/sess-1"]
    );
    let create = gateway.server.of("POST")[1].clone();
    assert_eq!(create.headers.get("authorization").map(String::as_str), Some("Bearer tok-1"));
    let body: serde_json::Value = serde_json::from_str(&create.body).unwrap();
    assert_eq!(body["cameraId"], "cam-7", "the field go2rtc writes is the one this gateway reads");
}
