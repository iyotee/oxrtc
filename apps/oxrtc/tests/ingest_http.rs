//! HTTP ingest on the running server, the real path (F14 TSOUT3):
//! `POST /api/stream.ts?dst=` and `POST /api/stream?dst=` written by FFmpeg's
//! own HTTP muxer (chunked, `-re`), read back through `stream.ts`, RTSP and
//! the stream's listing; the refusals a sender is told; a push that stops and
//! restarts; a second push that replaces the first; and go2rtc 1.9.15 receiving
//! the same push as the peer, for the record. Skipped (and passed) when FFmpeg
//! or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::raw::{base64_of, read_chunked};
use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use serde_json::Value;
use tokio::process::{Child, Command};

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";

fn config(tools: &Tools, extra_api: &str) -> String {
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n  allow_ingest: true\n{extra_api}\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  cam:\n  other:\n",
        tools.ffmpeg.display()
    )
}

/// FFmpeg pushing `seconds` of H.264 and AAC (or what `codecs` says) in real
/// time to `url`, as `-f` `format`, with the API's credential in a header.
fn push(tools: &Tools, seconds: u32, codecs: &[&str], format: &str, url: &str, auth: bool) -> Child {
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-re"].map(str::to_owned).to_vec();
    args.extend(["-t", &seconds.to_string(), "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25"].map(str::to_owned));
    args.extend(
        ["-t", &seconds.to_string(), "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"].map(str::to_owned),
    );
    args.extend(codecs.iter().map(|s| (*s).to_owned()));
    args.extend(["-f".to_owned(), format.to_owned()]);
    if auth {
        args.push("-headers".to_owned());
        args.push(format!("Authorization: Basic {}\r\n", base64_of(&format!("{USER}:{PASS}"))));
    }
    args.push(url.to_owned());
    let mut command = Command::new(&tools.ffmpeg);
    command.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    command.spawn().unwrap()
}

