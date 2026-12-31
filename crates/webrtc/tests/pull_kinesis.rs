//! Amazon Kinesis Video Streams' signalling as a source on the real path (F29
//! WS3): a real hub, the real engine and `PullFactory` pulling
//! `webrtc:ws://...#format=kinesis` from a stand-in channel written from the
//! service's guide (`common/kinesis_master.rs`) whose master is MediaMTX
//! 1.21.3 fed by a real FFmpeg camera (H.264 and Opus). No AWS account is
//! used: this proves the exchange against a stand-in and against go2rtc
//! 1.9.15's own Kinesis client, never "tested on AWS". The pictures that
//! arrive are decoded by FFmpeg with `-xerror`; a refused (expired) URL, a
//! missing client id and a service that cuts frames short are each handled.
//!
//! The binaries are `OXRTC_MEDIAMTX` and `OXRTC_GO2RTC`; a test skips itself
//! without them, and fails where `OXRTC_NO_SKIP` is set.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::atomic::Ordering;

use common::kinesis_master::{Master, master, master_with};
use common::pull_sources::{failure, hub, mtx, pictures};
use common::refs::{binary, decode, ffmpeg_camera, free_port, mediamtx, scratch, spawn, wait_tcp, wait_tcp_within};
use serde_json::json;

const GO2RTC: &str = "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe";
const SIGNATURE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A signed URL of the service's shape, pointing at the stand-in.
fn source(master: &Master, fragments: &str) -> String {
    format!(
        "webrtc:ws://127.0.0.1:{}/?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-ClientId=viewer-1&X-Amz-Signature={SIGNATURE}\
         #format=kinesis{fragments}",
        master.port
    )
}

#[tokio::test]
async fn oxrtc_pulls_from_a_kinesis_channel_offering_first_and_trickling_after() {
    let Some(mtx_binary) = mtx() else { return };
    let (_hub_server, rtsp, whep) = mediamtx(mtx_binary).await;
    let _camera = ffmpeg_camera(rtsp);
    let master = master(whep, "/cam/whep").await;
    let hub = hub();
    let stream = hub.upsert("cam", &[&source(&master, "")]).unwrap();
    let (subscription, annex_b) = pictures(&stream).await;
    assert_eq!(decode(&annex_b).await, 60);
    let frames = master.frames();
    assert_eq!(frames[0]["action"], "SDP_OFFER", "no candidate before the offer");
    assert_eq!(frames[0]["recipientClientId"], "viewer-1");
    let offer = Master::payload(&frames[0]);
    assert_eq!(offer["type"], "offer");
    let sdp = offer["sdp"].as_str().unwrap();
    assert!(sdp.contains("m=video") && sdp.contains("m=audio") && sdp.contains("a=recvonly"), "{sdp}");
    let target = master.targets().remove(0);
    assert!(target.contains(&format!("X-Amz-Signature={SIGNATURE}")), "the signed URL is passed on whole: {target}");
    let shown = format!("{:?}", stream.snapshot());
    assert!(!shown.contains(SIGNATURE), "the signature is a secret while it lives: {shown}");
    drop(subscription);
}

/// MediaMTX whose WebRTC listens on every interface and offers their addresses: go2rtc's own client gathers no
/// loopback candidate (its `NewAPI` takes no filter), so it can only reach a peer on an interface address.
async fn mediamtx_lan(binary: std::path::PathBuf) -> (common::refs::Proc, u16, u16) {
    let [rtsp, http, udp] = [(); 3].map(|()| free_port());
    let off =
        ["metrics", "pprof", "playback", "hls", "rtmp", "srt", "moq", "api"].map(|p| format!("{p}: no\n")).concat();
    let config = format!(
        "{off}rtspTransports: [tcp]\nrtspAddress: 127.0.0.1:{rtsp}\nwebrtcAddress: 127.0.0.1:{http}\n\
         webrtcLocalUDPAddress: :{udp}\nwebrtcLocalTCPAddress: ''\nwebrtcIPsFromInterfaces: yes\npaths:\n  cam:\n"
    );
    let dir = scratch("mediamtx-lan");
    let file = dir.join("mediamtx.yml");
    std::fs::write(&file, config).unwrap();
    let mut command = tokio::process::Command::new(binary);
    command.arg(&file);
    let proc = spawn(command, dir);
    wait_tcp(rtsp).await;
    wait_tcp(http).await;
    (proc, rtsp, http)
}

/// go2rtc with `cam` read from `source`, its own WebRTC listener on loopback.
async fn go2rtc_viewer(binary: std::path::PathBuf, source: &str) -> (common::refs::Proc, u16) {
    let [api, webrtc] = [(); 2].map(|()| free_port());
    let config = format!(
        "api: {{listen: \"127.0.0.1:{api}\"}}\nrtsp: {{listen: \"\"}}\nsrtp: {{listen: \"\"}}\n\
         webrtc: {{listen: \"127.0.0.1:{webrtc}\"}}\nstreams:\n  cam: {source}\n"
    );
    let dir = scratch("go2rtc-kinesis");
    let file = dir.join("go2rtc.yaml");
    std::fs::write(&file, config).unwrap();
    let mut command = tokio::process::Command::new(binary);
    command.arg("-config").arg(&file);
    let proc = spawn(command, dir);
    wait_tcp(api).await;
    wait_tcp(webrtc).await;
    (proc, api)
}

