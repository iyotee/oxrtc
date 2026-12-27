//! A Creality printer's camera on the real path (F29 WH3): a real hub, the real engine and
//! `PullFactory` pulling from a printer's envelope (base64 JSON, `plain/text`, the pion quirk in the
//! answer) that translates to go2rtc 1.9.15's WHEP server, fed by a real FFmpeg camera. The pictures
//! are decoded by FFmpeg with `-xerror`.
//!
//! No printer is on this PC: the endpoint is written from go2rtc's `crealityClient`, and go2rtc's OWN
//! client dials the same fake first (the oracle that the fake speaks the dialect).
//!
//! The binaries are `OXRTC_MEDIAMTX` and `OXRTC_GO2RTC`; a test skips itself without them, and fails
//! where `OXRTC_NO_SKIP` is set.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use common::pull_sources::{failure, hub, mtx, pictures};
use common::refs::{binary, decode, ffmpeg_camera, go2rtc, mediamtx};
use common::vendor_fakes::printer;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn go2rtc_binary() -> Option<std::path::PathBuf> {
    binary("OXRTC_GO2RTC", "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe")
}

/// The first bytes go2rtc streams of `src` as MP4, read for up to 20 s; a `404` is its API before its
/// modules have registered their routes (the same startup race `common::refs::go2rtc` waits out for
/// WebRTC), asked again.
async fn mp4_head(api: u16, src: &str) -> Vec<u8> {
    for _ in 0..20 {
        let head = mp4_once(api, src).await;
        if !head.starts_with(b"HTTP/1.0 404") {
            return head;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Vec::new()
}

async fn mp4_once(api: u16, src: &str) -> Vec<u8> {
    let mut stream = TcpStream::connect(("127.0.0.1", api)).await.unwrap();
    let request = format!("GET /api/stream.mp4?src={src} HTTP/1.0\r\nHost: 127.0.0.1:{api}\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut got = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while got.len() < 8192 && tokio::time::Instant::now() < deadline {
        let mut chunk = [0u8; 4096];
        match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => got.extend_from_slice(&chunk[..n]),
            _ => break,
        }
    }
    got
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oxrtc_pulls_a_printer_whose_answer_carries_the_quirk() {
    let (Some(go2rtc_binary), Some(mtx_binary)) = (go2rtc_binary(), mtx()) else { return };
    let (_hub_server, rtsp, _) = mediamtx(mtx_binary).await;
    let _camera = ffmpeg_camera(rtsp);
    let (_upstream, api) = go2rtc(go2rtc_binary, &format!("rtsp://127.0.0.1:{rtsp}/cam")).await;
    let (printer, offers) = printer(api).await;
    let hub = hub();
    let repaired_before = oxrtc_webrtc::source::creality_wire::repaired();
    let stream = hub
        .upsert(
            "printer",
            &[&format!("webrtc:http://127.0.0.1:{}/call/webrtc_local#format=creality", printer.addr.port())],
        )
        .unwrap();
    let (_held, annex_b) = pictures(&stream).await;
    assert_eq!(decode(&annex_b).await, 60);
    assert!(offers.load(Ordering::SeqCst) >= 1);
    assert!(oxrtc_webrtc::source::creality_wire::repaired() > repaired_before, "the answer was repaired, and counted");
    let post = &printer.of("POST")[0];
    assert_eq!(post.path, "/call/webrtc_local");
    assert_eq!(post.headers.get("content-type").map(String::as_str), Some("plain/text"));
    assert!(printer.of("DELETE").is_empty() && printer.of("PATCH").is_empty() && printer.of("OPTIONS").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go2rtcs_own_creality_client_plays_the_same_fake() {
    let (Some(go2rtc_binary), Some(mtx_binary)) = (go2rtc_binary(), mtx()) else { return };
    let (_hub_server, rtsp, _) = mediamtx(mtx_binary).await;
    let _camera = ffmpeg_camera(rtsp);
    let (_upstream, api) = go2rtc(go2rtc_binary.clone(), &format!("rtsp://127.0.0.1:{rtsp}/cam")).await;
    let (printer, offers) = printer(api).await;
    let source = format!("webrtc:http://127.0.0.1:{}/call/webrtc_local#format=creality", printer.addr.port());
    let (_client, client_api) = go2rtc(go2rtc_binary, &source).await;
    let head = mp4_head(client_api, "cam").await;
    assert!(
        head.windows(4).any(|w| w == b"ftyp") && head.len() >= 4096,
        "go2rtc streamed {} bytes: {}",
        head.len(),
        String::from_utf8_lossy(&head)
    );
    assert!(offers.load(Ordering::SeqCst) >= 1, "go2rtc's client reached the fake");
    assert_eq!(printer.of("POST")[0].headers.get("content-type").map(String::as_str), Some("plain/text"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_printer_that_refuses_is_a_classed_failure() {
    let Some(_) = go2rtc_binary() else { return };
    let (printer, _) = printer(1).await;
    let hub = hub();
    // The translator's upstream is not there: it answers 502, which is a server that is not up.
    let error =
        failure(&hub, &format!("webrtc:http://127.0.0.1:{}/call/webrtc_local#format=creality", printer.addr.port()))
            .await;
    assert!(error.starts_with("unreachable") || error.contains("502"), "{error}");
}
