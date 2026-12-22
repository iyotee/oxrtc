//! The WHEP source of `whep://` and `webrtc:http(s)://` on the real path
//! (F29 WH2): a real hub, the real engine and `PullFactory` pulling from
//! MediaMTX 1.21.3 and go2rtc 1.9.15, each fed by a real FFmpeg camera
//! (H.264 and Opus). The pictures that arrive are decoded by FFmpeg with
//! `-xerror`; a session that ends leaves nothing in the server's own list
//! (MediaMTX's `/v3/webrtcsessions/list`, go2rtc's `/api/streams`).
//!
//! The binaries are `OXRTC_MEDIAMTX` and `OXRTC_GO2RTC`; a test skips itself
//! without them, and fails where `OXRTC_NO_SKIP` is set.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::pulled::loopback_config;
use common::refs::{binary, binary_mtx, decode, ffmpeg_camera, go2rtc, go2rtc_with, mediamtx, mediamtx_with};
use common::*;
use oxrtc_core::{ConsumerTag, Drivers, Event, Hub, Limits, MediaKind, SourceState, Stream, Subscription, Want};
use oxrtc_webrtc::WebRtcClient;
use oxrtc_webrtc::source::PullFactory;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn hub() -> Arc<Hub> {
    let factory = PullFactory::new(Arc::new(WebRtcClient::default())).with_defaults(loopback_config());
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(factory));
    Hub::new(drivers, Limits { idle_grace: Duration::from_millis(300), ..Limits::default() })
}

/// 60 pictures of the pulled stream as Annex B, the subscription still held (the camera may not be publishing
/// when the source first dials: it is retried, so the wait is long).
async fn pictures(stream: &Arc<Stream>) -> (Subscription, Vec<u8>) {
    let mut subscription =
        tokio::time::timeout(Duration::from_secs(45), stream.subscribe(&Want::all(), ConsumerTag::new("whep-test")))
            .await
            .expect("the source connects")
            .expect("a subscription");
    let Event::Tracks(tracks) = tokio::time::timeout(WAIT, subscription.recv()).await.unwrap().unwrap() else {
        panic!("tracks first")
    };
    let video = tracks.iter().position(|t| t.kind == MediaKind::Video).expect("a video track");
    let (mut annex_b, mut pictures) = (Vec::new(), 0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while pictures < 60 && tokio::time::Instant::now() < deadline {
        let Ok(Ok(Event::Frame { track, frame })) =
            tokio::time::timeout(Duration::from_secs(3), subscription.recv()).await
        else {
            continue;
        };
        if track == video {
            annex_b.extend_from_slice(&frame.to_annex_b());
            pictures += 1;
        }
    }
    assert!(pictures >= 60, "only {pictures} pictures in 20 s");
    (subscription, annex_b)
}

/// What a source that cannot connect says, once it has tried.
async fn failure(hub: &Arc<Hub>, source: &str) -> String {
    let stream = hub.upsert("refused", &[source]).unwrap();
    let held = stream.clone();
    let _watch = tokio::spawn(async move { held.subscribe(&Want::all(), ConsumerTag::new("whep-test")).await });
    for _ in 0..200 {
        let source = stream.snapshot().sources[0].clone();
        match source.state {
            SourceState::Failed { error } | SourceState::Retrying { error, .. } => return error,
            _ => {}
        }
        if let Some(error) = source.last_error {
            return error;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the source did not fail: {:?}", stream.snapshot().sources[0].state);
}

async fn http_get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut response)).await.unwrap().ok();
    String::from_utf8_lossy(&response).into_owned()
}

/// Polls `check` on the server's list until it holds, for up to 10 s.
async fn eventually(what: &str, mut check: impl AsyncFnMut() -> bool) {
    for _ in 0..100 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{what}");
}

fn mtx() -> Option<std::path::PathBuf> {
    let binary = binary_mtx()?;
    if !ffmpeg_path().exists() {
        skip("no ffmpeg");
        return None;
    }
    Some(binary)
}

