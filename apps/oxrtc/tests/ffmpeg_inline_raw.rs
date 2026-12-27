//! Inline `#raw=` and `#input=` arguments on the real path (F16 FFRAW2): real
//! FFmpeg runs them, and what comes out is read back by ffprobe and a WebRTC
//! client; a hostile line is answered 400 and starts nothing. Skipped (and
//! passed) when FFmpeg, ffprobe or go2rtc (the fake camera) is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::Duration;

use common::http::Request;
use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;
use tokio::process::Command;

/// `text` as a query value.
fn query(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// A configuration with the camera as `cam_src` and the streams in `extra`.
fn config(dir: &std::path::Path, tools: &Tools, camera: &FakeCamera, ports: &Ports, extra: &str) -> std::path::PathBuf {
    let Ports { api, rtsp, webrtc } = ports;
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{ffmpeg}\"\n\
         log:\n  level: info\n\
         streams:\n\
         \x20 cam_src: [\"{camera}#timeout=10\"]\n{extra}",
        ffmpeg = tools.ffmpeg.display(),
        camera = camera.url("h264"),
    );
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, text).unwrap();
    path
}

/// Packets of the first video stream in the first seconds of `url`.
async fn packets(tools: &Tools, url: &str, seconds: u32) -> u32 {
    let output = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-rtsp_transport", "tcp", "-select_streams", "v:0", "-count_packets"])
        .args(["-read_intervals", &format!("%+{seconds}")])
        .args(["-show_entries", "stream=nb_read_packets", "-of", "csv=p=0", "-i", url])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(60), output).await.expect("ffprobe took 60 s").unwrap();
    String::from_utf8_lossy(&output.stdout).trim().trim_end_matches(',').parse().unwrap_or_else(|_| {
        panic!(
            "ffprobe on {url}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inline_raw_arguments_reach_a_real_ffmpeg_and_change_what_it_publishes() {
    let Some(tools) = Tools::find() else { return };
    let camera = FakeCamera::start(&tools).await;
    let dir = temp_dir("inline-raw");
    let ports = Ports::free();
    let extra = "\x20 plain: [\"ffmpeg:cam_src#video=h264#width=640#height=360\"]\n\
                 \x20 turned: [\"ffmpeg:cam_src#video=h264#width=640#height=360#raw=-vf transpose=1\"]\n\
                 \x20 slow: [\"ffmpeg:cam_src#video=h264#width=640#height=360#raw=-r 5\"]\n";
    let oxrtc = Oxrtc::start(&config(&dir, &tools, &camera, &ports, extra));
    wait_healthy(ports.api()).await;
    let rtsp = |name: &str| format!("rtsp://{}/{name}?video", ports.rtsp());

    // `#raw=-vf transpose=1` turns the picture a quarter: the sides swap.
    assert_eq!(probe(&tools, &rtsp("plain")).await, "h264,640,360");
    assert_eq!(probe(&tools, &rtsp("turned")).await, "h264,360,640");
    // `#raw=-r 5` is the frame rate of the output, read back from its packets.
    let (full, slow) = (packets(&tools, &rtsp("plain"), 4).await, packets(&tools, &rtsp("slow"), 4).await);
    assert!(slow * 3 <= full && slow >= 8, "5 pictures a second against the camera's: {slow} against {full}");

    drop(oxrtc);
    camera.stop().await;
    remove_dir(&dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_inline_input_template_reads_a_webcam_and_a_viewer_gets_its_pictures() {
    let Some(tools) = Tools::find() else { return };
    let dir = temp_dir("inline-input");
    let frames = webcam::pictures(&tools, &dir, "default").await;
    let camera = webcam::Webcam::start(frames).await;
    let ports = Ports::free();
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{ffmpeg}\"\n\
         log:\n  level: info\n\
         streams:\n\
         \x20 cam: [\"ffmpeg:http://{user}:{pass}@127.0.0.1:{port}/video.mjpg#video=h264#width=320#height=180\
         #input=-fflags nobuffer -flags low_delay -i {{input}}\"]\n",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
        ffmpeg = tools.ffmpeg.display(),
        user = webcam::CAMERA_USER,
        pass = webcam::CAMERA_PASS,
        port = camera.port,
    );
    let config = dir.join("oxrtc.yaml");
    std::fs::write(&config, text).unwrap();
    let oxrtc = Oxrtc::start(&config);
    wait_healthy(ports.api()).await;

    let played =
        whep::play_as(ports.api(), (API_USER, API_PASS), "cam", None, false, 30, Duration::from_secs(40)).await;
    assert_eq!(played.status, 201, "{played:?}");
    assert!(played.connected && played.video_frames >= 30, "{played:?}");
    assert!(camera.connections.load(std::sync::atomic::Ordering::SeqCst) >= 1, "FFmpeg read the webcam");

    drop(oxrtc);
    remove_dir(&dir).await;
}

async fn put(api: SocketAddr, name: &str, source: &str) -> (u16, String) {
    let target = format!("/api/streams?name={name}&src={}", query(source));
    let reply = Request::new("PUT", &target).auth(API_USER, API_PASS).send(api).await;
    (reply.status, reply.text())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hostile_inline_line_is_answered_400_and_starts_nothing() {
    let Some(tools) = Tools::find() else { return };
    let camera = FakeCamera::start(&tools).await;
    let dir = temp_dir("inline-hostile");
    let ports = Ports::free();
    let oxrtc = Oxrtc::start(&config(&dir, &tools, &camera, &ports, ""));
    wait_healthy(ports.api()).await;
    let api = ports.api();

    for (source, word) in [
        ("ffmpeg:cam_src#video=h264#raw=-y out.mp4", "-y"),
        ("ffmpeg:cam_src#video=h264#raw=-vf movie=secret.txt", "movie"),
        ("ffmpeg:cam_src#video=h264#raw=-filter_complex [0:v]null[o]", "-filter_complex"),
        ("ffmpeg:cam_src#video=h264#raw=-metadata title=x", "-metadata"),
        ("ffmpeg:cam_src#input=-f lavfi -i {input}", "lavfi"),
        ("ffmpeg:cam_src#input=-i /etc/passwd", "-i"),
    ] {
        let (status, body) = put(api, "evil", source).await;
        assert_eq!(status, 400, "{source}: {body}");
        assert!(body.contains(word), "{source}: {body}");
    }
    let streams = Request::new("GET", "/api/streams?src=evil").auth(API_USER, API_PASS).send(api).await;
    assert_eq!(streams.status, 404, "a refused stream does not exist");

    // What is lawful is added.
    let (status, body) = put(api, "turned", "ffmpeg:cam_src#video=h264#raw=-vf transpose=1").await;
    assert!(status == 200 || status == 201, "{status}: {body}");

    drop(oxrtc);
    camera.stop().await;
    remove_dir(&dir).await;
}
