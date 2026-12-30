//! A slate under hostile use (F24B3): many viewers coming and going, a camera
//! whose parameter set cannot be used, the streams route hammered while a
//! viewer reads, the maintenance slate given bad text, the generator limit, an
//! oversized slate file, a reader that never reads, and a stream deleted while
//! its camera comes back.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use common::lying::{Shape, lying_camera, sps};
use common::raw::base64_of;
use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::Command;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";

/// The configuration: `streams` (name, source) and the `always_available:` section.
fn configuration(streams: &[(&str, &str)], always: &str) -> String {
    let streams: String = streams.iter().map(|(name, source)| format!("  {name}: \"{source}\"\n")).collect();
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         streams:\n{streams}{always}"
    )
}

/// A camera that is not there: a port nothing listens on, refused at once.
fn dead_camera() -> String {
    format!("rtsp://127.0.0.1:{}/cam", free_tcp_port())
}

async fn start(streams: &[(&str, &str)], always: &str) -> App {
    let _ = tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_writer(std::io::stderr).try_init();
    App::start(&parse(&configuration(streams, always)).unwrap().0, None).await.unwrap()
}

/// `GET /api/stream.ts?src=<name>` on a fresh connection, the head read.
async fn open(api: SocketAddr, name: &str) -> Option<TcpStream> {
    let mut stream = TcpStream::connect(api).await.ok()?;
    let auth = base64_of(&format!("{USER}:{PASS}"));
    let request = format!("GET /api/stream.ts?src={name} HTTP/1.1\r\nHost: x\r\nAuthorization: Basic {auth}\r\n\r\n");
    stream.write_all(request.as_bytes()).await.ok()?;
    let mut head = [0u8; 12];
    tokio::time::timeout(Duration::from_secs(10), stream.read_exact(&mut head)).await.ok()?.ok()?;
    head.starts_with(b"HTTP/1.1 200").then_some(stream)
}

/// Bytes read from `stream` in `for_`.
async fn read_for(stream: &mut TcpStream, for_: Duration) -> usize {
    let deadline = tokio::time::Instant::now() + for_;
    let (mut total, mut buffer) = (0, [0u8; 16 * 1024]);
    while let Ok(Ok(n)) = tokio::time::timeout_at(deadline, stream.read(&mut buffer)).await {
        if n == 0 {
            break;
        }
        total += n;
    }
    total
}

/// Whether the listing says a slate runs on `name`.
async fn slate_runs(api: SocketAddr, name: &str) -> bool {
    let reply = Request::new("GET", &format!("/api/streams?src={name}")).auth(USER, PASS).send(api).await;
    reply.status == 200 && reply.json()["sources"][0]["slate"]["active"] == true
}

