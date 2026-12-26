//! The profiler on the running server, the real path (F21D2, D152): go2rtc and
//! FFmpeg as the camera, oxrtc in process with `profiling:` on a listener of
//! its own, FFmpeg's own RTSP and HTTP clients as the readers, and the
//! profiler read over a real socket the way `go tool pprof` reads it. Skipped
//! (and passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::process::Stdio;
use std::time::Duration;

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use tokio::process::{Child, Command};
use tracing_subscriber::layer::SubscriberExt;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const TOKEN: &str = "profiler-token-9";
const ANY: &str = "127.0.0.1:0";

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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_profiler_on_its_own_listener_profiles_a_running_server_and_names_who_holds_the_memory() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    // The binary installs this layer in its subscriber (`logging::build`).
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(oxrtc_diag::layer())).unwrap();
    let camera = FakeCamera::start(&tools).await;
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         profiling:\n  enabled: true\n  listen: \"{ANY}\"\n  token: \"{TOKEN}\"\n  max_seconds: 10\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  cam: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("h264"),
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let addresses = app.addresses();
    let (api, rtsp) = (addresses.api, addresses.rtsp);
    let profiler = addresses.profiling.expect("a listener of its own");
    assert_ne!(profiler, api);
    // Leaked once: a request borrows its headers for as long as it lives.
    let bearer: &'static str = Box::leak(format!("Bearer {TOKEN}").into_boxed_str());
    let ask = |target: &'static str| async move {
        Request::new("GET", target).header("Authorization", bearer).send(profiler).await
    };

    // Five readers as users have them: three RTSP, two HTTP.
    let mut readers = Vec::new();
    for _ in 0..3 {
        readers.push(reader(&tools, &format!("rtsp://{rtsp}/cam"), 30, true));
    }
    for _ in 0..2 {
        readers.push(reader(&tools, &format!("http://{USER}:{PASS}@{api}/api/stream.mp4?src=cam"), 30, false));
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let item = Request::new("GET", "/api/v1/streams/cam").auth(USER, PASS).send(api).await.json();
        if item["state"] == "ready"
            && item["consumers"].as_object().is_some_and(|c| c.values().filter_map(|n| n.as_u64()).sum::<u64>() >= 5)
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "five readers are not attached: {item}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // Who holds the memory.
    // The readers keep up, so their queues are empty and listed by no row
    // (the API's tests hold one back); the group of pictures is the owner. A
    // stream is `ready` from its first description of the tracks, before its
    // first keyframe opens the cache: the profile is read until the cache is
    // there (CI's Windows runner read it once at 1.7 s, and one run in six
    // here), never once.
    let until = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let heap = ask("/debug/pprof/heap?debug=1").await;
        assert_eq!(heap.status, 200, "{}", heap.text());
        let body = heap.text();
        if body.contains("stream cam;gop cache") {
            assert!(body.contains("process;unattributed"), "the remainder is not in the heap profile: {body}");
            break;
        }
        assert!(tokio::time::Instant::now() < until, "stream cam;gop cache is not in the heap profile: {body}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // Where the time goes: two captures, the second refused while the first runs.
    let capture = tokio::spawn(ask("/debug/pprof/profile?seconds=3"));
    let refused = loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let reply = ask("/debug/pprof/profile?seconds=1").await;
        if reply.status == 429 {
            break reply;
        }
        assert!(!capture.is_finished(), "the first capture ended before a second was refused: {}", reply.status);
    };
    assert!(refused.header("retry-after").is_some());
    let profile = capture.await.unwrap();
    assert_eq!(profile.status, 200, "{}", profile.text());
    let names = String::from_utf8_lossy(&profile.body).into_owned();
    for hot in ["hub_publish", "hub_fan_out", "queue_push", "subscription_deliver"] {
        assert!(names.contains(hot), "{hot} is in the profile of a server with five readers");
    }

    // Authentication: the API's credential is not the profiler's, and the
    // API's own listener serves no profiler.
    let by_api = Request::new("GET", "/debug/pprof/heap").auth(USER, PASS).send(profiler).await;
    assert_eq!(by_api.status, 401);
    let on_api = Request::new("GET", "/debug/pprof/heap").auth(USER, PASS).send(api).await;
    assert_eq!(on_api.status, 404);
    assert_eq!(ask("/debug/pprof/profile?seconds=11").await.status, 400, "longer than profiling.max_seconds");
    let cmdline = ask("/debug/pprof/cmdline").await;
    assert!(!cmdline.text().contains(' '), "{}", cmdline.text());

    for mut child in readers {
        child.kill().await.ok();
    }
    assert!(app.shutdown().await);
}
