//! An H.265 camera to a WebRTC viewer that offers no H.265, the real path
//! (H265T, D57): go2rtc and FFmpeg as the camera (H.265, 1280x720), oxrtc in
//! process, a str0m client offering H.264 alone (Edge 158 offers no H.265;
//! the camera has no sound, so the offer asks none).
//! The viewer gets the picture in H.264, from one FFmpeg that oxrtc starts
//! for the stream and shares between two such viewers, stopped once they
//! have gone; with `ffmpeg.h265_to_h264: false` the same offer gets no
//! picture and no FFmpeg starts, as before. Skipped (and passed) when FFmpeg
//! or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use str0m::format::Codec;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";

/// The FFmpeg processes oxrtc (in this process) runs.
fn transcodes() -> usize {
    still_running(&ffmpeg_children(std::process::id())).len()
}

async fn settle(check: impl Fn() -> bool, within: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    check()
}

fn config(tools: &Tools, camera: &FakeCamera, transcode: bool) -> String {
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n  h265_to_h264: {transcode}\n\
         streams:\n  hevc: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("h265"),
    )
}

/// Ends the viewer's session (`DELETE` of its resource), as a browser's page does.
async fn hang_up(api: std::net::SocketAddr, played: &whep::Played) {
    if let Some(location) = &played.location {
        let reply = Request::new("DELETE", location).auth(USER, PASS).send(api).await;
        assert!(matches!(reply.status, 200 | 204), "DELETE {location}: {}", reply.status);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_viewer_without_h265_gets_the_camera_in_h264_from_one_shared_transcode() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;

    let app = App::start(&parse(&config(&tools, &camera, true)).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    assert_eq!(transcodes(), 0, "nothing runs before a viewer");

    // The most FFmpeg processes seen while the two viewers play.
    let most = Arc::new(AtomicUsize::new(0));
    let watch = {
        let most = most.clone();
        tokio::spawn(async move {
            loop {
                most.fetch_max(transcodes(), Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    };
    let within = Duration::from_secs(40);
    let (first, second) = tokio::join!(
        whep::play(api, (USER, PASS), "hevc", false, 100, within),
        whep::play(api, (USER, PASS), "hevc", false, 100, within),
    );
    watch.abort();
    for played in [&first, &second] {
        assert_eq!(played.status, 201, "{played:?}");
        assert!(played.connected && played.video_frames >= 100, "the picture plays: {played:?}");
        assert_eq!(played.codecs, vec![Codec::H264], "{played:?}");
        assert_eq!(played.first_keyframe_at, Some(0), "it starts at a keyframe: {played:?}");
    }
    assert_eq!(most.load(Ordering::Relaxed), 1, "one transcode for both viewers");
    let listing = Request::new("GET", "/api/streams?src=hevc").auth(USER, PASS).send(api).await.json();
    let sources = listing["sources"].as_array().unwrap();
    let derived: Vec<&str> =
        sources.iter().filter(|s| s["derived"] == true).map(|s| s["url"].as_str().unwrap()).collect();
    assert_eq!(derived, vec!["ffmpeg:hevc#video=h264"], "{listing}");

    hang_up(api, &first).await;
    hang_up(api, &second).await;
    assert!(settle(|| transcodes() == 0, Duration::from_secs(15)).await, "the transcode stops with its viewers");
    drop(app);

    // The key off: the same offer gets no picture, and nothing is started.
    let app = App::start(&parse(&config(&tools, &camera, false)).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let played = whep::play(api, (USER, PASS), "hevc", false, 10, Duration::from_secs(10)).await;
    assert_eq!((played.status, played.video_frames), (400, 0), "refused, as before: {played:?}");
    assert_eq!(transcodes(), 0, "no transcode with the key off");
    drop(app);
    camera.stop().await;
}
