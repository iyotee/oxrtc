//! The built binary's RTMP listener (`rtmp.listen`, SRV3): bound with the
//! others, reported by `GET /api`, bound again by `POST /api/restart`, and
//! absent unless the file asks. Needs no camera, FFmpeg or go2rtc.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::time::Duration;

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The plain handshake of an RTMP client: `S0`, `S1` and `S2` come back.
async fn handshake(port: u16) -> TcpStream {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut hello = vec![0u8; 1537];
    hello[0] = 3;
    socket.write_all(&hello).await.unwrap();
    let mut answer = vec![0u8; 3073];
    tokio::time::timeout(Duration::from_secs(10), socket.read_exact(&mut answer)).await.unwrap().unwrap();
    assert_eq!(answer[0], 3);
    socket.write_all(&answer[1..1537]).await.unwrap();
    socket
}

fn config(ports: &Ports, extra: &str) -> String {
    format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n  \
         allow_restart: true\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n{extra}",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
    )
}

#[tokio::test]
async fn the_listener_is_bound_reported_and_bound_again_by_a_restart() {
    let dir = temp_dir("rtmp-listener");
    let ports = Ports::free();
    let port = free_tcp_port();
    let listen = format!("127.0.0.1:{port}");
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, config(&ports, &format!("rtmp:\n  listen: \"{listen}\"\n"))).unwrap();
    let oxrtc = Oxrtc::start(&path);
    let api = ports.api();
    wait_healthy(api).await;

    let info = Request::new("GET", "/api").auth(API_USER, API_PASS).send(api).await.json();
    assert_eq!(info["rtmp"]["listen"], listen, "{info}");
    let mut held = handshake(port).await;

    let reply = Request::new("POST", "/api/restart").auth(API_USER, API_PASS).send(api).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    // The connection that was open ends with the server that held it.
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(20), held.read_to_end(&mut rest)).await.expect("never closed");
    wait_healthy(api).await;
    drop(handshake(port).await);

    oxrtc.drain().await;
    remove_dir(&dir).await;
}

#[tokio::test]
async fn a_file_with_no_rtmp_section_has_no_listener() {
    let dir = temp_dir("rtmp-none");
    let ports = Ports::free();
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, config(&ports, "")).unwrap();
    let oxrtc = Oxrtc::start(&path);
    let api = ports.api();
    wait_healthy(api).await;
    let info = Request::new("GET", "/api").auth(API_USER, API_PASS).send(api).await.json();
    assert!(info.get("rtmp").is_none(), "{info}");
    let log = oxrtc.drain().await;
    assert!(!log.iter().any(|line| line.contains("rtmp:")), "{log:?}");
    remove_dir(&dir).await;
}
