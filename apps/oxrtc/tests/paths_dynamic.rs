//! A `paths:` pattern on the built binary (N-PATHS-REGEX PC3), against a real
//! camera server that FFmpeg publishes into (go2rtc 1.9.15, and MediaMTX when
//! `OXRTC_MEDIAMTX` names it): no stream before a client asks; FFmpeg reads
//! `cam1` and `cam2` over RTSP and `/api/frame.jpeg` answers; a name no entry
//! covers is `404` and creates nothing; one past `api.max_dynamic_streams` is
//! `503`; once the readers leave the streams are gone. Skipped (and passed)
//! when FFmpeg, ffprobe or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

#[path = "paths_live/cameras.rs"]
mod cameras;
mod common;

use std::path::{Path, PathBuf};

use cameras::{cameras, describe, spawn, streams, wait_for};
use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;
use tokio::process::Child;

fn config(dir: &Path, tools: &Tools, camera: u16, ports: &Ports) -> PathBuf {
    let Ports { api, rtsp, webrtc } = ports;
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         \x20 max_dynamic_streams: 2\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{ffmpeg}\"\n\
         paths:\n  \"~^cam(\\\\d+)$\":\n    source: \"rtsp://127.0.0.1:{camera}/camera/$G1\"\n\
         \x20   sourceOnDemand: yes\n    sourceOnDemandCloseAfter: 2s\n",
        ffmpeg = tools.ffmpeg.display(),
    );
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, text).unwrap();
    path
}

/// An FFmpeg reader that goes on until killed.
fn reader(tools: &Tools, url: &str, dir: &Path) -> Child {
    spawn(
        &tools.ffmpeg,
        &["-hide_banner", "-loglevel", "error", "-rtsp_transport", "tcp", "-i", url, "-f", "null", "-"],
        dir,
    )
}

async fn a_pattern_serves_its_cameras(mediamtx: Option<PathBuf>) {
    let Some(tools) = Tools::find() else { return };
    let dir = temp_dir("paths-dynamic");
    let camera = cameras(&tools, mediamtx.as_deref(), &dir).await;
    let ports = Ports::free();
    let oxrtc = Oxrtc::start(&config(&dir, &tools, camera.rtsp, &ports));
    wait_healthy(ports.api()).await;
    assert!(streams(ports.api()).await.is_empty(), "a pattern makes no stream until a name asks");

    let url = |name: &str| format!("rtsp://127.0.0.1:{}/{name}", ports.rtsp);
    let mut one = reader(&tools, &url("cam1"), &dir);
    wait_for("cam1 is made for its reader", async || streams(ports.api()).await.contains(&"cam1".to_owned())).await;
    assert_eq!(probe(&tools, &url("cam1")).await, "h264,640,360");

    let jpeg = Request::new("GET", "/api/frame.jpeg?src=cam2").auth(API_USER, API_PASS).send(ports.api()).await;
    assert_eq!(jpeg.status, 200, "an HTTP route makes it too");
    assert_eq!(streams(ports.api()).await, ["cam1", "cam2"]);

    assert_eq!(describe(ports.rtsp, "garage").await, "RTSP/1.0 404 Not Found");
    assert_eq!(describe(ports.rtsp, "cam3").await, "RTSP/1.0 503 Service Unavailable", "past the cap");
    assert_eq!(streams(ports.api()).await, ["cam1", "cam2"], "neither made a stream");

    one.kill().await.unwrap();
    wait_for("unused streams are removed", async || streams(ports.api()).await.is_empty()).await;
    assert_eq!(probe(&tools, &url("cam2")).await, "h264,640,360", "and made again for the next reader");

    drop(oxrtc);
    drop(camera);
    remove_dir(&dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pattern_serves_the_cameras_of_a_go2rtc() {
    a_pattern_serves_its_cameras(None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pattern_serves_the_cameras_of_a_mediamtx() {
    match std::env::var_os("OXRTC_MEDIAMTX").map(PathBuf::from).filter(|p| p.is_file()) {
        Some(mediamtx) => a_pattern_serves_its_cameras(Some(mediamtx)).await,
        None => skip("OXRTC_MEDIAMTX does not name MediaMTX's binary"),
    }
}
