//! The client engine against the two reference servers as WHEP answerers, on
//! the loopback address (F29 WP1): MediaMTX 1.21.3 and go2rtc 1.9.15, each
//! fed by a real FFmpeg camera (H.264 and Opus), the offer sent by hand-written
//! HTTP (the `whep` source layer is another stream's). The pulled pictures are
//! decoded by FFmpeg with `-xerror`.
//!
//! The binaries are `OXRTC_MEDIAMTX` and `OXRTC_GO2RTC`; a test skips itself
//! without them, and fails where `OXRTC_NO_SKIP` is set.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use common::pulled::{loopback_config, pulled};
use common::*;
use oxrtc_core::peer::{PeerConnector, PeerMedia};
use oxrtc_core::{CancellationToken, Codec, CodecParams, Event, MediaKind};
use oxrtc_webrtc::WebRtcClient;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use common::refs::{binary, binary_mtx, decode, ffmpeg_camera, go2rtc, mediamtx};
/// `POST path` with `offer` as `application/sdp`; the status and the body.
async fn post_sdp(port: u16, path: &str, offer: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "POST {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{offer}",
        offer.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(15), stream.read_to_end(&mut response)).await.unwrap().ok();
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_owned()).unwrap_or_default();
    (status, body)
}

/// Pulls `path` from the WHEP server on `port` with the engine and checks
/// what comes out; returns how many pictures were decoded.
async fn pull_and_decode(port: u16, path: &str) -> usize {
    let pull = pulled("reference").await;
    let session = WebRtcClient::default().open(loopback_config(), pull.sink.clone(), CancellationToken::new()).unwrap();
    let media = vec![
        PeerMedia::recv(MediaKind::Video, vec![Codec::H264, Codec::H265]),
        PeerMedia::recv(MediaKind::Audio, vec![Codec::Opus, Codec::Pcma, Codec::Pcmu]),
    ];
    let offer = session.offer(&media).await.unwrap();
    // The camera may not be publishing yet: the same offer is sent again.
    let mut answer = None;
    for _ in 0..60 {
        let (status, body) = post_sdp(port, path, &offer).await;
        if status == 201 || status == 200 {
            answer = Some(body);
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    session.accept_answer(&answer.expect("the server answers the offer")).await.unwrap();
    tokio::time::timeout(WAIT, session.connected()).await.expect("connects").unwrap();
    let mut subscription = tokio::time::timeout(WAIT, pull.subscription).await.expect("tracks").unwrap();
    let Event::Tracks(tracks) = subscription.recv().await.unwrap() else { panic!("tracks first") };
    let video = tracks.iter().position(|t| t.kind == MediaKind::Video).expect("a video track");
    assert_eq!(tracks[video].codec, Codec::H264);
    assert!(matches!(tracks[video].params, CodecParams::H264 { .. }));
    assert!(tracks.iter().any(|t| t.codec == Codec::Opus), "the sound is Opus: {tracks:?}");

    let mut annex_b = Vec::new();
    let (mut pictures, mut first) = (0, true);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while pictures < 60 && tokio::time::Instant::now() < deadline {
        let Ok(Ok(Event::Frame { track, frame })) =
            tokio::time::timeout(Duration::from_secs(3), subscription.recv()).await
        else {
            continue;
        };
        if track != video {
            continue;
        }
        assert!(!first || frame.keyframe, "the first picture is a keyframe");
        first = false;
        annex_b.extend_from_slice(&frame.to_annex_b());
        pictures += 1;
    }
    assert!(pictures >= 60, "only {pictures} pictures in 20 s");
    let stats = session.stats();
    assert!(stats.packets > 0 && stats.peer.is_some(), "{stats:?}");
    eprintln!("pulled: {stats:?}");
    decode(&annex_b).await
}

#[tokio::test]
async fn the_engine_pulls_from_mediamtx_over_whep_on_loopback() {
    let Some(binary) = binary("OXRTC_MEDIAMTX", "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe")
    else {
        return;
    };
    if !ffmpeg_path().exists() {
        return skip("no ffmpeg");
    }
    let (_server, rtsp, http) = mediamtx(binary).await;
    let _camera = ffmpeg_camera(rtsp);
    assert_eq!(pull_and_decode(http, "/cam/whep").await, 60);
}

#[tokio::test]
async fn the_engine_pulls_from_go2rtc_over_whep_on_loopback() {
    let Some(binary) = binary("OXRTC_GO2RTC", "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe") else {
        return;
    };
    let Some(mtx) = binary_mtx() else { return };
    if !ffmpeg_path().exists() {
        return skip("no ffmpeg");
    }
    // go2rtc reads the camera from a MediaMTX path: its own RTSP client.
    let (_hub, rtsp, _) = mediamtx(mtx).await;
    let _camera = ffmpeg_camera(rtsp);
    let (_server, api) = go2rtc(binary, &format!("rtsp://127.0.0.1:{rtsp}/cam")).await;
    assert_eq!(pull_and_decode(api, "/api/webrtc?src=cam").await, 60);
}
