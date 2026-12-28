//! `#hardware` on the real path (F16 FFHW3): real FFmpeg encodes with this
//! machine's NVENC and what comes out is read back by ffprobe. Skipped (and
//! passed) when FFmpeg, go2rtc (the fake camera) or an NVIDIA encoder is absent.
//! A missing GPU is not a failure under `OXRTC_NO_SKIP` (the hosted CI jobs
//! have none, and no program can be installed there to make one), unlike a
//! missing program: the test says so and ends; the owner's PC runs it.
//!
//! What proves the encoder is the stream itself: x264 writes its own
//! version and settings in an SEI of the first picture, NVENC writes none.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::process::Stdio;
use std::time::Duration;

use common::http::Request;
use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;
use tokio::process::Command;

/// Says that no NVIDIA encoder runs here and the test ends. Not `skip`: that
/// fails where `OXRTC_NO_SKIP` is set, and a hosted runner has no GPU.
fn no_gpu() {
    eprintln!("no NVIDIA encoder here (h264_nvenc does not run): this test needs a GPU and ends");
}

/// Whether this FFmpeg encodes on an NVIDIA GPU here: the probe's own line.
async fn nvenc_works(tools: &Tools) -> bool {
    let run = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-v", "error", "-init_hw_device", "cuda", "-f", "lavfi"])
        .args(["-i", "testsrc2", "-t", "1", "-c", "h264_nvenc", "-f", "null", "-"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .status();
    matches!(tokio::time::timeout(Duration::from_secs(40), run).await, Ok(Ok(status)) if status.success())
}

/// The first seconds of `url`'s video, as a raw Annex B stream.
async fn elementary_stream(tools: &Tools, url: &str) -> Vec<u8> {
    let output = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-v", "error", "-rtsp_transport", "tcp", "-i", url])
        .args(["-t", "2", "-an", "-c:v", "copy", "-f", "h264", "pipe:1"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    tokio::time::timeout(Duration::from_secs(60), output).await.expect("ffmpeg took 60 s").unwrap().stdout
}

fn has_x264_signature(stream: &[u8]) -> bool {
    stream.windows(8).any(|w| w == b"x264 - c")
}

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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cuda_engine_encodes_on_the_gpu_and_the_picture_keeps_its_shape() {
    let Some(tools) = Tools::find() else { return };
    if !nvenc_works(&tools).await {
        no_gpu();
        return;
    }
    let camera = FakeCamera::start(&tools).await;
    let dir = temp_dir("hardware-cuda");
    let ports = Ports::free();
    let extra = "\x20 soft: [\"ffmpeg:cam_src#video=h264#width=640#height=360\"]\n\
                 \x20 gpu: [\"ffmpeg:cam_src#video=h264#width=640#height=360#hardware=cuda\"]\n\
                 \x20 auto: [\"ffmpeg:cam_src#video=h264#width=640#height=360#hardware\"]\n\
                 \x20 turned: [\"ffmpeg:cam_src#video=h264#width=640#height=360#rotate=90#hardware=cuda\"]\n\
                 \x20 half: [\"ffmpeg:cam_src#video=h265#width=640#height=360#hardware=cuda\"]\n\
                 \x20 plain: [\"ffmpeg:cam_src#video=h264#hardware=cuda\"]\n";
    let oxrtc = Oxrtc::start(&config(&dir, &tools, &camera, &ports, extra));
    wait_healthy(ports.api()).await;
    let rtsp = |name: &str| format!("rtsp://{}/{name}?video", ports.rtsp());

    // Control: x264 signs its pictures, so the check below can fail.
    assert_eq!(probe(&tools, &rtsp("soft")).await, "h264,640,360");
    assert!(has_x264_signature(&elementary_stream(&tools, &rtsp("soft")).await), "x264 writes its SEI");

    // `#hardware=cuda` and `#hardware`: scale_cuda, the same size, no x264.
    for name in ["gpu", "auto"] {
        assert_eq!(probe(&tools, &rtsp(name)).await, "h264,640,360", "{name}");
        let stream = elementary_stream(&tools, &rtsp(name)).await;
        assert!(stream.len() > 1000 && !has_x264_signature(&stream), "{name}: NVENC wrote {} bytes", stream.len());
    }
    // A rotation takes the pictures back to system memory (CUDA has no transpose) and encodes on the GPU.
    assert_eq!(probe(&tools, &rtsp("turned")).await, "h264,360,640");
    assert!(!has_x264_signature(&elementary_stream(&tools, &rtsp("turned")).await));
    // H.265 on NVENC.
    assert!(probe(&tools, &rtsp("half")).await.starts_with("hevc,640,360"));
    // No filter at all: the picture of the camera as it is.
    assert!(probe(&tools, &rtsp("plain")).await.starts_with("h264,"));

    drop(oxrtc);
    camera.stop().await;
    remove_dir(&dir).await;
}

/// An engine this machine lacks is refused at the request, naming it, or runs
/// as FFmpeg answers (the next step, FFHW4, falls back): never silently as
/// software, which go2rtc does for a word that is no engine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_word_that_is_no_engine_is_refused_when_the_stream_is_added() {
    let Some(tools) = Tools::find() else { return };
    let camera = FakeCamera::start(&tools).await;
    let dir = temp_dir("hardware-refused");
    let ports = Ports::free();
    let oxrtc = Oxrtc::start(&config(&dir, &tools, &camera, &ports, ""));
    wait_healthy(ports.api()).await;
    let source = "ffmpeg:cam_src#video=h264#hardware=nvenc";
    let encoded: String = source
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect();
    let reply = Request::new("PUT", &format!("/api/streams?name=bad&src={encoded}"))
        .auth(API_USER, API_PASS)
        .send(ports.api())
        .await;
    let (status, body) = (reply.status, reply.text());
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("hardware") && body.contains("cuda"), "{body}");
    drop(oxrtc);
    camera.stop().await;
    remove_dir(&dir).await;
}

/// What headless Edge makes of the GPU's stream over WebRTC: the page of
/// `bench/clients/codec_probe.mjs` plays each for thirty seconds (the first picture of a cold GPU path took 13 to 20 s here: FFHW4's open question) and reports the
/// pictures it decoded and their size. Skipped without node, Playwright (the
/// openIVR frontend's `node_modules`) or Edge.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edge_plays_the_gpus_h264_and_h265_over_webrtc() {
    use base64::Engine as _;
    let Some(tools) = Tools::find() else { return };
    if !nvenc_works(&tools).await {
        no_gpu();
        return;
    }
    let probe = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/clients/codec_probe.mjs");
    let Ok(node) = which_node() else {
        skip("node is not on the PATH");
        return;
    };
    // The probe's page loads hls.js even for WebRTC (`npm install` in bench/clients, or OXRTC_PLAYER_LIBS).
    let libs = std::env::var_os("OXRTC_PLAYER_LIBS")
        .map_or_else(|| probe.parent().unwrap().join("node_modules"), std::path::PathBuf::from);
    if !libs.join("hls.js/dist/hls.min.js").is_file() {
        skip("hls.js is not installed for the browser probe (npm install in bench/clients, or OXRTC_PLAYER_LIBS)");
        return;
    }
    let camera = FakeCamera::start(&tools).await;
    let dir = temp_dir("hardware-edge");
    let ports = Ports::free();
    let extra = "\x20 soft: [\"ffmpeg:cam_src#video=h264#width=640#height=360\"]\n\
                 \x20 gpu: [\"ffmpeg:cam_src#video=h264#width=640#height=360#hardware=cuda\"]\n\
                 \x20 turned: [\"ffmpeg:cam_src#video=h264#width=640#height=360#rotate=90#hardware=cuda\"]\n\
                 \x20 half: [\"ffmpeg:cam_src#video=h265#width=640#height=360#hardware=cuda\"]\n";
    let oxrtc = Oxrtc::start(&config(&dir, &tools, &camera, &ports, extra));
    wait_healthy(ports.api()).await;
    let auth = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{API_USER}:{API_PASS}")));
    let play = |name: &str| {
        serde_json::json!({
            "name": name, "kind": "whep", "upstream": format!("http://{}", ports.api()), "auth": auth,
            "path": format!("/api/webrtc?src={name}"), "seconds": 30,
        })
    };
    // One viewer at a time: each stream starts cold, and the first picture is what is read.
    let mut sizes: Vec<(String, String, u64)> = Vec::new();
    let mut first_ms = Vec::new();
    for name in ["soft", "gpu", "turned", "half"] {
        let job = serde_json::json!({ "plays": [play(name)] });
        let (job_path, out_path) = (dir.join("job.json"), dir.join("out.json"));
        std::fs::write(&job_path, job.to_string()).unwrap();
        let run = Command::new(&node)
            .arg(&probe)
            .arg(&job_path)
            .arg(&out_path)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let run = tokio::time::timeout(Duration::from_secs(120), run).await.expect("the browser took 120 s").unwrap();
        let out: serde_json::Value = serde_json::from_slice(&std::fs::read(&out_path).unwrap_or_default())
            .unwrap_or_else(|e| panic!("no answer from the browser ({e}): {}", String::from_utf8_lossy(&run.stderr)));
        if out["error"]
            .as_str()
            .is_some_and(|e| e.contains("Executable doesn't exist") || e.contains("Cannot find module"))
        {
            skip(&format!("no browser to drive: {}", out["error"]));
            break;
        }
        assert!(out["error"].is_null(), "{out}");
        let p = &out["plays"][0];
        sizes.push((
            name.to_owned(),
            p["size"].as_str().unwrap_or("none").to_owned(),
            p["frames"].as_u64().unwrap_or(0),
        ));
        first_ms.push(p["first_picture_ms"].clone());
    }
    eprintln!("edge: {sizes:?} first picture ms: {first_ms:?}");
    for (name, size, frames) in sizes.iter().filter(|(name, ..)| name != "soft") {
        let want = if name == "turned" { "360x640" } else { "640x360" };
        assert_eq!(size, want, "{name}");
        assert!(*frames >= 50, "{name}: {frames} pictures in thirty seconds");
    }
    drop(oxrtc);
    camera.stop().await;
    remove_dir(&dir).await;
}

fn which_node() -> Result<std::path::PathBuf, ()> {
    let names: &[&str] = if cfg!(windows) { &["node.exe"] } else { &["node"] };
    let path = std::env::var_os("PATH").ok_or(())?;
    std::env::split_paths(&path)
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
        .ok_or(())
}
