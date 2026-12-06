//! A stream whose sources are changed keeps its readers (D67): a WebRTC
//! viewer and an RTSP reader of a stream go on, with no new session, once
//! `PATCH /api/streams` points the stream at another camera. The built binary
//! against two real cameras (go2rtc serving FFmpeg's test pattern), a str0m
//! viewer and FFmpeg as the RTSP reader. Skipped when a tool is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::process::Stdio;
use std::time::Duration;

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::whep::{Played, Viewer};
use common::*;
use tokio::process::Command;

fn write_config(dir: &std::path::Path, tools: &Tools, camera: &FakeCamera, ports: &Ports) -> std::path::PathBuf {
    let Ports { api, rtsp, webrtc } = ports;
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{ffmpeg}\"\n\
         log:\n  level: info\n\
         streams:\n  cam: [\"{camera}#timeout=10\"]\n",
        ffmpeg = tools.ffmpeg.display(),
        camera = camera.url("h264"),
    );
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, text).unwrap();
    path
}

/// Decode times (seconds) of the video packets of `file`, in file order.
async fn video_times(tools: &Tools, file: &std::path::Path) -> Vec<f64> {
    let output = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "packet=dts_time", "-of", "csv=p=0"])
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    String::from_utf8_lossy(&output.stdout).lines().filter_map(|l| l.split(',').next()?.trim().parse().ok()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_viewer_and_a_reader_go_on_when_the_stream_is_pointed_at_another_camera() {
    let Some(tools) = Tools::find() else { return };
    let (first, second) = (FakeCamera::start(&tools).await, FakeCamera::start(&tools).await);
    let dir = temp_dir("patch-sources");
    let ports = Ports::free();
    let config = write_config(&dir, &tools, &first, &ports);
    let (api, auth) = (ports.api(), (API_USER, API_PASS));
    let oxrtc = Oxrtc::start(&config);
    wait_healthy(api).await;

    // An RTSP reader of the stream, FFmpeg copying it to a file for 16 s.
    let captured = dir.join("captured.ts");
    let mut reader = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-rtsp_transport", "tcp", "-i"])
        .arg(format!("rtsp://{API_USER}:{API_PASS}@127.0.0.1:{}/cam", ports.rtsp))
        .args(["-map", "0:v:0", "-c", "copy", "-t", "16", "-f", "mpegts"])
        .arg(&captured)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();

    // A WebRTC viewer of it, playing from the first camera.
    let mut viewer = Viewer::new(false, true);
    let reply = Request::new("POST", "/api/webrtc?src=cam")
        .auth(auth.0, auth.1)
        .body("application/sdp", viewer.offer.as_bytes())
        .send(api)
        .await;
    assert!(matches!(reply.status, 200 | 201), "{}", reply.text());
    viewer.accept(&reply.text());
    let mut played = Played::default();
    viewer.play(api, auth, "cam", 50, Duration::from_secs(20), &mut played).await;
    assert!(played.connected && played.video_frames >= 50, "before the change: {played:?}");
    let before = played.video_frames;
    let listing = Request::new("GET", "/api/streams?src=cam").auth(auth.0, auth.1).send(api).await.text();
    assert!(listing.contains(&format!(":{}/", first.rtsp_port)), "{listing}");

    // The stream is pointed at the second camera.
    let target = format!(
        "/api/streams?name=cam&src={}",
        second.url("h264").replace('@', "%40").replace(':', "%3A").replace('/', "%2F")
    );
    let patched = Request::new("PATCH", &target).auth(auth.0, auth.1).send(api).await;
    assert_eq!(patched.status, 200, "{}", patched.text());

    // The same viewer goes on, from the second camera, with no new session.
    viewer.play(api, auth, "cam", before + 75, Duration::from_secs(25), &mut played).await;
    assert!(played.video_frames >= before + 75, "the viewer stopped after the change: {played:?}");
    assert!(played.keyframes >= 2, "a keyframe of the new camera reached it: {played:?}");
    let listing = Request::new("GET", "/api/streams?src=cam").auth(auth.0, auth.1).send(api).await;
    let listing = listing.json();
    let consumers = listing["consumers"].as_array().unwrap();
    assert_eq!(consumers.iter().filter(|c| c["format_name"] == "webrtc/whep").count(), 1, "{listing}");
    let text = listing.to_string();
    assert!(
        text.contains(&format!(":{}/", second.rtsp_port)) && !text.contains(&format!(":{}/", first.rtsp_port)),
        "{text}"
    );

    // The RTSP reader did not end with the change: it ran its 16 s.
    let status =
        tokio::time::timeout(Duration::from_secs(40), reader.wait()).await.expect("ffmpeg did not end").unwrap();
    assert!(status.success(), "the RTSP reader failed: {status:?}");
    let times = video_times(&tools, &captured).await;
    let (start, end) = (times.first().copied().unwrap_or(0.0), times.last().copied().unwrap_or(0.0));
    assert!(end - start > 12.0, "the reader read {:.1} s of 16: {} packets", end - start, times.len());
    let widest = times.windows(2).map(|w| w[1] - w[0]).fold(0.0_f64, f64::max);
    assert!(widest < 4.0, "a gap of {widest:.1} s in what the reader read");
    assert!(times.windows(2).all(|w| w[1] >= w[0] - 0.001), "the reader's times went back");

    drop(viewer);
    let log = oxrtc.log();
    assert!(log.iter().any(|l| l.contains("sources replaced in place")), "{log:#?}");
    first.stop().await;
    second.stop().await;
    remove_dir(&dir).await;
}
