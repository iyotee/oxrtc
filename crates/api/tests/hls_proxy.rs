//! HLS through the WebRTC Camera card's Home Assistant proxy (D53): the card
//! (AlexxIT/WebRTC v3.6.1) plays a session opened over `/api/ws` from its
//! own `/api/webrtc/hls/<file>` view, which forwards four file names alone -
//! `playlist.m3u8`, `init.mp4`, `segment.m4s`, `segment.ts` - with their
//! query. Every address a media playlist names must be one of them: parts
//! are `segment.<ext>?id=&n=&p=`, the same bytes as the older `part.<ext>`.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::*;
use oxrtc_api::ApiState;
use oxrtc_core::{Codec, CodecParams, Hub, TrackInfo};
use oxrtc_mp4::fuzzing::{H264_PPS, H264_SPS, hex};
use tower::ServiceExt;

/// The names `custom_components/webrtc/__init__.py` (`HLSView`) forwards.
const CARD_FORWARDS: [&str; 4] = ["playlist.m3u8", "init.mp4", "segment.m4s", "segment.ts"];

fn setup() -> (axum::Router, Arc<Hub>) {
    let h264 = TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) });
    let aac = TrackInfo::audio(Codec::Aac, 48_000, 2)
        .with_params(CodecParams::Aac { config: bytes::Bytes::from_static(&[0x11, 0x90]) });
    let factory = Arc::new(FakeFactory::default());
    // 25 pictures a second in real time, a keyframe a second, with sound.
    factory.add(
        "cam",
        Script { interval: Duration::from_millis(40), keyframe_every: 25, ..Script::tracks(vec![h264, aac], 100_000) },
    );
    let hub = hub(factory);
    hub.upsert("cam", &["fake:cam"]).unwrap();
    let state = ApiState::new(hub.clone(), "1.9.15", auth());
    (oxrtc_api::router(state), hub)
}

async fn get(router: &axum::Router, uri: &str, authenticated: bool) -> (StatusCode, Vec<u8>) {
    let mut request = Request::get(uri);
    if authenticated {
        request = request.header(header::AUTHORIZATION, basic(USER, PASS));
    }
    let response = router.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
    let status = response.status();
    (status, axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap().to_vec())
}

/// What the card's view does with `/api/webrtc/hls/<uri>`: `404` for any
/// other file name, else the server's `/api/hls/<uri>`.
async fn through_the_card(router: &axum::Router, uri: &str) -> (StatusCode, Vec<u8>) {
    let name = uri.split('?').next().unwrap_or_default();
    if !CARD_FORWARDS.contains(&name) {
        return (StatusCode::NOT_FOUND, Vec::new());
    }
    get(router, &format!("/api/hls/{uri}"), false).await
}

/// The media playlist of a new session once it lists parts of a complete
/// segment past the first (the first keyframe alone, D47), and every address
/// it names.
async fn session_playlist(router: &axum::Router, query: &str) -> (String, String, Vec<String>) {
    let (status, master) = get(router, &format!("/api/stream.m3u8?{query}"), true).await;
    assert_eq!(status, StatusCode::OK);
    let master = String::from_utf8(master).unwrap();
    let id = master.lines().last().unwrap().strip_prefix("hls/playlist.m3u8?id=").unwrap().to_owned();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let (status, body) = through_the_card(router, &format!("playlist.m3u8?id={id}")).await;
        assert_eq!(status, StatusCode::OK);
        let text = String::from_utf8(body).unwrap();
        let mut uris: Vec<String> =
            text.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).map(str::to_owned).collect();
        uris.extend(text.split("URI=\"").skip(1).filter_map(|r| r.split('"').next()).map(str::to_owned));
        let complete_parts = text.lines().filter(|l| l.starts_with("#EXT-X-PART:")).count();
        let whole = uris.iter().filter(|u| !u.contains("&p=") && u.contains("&n=")).count();
        if (complete_parts > 3 && whole >= 2) || Instant::now() > deadline {
            return (id, text, uris);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_address_of_a_low_latency_session_passes_the_card_s_proxy() {
    let (router, _hub) = setup();
    for (query, ext) in [("src=cam&mp4", "m4s"), ("src=cam", "ts")] {
        let (_, text, uris) = session_playlist(&router, query).await;
        assert!(uris.iter().any(|u| u.contains("&p=")), "{query}: parts listed: {text}");
        // The newest part is the preload hint, answered once it is complete.
        for uri in &uris {
            let (status, body) = through_the_card(&router, uri).await;
            assert_eq!(status, StatusCode::OK, "{query}: {uri} through the card's proxy");
            assert!(!body.is_empty(), "{query}: {uri}");
            assert!(uri.starts_with("init.mp4") || uri.starts_with(&format!("segment.{ext}")), "{uri}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_part_under_the_segment_s_name_is_the_part() {
    let (router, _hub) = setup();
    for (query, ext) in [("src=cam&mp4", "m4s"), ("src=cam", "ts")] {
        let (id, text, uris) = session_playlist(&router, query).await;
        let parts: Vec<&String> = uris.iter().filter(|u| u.contains("&p=")).collect();
        assert!(parts.len() > 3, "{text}");
        for uri in parts.iter().take(4) {
            let (n, p) = uri.split("&n=").nth(1).unwrap().split_once("&p=").unwrap();
            let (status, by_segment) =
                get(&router, &format!("/api/hls/segment.{ext}?id={id}&n={n}&p={p}"), false).await;
            assert_eq!(status, StatusCode::OK);
            let (status, by_part) = get(&router, &format!("/api/hls/part.{ext}?id={id}&n={n}&p={p}"), false).await;
            assert_eq!(status, StatusCode::OK, "the older name still answers");
            assert_eq!(by_segment, by_part, "{query}: part {n}.{p}");
        }
        // A whole segment is still the segment, not its first part.
        let whole = uris.iter().rfind(|u| !u.contains("&p=") && u.starts_with("segment.")).unwrap();
        let n = whole.split("&n=").nth(1).unwrap();
        let (_, segment) = get(&router, &format!("/api/hls/segment.{ext}?id={id}&n={n}"), false).await;
        let (_, first_part) = get(&router, &format!("/api/hls/segment.{ext}?id={id}&n={n}&p=0"), false).await;
        assert!(segment.len() > first_part.len(), "{query}: segment {n}");
        // A part of no session, or past what a session writes.
        let (status, _) = get(&router, &format!("/api/hls/segment.{ext}?id={id}&n={n}&p=99999"), false).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = get(&router, &format!("/api/hls/segment.{ext}?id={id}&p=0"), false).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "n is required");
    }
}