/// A bare `GET` that is given 45 s: go2rtc dials its source before it answers.
async fn http_get_long(port: u16, path: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(std::time::Duration::from_secs(45), stream.read_to_end(&mut response)).await.unwrap().ok();
    String::from_utf8_lossy(&response).into_owned()
}

#[tokio::test]
async fn go2rtcs_own_kinesis_client_plays_from_the_same_channel() {
    let (Some(go2rtc_binary), Some(mtx_binary)) = (binary("OXRTC_GO2RTC", GO2RTC), mtx()) else { return };
    let (_hub_server, rtsp, whep) = mediamtx_lan(mtx_binary).await;
    let _camera = ffmpeg_camera(rtsp);
    let master = master(whep, "/cam/whep").await;
    let signed = format!(
        "webrtc:ws://127.0.0.1:{}/?X-Amz-ClientId=viewer-1&X-Amz-Signature={SIGNATURE}#format=kinesis#client_id=viewer-1",
        master.port
    );
    let (_server, api) = go2rtc_viewer(go2rtc_binary, &signed).await;
    // go2rtc registers `/api/frame.mp4` after its WebRTC listener is up: a route not there yet is a plain 404.
    let mut frame = String::new();
    for _ in 0..40 {
        frame = http_get_long(api, "/api/frame.mp4?src=cam").await;
        if !frame.contains("404 page not found") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let said: String = frame.chars().take(300).collect();
    assert!(
        frame.contains("ftyp"),
        "go2rtc's own client got a picture from the stand-in: {said} / the viewer sent {:?} / {:?}",
        master.frames().iter().map(|f| f["action"].clone()).collect::<Vec<_>>(),
        master.targets()
    );
    let first = master.frames().remove(0);
    assert_eq!(first["action"], "SDP_OFFER");
    assert_eq!(first["recipientClientId"], "viewer-1", "the oracle names the viewer the way this client does");
    assert_eq!(Master::payload(&first)["type"], "offer");
}

#[tokio::test]
async fn candidates_before_the_answer_and_frames_cut_short_do_not_stop_the_pull() {
    let Some(mtx_binary) = mtx() else { return };
    let (_hub_server, rtsp, whep) = mediamtx(mtx_binary).await;
    let _camera = ffmpeg_camera(rtsp);
    let cut = json!({"messageType": "SDP_ANSWER", "messagePayload": "eyJ0eXBlIjoiYW5zd2Vy"}).to_string();
    let early = json!({"messageType": "ICE_CANDIDATE", "messagePayload": base64_of(
        &json!({"candidate": "candidate:1 1 udp 2130706431 127.0.0.1 9 typ host", "sdpMid": "0"})
    )})
    .to_string();
    let master = master_with(
        whep,
        "/cam/whep",
        vec![cut, early, json!({"messageType": "GO_AWAY"}).to_string(), "{\"messageType\":\"SDP_AN".to_owned()],
    )
    .await;
    let hub = hub();
    let stream = hub.upsert("cam", &[&source(&master, "")]).unwrap();
    let (_subscription, annex_b) = pictures(&stream).await;
    assert_eq!(decode(&annex_b).await, 60);
}

fn base64_of(value: &serde_json::Value) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(value.to_string())
}

#[tokio::test]
async fn an_expired_signed_url_is_an_authentication_refusal_that_never_shows_the_url() {
    let Some(mtx_binary) = mtx() else { return };
    let (_hub_server, _rtsp, whep) = mediamtx(mtx_binary).await;
    let master = master(whep, "/cam/whep").await;
    master.refuse.store(403, Ordering::SeqCst);
    let hub = hub();
    let refused = failure(&hub, &source(&master, "")).await;
    assert!(refused.contains("authentication"), "{refused}");
    assert!(!refused.contains(SIGNATURE) && !refused.contains("viewer-1"), "{refused}");
}

#[tokio::test]
async fn a_source_with_no_client_id_is_refused_naming_it() {
    let hub = hub();
    let error = hub
        .upsert("cam", &["webrtc:wss://v-1.kinesisvideo.eu-west-1.amazonaws.com/?X-Amz-Signature=abc#format=kinesis"])
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(error.contains("#client_id") && !error.contains("abc"), "{error}");
}

#[tokio::test]
async fn waiting_for_a_server_that_is_not_there_gives_up_on_time() {
    let port = free_port();
    let started = std::time::Instant::now();
    let waited = tokio::spawn(wait_tcp_within(port, std::time::Duration::from_secs(3))).await;
    assert!(waited.is_err_and(|e| e.is_panic()));
    assert!(started.elapsed() < std::time::Duration::from_secs(8), "{:?}", started.elapsed());
}
