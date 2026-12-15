//! `GET /api/stream.aac` on the running server, the real path (F14 TSOUT1):
//! go2rtc and FFmpeg as the camera (H.264 and AAC, 16 kHz mono), oxrtc in
//! process, and FFmpeg's own HTTP client reading the URL a user gives VLC,
//! ffplay or an `<audio>`. Its ADTS frames are the camera's AAC access units
//! as they came (each found, byte for byte, in what FFmpeg reads of the same
//! stream over RTSP), FFmpeg decodes it with no error to the duration asked,
//! ten readers read it at once, and go2rtc 1.9.15's `stream.aac` of the same
//! camera is the peer: the same codec parameters in its headers, the same
//! ADTS profile, rate and channels. Skipped (and passed) when FFmpeg or go2rtc
//! is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::collections::HashSet;
use std::net::SocketAddr;
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::Command;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";

fn url(api: SocketAddr, path: &str) -> String {
    format!("http://{USER}:{PASS}@{api}{path}")
}

/// The ADTS frames of `bytes`, each with its header: the syncword and a
/// length that fits, to the last whole frame. Panics on bytes that are not.
fn adts_frames(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let mut at = 0;
    while at + 7 <= bytes.len() {
        let head = &bytes[at..at + 7];
        assert_eq!((head[0], head[1] & 0xF6), (0xFF, 0xF0), "an ADTS syncword at {at}");
        let length = ((usize::from(head[3]) & 3) << 11) | (usize::from(head[4]) << 3) | (usize::from(head[5]) >> 5);
        assert!(length > 7, "a frame length at {at}");
        if at + length > bytes.len() {
            break;
        }
        frames.push(bytes[at..at + length].to_vec());
        at += length;
    }
    frames
}

/// What ffprobe reads of `url`'s one audio stream.
async fn probe_audio(tools: &Tools, url: &str) -> Value {
    let output = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-select_streams", "a", "-show_entries"])
        .args(["stream=codec_name,profile,sample_rate,channels:format=format_name"])
        .args(["-of", "json", url])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "ffprobe: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

/// `ffmpeg` copying the audio of `input` to an ADTS file for `seconds`, its
/// errors (decoded as well, `-xerror`: any is a failure).
async fn copy_adts(tools: &Tools, input: &str, seconds: u32, out: &std::path::Path, decode: bool) -> String {
    let mut command = Command::new(&tools.ffmpeg);
    command.args(["-hide_banner", "-v", "error", "-xerror"]);
    if input.starts_with("rtsp") {
        command.args(["-rtsp_transport", "tcp"]);
    }
    command.args(["-i", input, "-map", "0:a", "-t", &seconds.to_string(), "-c", "copy", "-f", "adts", "-y"]);
    command.arg(out);
    if decode {
        command.args(["-map", "0:a", "-f", "null", "-"]);
    }
    let output = command.stdin(Stdio::null()).output().await.unwrap();
    let errors = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if output.status.success() { errors } else { format!("exit {:?}: {errors}", output.status.code()) }
}

/// `ffmpeg` copying the audio of an RTSP stream to an ADTS file for
/// `seconds`: whether it exited well, and the tail of what it logged.
///
/// `-copyinkf`: FFmpeg 7.1 marks no AAC packet it reads over RTSP as a
/// keyframe, and a stream copy waits for one, so it writes nothing and exits
/// 0 (measured with Debian 13's 7.1.5, from go2rtc 1.9.15's RTSP server as
/// from oxrtc's). The option copies what comes before a keyframe.
async fn tap_adts(tools: &Tools, input: &str, seconds: u32, out: &std::path::Path) -> (bool, String) {
    let output = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-v", "info", "-rtsp_transport", "tcp", "-i", input])
        .args(["-map", "0:a", "-t", &seconds.to_string(), "-c", "copy", "-copyinkf", "-f", "adts", "-y"])
        .arg(out)
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    let lines: Vec<&str> = log.lines().collect();
    (output.status.success(), lines[lines.len().saturating_sub(40)..].join("\n"))
}

/// One reader over a raw socket: its request, the response head and the
/// chunked body's bytes for `seconds` or until the server ends it; the API's
/// credential sent when `credential` (go2rtc's API wants none).
async fn read_chunked(addr: SocketAddr, path: String, seconds: u64, credential: bool) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let auth = if credential {
        format!("Authorization: Basic {}\r\n", base64_of(&format!("{USER}:{PASS}")))
    } else {
        String::new()
    };
    let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\n{auth}\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    let mut buffer = [0u8; 8192];
    while let Ok(Ok(n)) = tokio::time::timeout_at(deadline, stream.read(&mut buffer)).await {
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..n]);
    }
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("a response head") + 4;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    // Un-chunk what came (the last chunk may be cut by the deadline).
    let mut body = Vec::new();
    let mut rest = &raw[split..];
    while let Some(end) = rest.windows(2).position(|w| w == b"\r\n") {
        let size = usize::from_str_radix(std::str::from_utf8(&rest[..end]).unwrap().trim(), 16).unwrap();
        if size == 0 || rest.len() < end + 2 + size + 2 {
            break;
        }
        body.extend_from_slice(&rest[end + 2..end + 2 + size]);
        rest = &rest[end + 2 + size + 2..];
    }
    (head, body)
}

