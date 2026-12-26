//! What the tests of the pulled sources share (F29 WH2, WS2): a hub whose only
//! driver is the pull factory, the pictures a pulled stream delivers, the
//! failure a source that cannot connect reports, a bare HTTP `GET`, a wait on
//! a server's own list, and the MediaMTX binary a camera needs.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{ConsumerTag, Drivers, Event, Hub, Limits, MediaKind, SourceState, Stream, Subscription, Want};
use oxrtc_webrtc::WebRtcClient;
use oxrtc_webrtc::source::PullFactory;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::pulled::loopback_config;
use super::refs::binary_mtx;
use super::{WAIT, ffmpeg_path, skip};

pub fn hub() -> Arc<Hub> {
    let factory = PullFactory::new(Arc::new(WebRtcClient::default())).with_defaults(loopback_config());
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(factory));
    // The reference servers start cold (go2rtc dials its camera first) on a PC shared with other runs: a source that
    // declares no codecs gets 40 s to show its tracks here, not the 8 s a deployment is given (a run at 8 s ended
    // `NoMatchingSource` whenever the machine was busy, on whichever test came first).
    let limits =
        Limits { idle_grace: Duration::from_millis(300), probe_timeout: Duration::from_secs(40), ..Limits::default() };
    Hub::new(drivers, limits)
}

/// 60 pictures of the pulled stream as Annex B, the subscription still held (the camera may not be publishing
/// when the source first dials: it is retried, so the wait is long).
pub async fn pictures(stream: &Arc<Stream>) -> (Subscription, Vec<u8>) {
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
pub async fn failure(hub: &Arc<Hub>, source: &str) -> String {
    let stream = hub.upsert("refused", &[source]).unwrap();
    let held = stream.clone();
    let _watch = tokio::spawn(async move { held.subscribe(&Want::all(), ConsumerTag::new("whep-test")).await });
    // A source that declined is idle again as soon as its one viewer is refused, so the
    // failure is read every few milliseconds, not every tenth of a second.
    for _ in 0..4000 {
        let source = stream.snapshot().sources[0].clone();
        match source.state {
            SourceState::Failed { error } | SourceState::Retrying { error, .. } => return error,
            _ => {}
        }
        if let Some(error) = source.last_error {
            return error;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the source did not fail: {:?}", stream.snapshot().sources[0]);
}

pub async fn http_get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut response)).await.unwrap().ok();
    String::from_utf8_lossy(&response).into_owned()
}

/// Polls `check` on the server's list until it holds, for up to 10 s.
pub async fn eventually(what: &str, mut check: impl AsyncFnMut() -> bool) {
    for _ in 0..100 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{what}");
}

pub fn mtx() -> Option<std::path::PathBuf> {
    let binary = binary_mtx()?;
    if !ffmpeg_path().exists() {
        skip("no ffmpeg");
        return None;
    }
    Some(binary)
}
