//! One session a stream and variant (D71): every request of a master playlist
//! with the same query reads the session the first opened, as every reader of
//! MediaMTX's stream reads its one muxer, where go2rtc cuts and holds a window
//! of segments a reader (100 readers of one camera: 190 MiB resident). A module
//! of `hls.rs`, its setup and requests.

use std::time::Duration;

use axum::http::StatusCode;
use oxrtc_api::HlsLimits;

use super::{get, open, playlist_with, segments, setup};

/// Two readers of one query read one session, and so one consumer of the
/// stream; another variant of the stream is another session.
#[tokio::test(flavor = "multi_thread")]
async fn readers_of_one_stream_and_variant_play_one_session() {
    let (router, hub) = setup(HlsLimits::default());
    let (a, _) = open(&router, "src=cam&mp4").await;
    let (b, _) = open(&router, "src=cam&mp4").await;
    assert_eq!(a, b, "the second master playlist names the first's session");
    assert_eq!(hub.get("cam").unwrap().snapshot().consumers.len(), 1);
    let (ts, _) = open(&router, "src=cam").await;
    assert_ne!(ts, a, "MPEG-TS is another variant");
    let (other, _) = open(&router, "src=video&mp4").await;
    assert_ne!(other, a, "another stream is another session");
    assert_eq!(hub.get("cam").unwrap().snapshot().consumers.len(), 2);
}

/// A burst of readers (a hundred over two seconds in the bench) opens one
/// session, not one a reader before the first has its tracks.
#[tokio::test(flavor = "multi_thread")]
async fn a_burst_of_readers_opens_one_session() {
    let (router, hub) = setup(HlsLimits::default());
    let ids = futures_util::future::join_all((0..16).map(|_| open(&router, "src=cam&mp4"))).await;
    let first = &ids[0].0;
    assert!(ids.iter().all(|(id, _)| id == first), "{:?}", ids.iter().map(|(id, _)| id).collect::<Vec<_>>());
    assert_eq!(hub.get("cam").unwrap().snapshot().consumers.len(), 1);
}

/// A reader that comes after the window has filled plays the window as it is:
/// its first playlist lists the segments already complete, at once, with the
/// numbers of the session's own (it does not wait for a window of its own).
#[tokio::test(flavor = "multi_thread")]
async fn a_late_reader_is_served_the_window_already_cut() {
    let (router, _hub) = setup(HlsLimits::default());
    let (id, _) = open(&router, "src=cam&mp4").await;
    let early = playlist_with(&router, &id, 3, "m4s").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let started = std::time::Instant::now();
    let (late, _) = open(&router, "src=cam&mp4").await;
    assert_eq!(late, id);
    let got = get(&router, &format!("/api/hls/playlist.m3u8?id={late}"), false).await;
    assert_eq!(got.status, StatusCode::OK);
    assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
    let listed = segments(&got.text(), "m4s");
    assert!(listed.len() >= 3, "{listed:?}");
    assert!(listed.last() > segments(&early, "m4s").last(), "the window moved on: {listed:?}");
}
