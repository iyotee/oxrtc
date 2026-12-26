//! go2rtc's WebSocket signalling as a source on the real path (F29 WS2): a
//! real hub, the real engine and `PullFactory` pulling `webrtc:ws://` from
//! go2rtc 1.9.15 fed by a real FFmpeg camera (H.264 and Opus). The pictures
//! that arrive are decoded by FFmpeg with `-xerror`; a stream the server does
//! not have, a wrong password and an address nothing answers at are each
//! refused in their own class, and a session that ends leaves nothing in
//! go2rtc's own list.
//!
//! The binaries are `OXRTC_MEDIAMTX` (the camera's RTSP hub) and
//! `OXRTC_GO2RTC`; a test skips itself without them, and fails where
//! `OXRTC_NO_SKIP` is set.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::pull_sources::{eventually, failure, http_get, hub, mtx, pictures};
use common::refs::{binary, decode, ffmpeg_camera, go2rtc, go2rtc_with, mediamtx};

const GO2RTC: &str = "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe";

#[tokio::test]
async fn oxrtc_pulls_from_go2rtc_over_its_websocket_and_leaves_nothing_in_its_list() {
    let (Some(go2rtc_binary), Some(mtx_binary)) = (binary("OXRTC_GO2RTC", GO2RTC), mtx()) else { return };
    let (_hub_server, rtsp, _) = mediamtx(mtx_binary).await;
    let _camera = ffmpeg_camera(rtsp);
    let (_server, api) = go2rtc(go2rtc_binary, &format!("rtsp://127.0.0.1:{rtsp}/cam")).await;
    let hub = hub();
    let stream = hub.upsert("cam", &[&format!("webrtc:ws://127.0.0.1:{api}/api/ws?src=cam")]).unwrap();
    let (subscription, annex_b) = pictures(&stream).await;
    assert_eq!(decode(&annex_b).await, 60);
    let listed = http_get(api, "/api/streams?src=cam").await;
    assert!(
        listed.replace(' ', "").contains("\"protocol\":\"ws+udp\""),
        "go2rtc lists the consumer with its own word, ws+udp: {listed}"
    );
    let detail = stream.snapshot().sources[0].detail.clone().expect("the source lists its detail");
    assert_eq!(detail.protocol.as_deref(), Some("ws+udp"), "go2rtc's own word for it");
    drop(subscription);
    eventually("go2rtc dropped the consumer", async || {
        !http_get(api, "/api/streams?src=cam").await.replace(' ', "").contains("\"protocol\":\"ws+udp\"")
    })
    .await;
}

#[tokio::test]
async fn go2rtcs_password_goes_through_the_address_and_a_wrong_one_is_an_authentication_refusal() {
    let (Some(go2rtc_binary), Some(mtx_binary)) = (binary("OXRTC_GO2RTC", GO2RTC), mtx()) else { return };
    let (_hub_server, rtsp, _) = mediamtx(mtx_binary).await;
    let _camera = ffmpeg_camera(rtsp);
    let (_server, api) = go2rtc_with(
        go2rtc_binary,
        &format!("rtsp://127.0.0.1:{rtsp}/cam"),
        ", local_auth: true, username: \"viewer\", password: \"p@ss:w0rd\"",
    )
    .await;
    let hub = hub();
    let refused = failure(&hub, &format!("webrtc:ws://127.0.0.1:{api}/api/ws?src=cam")).await;
    assert!(refused.contains("authentication"), "{refused}");
    let wrong = failure(&hub, &format!("webrtc:ws://viewer:nope@127.0.0.1:{api}/api/ws?src=cam")).await;
    assert!(wrong.contains("authentication") && !wrong.contains("nope"), "{wrong}");
    let stream =
        hub.upsert("cam", &[&format!("webrtc:ws://viewer:p%40ss%3Aw0rd@127.0.0.1:{api}/api/ws?src=cam")]).unwrap();
    let (subscription, annex_b) = pictures(&stream).await;
    assert_eq!(decode(&annex_b).await, 60);
    drop(subscription);
}

#[tokio::test]
async fn a_stream_go2rtc_does_not_have_is_declined_in_its_own_words() {
    let (Some(go2rtc_binary), Some(mtx_binary)) = (binary("OXRTC_GO2RTC", GO2RTC), mtx()) else { return };
    let (_hub_server, rtsp, _) = mediamtx(mtx_binary).await;
    let (_server, api) = go2rtc(go2rtc_binary, &format!("rtsp://127.0.0.1:{rtsp}/cam")).await;
    let hub = hub();
    let declined = failure(&hub, &format!("webrtc:ws://127.0.0.1:{api}/api/ws?src=nope")).await;
    assert!(declined.contains("declined") && declined.contains("stream not found"), "{declined}");
}

#[tokio::test]
async fn an_address_nothing_answers_at_is_unreachable() {
    let hub = hub();
    let port = common::refs::free_port();
    let error = failure(&hub, &format!("webrtc:ws://127.0.0.1:{port}/api/ws?src=cam")).await;
    assert!(error.starts_with("unreachable"), "{error}");
}