/// Waits (10 s at most) until the runtime has `at_most` tasks, and says how many it has.
async fn settle(at_most: usize) -> usize {
    let tasks = || tokio::runtime::Handle::current().metrics().num_alive_tasks();
    let deadline = Instant::now() + Duration::from_secs(10);
    while tasks() > at_most && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tasks()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn five_hundred_viewers_of_a_slate_come_and_go_and_leave_nothing_behind() {
    let app = start(&[("cam", &dead_camera())], "always_available:\n  streams:\n    cam: {connect_ms: 100}\n").await;
    let api = app.addresses().api;
    let mut keeper = open(api, "cam").await.expect("the first viewer");
    assert!(read_for(&mut keeper, Duration::from_secs(2)).await > 188, "no slate reaches the first viewer");
    assert!(slate_runs(api, "cam").await, "the listing does not say the slate runs");
    tokio::time::sleep(Duration::from_secs(1)).await;
    let before = tokio::runtime::Handle::current().metrics().num_alive_tasks();

    let started = Instant::now();
    let mut served = 0;
    // Fifteen at a time: one address is given sixteen of these responses at once, the keeper's included.
    for round in 0..34 {
        let batch: Vec<_> = (0..if round == 33 { 5 } else { 15 })
            .map(|_| {
                tokio::spawn(async move {
                    let Some(mut viewer) = open(api, "cam").await else { return false };
                    read_for(&mut viewer, Duration::from_millis(150)).await > 0
                })
            })
            .collect();
        for viewer in batch {
            served += usize::from(viewer.await.unwrap());
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    eprintln!("500 viewers in {:?}, {served} served", started.elapsed());
    assert_eq!(served, 500, "every viewer is given the slate");
    assert!(read_for(&mut keeper, Duration::from_secs(1)).await > 0, "the first viewer was cut off");
    assert!(slate_runs(api, "cam").await);
    let after = settle(before + 4).await;
    assert!(after <= before + 4, "tasks grew from {before} to {after}");
    let reply = Request::new("GET", "/api/streams?src=cam").auth(USER, PASS).send(api).await;
    let listed = reply.json();
    assert_eq!(listed["consumers"].as_array().map(Vec::len), Some(1), "viewers who left are still listed: {listed}");
    assert_eq!(listed["sources"][0]["slate"]["runs"], 1, "one generator, run once: {listed}");
    drop(keeper);
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_generator_limit_holds_and_the_stream_beyond_it_is_as_without_a_section() {
    let always = "always_available:\n  max_active: 1\n  streams:\n    a: {connect_ms: 100}\n    b: {connect_ms: 100}\n";
    let (one, two) = (dead_camera(), dead_camera());
    let app = start(&[("a", &one), ("b", &two)], always).await;
    let api = app.addresses().api;
    let mut first = open(api, "a").await.expect("the first stream's slate");
    assert!(read_for(&mut first, Duration::from_secs(2)).await > 188);
    let beyond = open(api, "b").await;
    let got = match beyond {
        Some(mut viewer) => read_for(&mut viewer, Duration::from_secs(3)).await,
        None => 0,
    };
    assert_eq!(got, 0, "a second generator ran beyond max_active");
    assert!(slate_runs(api, "a").await);
    assert!(!slate_runs(api, "b").await);
    drop(first);
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_streams_route_is_hammered_while_a_viewer_reads_a_slate() {
    let camera = dead_camera();
    let app = start(&[("cam", &camera)], "always_available:\n  streams:\n    cam: {connect_ms: 100}\n").await;
    let api = app.addresses().api;
    let mut first = open(api, "cam").await.expect("a viewer");
    assert!(read_for(&mut first, Duration::from_secs(2)).await > 188);
    drop(first);
    let before = tokio::runtime::Handle::current().metrics().num_alive_tasks();
    let churn = tokio::spawn(async move {
        let started = Instant::now();
        let (mut sent, mut answered) = (0u32, 0u32);
        // 100 a second for 20 s, between two sources that are both away.
        while started.elapsed() < Duration::from_secs(20) {
            let source = if sent.is_multiple_of(2) { dead_camera() } else { camera.clone() };
            let path = format!("/api/streams?name=cam&src={source}");
            let reply = Request::new("PUT", &path).auth(USER, PASS).send(api).await;
            sent += 1;
            answered += u32::from(reply.status == 200);
            tokio::time::sleep_until((started + Duration::from_millis(10) * sent).into()).await;
        }
        (sent, answered)
    });
    // Viewers ask beside the changes. Each change replaces the source they would be given, so at this rate a viewer
    // may be answered with the refusal of a source that never started; what is held is that every one is answered,
    // and that the stream serves once the changes stop.
    let (mut read, mut viewers) = (0, 0);
    while !churn.is_finished() {
        if let Some(mut viewer) = open(api, "cam").await {
            viewers += 1;
            read += read_for(&mut viewer, Duration::from_millis(500)).await;
        }
    }
    let (sent, answered) = churn.await.unwrap();
    eprintln!("{sent} changes, {answered} answered 200, {viewers} viewers read {read} bytes beside them");
    assert_eq!(sent, answered, "a change was refused or failed");
    // The stream is still served, by the slate, whatever became of those viewers.
    let mut again = open(api, "cam").await.expect("a viewer after the churn");
    assert!(read_for(&mut again, Duration::from_secs(3)).await > 188, "no slate after the churn");
    drop(again);
    let after = settle(before + 4).await;
    assert!(after <= before + 4, "tasks grew from {before} to {after}");
    assert!(app.shutdown().await);
}

/// `text` percent-encoded for a query.
fn encoded(text: &str) -> String {
    text.bytes().map(|b| format!("%{b:02X}")).collect()
}

#[tokio::test]
async fn a_maintenance_slate_refuses_hostile_text_and_times() {
    let app = start(&[("cam", &dead_camera())], "always_available:\n  streams:\n    cam: {connect_ms: 100}\n").await;
    let api = app.addresses().api;
    let post = async |query: String| {
        Request::new("POST", &format!("/api/slate?src=cam&{query}")).auth(USER, PASS).send(api).await.status
    };
    assert_eq!(post(format!("text={}", "a".repeat(100 * 1024))).await / 100, 4, "100 KB of text");
    for hostile in ["\u{0}", "\u{7}", "\r\nSet-Cookie: x", "\u{1b}[2J"] {
        assert_eq!(post(format!("text={}", encoded(hostile))).await, 400, "control characters {hostile:?}");
    }
    assert_eq!(post(format!("text={}", encoded(&"\u{1F600}".repeat(256)))).await, 400, "256 emoji are 1024 bytes");
    for lasts in ["0", "-1", "86401", "99999999999999999999", "1e3"] {
        assert_eq!(post(format!("for={lasts}")).await, 400, "for={lasts}");
    }
    let reply = Request::new("GET", "/api/streams?src=cam").auth(USER, PASS).send(api).await;
    assert!(
        reply.json()["sources"][0]["slate"]["forced"].is_null(),
        "a refused request left a slate: {}",
        reply.text()
    );
    // The bound itself is taken: 64 emoji are 256 bytes.
    assert_eq!(post(format!("text={}&for=60", encoded(&"\u{1F600}".repeat(64)))).await, 200);
    let mut viewer = open(api, "cam").await.expect("a viewer of the maintenance slate");
    assert!(read_for(&mut viewer, Duration::from_secs(3)).await > 188);
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn a_slate_file_over_the_limit_is_refused_before_it_is_read() {
    let dir = temp_dir("slate-file");
    let path = dir.join("huge.mp4");
    // A length with nothing written: 1 GiB that would take seconds to read.
    std::fs::File::create(&path).unwrap().set_len(1 << 30).unwrap();
    let file = path.display().to_string().replace('\\', "/");
    let text = configuration(
        &[("cam", &dead_camera())],
        &format!("always_available:\n  file: \"{file}\"\n  streams:\n    cam:\n"),
    );
    let started = Instant::now();
    // The files of the section are read as the server starts, so that is what refuses it.
    let refused = match App::start(&parse(&text).unwrap().0, None).await {
        Err(error) => error.to_string(),
        Ok(_) => panic!("a server started with a 1 GiB slate file"),
    };
    assert!(started.elapsed() < Duration::from_secs(2), "it was read before it was refused");
    assert!(refused.contains("always_available"), "{refused}");
    remove_dir(&dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reader_that_never_reads_does_not_hold_back_the_others() {
    let app = start(&[("cam", &dead_camera())], "always_available:\n  streams:\n    cam: {connect_ms: 100}\n").await;
    let api = app.addresses().api;
    let stuck = open(api, "cam").await.expect("the slow viewer");
    let mut other = open(api, "cam").await.expect("the other viewer");
    assert!(read_for(&mut other, Duration::from_secs(2)).await > 188);
    for second in 0..10 {
        assert!(read_for(&mut other, Duration::from_secs(1)).await > 0, "nothing in second {second}");
    }
    drop(stuck);
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_camera_whose_parameter_set_cannot_be_used_gets_a_slate_of_a_size_that_can() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let whole = sps(66, 30, (80, 45), Shape::Plain);
    let cameras = [
        ("oversize", sps(66, 52, (4096, 4096), Shape::Plain)),
        ("level0", sps(66, 0, (80, 45), Shape::Plain)),
        ("interlaced", sps(77, 30, (80, 23), Shape::Interlaced)),
        ("yuv444", sps(244, 30, (80, 45), Shape::Yuv444)),
        ("tenbits", sps(110, 30, (80, 45), Shape::TenBits)),
        ("poc1", sps(77, 30, (80, 45), Shape::PocOne)),
        ("truncated", whole[..4].to_vec()),
    ];
    let mut streams = Vec::new();
    for (name, set) in cameras {
        streams.push((name, lying_camera(set).await));
    }
    let listed: Vec<(&str, &str)> = streams.iter().map(|(name, url)| (*name, url.as_str())).collect();
    let section: String = streams.iter().map(|(name, _)| format!("    {name}:\n")).collect();
    let app = start(&listed, &format!("always_available:\n  streams:\n{section}")).await;
    for (name, _) in &streams {
        let url = format!("rtsp://{}/{name}", app.addresses().rtsp);
        // The first read may still find the camera "there"; the pictures decoded are the slate's.
        let decoded = Command::new(&tools.ffmpeg)
            .args(["-v", "error", "-xerror", "-rtsp_transport", "tcp", "-i", &url])
            .args(["-an", "-frames:v", "10", "-f", "null", "-"])
            .kill_on_drop(true)
            .output();
        let decoded = tokio::time::timeout(Duration::from_secs(40), decoded).await.expect(name).unwrap();
        assert!(decoded.status.success(), "{name}: {}", String::from_utf8_lossy(&decoded.stderr));
        let shown = probe(&tools, &url).await;
        eprintln!("{name}: {shown}");
        let size: Vec<u32> = shown.split(',').skip(1).filter_map(|v| v.trim().parse().ok()).collect();
        let [width, height] = size[..] else { panic!("{name}: {shown}") };
        assert!(shown.starts_with("h264,"), "{name}: {shown}");
        assert!((16..=8192).contains(&width) && (16..=4320).contains(&height), "{name}: {shown}");
    }
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_deleted_as_its_camera_comes_back_ends_its_readers_and_leaves_no_task() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let mut camera = FakeCamera::start_with_sound(&tools).await;
    let url = camera.url("with_sound");
    let app = start(&[("cam", &url)], "always_available:\n  streams:\n    cam:\n").await;
    let api = app.addresses().api;
    let idle = tokio::runtime::Handle::current().metrics().num_alive_tasks();
    let mut viewer = open(api, "cam").await.expect("a viewer of the camera");
    assert!(read_for(&mut viewer, Duration::from_secs(3)).await > 100_000);
    camera.go_away().await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !slate_runs(api, "cam").await {
        read_for(&mut viewer, Duration::from_millis(200)).await;
        assert!(Instant::now() < deadline, "no slate within 30 s of the camera going away");
    }
    camera.come_back(&tools).await;
    // The camera is back and the hand-over may be anywhere in its course.
    read_for(&mut viewer, Duration::from_millis(500)).await;
    let reply = Request::new("DELETE", "/api/streams?src=cam").auth(USER, PASS).send(api).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    // The body ends with the last chunk (the connection itself may stay open for another request).
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        let (mut tail, mut buffer) = (Vec::new(), [0u8; 16 * 1024]);
        while let Ok(n @ 1..) = viewer.read(&mut buffer).await {
            tail.extend_from_slice(&buffer[..n]);
            if tail.ends_with(b"0\r\n\r\n") {
                return;
            }
            tail.drain(..tail.len().saturating_sub(8));
        }
    })
    .await;
    assert!(ended.is_ok(), "the viewer of a deleted stream was not ended");
    drop(viewer);
    let after = settle(idle + 4).await;
    assert!(after <= idle + 4, "tasks grew from {idle} to {after}");
    camera.stop().await;
    assert!(app.shutdown().await);
}