#[tokio::test]
async fn oxrtc_pulls_from_mediamtx_and_its_delete_leaves_no_session() {
    let Some(binary) = mtx() else { return };
    let (_server, ports) = mediamtx_with(binary, "", true).await;
    let _camera = ffmpeg_camera(ports.rtsp);
    let hub = hub();
    let stream = hub.upsert("cam", &[&format!("whep://127.0.0.1:{}/cam/whep", ports.http)]).unwrap();
    let (subscription, annex_b) = pictures(&stream).await;
    assert_eq!(decode(&annex_b).await, 60);
    let listed = http_get(ports.api, "/v3/webrtcsessions/list").await;
    assert!(listed.contains("\"itemCount\":1"), "one session while it is pulled: {listed}");
    drop(subscription);
    eventually("the DELETE of the session reached MediaMTX", async || {
        http_get(ports.api, "/v3/webrtcsessions/list").await.contains("\"itemCount\":0")
    })
    .await;
}

/// MediaMTX asking an HTTP server whether a request may go on: a publisher
/// and a reader with the token `tok-ok` may, anyone else may not.
async fn auth_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let mut buf = Vec::new();
                loop {
                    let mut chunk = [0u8; 4096];
                    let n = stream.read(&mut chunk).await.unwrap_or(0);
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        if n == 0 {
                            break;
                        }
                        continue;
                    };
                    let want: usize = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse().ok())
                        })
                        .unwrap_or(0);
                    if body.len() >= want || n == 0 {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&buf).into_owned();
                let allowed = request.contains("\"action\":\"publish\"") || request.contains("\"token\":\"tok-ok\"");
                let status = if allowed { "200 OK" } else { "401 Unauthorized" };
                let _ = stream
                    .write_all(
                        format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes(),
                    )
                    .await;
            });
        }
    });
    port
}

#[tokio::test]
async fn the_bearer_token_is_what_mediamtx_asks_its_auth_server_about() {
    let Some(binary) = mtx() else { return };
    let auth = auth_server().await;
    let extra = format!("authMethod: http\nauthHTTPAddress: http://127.0.0.1:{auth}/auth\n");
    let (_server, ports) = mediamtx_with(binary, &extra, false).await;
    let _camera = ffmpeg_camera(ports.rtsp);
    let hub = hub();
    let url = format!("whep://127.0.0.1:{}/cam/whep", ports.http);
    let refused = failure(&hub, &url).await;
    assert!(refused.starts_with("authentication refused") || refused.contains("authentication"), "{refused}");
    let stream = hub.upsert("cam", &[&format!("{url}#token=tok-ok")]).unwrap();
    let (_held, annex_b) = pictures(&stream).await;
    assert_eq!(decode(&annex_b).await, 60);
}

fn pem(label: &str, der: &[u8]) -> String {
    use base64::Engine;
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    let lines: Vec<&str> = body.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap()).collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
}

fn certificate(dir: &std::path::Path) -> (String, String) {
    let key = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let (cert, private) = (dir.join("server.crt"), dir.join("server.key"));
    std::fs::write(&cert, pem("CERTIFICATE", key.cert.der())).unwrap();
    std::fs::write(&private, pem("PRIVATE KEY", &key.signing_key.serialize_der())).unwrap();
    (cert.display().to_string().replace('\\', "/"), private.display().to_string().replace('\\', "/"))
}

