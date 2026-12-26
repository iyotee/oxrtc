//! A chain of two oxrtc over go2rtc's WebSocket signalling (F29 WS2): the
//! downstream pulls `webrtc:ws://` from the upstream's own `/api/ws`, the
//! upstream is fed by a real camera (go2rtc and FFmpeg), and FFmpeg reads the
//! downstream's RTSP. The pictures advance, the downstream lists its source
//! with go2rtc's `ws+udp` word, the upstream lists the pull as a
//! consumer, a wrong password is an authentication refusal, and a stream
//! the upstream does not have is a refusal in go2rtc's own words.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::time::Duration;

use common::reader::Reader;
use common::{CAMERA_PASS, CAMERA_USER, FakeCamera, Request, Tools, free_tcp_port};
use oxrtc::App;
use oxrtc_api::config::parse;
use oxrtc_core::{ConsumerTag, SourceState, Want};

/// An oxrtc whose API asks for `a`/`b` and whose RTSP is on the port returned.
async fn start(streams: &str) -> (App, u16) {
    let rtsp = free_tcp_port();
    let text = format!(
        "api:\n  listen: 127.0.0.1:0\n  username: a\n  password: b\nrtsp:\n  listen: 127.0.0.1:{rtsp}\n\
         webrtc:\n  listen: 127.0.0.1:0\nstreams:\n{streams}"
    );
    let (config, warnings) = parse(&text).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    (App::start(&config, None).await.unwrap(), rtsp)
}

async fn upstream(tools: &Tools) -> (FakeCamera, App, std::net::SocketAddr) {
    let camera = FakeCamera::start(tools).await;
    let (app, _) =
        start(&format!("  cam: rtsp://{CAMERA_USER}:{CAMERA_PASS}@127.0.0.1:{}/h264\n", camera.rtsp_port)).await;
    let api = app.addresses().api;
    (camera, app, api)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oxrtc_pulls_from_oxrtc_over_its_websocket_and_both_ends_list_it() {
    let Some(tools) = Tools::find() else { return };
    let (_camera, up, api) = upstream(&tools).await;
    let (down, rtsp) = start(&format!("  far: webrtc:ws://a:b@127.0.0.1:{}/api/ws?src=cam\n", api.port())).await;
    let reader = Reader::start(&tools, &format!("rtsp://127.0.0.1:{rtsp}/far"));
    reader.advances_within("the pictures of the chain", Duration::from_secs(45)).await;
    let listed = Request::new("GET", "/api/streams?src=far").auth("a", "b").send(down.addresses().api).await.text();
    assert!(listed.contains("ws+udp"), "the downstream lists go2rtc's word for the source: {listed}");
    assert!(!listed.contains("a:b@") && !listed.contains(":b@"), "no password in the listing: {listed}");
    let upstream_listing = Request::new("GET", "/api/streams?src=cam").auth("a", "b").send(api).await.text();
    assert!(
        upstream_listing.contains("\"consumers\":[{"),
        "the upstream lists the pull as a consumer: {upstream_listing}"
    );
    drop(reader);
    assert!(down.shutdown().await);
    assert!(up.shutdown().await);
}

async fn failure_of(down: &App, name: &str) -> String {
    let stream = down.hub().get(name).unwrap();
    let held = stream.clone();
    let _watch = tokio::spawn(async move { held.subscribe(&Want::all(), ConsumerTag::new("test")).await });
    for _ in 0..4000 {
        let source = stream.snapshot().sources[0].clone();
        match source.state {
            SourceState::Failed { error } | SourceState::Retrying { error, .. } => return error,
            _ => {}
        }
        if let Some(error) = source.last_error {
            return error;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the source did not fail: {:?}", stream.snapshot().sources[0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wrong_password_and_a_stream_the_upstream_lacks_are_refused_in_their_own_class() {
    let Some(tools) = Tools::find() else { return };
    let (_camera, up, api) = upstream(&tools).await;
    let (down, _) = start(&format!(
        "  nopass: webrtc:ws://127.0.0.1:{p}/api/ws?src=cam\n  wrong: webrtc:ws://a:nope@127.0.0.1:{p}/api/ws?src=cam\n  \
         missing: webrtc:ws://a:b@127.0.0.1:{p}/api/ws?src=nothing\n",
        p = api.port()
    ))
    .await;
    for name in ["nopass", "wrong"] {
        let error = failure_of(&down, name).await;
        assert!(error.contains("authentication") && !error.contains("nope"), "{name}: {error}");
    }
    let missing = failure_of(&down, "missing").await;
    assert!(missing.contains("declined") && missing.contains("not found"), "{missing}");
    assert!(down.shutdown().await);
    assert!(up.shutdown().await);
}