const H264_AAC: &[&str] =
    &["-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "64k"];

async fn listing(api: SocketAddr, name: &str) -> Value {
    Request::new("GET", &format!("/api/streams?src={name}")).auth(USER, PASS).send(api).await.json()
}

/// Waits until the stream's listing shows a producer that has tracks.
async fn feeding(api: SocketAddr, name: &str, seconds: u64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        let found = listing(api, name).await;
        let tracks = found["producers"].as_array().is_some_and(|p| p.iter().any(|p| p["medias"].is_array()));
        if tracks && found["producers"][0]["medias"].as_array().is_some_and(|m| !m.is_empty()) {
            return found;
        }
        assert!(Instant::now() < deadline, "no producer with tracks in {seconds} s: {found}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn probe_codecs(tools: &Tools, input: &str) -> Vec<String> {
    let output = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-show_entries", "stream=codec_name", "-of", "json", input])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "ffprobe {input}: {}", String::from_utf8_lossy(&output.stderr));
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut names: Vec<String> =
        json["streams"].as_array().unwrap().iter().map(|s| s["codec_name"].as_str().unwrap().to_owned()).collect();
    names.sort();
    names
}

async fn finished(mut sender: Child) -> (bool, String) {
    let status = tokio::time::timeout(Duration::from_secs(40), sender.wait()).await.expect("ffmpeg ended").unwrap();
    let mut said = String::new();
    if let Some(mut err) = sender.stderr.take() {
        tokio::io::AsyncReadExt::read_to_string(&mut err, &mut said).await.unwrap();
    }
    (status.success(), said)
}

#[tokio::test]
async fn ffmpeg_pushes_mpegts_and_every_reader_sees_the_stream_as_a_camera() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let app = App::start(&parse(&config(&tools, "")).unwrap().0, None).await.unwrap();
    let (api, rtsp) = (app.addresses().api, app.addresses().rtsp);

    let sender = push(&tools, 8, H264_AAC, "mpegts", &format!("http://{api}/api/stream.ts?dst=cam"), true);
    let found = feeding(api, "cam", 15).await;
    let medias = found["producers"][0]["medias"].to_string();
    assert!(medias.contains("H264") && medias.contains("MPEG4-GENERIC"), "{found}");
    let began = Instant::now();
    // The same push read back as HTTP MPEG-TS and as RTSP.
    let back = format!("http://{USER}:{PASS}@{api}/api/stream.ts?src=cam");
    assert_eq!(probe_codecs(&tools, &back).await, ["aac", "h264"]);
    assert_eq!(probe_codecs(&tools, &format!("rtsp://{rtsp}/cam")).await, ["aac", "h264"]);
    eprintln!("a push read back by ffprobe over HTTP and RTSP in {:?}", began.elapsed());
    // The listing names who feeds it.
    let held = listing(api, "cam").await;
    assert_eq!(held["sources"][0]["publisher"]["protocol"], "http", "{held}");

    let (ok, said) = finished(sender).await;
    assert!(ok, "FFmpeg's push ended without an error (the response was 200): {said}");
    // The push is over: nobody feeds the stream, and a new push feeds it again.
    let gone = listing(api, "cam").await;
    assert!(gone["sources"][0].get("publisher").is_none(), "{gone}");
    let again = push(&tools, 4, H264_AAC, "mpegts", &format!("http://{api}/api/stream.ts?dst=cam"), true);
    feeding(api, "cam", 15).await;
    assert_eq!(probe_codecs(&tools, &format!("rtsp://{rtsp}/cam")).await, ["aac", "h264"]);
    assert!(finished(again).await.0);
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn bitstreams_are_told_from_their_first_bytes_on_the_sniffing_route() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let app = App::start(&parse(&config(&tools, "")).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    // H.264 as Annex B, and ADTS, FFmpeg's `-f h264` and `-f adts`.
    let video = ["-an", "-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-pix_fmt", "yuv420p"];
    let sender = push(&tools, 5, &video, "h264", &format!("http://{api}/api/stream?dst=cam"), true);
    let found = feeding(api, "cam", 15).await;
    assert!(found["producers"][0]["medias"].to_string().contains("H264"), "{found}");
    assert!(finished(sender).await.0);
    let sound = ["-vn", "-c:a", "aac", "-b:a", "64k"];
    let sender = push(&tools, 5, &sound, "adts", &format!("http://{api}/api/stream?dst=other"), true);
    let found = feeding(api, "other", 15).await;
    assert!(found["producers"][0]["medias"].to_string().contains("MPEG4-GENERIC"), "{found}");
    assert!(finished(sender).await.0);
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn a_wav_and_an_h265_push_are_read_back_over_rtsp() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let app = App::start(&parse(&config(&tools, "")).unwrap().0, None).await.unwrap();
    let (api, rtsp) = (app.addresses().api, app.addresses().rtsp);
    // FFmpeg's `-f wav` into a socket (a data chunk of unknown length) and `-f hevc`.
    let sound = ["-vn", "-c:a", "pcm_s16le"];
    let sender = push(&tools, 6, &sound, "wav", &format!("http://{api}/api/stream?dst=cam"), true);
    feeding(api, "cam", 15).await;
    assert_eq!(probe_codecs(&tools, &format!("rtsp://{rtsp}/cam")).await, ["pcm_s16be"]);
    assert!(finished(sender).await.0);
    let video = ["-an", "-c:v", "libx265", "-preset", "ultrafast", "-g", "25", "-pix_fmt", "yuv420p"];
    let sender = push(&tools, 8, &video, "hevc", &format!("http://{api}/api/stream?dst=other"), true);
    feeding(api, "other", 20).await;
    assert_eq!(probe_codecs(&tools, &format!("rtsp://{rtsp}/other")).await, ["hevc"]);
    assert!(finished(sender).await.0);
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn motion_jpeg_pushes_in_both_framings_are_read_back_over_rtsp() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let app = App::start(&parse(&config(&tools, "")).unwrap().0, None).await.unwrap();
    let (api, rtsp) = (app.addresses().api, app.addresses().rtsp);
    // RTP/JPEG (RFC 2435) carries 4:2:0 pictures with the standard Huffman tables.
    let video = ["-an", "-c:v", "mjpeg", "-huffman", "default", "-pix_fmt", "yuvj420p", "-q:v", "5"];
    for (format, name) in [("mjpeg", "cam"), ("mpjpeg", "other")] {
        let sender = push(&tools, 6, &video, format, &format!("http://{api}/api/stream?dst={name}"), true);
        let found = feeding(api, name, 15).await;
        assert!(found["producers"][0]["medias"].to_string().contains("JPEG"), "{format}: {found}");
        assert_eq!(probe_codecs(&tools, &format!("rtsp://{rtsp}/{name}")).await, ["mjpeg"], "{format}");
        let (ok, said) = finished(sender).await;
        assert!(ok, "{format}: {said}");
    }
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn a_sender_is_told_why_it_was_refused() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    // Off by default: 403 naming the key.
    let off = config(&tools, "").replace("  allow_ingest: true\n", "");
    let app = App::start(&parse(&off).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let refused =
        Request::new("POST", "/api/stream.ts?dst=cam").auth(USER, PASS).body("video/mp2t", b"").send(api).await;
    assert_eq!(refused.status, 403);
    assert!(refused.text().contains("api.allow_ingest"), "{}", refused.text());
    assert!(app.shutdown().await);

    let app = App::start(&parse(&config(&tools, "")).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    // The API's credential, like every write route.
    let anonymous = Request::new("POST", "/api/stream.ts?dst=cam").body("video/mp2t", b"").send(api).await;
    assert_eq!(anonymous.status, 401);
    // go2rtc's words for a stream that does not exist.
    let missing =
        Request::new("POST", "/api/stream.ts?dst=nowhere").auth(USER, PASS).body("video/mp2t", b"").send(api).await;
    assert_eq!((missing.status, missing.text().as_str()), (404, "stream not found"));
    let none = Request::new("POST", "/api/stream?dst=").auth(USER, PASS).body("video/mp2t", b"").send(api).await;
    assert_eq!(none.status, 404);
    // Bytes that are no media: told so, not stored.
    let junk = vec![0x5Au8; 4096];
    let bad = Request::new("POST", "/api/stream?dst=cam")
        .auth(USER, PASS)
        .body("application/octet-stream", &junk)
        .send(api)
        .await;
    assert_eq!(bad.status, 400, "{}", bad.text());
    let none_left = listing(api, "cam").await;
    assert!(none_left["sources"][0].get("publisher").is_none(), "{none_left}");
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn a_second_push_replaces_the_first_and_the_first_is_told() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let app = App::start(&parse(&config(&tools, "")).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let url = format!("http://{api}/api/stream.ts?dst=cam");
    let first = push(&tools, 20, H264_AAC, "mpegts", &url, true);
    feeding(api, "cam", 15).await;
    let second = push(&tools, 4, H264_AAC, "mpegts", &url, true);
    // The first ends (its response is a 409) before its 20 s are up.
    let began = Instant::now();
    let (ok, said) = finished(first).await;
    assert!(!ok && began.elapsed() < Duration::from_secs(12), "the first push is cut: ok {ok}, said {said:?}");
    assert!(finished(second).await.0);
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn a_body_that_goes_quiet_ends_the_push() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let app = App::start(&parse(&config(&tools, "")).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let _ = read_chunked;
    let head = format!(
        "POST /api/stream.ts?dst=cam HTTP/1.1\r\nHost: x\r\nAuthorization: Basic {}\r\nTransfer-Encoding: chunked\r\n\r\n",
        base64_of(&format!("{USER}:{PASS}"))
    );
    let mut socket = tokio::net::TcpStream::connect(api).await.unwrap();
    tokio::io::AsyncWriteExt::write_all(&mut socket, head.as_bytes()).await.unwrap();
    // One TS packet of padding, then nothing: the stream is not media yet and the sender is silent.
    let packet = [0x47u8, 0x1F, 0xFF, 0x10].iter().copied().chain(std::iter::repeat_n(0xFF, 184)).collect::<Vec<u8>>();
    let chunk = format!("{:x}\r\n", packet.len());
    tokio::io::AsyncWriteExt::write_all(&mut socket, chunk.as_bytes()).await.unwrap();
    tokio::io::AsyncWriteExt::write_all(&mut socket, &packet).await.unwrap();
    tokio::io::AsyncWriteExt::write_all(&mut socket, b"\r\n").await.unwrap();
    let began = Instant::now();
    let mut answer = Vec::new();
    tokio::time::timeout(Duration::from_secs(40), tokio::io::AsyncReadExt::read_to_end(&mut socket, &mut answer))
        .await
        .expect("the server ended the push")
        .unwrap();
    let said = String::from_utf8_lossy(&answer);
    assert!(said.starts_with("HTTP/1.1 4"), "{said}");
    assert!(began.elapsed() < Duration::from_secs(25), "ended after {:?}", began.elapsed());
    assert!(app.shutdown().await);
}

/// go2rtc 1.9.15 receiving the same push, for the record: the time to its
/// first track, and what its response says when the push ends.
#[tokio::test]
async fn go2rtc_receiving_the_same_push_is_the_peer() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let [api, rtsp, webrtc] = [free_tcp_port(), free_tcp_port(), free_tcp_port()];
    let dir = temp_dir("ingest-peer");
    let config = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\nstreams:\n  cam:\n"
    );
    std::fs::write(dir.join("go2rtc.yaml"), config).unwrap();
    let log = std::fs::File::create(dir.join("go2rtc.log")).unwrap();
    let mut peer = Command::new(&tools.go2rtc)
        .arg("-config")
        .arg(dir.join("go2rtc.yaml"))
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    while tokio::net::TcpStream::connect(("127.0.0.1", api)).await.is_err() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let started = Instant::now();
    let sender = push(&tools, 4, H264_AAC, "mpegts", &format!("http://127.0.0.1:{api}/api/stream.ts?dst=cam"), false);
    let address = SocketAddr::from(([127, 0, 0, 1], api));
    let first = loop {
        let found = Request::new("GET", "/api/streams?src=cam").send(address).await.json();
        if found["producers"].as_array().is_some_and(|p| !p.is_empty()) {
            break started.elapsed();
        }
        assert!(started.elapsed() < Duration::from_secs(20), "go2rtc never showed a producer: {found}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let (ok, said) = finished(sender).await;
    eprintln!("go2rtc 1.9.15 took a stream.ts push: a producer after {first:?}, the push ended ok {ok}, said {said:?}");
    let _ = peer.kill().await;
    remove_dir(&dir).await;
}