#[tokio::test]
async fn wheps_verifies_the_certificate_by_default_and_takes_a_pin_or_insecure() {
    let Some(binary) = mtx() else { return };
    let dir = std::env::temp_dir().join(format!("oxrtc-wheps-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (cert, key) = certificate(&dir);
    let extra = format!("webrtcEncryption: yes\nwebrtcServerKey: '{key}'\nwebrtcServerCert: '{cert}'\n");
    let (_server, ports) = mediamtx_with(binary, &extra, false).await;
    let _camera = ffmpeg_camera(ports.rtsp);
    let hub = hub();
    let url = format!("wheps://127.0.0.1:{}/cam/whep", ports.http);
    let untrusted = failure(&hub, &url).await;
    assert!(untrusted.starts_with("unreachable") && untrusted.contains("TLS"), "{untrusted}");
    // A wrong pin names the digest the server showed; that digest then pins it.
    let wrong = failure(&hub, &format!("{url}#fingerprint=sha256:{}", "00".repeat(32))).await;
    let digest = wrong.split("sha256:").nth(1).and_then(|d| d.get(..64)).unwrap_or_else(|| panic!("{wrong}"));
    let pinned = hub.upsert("pinned", &[&format!("{url}#fingerprint=sha256:{digest}")]).unwrap();
    let (held, annex_b) = pictures(&pinned).await;
    assert_eq!(decode(&annex_b).await, 60);
    drop(held);
    let lax = hub.upsert("lax", &[&format!("{url}#insecure")]).unwrap();
    let (_held, annex_b) = pictures(&lax).await;
    assert_eq!(decode(&annex_b).await, 60);
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn mediamtx_names_its_ice_servers_in_link_headers_and_this_client_reads_them() {
    let Some(binary) = mtx() else { return };
    let extra = "webrtcICEServers2:\n  - url: stun:127.0.0.1:3478\n  - url: turn:127.0.0.1:3478\n    username: tu\n    password: tp\n";
    let (_server, ports) = mediamtx_with(binary, extra, false).await;
    let options = {
        let mut stream = TcpStream::connect(("127.0.0.1", ports.http)).await.unwrap();
        let request =
            format!("OPTIONS /cam/whep HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", ports.http);
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.ok();
        String::from_utf8_lossy(&response).into_owned()
    };
    assert!(options.contains("PATCH"), "{options}");
    let links: Vec<&str> = options.lines().filter(|l| l.to_ascii_lowercase().starts_with("link:")).collect();
    let servers = oxrtc_webrtc::source::link::ice_servers(links.iter().map(|l| l.split_once(':').unwrap().1.trim()));
    assert_eq!(servers.len(), 2, "{links:?}");
    assert_eq!(servers[1].username.as_deref(), Some("tu"));
    assert_eq!(servers[1].credential.as_ref().map(oxrtc_core::Secret::expose), Some("tp"));
}

#[tokio::test]
async fn oxrtc_pulls_from_go2rtc_with_and_without_the_password() {
    let (Some(go2rtc_binary), Some(mtx_binary)) =
        (binary("OXRTC_GO2RTC", "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe"), mtx())
    else {
        return;
    };
    let (_hub_server, rtsp, _) = mediamtx(mtx_binary).await;
    let _camera = ffmpeg_camera(rtsp);
    let (_server, api) = go2rtc_with(
        go2rtc_binary,
        &format!("rtsp://127.0.0.1:{rtsp}/cam"),
        ", local_auth: true, username: \"viewer\", password: \"p@ss:w0rd\"",
    )
    .await;
    let hub = hub();
    let bare = format!("webrtc:http://127.0.0.1:{api}/api/webrtc?src=cam");
    let refused = failure(&hub, &bare).await;
    assert!(refused.contains("authentication"), "{refused}");
    let stream = hub
        .upsert("cam", &[&format!("webrtc:http://viewer:p%40ss%3Aw0rd@127.0.0.1:{api}/api/webrtc?src=cam")])
        .unwrap();
    let (subscription, annex_b) = pictures(&stream).await;
    assert_eq!(decode(&annex_b).await, 60);
    drop(subscription);
}

#[tokio::test]
async fn oxrtc_pulls_from_go2rtc_over_plain_whep_with_no_options_and_no_location() {
    let (Some(go2rtc_binary), Some(mtx_binary)) =
        (binary("OXRTC_GO2RTC", "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe"), mtx())
    else {
        return;
    };
    let (_hub_server, rtsp, _) = mediamtx(mtx_binary).await;
    let _camera = ffmpeg_camera(rtsp);
    let (_server, api) = go2rtc(go2rtc_binary, &format!("rtsp://127.0.0.1:{rtsp}/cam")).await;
    let hub = hub();
    let stream = hub.upsert("cam", &[&format!("webrtc:http://127.0.0.1:{api}/api/webrtc?src=cam")]).unwrap();
    let (_held, annex_b) = pictures(&stream).await;
    assert_eq!(decode(&annex_b).await, 60);
    let streams = http_get(api, "/api/streams?src=cam").await;
    assert!(streams.contains("consumers"), "go2rtc lists the consumer while it is pulled: {streams}");
}