/// Time from the request to the first byte of the body (and to the head), on
/// a fresh connection: what a player waits before its first sound.
async fn first_byte(addr: SocketAddr, path: &str, credential: bool) -> (Duration, Duration) {
    let started = Instant::now();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let auth = if credential {
        format!("Authorization: Basic {}\r\n", base64_of(&format!("{USER}:{PASS}")))
    } else {
        String::new()
    };
    stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n{auth}\r\n").as_bytes()).await.unwrap();
    let (mut raw, mut head_at) = (Vec::new(), None);
    let mut buffer = [0u8; 8192];
    let limit = Duration::from_secs(10);
    while started.elapsed() < limit {
        let Ok(Ok(n)) = tokio::time::timeout(limit, stream.read(&mut buffer)).await else { break };
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..n]);
        if head_at.is_none() && raw.windows(4).any(|w| w == b"\r\n\r\n") {
            head_at = Some(started.elapsed());
        }
        if let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n")
            && raw.len() > split + 4 + 16
        {
            return (head_at.unwrap_or_default(), started.elapsed());
        }
    }
    (head_at.unwrap_or_default(), started.elapsed())
}

fn base64_of(text: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = text.as_bytes();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[tokio::test]
async fn ffmpeg_reads_stream_aac_which_is_the_cameras_aac_as_it_came() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_aac(&tools).await;
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  sound: \"{}\"\n  silent: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("with_sound"),
        camera.url("h264"),
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let addresses = app.addresses();
    let (api, rtsp) = (addresses.api, addresses.rtsp);
    let dir = temp_dir("stream-aac");

    // What the stream carries, as ffprobe reads the ADTS: AAC-LC, 16 kHz, mono.
    let aac = url(api, "/api/stream.aac?src=sound");
    let probed = probe_audio(&tools, &aac).await;
    assert_eq!(probed["format"]["format_name"], "aac", "{probed}");
    let audio = &probed["streams"][0];
    assert_eq!(
        (&audio["codec_name"], &audio["sample_rate"], &audio["channels"]),
        (&"aac".into(), &"16000".into(), &1.into())
    );
    assert_eq!(audio["profile"], "LC");

    // The same stream over RTSP, read for 12 s from before the HTTP reads
    // begin to after they end: its access units are the reference.
    let tap_path = dir.join("tap.aac");
    let tap_url = format!("rtsp://{rtsp}/sound");
    let tap = {
        let (tools, path) = (tools.clone(), tap_path.clone());
        tokio::spawn(async move { tap_adts(&tools, &tap_url, 12, &path).await })
    };
    tokio::time::sleep(Duration::from_secs(2)).await;

    // FFmpeg decodes five seconds of it, with no error.
    let began = Instant::now();
    let five = dir.join("five.aac");
    let errors = copy_adts(&tools, &url(api, "/api/stream.aac?src=sound&duration=5"), 30, &five, true).await;
    assert_eq!(errors, "", "FFmpeg decodes it with no error");
    assert!(began.elapsed() < Duration::from_secs(12), "the response ended on its duration: {:?}", began.elapsed());
    let frames = adts_frames(&std::fs::read(&five).unwrap());
    // 16 kHz in frames of 1024: 15.6 a second, five seconds of them.
    assert!((74..=83).contains(&frames.len()), "five seconds of AAC: {} frames", frames.len());

    // Ten readers at once, each a run of whole frames; a reader that leaves
    // early takes nothing of the others'.
    let mut readers = Vec::new();
    for i in 0..10u64 {
        let seconds = if i == 0 { 1 } else { 3 };
        readers.push(tokio::spawn(read_chunked(api, "/api/stream.aac?src=sound".to_owned(), seconds, true)));
    }
    let mut seen: Vec<Vec<Vec<u8>>> = Vec::new();
    for reader in readers {
        let (head, body) = reader.await.unwrap();
        let head = head.to_ascii_lowercase();
        assert!(head.starts_with("http/1.1 200") && head.contains("content-type: audio/aac"), "{head}");
        assert!(head.contains("transfer-encoding: chunked") && !head.contains("content-length"), "{head}");
        seen.push(adts_frames(&body));
    }
    assert!(
        seen.iter().all(|f| f.len() >= 10),
        "every reader got frames: {:?}",
        seen.iter().map(Vec::len).collect::<Vec<_>>()
    );

    let (tap_ok, tap_log) = tap.await.unwrap();
    let tap_bytes = std::fs::read(&tap_path).unwrap();
    let reference: HashSet<Vec<u8>> = adts_frames(&tap_bytes).into_iter().collect();
    assert!(
        tap_ok && reference.len() > 150,
        "the RTSP tap (ok: {tap_ok}) read {} frames of {} bytes; FFmpeg said:\n{tap_log}",
        reference.len(),
        tap_bytes.len()
    );
    // Each frame of the HTTP reads, header and payload, is one the camera sent.
    let mut checked = 0;
    for frame in frames.iter().chain(seen.iter().flatten()) {
        assert!(reference.contains(frame), "a frame of {} bytes is not the camera's", frame.len());
        checked += 1;
    }
    assert!(checked > 200, "{checked} frames checked");

    // go2rtc 1.9.15 as the peer: its stream.aac of the same camera.
    let peer = SocketAddr::from(([127, 0, 0, 1], camera.api_port));
    let (head, body) = read_chunked(peer, "/api/stream.aac?src=with_sound".to_owned(), 3, false).await;
    let peer_frames = adts_frames(&body);
    assert!(head.to_ascii_lowercase().contains("content-type: audio/aac"), "go2rtc: {head}");
    assert!(peer_frames.len() >= 10, "go2rtc gave {} frames", peer_frames.len());
    assert_eq!(peer_frames[0][..3], frames[0][..3], "the same ADTS profile, rate and channels as go2rtc's");
    // The record: bytes a second over three seconds, and the wait before the
    // first sound (head, then first bytes of the body), each on a fresh
    // connection to a stream that has run for a while.
    let (_, ours) = read_chunked(api, "/api/stream.aac?src=sound".to_owned(), 3, true).await;
    let (_, theirs) = read_chunked(peer, "/api/stream.aac?src=with_sound".to_owned(), 3, false).await;
    let (our_head, our_first) = first_byte(api, "/api/stream.aac?src=sound", true).await;
    let (their_head, their_first) = first_byte(peer, "/api/stream.aac?src=with_sound", false).await;
    eprintln!(
        "stream.aac, a camera's AAC 16 kHz mono: oxrtc {} bytes in 3 s, head {our_head:?}, first bytes {our_first:?}; \
         go2rtc 1.9.15 {} bytes in 3 s, head {their_head:?}, first bytes {their_first:?}",
        ours.len(),
        theirs.len()
    );

    // A camera with no sound: a 404 that says what it carries, where go2rtc
    // answers 500 (measured here, and printed for the record).
    let reply = Request::new("GET", "/api/stream.aac?src=silent").auth(USER, PASS).send(api).await;
    assert_eq!(reply.status, 404, "{}", reply.text());
    assert!(reply.text().contains("no AAC track (it carries h264)"), "{}", reply.text());
    let (head, body) = read_chunked(peer, "/api/stream.aac?src=h264".to_owned(), 5, false).await;
    eprintln!(
        "go2rtc 1.9.15, a stream with no AAC: {} / {}",
        head.lines().next().unwrap_or(""),
        String::from_utf8_lossy(&body).trim()
    );
    camera.stop().await;
    remove_dir(&dir).await;
    assert!(app.shutdown().await);
}

