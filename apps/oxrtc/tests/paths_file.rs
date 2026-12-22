//! `streams:` and `paths:` in one file, on the built binary against a real
//! camera (N-PATHS-REGEX PF2, D196): go2rtc's file and MediaMTX's path section
//! each run as written, and together; FFmpeg reads each name; a `paths:`
//! source is held from the start and a `streams:` one waits for a reader; a
//! file that gives one name sources twice is refused by a start and by
//! `--validate-conf`, naming both keys and no source. Skipped (and passed) when
//! FFmpeg, ffprobe or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::process::Command;
use std::time::{Duration, Instant};

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;

fn config(
    dir: &std::path::Path,
    tools: &Tools,
    camera: &FakeCamera,
    ports: &Ports,
    sections: &str,
) -> std::path::PathBuf {
    let Ports { api, rtsp, webrtc } = ports;
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{ffmpeg}\"\n\
         log:\n  level: info\n{sections}",
        ffmpeg = tools.ffmpeg.display(),
    )
    .replace("CAMERA", &camera.url("h264"));
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, text).unwrap();
    path
}

/// The consumer kinds of a stream, as `GET /api/streams` lists them.
async fn consumers(api: SocketAddr, name: &str) -> Vec<String> {
    let reply = Request::new("GET", &format!("/api/streams?src={name}")).auth(API_USER, API_PASS).send(api).await;
    if reply.status != 200 {
        return Vec::new();
    }
    let info = reply.json();
    let listed = info["consumers"].as_array().cloned().unwrap_or_default();
    listed.iter().filter_map(|c| c["format_name"].as_str().map(str::to_owned)).collect()
}

async fn wait_for(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done().await {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_with_both_sections_serves_each_name_and_holds_what_mediamtx_holds() {
    let Some(tools) = Tools::find() else { return };
    let camera = FakeCamera::start(&tools).await;
    let dir = temp_dir("paths_file");
    let ports = Ports { api: free_tcp_port(), rtsp: free_tcp_port(), webrtc: free_webrtc_port() };
    let sections = "streams:\n  lit: [\"CAMERA#timeout=10\"]\n  merged: [\"CAMERA#timeout=10\"]\n\
         pathDefaults:\n  maxReaders: 8\n\
         paths:\n  held:\n    source: \"CAMERA#timeout=10\"\n\
         \x20 lazy:\n    source: \"CAMERA#timeout=10\"\n    sourceOnDemand: yes\n\
         \x20 merged:\n    maxReaders: 2\n\
         \x20 waits:\n\
         \x20 '~^cam(\\d+)$':\n    source: \"rtsp://127.0.0.1:9/camera/$G1\"\n    sourceOnDemand: yes\n";
    let path = config(&dir, &tools, &camera, &ports, sections);
    let (api, rtsp) = (SocketAddr::from(([127, 0, 0, 1], ports.api)), ports.rtsp);

    let oxrtc = Oxrtc::start(&path);
    wait_healthy(api).await;

    // A `paths:` source is held from the start, with no reader: the preload.
    wait_for("`held` was not held from the start", async || {
        consumers(api, "held").await.iter().any(|c| c == "preload")
    })
    .await;
    // The ones go2rtc waits for, and MediaMTX's explicit on-demand, have no consumer yet.
    for name in ["lit", "merged", "lazy"] {
        assert!(consumers(api, name).await.is_empty(), "{name} waits for a reader");
    }
    // Each name plays through the RTSP server: the literal, the merged one, both kinds of `paths:` entry.
    for name in ["lit", "merged", "held", "lazy"] {
        let seen = probe(&tools, &format!("rtsp://127.0.0.1:{rtsp}/{name}?video")).await;
        assert!(seen.starts_with("h264,"), "{name}: {seen}");
    }
    // The publisher entry and the pattern make no stream at start.
    let listing = Request::new("GET", "/api/streams").auth(API_USER, API_PASS).send(api).await.json();
    let listed: Vec<&str> = listing.as_object().unwrap().keys().map(String::as_str).collect();
    assert!(!listed.contains(&"waits") && !listed.iter().any(|name| name.starts_with("cam")), "{listed:?}");
    let log = oxrtc.log().join("\n");
    assert!(log.contains("paths: configured") && log.contains("pattern or all_others entry read"), "{log}");
    assert!(!log.contains("127.0.0.1:9"), "no source in the log: {log}");
    let _ = remove_dir(&dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_given_sources_in_both_sections_is_refused_at_start_and_by_the_check() {
    let dir = temp_dir("paths_twice");
    let text = "api:\n  token: t\nstreams:\n  cam: rtsp://u:SECRETPW@127.0.0.1:9/a\npaths:\n  cam:\n    source: rtsp://u:SECRETPW@127.0.0.1:9/b\n";
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, text).unwrap();
    let said = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_oxrtc")).args(args).arg(&path).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout))
    };
    let (code, text) = said(&["--validate-conf"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("streams.cam") && text.contains("paths.cam") && !text.contains("SECRETPW"), "{text}");
    let (code, text) = said(&["-c"]);
    assert_eq!(code, Some(1), "a start refuses it too: {text}");
    assert!(text.contains("streams.cam") && text.contains("paths.cam") && !text.contains("SECRETPW"), "{text}");
    remove_dir(&dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_section_alone_and_a_go2rtc_file_alone_pass_the_check() {
    let dir = temp_dir("paths_alone");
    let both = [
        ("go2rtc", "api:\n  token: t\nstreams:\n  a: [\"rtsp://127.0.0.1:9/a\", \"ffmpeg:a#video=h264\"]\n"),
        (
            "mediamtx",
            "api:\n  token: t\npathDefaults:\n  sourceOnDemand: yes\npaths:\n  cam: {source: \"rtsp://127.0.0.1:9/a\"}\n  '~^(.+)$':\n    source: rtsp://127.0.0.1:9/$G1\n  all_others:\n    source: rtsp://127.0.0.1:9/$MTX_PATH\n",
        ),
    ];
    for (name, text) in both {
        let path = dir.join(format!("{name}.yaml"));
        std::fs::write(&path, text).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_oxrtc")).arg("--validate-conf").arg(&path).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{name}: {said}");
        assert!(said.contains("configuration is valid"), "{name}: {said}");
    }
    remove_dir(&dir).await;
}
