//! The client engine against the two reference servers as WHEP answerers, on
//! the loopback address (F29 WP1): MediaMTX 1.21.3 and go2rtc 1.9.15, each
//! fed by a real FFmpeg camera (H.264 and Opus), the offer sent by hand-written
//! HTTP (the `whep` source layer is another stream's). The pulled pictures are
//! decoded by FFmpeg with `-xerror`.
//!
//! The binaries are `OXRTC_MEDIAMTX` and `OXRTC_GO2RTC`; a test skips itself
//! without them, and fails where `OXRTC_NO_SKIP` is set.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::pulled::loopback_config;
use common::refs::{binary, binary_mtx, ffmpeg_camera, go2rtc, mediamtx};
use common::whep_pull::pull_and_decode;
use common::*;
#[tokio::test]
async fn the_engine_pulls_from_mediamtx_over_whep_on_loopback() {
    let Some(binary) = binary("OXRTC_MEDIAMTX", "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe")
    else {
        return;
    };
    if !ffmpeg_path().exists() {
        return skip("no ffmpeg");
    }
    let (_server, rtsp, http) = mediamtx(binary).await;
    let _camera = ffmpeg_camera(rtsp);
    assert_eq!(pull_and_decode(loopback_config(), http, "/cam/whep").await.0, 60);
}

#[tokio::test]
async fn the_engine_pulls_from_go2rtc_over_whep_on_loopback() {
    let Some(binary) = binary("OXRTC_GO2RTC", "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe") else {
        return;
    };
    let Some(mtx) = binary_mtx() else { return };
    if !ffmpeg_path().exists() {
        return skip("no ffmpeg");
    }
    // go2rtc reads the camera from a MediaMTX path: its own RTSP client.
    let (_hub, rtsp, _) = mediamtx(mtx).await;
    let _camera = ffmpeg_camera(rtsp);
    let (_server, api) = go2rtc(binary, &format!("rtsp://127.0.0.1:{rtsp}/cam")).await;
    assert_eq!(pull_and_decode(loopback_config(), api, "/api/webrtc?src=cam").await.0, 60);
}