/// Headless Edge plays the response in an `<audio>` element: its
/// `currentTime` advances with the wall clock, no error. Needs Edge and
/// Playwright (the openIVR frontend's): run by hand,
/// `cargo test -p oxrtc --test stream_aac -- --ignored`. The server answers
/// without a credential, which an element's address cannot carry.
#[tokio::test]
#[ignore = "needs headless Edge and Playwright (OXRTC_PLAYWRIGHT_FROM)"]
async fn edge_plays_stream_aac() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_aac(&tools).await;
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  allow_unauthenticated: true\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  sound: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("with_sound"),
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/api/tests/browser/stream_aac.mjs");
    let ours = Command::new("node")
        .arg(&script)
        .arg(format!("http://{api}/api/stream.aac?src=sound"))
        .arg("5")
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    let said = String::from_utf8_lossy(&ours.stdout).into_owned();
    eprintln!("oxrtc: {said}");
    assert!(ours.status.success(), "Edge did not play stream.aac: {said} {}", String::from_utf8_lossy(&ours.stderr));
    // go2rtc 1.9.15's, for the record.
    let theirs = Command::new("node")
        .arg(&script)
        .arg(format!("http://127.0.0.1:{}/api/stream.aac?src=with_sound", camera.api_port))
        .arg("5")
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    eprintln!("go2rtc: {}", String::from_utf8_lossy(&theirs.stdout));
    camera.stop().await;
    assert!(app.shutdown().await);
}
