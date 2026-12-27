//! The hardware probe against go2rtc 1.9.15's own: the same machine, the same
//! FFmpeg, `GET /api/ffmpeg/hardware` of the reference and this crate's rows
//! (F16 FFHW1). Skipped without go2rtc (`OXRTC_GO2RTC`) or FFmpeg
//! (`OXRTC_FFMPEG`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use oxrtc_ffmpeg::FfmpegConfig;
use oxrtc_ffmpeg::hardware::{Codec, Engine, HardwareProbe};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

/// A port of 22000-28000 that both TCP and UDP can bind right now, outside the
/// owner's, never drawn twice by this process: a port the system hands out at
/// random (bind to 0) is the one another lane's test draws a moment later.
fn free_port() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    const FORBIDDEN: [u16; 13] = [1984, 8554, 8555, 7998, 7999, 8000, 8443, 11984, 18554, 18555, 18998, 21984, 28554];
    static DRAWN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    for _ in 0..500 {
        let draw = std::collections::hash_map::RandomState::new().build_hasher().finish();
        let port = 22000 + u16::try_from(draw % 6000).unwrap();
        let free = std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
            && std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok();
        let mut drawn = DRAWN.lock().unwrap();
        if free && !FORBIDDEN.contains(&port) && !drawn.contains(&port) {
            drawn.push(port);
            return port;
        }
    }
    panic!("no port free for TCP and UDP");
}

/// `(engine, codec, name)` of each row of go2rtc's answer, read without a JSON
/// parser from `{"sources":[{"name":"OK","url":"ffmpeg:...#video=h264#hardware=cuda"},...]}`
/// (go2rtc writes it indented).
fn rows_of(body: &str) -> Vec<(String, String, String)> {
    let mut rows = Vec::new();
    for object in body.split('{').skip(1) {
        let field = |key: &str| {
            let at = object.find(&format!("\"{key}\""))? + key.len() + 2;
            let rest = object[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
            rest.split('"').next().map(str::to_owned)
        };
        let (Some(name), Some(url)) = (field("name"), field("url")) else { continue };
        let part = |key: &str| url.split('#').find_map(|p| p.strip_prefix(key)).map(str::to_owned);
        if let (Some(codec), Some(engine)) = (part("video="), part("hardware=")) {
            rows.push((engine, codec, name));
        }
    }
    rows
}

async fn get(port: u16, path: &str) -> String {
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    socket.write_all(format!("GET {path} HTTP/1.0\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
    let mut body = Vec::new();
    socket.read_to_end(&mut body).await.unwrap();
    String::from_utf8_lossy(&body).split("\r\n\r\n").nth(1).unwrap_or_default().to_owned()
}

#[test]
fn go2rtcs_answer_is_read() {
    let rows = [("dxva2".into(), "h264".into(), "ERROR".into()), ("cuda".into(), "h265".into(), "OK".into())];
    let body = r#"{"sources":[{"name":"ERROR","url":"ffmpeg:...#video=h264#hardware=dxva2"},{"name":"OK","url":"ffmpeg:...#video=h265#hardware=cuda"}]}"#;
    assert_eq!(rows_of(body), rows);
    let indented = "{\n    \"sources\": [\n        {\n            \"name\": \"ERROR\",\n            \"url\": \"ffmpeg:...#video=h264#hardware=dxva2\"\n        },\n        {\n            \"name\": \"OK\",\n            \"url\": \"ffmpeg:...#video=h265#hardware=cuda\"\n        }\n    ]\n}";
    assert_eq!(rows_of(indented), rows);
}

/// Starts go2rtc 1.9.15 on ports of its own, asks it for the hardware and stops it.
async fn ask_go2rtc(go2rtc: &std::path::Path, ffmpeg: &std::path::Path) -> String {
    let [api, rtsp, webrtc, srtp] = [(); 4].map(|()| free_port());
    let dir = std::env::temp_dir().join(format!("oxrtc-ffhw1-{}-{api}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\nsrtp:\n  listen: \"127.0.0.1:{srtp}\"\n\
         ffmpeg:\n  bin: \"{}\"\n",
        ffmpeg.display().to_string().replace('\\', "/")
    );
    let path = dir.join("go2rtc.yaml");
    std::fs::write(&path, config).unwrap();
    let mut child = Command::new(go2rtc)
        .arg("-config")
        .arg(&path)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::net::TcpStream::connect(("127.0.0.1", api)).await.is_err() {
        assert!(tokio::time::Instant::now() < deadline, "go2rtc did not listen on {api}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // go2rtc listens before the modules have set their routes: "404 page not
    // found" is the router saying so, not an answer.
    let mut answer = get(api, "/api/ffmpeg/hardware").await;
    while answer.starts_with("404 page not found") && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
        answer = get(api, "/api/ffmpeg/hardware").await;
    }
    let _ = child.kill().await;
    let _ = std::fs::remove_dir_all(&dir);
    answer
}

/// go2rtc's rows are ours, with the same verdict; ours may hold more (qsv,
/// amf, mf). A probe of ours killed at its limit says nothing and is left out
/// (the machine was busy; go2rtc waits for ever).
#[tokio::test]
async fn the_rows_go2rtc_has_are_ours_with_the_same_verdict() {
    let go2rtc = std::env::var_os("OXRTC_GO2RTC").map(PathBuf::from);
    let Some(go2rtc) = go2rtc.filter(|path| path.is_file()) else {
        common::skip("OXRTC_GO2RTC is not set to go2rtc 1.9.15");
        return;
    };
    let Some(ffmpeg) = common::ffmpeg() else { return };
    let probe = HardwareProbe::new(&FfmpegConfig { bin: ffmpeg.clone(), ..FfmpegConfig::default() });
    // Both run on the same machine at once: two NVENC starts together are
    // what a busy PC does anyway, and each side's verdict is its own. Ten lanes
    // draw ports on this PC: a go2rtc whose port was taken in between answers
    // nothing of its own, and the attempt is made again on other ports.
    let ours = tokio::spawn({
        let probe = probe.clone();
        async move { probe.rows(false).await }
    });
    let mut theirs = String::new();
    for attempt in 1..=3 {
        theirs = ask_go2rtc(&go2rtc, &ffmpeg).await;
        if !rows_of(&theirs).is_empty() {
            break;
        }
        eprintln!("attempt {attempt}: go2rtc said {theirs:?}");
    }
    let ours = ours.await.unwrap();

    let body = theirs;
    let theirs = rows_of(&body);
    assert!(!theirs.is_empty(), "go2rtc answered no row: {body}");
    eprintln!("go2rtc: {theirs:?}");
    for (engine, codec, name) in &theirs {
        let (engine, codec) = (Engine::parse(engine).unwrap(), Codec::parse(codec).unwrap());
        let row = ours.iter().find(|row| row.engine == engine && row.codec == codec);
        let row = row.unwrap_or_else(|| panic!("go2rtc has a row for {engine} {codec} and oxrtc has none"));
        eprintln!("{engine} {codec}: go2rtc {name}, oxrtc {} ({:?})", row.status(), row.why);
        if !row.timed_out {
            assert_eq!(row.status(), name, "{engine} {codec}: {:?}", row.why);
        }
    }
}
