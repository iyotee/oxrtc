//! `GET /api/stream.y4m` on the running server, the real path (F16 FFRAW3):
//! go2rtc and FFmpeg as the camera (H.264 1280x720), oxrtc in process, a real
//! FFmpeg decoding it per request, and FFmpeg's and ffprobe's own readers as the
//! client. What a request names (`format`, `fps`, `width`, `rotate`) is what the
//! file holds, its bytes walk as frames of the header's size, a client that goes
//! frees its place, the places are bounded, and a request over the bounds is a
//! 400 that names the key. Skipped (and passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::{Duration, Instant};

use base64::Engine as _;
use common::http::Request;
use common::raw::first_byte;
use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use oxrtc_ffmpeg::{Chroma, Frames, parse_y4m_header};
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

/// The file `body` holds: its header and the whole frames, each walked.
fn walked(body: &[u8]) -> (oxrtc_ffmpeg::Y4mHeader, u64) {
    let header = parse_y4m_header(body).expect("a YUV4MPEG2 header");
    let mut frames = Frames::after(&header);
    frames.feed(&body[header.length..]).expect("every frame is where the header says");
    (header, frames.done())
}

/// What `path` answers: the status line, and what `GET` read of the body in `seconds`.
/// The `seconds` run from the head, not from the request: a debug build on a loaded machine spends many
/// seconds starting FFmpeg, and the route answers only once the first bytes are checked.
async fn get(api: SocketAddr, path: &str, seconds: u64) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(api).await.unwrap();
    let credential = base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{PASS}"));
    let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\nAuthorization: Basic {credential}\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    let mut buffer = [0u8; 16384];
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    let mut head_end = None;
    while let Ok(Ok(n)) = tokio::time::timeout_at(deadline, stream.read(&mut buffer)).await {
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..n]);
        if head_end.is_none() {
            head_end = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|at| at + 4);
            if head_end.is_some() {
                deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
            }
        }
    }
    let split = head_end.expect("a response head");
    let status = String::from_utf8_lossy(&raw[..split]).lines().next().unwrap_or_default().to_owned();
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
    (status, body)
}

/// A reader that keeps its response open and says the status: not read, so the
/// place it holds stays held.
async fn hold(api: SocketAddr, path: &str) -> (u16, TcpStream) {
    let mut stream = TcpStream::connect(api).await.unwrap();
    let credential = base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{PASS}"));
    stream
        .write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\nAuthorization: Basic {credential}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let n = tokio::time::timeout(Duration::from_secs(40), stream.read(&mut byte)).await.expect("a head").unwrap();
        assert!(n > 0, "the head ended early: {}", String::from_utf8_lossy(&head));
        head.push(byte[0]);
    }
    let status = String::from_utf8_lossy(&head)[9..12].parse().unwrap();
    if status >= 500 {
        // What the server says of its own failure, for the log of a red run.
        let mut said = [0u8; 400];
        let n = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut said))
            .await
            .map_or(0, Result::unwrap_or_default);
        eprintln!("y4m: {status} says {:?}", String::from_utf8_lossy(&said[..n]));
    }
    (status, stream)
}

