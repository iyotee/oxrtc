//! The native control API v1 on the running server, the real path (F21C1,
//! D99): go2rtc and FFmpeg as the camera, oxrtc in process, FFmpeg's own RTSP
//! and HTTP clients as the readers, and the API read over a real socket the
//! way a script reads it. Skipped (and passed) when FFmpeg or go2rtc is
//! absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::Duration;

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use serde_json::Value;
use tokio::process::{Child, Command};

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";

async fn get(api: SocketAddr, target: &str) -> (u16, Value) {
    let reply = Request::new("GET", target).auth(USER, PASS).send(api).await;
    (reply.status, reply.json())
}

/// The stream's v1 item once `ready` says so, within `seconds`.
async fn until(api: SocketAddr, seconds: u64, ready: impl Fn(&Value) -> bool) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    loop {
        let (status, item) = get(api, "/api/v1/streams/cam").await;
        assert_eq!(status, 200, "{item}");
        if ready(&item) {
            return item;
        }
        assert!(tokio::time::Instant::now() < deadline, "not as expected within {seconds} s: {item}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// FFmpeg reading `url` to nowhere for `seconds`, like a player would.
fn reader(tools: &Tools, url: &str, seconds: u32, rtsp: bool) -> Child {
    let mut command = Command::new(&tools.ffmpeg);
    command.args(["-hide_banner", "-v", "error"]);
    if rtsp {
        command.args(["-rtsp_transport", "tcp"]);
    }
    command
        .args(["-i", url, "-t", &seconds.to_string(), "-map", "0:v", "-c", "copy", "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

fn frames(item: &Value) -> u64 {
    item["sources"][0]["frames"].as_u64().unwrap()
}

#[tokio::test]
async fn v1_shows_a_live_camera_with_two_real_readers_and_a_restart_leaves_them_reading() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  cam: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("h264"),
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let addresses = app.addresses();
    let (api, rtsp) = (addresses.api, addresses.rtsp);

    // The server and its bounds, over a real socket.
    let (status, info) = get(api, "/api/v1/info").await;
    assert_eq!(status, 200);
    assert!(info["oxrtc_version"].as_str().is_some_and(|v| !v.is_empty()), "{info}");
    assert_eq!(info["features"]["webrtc"], true);
    let (_, limits) = get(api, "/api/v1/limits").await;
    let streams = limits.as_array().unwrap().iter().find(|l| l["name"] == "streams").unwrap();
    assert_eq!(streams["used"], 1, "{limits}");
    let (_, listeners) = get(api, "/api/v1/listeners").await;
    assert_eq!(listeners.as_array().unwrap().len(), 3, "{listeners}");

    // Two readers FFmpeg opens as a user would: over RTSP and over HTTP.
    let mut over_rtsp = reader(&tools, &format!("rtsp://{rtsp}/cam"), 40, true);
    let url = format!("http://{USER}:{PASS}@{api}/api/stream.mp4?src=cam");
    let mut over_http = reader(&tools, &url, 40, false);
    let live = until(api, 30, |item| {
        item["state"] == "ready"
            && item["consumers"].as_object().is_some_and(|c| c.values().map(|n| n.as_u64().unwrap()).sum::<u64>() >= 2)
    })
    .await;
    assert_eq!(live["tracks"][0]["kind"], "video", "{live}");
    assert_eq!(live["tracks"][0]["codec"], "h264", "{live}");
    assert_eq!(live["sources"][0]["state"], "running", "{live}");
    assert_eq!(live["source"]["type"], "rtsp", "{live}");
    assert!(
        live["tracks"][0]["width"].as_u64().unwrap() > 0 && live["tracks"][0]["height"].as_u64().unwrap() > 0,
        "{live}"
    );
    assert!(live["tracks"][0]["profile"].is_string() && live["tracks"][0]["level"].is_string(), "{live}");
    assert!(live["tracks"][0]["codec_string"].as_str().unwrap().starts_with("avc1."), "{live}");
    assert!(live["inbound_bytes"].as_u64().unwrap() > 0, "{live}");
    assert!(live["sources"][0]["last_frame_age_ms"].is_u64(), "{live}");
    assert!(!live.to_string().contains("hunter2"), "the camera's credential is shown: {live}");
    let before = frames(&live);
    let grown = until(api, 15, |item| frames(item) > before + 10).await;
    assert!(frames(&grown) > before, "the count grows while readers read");

    // The listing carries the same item.
    let (_, list) = get(api, "/api/v1/streams?per_page=10").await;
    assert_eq!(list["item_count"], 1);
    assert_eq!(list["items"][0]["name"], "cam");

    // A restart: the source's run is replaced (its counters begin again), the
    // stream and both readers stay, and the picture comes back.
    let reply = Request::new("POST", "/api/v1/streams/cam/restart").auth(USER, PASS).send(api).await;
    assert_eq!((reply.status, reply.json()), (200, serde_json::json!({"status": "ok"})));
    let after =
        until(api, 30, |item| item["state"] == "ready" && frames(item) > 0 && frames(item) < frames(&grown)).await;
    assert!(frames(&after) < frames(&grown), "a new run: {after}");
    let again = until(api, 20, |item| item["state"] == "ready" && frames(item) > frames(&after) + 10).await;
    assert_eq!(again["name"], "cam");
    assert!(over_rtsp.try_wait().unwrap().is_none(), "the RTSP reader is still reading after the restart");
    assert!(over_http.try_wait().unwrap().is_none(), "the HTTP reader is still reading after the restart");

    // An unknown stream and a refused page, as the router answers them.
    let missing = Request::new("POST", "/api/v1/streams/nope/restart").auth(USER, PASS).send(api).await;
    assert_eq!(missing.status, 404, "{}", missing.text());
    let wide = Request::new("GET", "/api/v1/streams?per_page=1001").auth(USER, PASS).send(api).await;
    assert_eq!((wide.status, wide.json()["error"].as_str().unwrap().to_owned()), (400, "per_page is invalid".into()));

    over_rtsp.kill().await.ok();
    over_http.kill().await.ok();
    camera.stop().await;
    assert!(app.shutdown().await);
}
