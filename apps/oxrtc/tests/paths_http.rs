//! MediaMTX's addresses of a name with slashes (N-PATHS-REGEX PE3), on the
//! real path: the camera is go2rtc 1.9.15's test picture; FFmpeg's HLS input
//! reads `/live/cam1/index.m3u8` as it would read MediaMTX's, and a WebRTC
//! client (str0m) posts its offer to `/live/cam1/whep` and plays. Skipped
//! (and passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::process::Stdio;
use std::time::Duration;

use common::whep::{Played, Viewer};
use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use tokio::process::Command;

const ANY: &str = "127.0.0.1:0";
const AUTH: (&str, &str) = ("admin", "s3cret-api");

fn config(camera: &FakeCamera) -> String {
    let source = camera.url("h264");
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{}\"\n  password: \"{}\"\nrtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\nstreams:\n  \"live/cam1\": \"{source}\"\n",
        AUTH.0, AUTH.1
    )
}

/// The codec and the pictures ffprobe reads of `url` in the first seconds.
async fn probe(tools: &Tools, url: &str) -> (bool, String) {
    let output = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-count_packets", "-read_intervals", "%+2"])
        .args(["-show_entries", "stream=codec_name,nb_read_packets", "-of", "csv=p=0", "-i", url])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(60), output).await.expect("ffprobe in time").unwrap();
    let text = if output.status.success() { &output.stdout } else { &output.stderr };
    (output.status.success(), String::from_utf8_lossy(text).trim().to_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ffmpeg_and_a_whep_client_read_a_name_with_slashes_at_mediamtxs_addresses() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let app = App::start(&parse(&config(&camera)).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;

    let (ok, said) = probe(&tools, &format!("http://{}:{}@{api}/live/cam1/index.m3u8", AUTH.0, AUTH.1)).await;
    let (codec, packets) = said.lines().next().unwrap_or_default().split_once(',').unwrap_or_default();
    assert!(ok && codec == "h264" && packets.trim_end_matches(',').parse::<u32>().unwrap() >= 10, "{ok} {said}");

    let mut viewer = Viewer::new(false, true);
    let request = common::Request::new("POST", "/live/cam1/whep")
        .auth(AUTH.0, AUTH.1)
        .body("application/sdp", viewer.offer.as_bytes());
    let reply = request.send(api).await;
    assert_eq!(reply.status, 201, "{}", reply.text());
    let location = reply.header("location").unwrap().to_owned();
    assert!(location.starts_with("/live/cam1/whep/"), "{location}");
    viewer.accept(&reply.text());
    let mut played = Played::default();
    viewer.play(api, AUTH, "live/cam1", 20, Duration::from_secs(30), &mut played).await;
    assert!(played.connected && played.first_keyframe && played.video_frames >= 20, "{played:?}");

    let closed = common::Request::new("DELETE", &location).auth(AUTH.0, AUTH.1).send(api).await;
    assert_eq!(closed.status, 200, "{}", closed.text());
    drop(app);
    camera.stop().await;
}