/// What ffprobe reads of the file at `url`, for `seconds` of it.
async fn probe(tools: &Tools, url: &str, seconds: u32) -> Value {
    let output = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-count_frames"])
        .args(["-read_intervals", &format!("%+{seconds}")])
        .args([
            "-show_entries",
            "stream=codec_name,pix_fmt,width,height,r_frame_rate,nb_read_frames:format=format_name",
        ])
        .args(["-of", "json", "-i", url])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(90), output).await.expect("ffprobe took 90 s").unwrap();
    assert!(output.status.success(), "ffprobe: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

async fn start(tools: &Tools, camera: &FakeCamera, extra_api: &str) -> App {
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n{extra_api}\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  cam: \"{}\"\n  silent: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("h264"),
        camera.url("h264"),
    );
    App::start(&parse(&text).unwrap().0, None).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_file_is_what_the_request_names_and_ffmpeg_and_ffprobe_read_it() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let app = start(&tools, &camera, "").await;
    let api = app.addresses().api;

    // The default: 4:2:0, a constant 15 a second (the camera's own is 25; its 1280x720 is under the bound).
    let (status, body) = get(api, "/api/stream.y4m?src=cam&width=640", 6).await;
    assert!(status.contains("200"), "{status}");
    let (header, frames) = walked(&body);
    assert_eq!((header.width, header.height, header.rate, header.chroma), (640, 360, (15, 1), Chroma::C420));
    // At most 15 a second whatever the camera sends (the upper bound is the rate); the lower bound only says pictures
    // flow: a debug build starting FFmpeg on a loaded machine spends seconds of the six before its first byte.
    assert!((8..=95).contains(&frames), "a 6 second read of 15 a second: {frames} frames");

    // Each format of go2rtc's raw/ templates is a frame size the header says.
    for (format, chroma, bytes) in [
        ("gray8", Chroma::Mono, 320 * 180),
        ("yuv420p", Chroma::C420, 320 * 180 * 3 / 2),
        ("yuv422p", Chroma::C422, 320 * 180 * 2),
        ("yuv444p", Chroma::C444, 320 * 180 * 3),
    ] {
        let path = format!("/api/stream.y4m?src=cam&format={format}&width=320&fps=10");
        let (_, body) = get(api, &path, 5).await;
        let (header, frames) = walked(&body);
        assert_eq!((header.width, header.height, header.rate, header.chroma), (320, 180, (10, 1), chroma), "{format}");
        assert_eq!(header.frame_len(), bytes, "{format}");
        assert!(frames >= 10, "{format}: {frames} frames");
    }

    // A turn and a bound on the pixels: the file's size is what the filters make.
    let (_, body) = get(api, "/api/stream.y4m?src=cam&format=gray8&rotate=90&width=320", 4).await;
    assert_eq!(walked(&body).0.width, 180);
    assert_eq!(walked(&body).0.height, 320);

    // `start=next` begins at the next keyframe, `start=cache` at the cached one; both are files.
    for start in ["next", "cache"] {
        let (_, body) = get(api, &format!("/api/stream.y4m?src=cam&format=gray8&width=160&start={start}"), 12).await;
        let (header, frames) = walked(&body);
        assert_eq!((header.width, header.chroma), (160, Chroma::Mono), "start={start}");
        assert!(frames >= 5, "start={start}: {frames} frames");
    }
    let reply = Request::new("GET", "/api/stream.y4m?src=cam&start=later").auth(USER, PASS).send(api).await;
    assert_eq!(reply.status, 400, "{}", reply.text());

    // FFmpeg's own reader and ffprobe's: the stream is a rawvideo y4m of the size asked.
    let probed = probe(&tools, &url(api, "/api/stream.y4m?src=cam&format=gray8&fps=10&width=320"), 3).await;
    let video = &probed["streams"][0];
    assert_eq!(probed["format"]["format_name"], "yuv4mpegpipe", "{probed}");
    assert_eq!(
        (&video["codec_name"], &video["pix_fmt"], &video["width"], &video["height"], &video["r_frame_rate"]),
        (&"rawvideo".into(), &"gray".into(), &320.into(), &180.into(), &"10/1".into()),
        "{probed}"
    );
    let decoded = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-v", "error", "-xerror", "-t", "2", "-i"])
        .arg(url(api, "/api/stream.y4m?src=cam&format=yuv420p&width=320"))
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(decoded.status.success(), "{}", String::from_utf8_lossy(&decoded.stderr));

    drop(app);
    camera.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_over_the_bounds_is_a_400_that_names_the_key_and_a_stream_with_no_picture_is_not_a_file() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let app = start(&tools, &camera, "  y4m_max_pixels: 100000\n  y4m_max_fps: 20\n").await;
    let api = app.addresses().api;
    for (query, says) in [
        ("fps=25", "api.y4m_max_fps"),
        ("fps=0", "api.y4m_max_fps"),
        ("format=rgb24", "yuv420p"),
        ("width=640&height=360", "api.y4m_max_pixels"),
    ] {
        let target = format!("/api/stream.y4m?src=cam&{query}");
        let reply = Request::new("GET", &target).auth(USER, PASS).send(api).await;
        assert_eq!(reply.status, 400, "{query}: {}", reply.text());
        assert!(reply.text().contains(says), "{query}: {}", reply.text());
    }
    // 640x360 is over 100000 pixels: the picture is scaled down to it, even sides, aspect kept.
    let (_, body) = get(api, "/api/stream.y4m?src=cam", 4).await;
    let (header, _) = walked(&body);
    assert!(header.pixels() <= 100_000 && header.width % 2 == 0 && header.height % 2 == 0, "{header:?}");
    assert!((header.width * 9).abs_diff(header.height * 16) <= 32, "aspect kept: {header:?}");
    // The default rate is the lower of 15 and the bound; 20 is allowed.
    assert_eq!(header.rate, (15, 1));
    let (_, body) = get(api, "/api/stream.y4m?src=cam&fps=20&format=gray8", 3).await;
    assert_eq!(walked(&body).0.rate, (20, 1));
    // No stream of that name: 404, as every route.
    let reply = Request::new("GET", "/api/stream.y4m?src=nothing").auth(USER, PASS).send(api).await;
    assert_eq!(reply.status, 404, "{}", reply.text());
    drop(app);
    camera.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_readers_of_one_address_are_served_and_a_new_one_at_once_after_one_goes() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let app = start(&tools, &camera, "").await;
    let api = app.addresses().api;
    let path = "/api/stream.y4m?src=cam&format=gray8&width=160";
    // Three readers from one address, as an analyser of three cameras is
    // (go2rtc serves any number); the refusals past the bound are
    // `y4m_places.rs`'s, without sixteen FFmpeg processes.
    let (a, first) = hold(api, path).await;
    let (b, second) = hold(api, path).await;
    let (c, third) = hold(api, path).await;
    assert_eq!((a, b, c), (200, 200, 200));
    // One goes: another reader is served within a second (the time is that of
    // the request that got it, sent after the first went; the file's own first
    // bytes come about 2 s later, which FFmpeg's start takes).
    drop(first);
    let gone = Instant::now();
    let mut again = None;
    while gone.elapsed() < Duration::from_secs(5) {
        let sent = gone.elapsed();
        let (status, stream) = hold(api, path).await;
        if status == 200 {
            again = Some((stream, sent));
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (_fourth, sent) = again.expect("the place is free again");
    eprintln!("y4m: a reader's place was taken again by a request sent {sent:?} after the first went");
    assert!(sent < Duration::from_secs(1), "{sent:?}");
    drop((second, third, _fourth));
    // The first bytes of the file: what a reader waits for.
    let (head, byte) = first_byte(api, "/api/stream.y4m?src=cam&format=gray8", true).await;
    eprintln!("y4m: head {head:?}, first byte {byte:?}");
    assert!(byte < Duration::from_secs(20));
    drop(app);
    camera.stop().await;
}
