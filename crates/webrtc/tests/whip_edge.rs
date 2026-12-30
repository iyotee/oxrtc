//! A real browser as the camera (F11 WHIPE3): Edge, headless, with its fake camera and microphone, publishes to
//! `accept_publisher` through the bench's own publishing page (`bench/clients/whip_publisher.mjs`, the one that
//! measures go2rtc and MediaMTX), and what reaches the stream is read back. The route that carries the offer is a
//! small HTTP server of this test (the binary's own WHIP route is WHIPR1's): `POST /whip/cam` answers `201` with a
//! `Location`, `DELETE` of it ends the session.
//!
//! Skipped (and failing where `OXRTC_NO_SKIP` is set) when `node`, Edge or the Playwright of the openIVR frontend is
//! not on this machine.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::whipkit::{ingest_of, whip_server};
use common::*;
use oxrtc_core::{ConsumerTag, Event, Ingest, MediaKind, PublishRequest, Want};
use oxrtc_webrtc::{PublishConfig, PublisherState, WebRtcServer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const EDGE: &str = "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";

fn bench_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/clients/whip_publisher.mjs")
}

/// What a request carried.
struct Request {
    method: String,
    path: String,
    agent: Option<String>,
    body: String,
}

async fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 || raw.len() > 1 << 20 {
            return None;
        }
        raw.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
    let header = |name: &str| {
        lines.clone().find_map(|l| {
            l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_owned())
        })
    };
    let length: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let agent = header("user-agent");
    let mut body = raw[head_end + 4..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Request { method, path, agent, body: String::from_utf8_lossy(&body).into_owned() })
}

async fn reply(stream: &mut TcpStream, status: &str, headers: &str, body: &str) {
    let text =
        format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = stream.write_all(text.as_bytes()).await;
}

async fn serve(listener: TcpListener, server: Arc<WebRtcServer>, ingest: Arc<Ingest>) {
    while let Ok((mut stream, peer)) = listener.accept().await {
        let (server, ingest) = (server.clone(), ingest.clone());
        tokio::spawn(async move {
            let Some(request) = read_request(&mut stream).await else { return };
            match (request.method.as_str(), request.path.as_str()) {
                ("POST", "/whip/cam") => {
                    let ask = PublishRequest { protocol: "whip", path: "cam", peer, credentials: None };
                    match server.accept_publisher(&ingest, &ask, &request.body, request.agent.as_deref()).await {
                        Ok(answered) => {
                            let headers = format!(
                                "Content-Type: application/sdp\r\nLocation: /whip/cam/{}\r\n",
                                answered.resource
                            );
                            reply(&mut stream, "201 Created", &headers, &answered.sdp).await;
                        }
                        Err(error) => reply(&mut stream, "400 Bad Request", "", &error.to_string()).await,
                    }
                }
                ("DELETE", path) if path.starts_with("/whip/cam/") => {
                    let ended = server.close(path.trim_start_matches("/whip/cam/")).await;
                    reply(&mut stream, if ended.is_ok() { "200 OK" } else { "404 Not Found" }, "", "").await;
                }
                _ => reply(&mut stream, "404 Not Found", "", "").await,
            }
        });
    }
}

async fn has_node() -> bool {
    tokio::process::Command::new("node").arg("--version").output().await.is_ok_and(|o| o.status.success())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg_attr(not(windows), ignore = "drives Edge where Windows installs it; CI's Windows job runs it")]
async fn edge_publishes_h264_and_opus_and_its_sender_reports_are_taken() {
    if !has_node().await || !Path::new(EDGE).exists() || !bench_script().exists() {
        return skip("node, Edge or the bench's publishing script is not on this machine");
    }
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = Arc::new(whip_server(PublishConfig::default(), 4).await);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve(listener, server.clone(), ingest.clone()));

    let work = std::env::temp_dir().join(format!("oxrtc-whip-edge-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let (job, status, stop, out) =
        (work.join("job.json"), work.join("status.json"), work.join("stop"), work.join("out.json"));
    let spec = serde_json::json!({
        "channel": "msedge", "origin": origin, "codec": "unpinned", "bitrateKbps": 1500, "referenceWidth": 640,
        "captureArgs": ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"],
        "statusPath": status, "goPath": work.join("go.json"), "stopPath": stop,
        "publishers": [{ "label": "cam", "mode": "whip", "url": format!("{origin}/whip/cam"), "headers": {} }],
    });
    std::fs::write(&job, spec.to_string()).unwrap();
    let mut child = tokio::process::Command::new("node")
        .arg(bench_script())
        .arg(&job)
        .arg(&out)
        .kill_on_drop(true)
        .spawn()
        .unwrap();

    let published = eventually(Duration::from_secs(60), || {
        server.publishers().first().is_some_and(|p| p.state == PublisherState::Publishing && p.fps > 0)
    })
    .await;
    let stream = hub.get("cam");
    let mut seen = (0u32, 0u32, Vec::new());
    if let Some(stream) = stream.filter(|_| published) {
        let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
        let mut kinds: Vec<MediaKind> = Vec::new();
        while seen.0 < 40 || seen.1 < 100 {
            let Ok(Some(event)) = tokio::time::timeout(WAIT, sub.recv()).await.map(Result::ok) else { break };
            match event {
                Event::Tracks(list) => {
                    kinds = list.iter().map(|t| t.kind).collect();
                    seen.2 = list.iter().map(|t| t.codec).collect();
                }
                Event::Frame { track, .. } => match kinds.get(track) {
                    Some(MediaKind::Video) => seen.0 += 1,
                    Some(MediaKind::Audio) => seen.1 += 1,
                    _ => {}
                },
                _ => {}
            }
        }
    }
    // The reports come about once a second: give them time to be taken.
    let reported =
        eventually(Duration::from_secs(20), || server.publishers().first().is_some_and(|p| p.reports_taken > 0)).await;
    let stats = server.publishers();
    std::fs::write(&stop, "stop").unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(90), child.wait()).await;
    let _ = std::fs::remove_dir_all(&work);

    assert!(published, "Edge published: {stats:?}");
    let stats = stats.first().expect("a publisher");
    assert!(seen.0 >= 40 && seen.1 >= 100, "pictures {} and sound {} reached the stream", seen.0, seen.1);
    assert!(
        seen.2.contains(&oxrtc_core::Codec::H264),
        "oxrtc's answer picks H.264, not the offer's first (VP8): {:?}",
        seen.2
    );
    assert!(seen.2.contains(&oxrtc_core::Codec::Opus), "{:?}", seen.2);
    assert!(stats.width >= 320 && stats.height >= 240, "{}x{}", stats.width, stats.height);
    assert!(stats.user_agent.as_deref().is_some_and(|ua| ua.contains("Edg/")), "{:?}", stats.user_agent);
    assert!(reported, "Edge's sender reports were taken: {stats:?}");
    assert_eq!(stats.reports_refused, 0, "{stats:?}");
    assert!(stats.keyframes >= 1 && stats.packets > 0, "{stats:?}");
    assert!(ended.is_ok(), "the publishing script ended");
    assert!(eventually(WAIT, || server.publishers().is_empty()).await, "DELETE ended the session");
}
