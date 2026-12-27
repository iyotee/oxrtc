//! `hls.segment_ms`, `hls.part_ms` and `hls.segment_count` (P7, MediaMTX's
//! `hlsSegmentDuration`, `hlsPartDuration` and `hlsSegmentCount`): read from
//! the file, they reach the sessions' playlists - the segments' lengths, the
//! parts' target and how many segments a playlist keeps.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::*;
use oxrtc_api::{ApiState, HlsLimits, config};
use oxrtc_core::{Codec, CodecParams, TrackInfo};
use oxrtc_mp4::fuzzing::{H264_PPS, H264_SPS, hex};
use tower::ServiceExt;

/// `video`: H.264, a picture every 20 ms of 40 ms of media, a keyframe every
/// tenth, so every 400 ms of media.
fn router(limits: HlsLimits) -> axum::Router {
    let factory = Arc::new(FakeFactory::default());
    let track = TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) });
    factory.add("video", Script::tracks(vec![track], 100_000));
    let hub = hub(factory);
    hub.upsert("video", &["fake:video"]).unwrap();
    oxrtc_api::router(ApiState::new(hub, "1.9.15", auth()).with_hls_limits(limits))
}

async fn get(router: &axum::Router, uri: &str, authenticated: bool) -> (StatusCode, String) {
    let mut request = Request::get(uri);
    if authenticated {
        request = request.header(header::AUTHORIZATION, basic(USER, PASS));
    }
    let response = router.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
    let (parts, body) = response.into_parts();
    (parts.status, String::from_utf8(axum::body::to_bytes(body, usize::MAX).await.unwrap().to_vec()).unwrap())
}

/// The media playlist of a new session once it lists `count` segments, and
/// at least `wait` has passed (the stream is 2x real time).
async fn playlist(router: &axum::Router, count: usize, wait: Duration) -> String {
    let (status, master) = get(router, "/api/stream.m3u8?src=video&mp4", true).await;
    assert_eq!(status, StatusCode::OK, "{master}");
    let id = master.lines().last().unwrap().strip_prefix("hls/playlist.m3u8?id=").unwrap().to_owned();
    let until = Instant::now() + wait;
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (status, text) = get(router, &format!("/api/hls/playlist.m3u8?id={id}"), false).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        if text.matches("#EXTINF:").count() >= count && Instant::now() >= until {
            return text;
        }
        assert!(Instant::now() < until + Duration::from_secs(10), "no playlist with {count} segments: {text}");
    }
}

fn durations(playlist: &str) -> Vec<f64> {
    playlist
        .lines()
        .filter_map(|l| l.strip_prefix("#EXTINF:"))
        .map(|d| d.trim_end_matches(',').parse().unwrap())
        .collect()
}

fn limits_of(yaml: &str) -> HlsLimits {
    config::parse(yaml).unwrap().0.hls.limits()
}

#[test]
fn the_keys_over_their_defaults_reach_the_limits() {
    let defaults = HlsLimits::default();
    assert_eq!(
        (defaults.segment, defaults.part, defaults.segments),
        (Duration::from_secs(1), Duration::from_millis(100), 7),
        "MediaMTX's hlsSegmentDuration, the F6 review's part and hlsSegmentCount"
    );
    let set = limits_of("hls:\n  segment_ms: 400\n  part_ms: 40\n  segment_count: 3\n");
    assert_eq!((set.segment, set.part, set.segments), (Duration::from_millis(400), Duration::from_millis(40), 3));
    // One alone keeps the others' defaults.
    assert_eq!(limits_of("hls:\n  segment_count: 4\n").segment, defaults.segment);
    assert_eq!(limits_of("hls:\n  segment_ms: 2000\n").segments, defaults.segments);
}

#[test]
fn every_key_is_held_at_its_limits() {
    for (yaml, ok) in [
        ("hls:\n  segment_ms: 199\n", false),
        ("hls:\n  segment_ms: 200\n", true),
        ("hls:\n  segment_ms: 10000\n", true),
        ("hls:\n  segment_ms: 10001\n", false),
        ("hls:\n  part_ms: 19\n", false),
        ("hls:\n  part_ms: 20\n", true),
        ("hls:\n  part_ms: 1000\n", true),
        ("hls:\n  part_ms: 1001\n", false),
        ("hls:\n  segment_count: 2\n", false),
        ("hls:\n  segment_count: 3\n", true),
        ("hls:\n  segment_count: 30\n", true),
        ("hls:\n  segment_count: 31\n", false),
        ("hls:\n  segment_count: -3\n", false),
        ("hls:\n  segment_ms: 1.5\n", false),
        ("hls:\n  part_ms: soon\n", false),
        // A part is a piece of a segment, whichever key is the one that is set.
        ("hls:\n  segment_ms: 200\n  part_ms: 300\n", false),
        ("hls:\n  segment_ms: 200\n  part_ms: 200\n", true),
        ("hls:\n  part_ms: 1000\n", true),
        ("hls:\n  segment_ms:\n  part_ms:\n  segment_count:\n", true),
    ] {
        assert_eq!(config::parse(yaml).is_ok(), ok, "{yaml}");
    }
    let error = config::parse("hls:\n  segment_ms: 200\n  part_ms: 300\n").unwrap_err().to_string();
    assert!(error.contains("hls.part_ms") && error.contains("hls.segment_ms"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shorter_segment_and_a_smaller_count_reach_the_playlist() {
    // Default: a segment ends at the first keyframe past a second (1.2 s of media here).
    let by_default = playlist(&router(HlsLimits::default()), 3, Duration::from_millis(1500)).await;
    let long = durations(&by_default);
    assert!(long.iter().skip(2).all(|d| *d > 0.9), "{long:?}");
    assert!(by_default.contains("PART-TARGET=0.1"), "{by_default}");

    // 400 ms segments, 40 ms parts, three segments kept: the stream is well past
    // three segments after 1.5 s, and the playlist lists three (more would be a leak).
    let limits = limits_of("hls:\n  segment_ms: 400\n  part_ms: 40\n  segment_count: 3\n");
    let short = playlist(&router(limits), 3, Duration::from_millis(1500)).await;
    let lengths = durations(&short);
    assert_eq!(lengths.len(), 3, "three segments kept: {short}");
    assert!(lengths.iter().all(|d| *d < 0.6 && *d > 0.3), "400 ms segments: {lengths:?}");
    assert!(short.contains("PART-TARGET=0.04"), "40 ms parts: {short}");
    let sequence: u64 = short.lines().find_map(|l| l.strip_prefix("#EXT-X-MEDIA-SEQUENCE:")).unwrap().parse().unwrap();
    assert!(sequence > 0, "the window moved on past what it keeps: {short}");
}
