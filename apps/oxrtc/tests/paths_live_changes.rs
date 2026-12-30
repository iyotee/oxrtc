//! A change of the path table through the API reaches the streams (N-PATHS-REGEX
//! PA3 review): on the built binary, against a real go2rtc camera server that
//! FFmpeg publishes into. A pattern added through `POST /api/paths/config` plays
//! over RTSP, a deleted one stops playing, a plain entry is a stream like the
//! file's, and the dry run says what a client will get. Skipped (and passed)
//! when FFmpeg, ffprobe or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

#[path = "paths_live/cameras.rs"]
mod cameras;
mod common;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use cameras::{cameras, describe, streams, wait_for};
use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;
use serde_json::{Value, json};

fn config(dir: &Path, tools: &Tools, camera: u16, ports: &Ports) -> PathBuf {
    let Ports { api, rtsp, webrtc } = ports;
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         \x20 allow_path_changes: true\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{ffmpeg}\"\n\
         streams:\n  fixed: \"rtsp://127.0.0.1:{camera}/camera/1\"\n",
        ffmpeg = tools.ffmpeg.display(),
    );
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, text).unwrap();
    path
}

/// A change of one entry (`name` already percent-encoded): status and body.
async fn change(api: SocketAddr, method: &str, name: &str, body: Value) -> (u16, Value) {
    let target = format!("/api/paths/config?name={name}");
    let bytes = body.to_string().into_bytes();
    let mut request = Request::new(method, &target).auth(API_USER, API_PASS);
    if method != "DELETE" {
        request = request.body("application/json", &bytes);
    }
    let reply = request.send(api).await;
    (reply.status, reply.json())
}

async fn dry_run(api: SocketAddr, name: &str) -> Value {
    let target = format!("/api/paths/resolve?name={name}");
    let reply = Request::new("GET", &target).auth(API_USER, API_PASS).send(api).await;
    assert_eq!(reply.status, 200);
    reply.json()
}

/// The streams the server holds open without a reader.
async fn held(api: SocketAddr) -> Vec<String> {
    let reply = Request::new("GET", "/api/preload").auth(API_USER, API_PASS).send(api).await;
    assert_eq!(reply.status, 200);
    reply.json().as_object().map(|map| map.keys().cloned().collect()).unwrap_or_default()
}

const PATTERN: &str = "~%5Ecam(%5Cd%2B)%24";
const NOT_FOUND: &str = "RTSP/1.0 404 Not Found";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_through_the_api_reaches_the_streams() {
    let Some(tools) = Tools::find() else { return };
    let dir = temp_dir("paths-live");
    let camera = cameras(&tools, None, &dir).await;
    let ports = Ports::free();
    let oxrtc = Oxrtc::start(&config(&dir, &tools, camera.rtsp, &ports));
    wait_healthy(ports.api()).await;
    let api = ports.api();
    let url = |name: &str| format!("rtsp://127.0.0.1:{}/{name}", ports.rtsp);
    let source = |path: &str| format!("rtsp://127.0.0.1:{}/camera/{path}", camera.rtsp);
    assert_eq!(describe(ports.rtsp, "cam1").await, NOT_FOUND);

    // A pattern added through the API plays at once, as in MediaMTX.
    let body = json!({"source": source("$G1"), "sourceOnDemand": true, "maxDynamic": 1});
    let (status, reply) = change(api, "POST", PATTERN, body).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(probe(&tools, &url("cam1")).await, "h264,640,360", "an added pattern plays");
    assert_eq!(streams(api).await, ["cam1", "fixed"]);

    // The dry run counts the entry's own cap, as the hub does.
    let full = dry_run(api, "cam2").await;
    assert_eq!(describe(ports.rtsp, "cam2").await, "RTSP/1.0 503 Service Unavailable");
    assert_eq!(full["accepted"], false, "{full}");
    assert_eq!(full["reason"]["code"], "cap_reached", "{full}");
    assert_eq!(dry_run(api, "cam1").await["accepted"], true, "the one that is there is served");

    // Deleted, its streams go with it.
    let (status, reply) = change(api, "DELETE", PATTERN, Value::Null).await;
    assert_eq!(status, 200, "{reply}");
    wait_for("the deleted pattern's stream ends", async || streams(api).await == ["fixed"]).await;
    assert_eq!(describe(ports.rtsp, "cam1").await, NOT_FOUND);

    // A plain entry is a stream, as one of the file is: added, repointed, removed.
    let (status, reply) = change(api, "POST", "door", json!({"source": source("1")})).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(streams(api).await, ["door", "fixed"]);
    // MediaMTX's default, `sourceOnDemand: no`: pulled without a reader.
    wait_for("the added entry is held", async || held(api).await == ["door"]).await;
    assert_eq!(probe(&tools, &url("door")).await, "h264,640,360");
    let (status, reply) = change(api, "PATCH", "door", json!({"source": source("2")})).await;
    assert_eq!(status, 200, "{reply}");
    let listed = Request::new("GET", "/api/streams?src=door").auth(API_USER, API_PASS).send(api).await;
    assert!(listed.json().to_string().contains("/camera/2"), "the new source is the stream's");
    let (status, reply) = change(api, "DELETE", "door", Value::Null).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(streams(api).await, ["fixed"], "the deleted entry's stream is gone");
    assert!(held(api).await.is_empty(), "and its hold with it");

    // A name `streams:` gives a source cannot be given one again, as at start.
    let (status, reply) = change(api, "POST", "fixed", json!({"source": source("2")})).await;
    assert_eq!(status, 400, "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("both give a source"), "{reply}");
    assert_eq!(streams(api).await, ["fixed"]);

    // No protocol answers a redirect yet, and the dry run says so.
    let body = json!({"source": "redirect", "sourceRedirect": source("1")});
    let (status, reply) = change(api, "POST", "moved", body).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(describe(ports.rtsp, "moved").await, NOT_FOUND);
    let moved = dry_run(api, "moved").await;
    assert_eq!(moved["accepted"], false, "{moved}");
    assert_eq!(moved["reason"]["code"], "redirect_not_served", "{moved}");

    drop(oxrtc);
    drop(camera);
    remove_dir(&dir).await;
}
