//! The camera server and the two questions the path tests ask the binary.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::net::SocketAddr;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};

use crate::common::launch::{API_PASS, API_USER};
use crate::common::*;

pub async fn wait_for(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done().await {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub fn spawn(program: &Path, args: &[&str], dir: &Path) -> Child {
    Command::new(program)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap_or_else(|e| panic!("{} did not start: {e}", program.display()))
}

/// A camera server with `camera/1` and `camera/2`, FFmpeg publishing into
/// each. Its children die with the value.
pub struct Cameras {
    _children: Vec<Child>,
    pub rtsp: u16,
}

pub async fn cameras(tools: &Tools, mediamtx: Option<&Path>, dir: &Path) -> Cameras {
    let rtsp = free_tcp_port();
    let file = dir.join("camera.yaml");
    let server = if let Some(mediamtx) = mediamtx {
        let config = format!(
            "logLevel: warn\nrtspAddress: 127.0.0.1:{rtsp}\nrtspTransports: [tcp]\nrtmp: no\nhls: no\n\
             webrtc: no\nsrt: no\nmoq: no\npaths:\n  all_others:\n"
        );
        std::fs::write(&file, config).unwrap();
        spawn(mediamtx, &[file.to_str().unwrap()], dir)
    } else {
        let api = free_tcp_port();
        let config = format!(
            "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
             webrtc:\n  listen: \"\"\nsrtp:\n  listen: \"\"\nstreams:\n  camera/1:\n  camera/2:\n"
        );
        std::fs::write(&file, config).unwrap();
        spawn(&tools.go2rtc, &["-config", file.to_str().unwrap()], dir)
    };
    wait_for("the camera server listens", async || TcpStream::connect(("127.0.0.1", rtsp)).await.is_ok()).await;
    let mut children = vec![server];
    for n in 1..=2 {
        let url = format!("rtsp://127.0.0.1:{rtsp}/camera/{n}");
        let source = "testsrc2=size=640x360:rate=25";
        let mut args = vec!["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", source];
        args.extend(["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "25", "-bf", "0"]);
        args.extend(["-pix_fmt", "yuv420p", "-f", "rtsp", "-rtsp_transport", "tcp", &url]);
        children.push(spawn(&tools.ffmpeg, &args, dir));
        wait_for("the camera is published", async || {
            let seen = tokio::time::timeout(Duration::from_secs(5), codecs(tools, &url)).await;
            seen.is_ok_and(|seen| seen == "h264")
        })
        .await;
    }
    Cameras { _children: children, rtsp }
}

/// The names `GET /api/streams` lists.
pub async fn streams(api: SocketAddr) -> Vec<String> {
    let reply = Request::new("GET", "/api/streams").auth(API_USER, API_PASS).send(api).await;
    assert_eq!(reply.status, 200);
    reply.json().as_object().map(|map| map.keys().cloned().collect()).unwrap_or_default()
}

/// The status line of a `DESCRIBE` of `name`.
pub async fn describe(port: u16, name: &str) -> String {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("DESCRIBE rtsp://127.0.0.1:{port}/{name} RTSP/1.0\r\nCSeq: 1\r\n\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut answer = vec![0_u8; 256];
    let read = tokio::time::timeout(Duration::from_secs(20), socket.read(&mut answer)).await.unwrap().unwrap();
    String::from_utf8_lossy(&answer[..read]).lines().next().unwrap_or_default().to_owned()
}
