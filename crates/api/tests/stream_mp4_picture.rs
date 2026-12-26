//! `stream.mp4?rotate=` and `scale=`, and Safari's redirect (P7, D69): the init
//! segment's matrix and `pasp` as go2rtc 1.9.15 writes them, read back from
//! the bytes of the response, and the redirect to `stream.m3u8`.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::*;
use futures_util::StreamExt;
use oxrtc_api::ApiState;
use oxrtc_core::{Codec, CodecParams, TrackInfo};
use oxrtc_mp4::fuzzing::{H264_PPS, H264_SPS, hex};
use oxrtc_mp4::reader::read_init;
use tower::ServiceExt;

const SAFARI: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15";
const CHROME: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

fn router() -> axum::Router {
    let factory = Arc::new(FakeFactory::default());
    let h264 = TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) });
    factory.add("cam", Script::tracks(vec![h264, TrackInfo::audio(Codec::Pcma, 8000, 1)], 10_000));
    let hub = hub(factory);
    hub.upsert("cam", &["fake:cam"]).unwrap();
    oxrtc_api::router(ApiState::new(hub, "1.9.15", auth()))
}

async fn get(router: &axum::Router, uri: &str, agent: Option<&str>) -> axum::response::Response {
    let mut request = Request::get(uri).header(header::AUTHORIZATION, basic(USER, PASS));
    if let Some(agent) = agent {
        request = request.header(header::USER_AGENT, agent);
    }
    router.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap()
}

/// The init segment of a `stream.mp4`: its first chunk.
async fn init(router: &axum::Router, query: &str) -> Vec<u8> {
    let response = get(router, &format!("/api/stream.mp4?src=cam&{query}"), None).await;
    assert_eq!(response.status(), StatusCode::OK, "{query}");
    let mut body = response.into_body().into_data_stream();
    let first = tokio::time::timeout(Duration::from_secs(5), body.next()).await.unwrap().unwrap().unwrap();
    read_init(&first).unwrap();
    first.to_vec()
}

/// The matrix of the first track's `tkhd` (the video's), as nine words.
fn matrix(init: &[u8]) -> [u32; 9] {
    let at = init.windows(4).position(|w| w == b"tkhd").unwrap() + 4 + 40;
    std::array::from_fn(|i| u32::from_be_bytes(init[at + 4 * i..at + 4 * i + 4].try_into().unwrap()))
}

const IDENTITY: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

#[tokio::test]
async fn rotate_turns_the_picture_in_the_init_segment_and_leaves_the_media() {
    let router = router();
    let plain = init(&router, "").await;
    assert_eq!(matrix(&plain), IDENTITY);
    for (query, expected) in [
        ("rotate=90", [0, 0x0001_0000, 0, 0xFFFF_0000, 0, 0, 0, 0, 0x4000_0000]),
        ("rotate=180", [0xFFFF_0000, 0, 0, 0, 0xFFFF_0000, 0, 0, 0, 0x4000_0000]),
        ("rotate=270", [0, 0xFFFF_0000, 0, 0x0001_0000, 0, 0, 0, 0, 0x4000_0000]),
        ("rotate=0", IDENTITY),
        ("rotate=45", IDENTITY),
        ("rotate=-90", IDENTITY),
        ("rotate=abc", IDENTITY),
    ] {
        let patched = init(&router, query).await;
        assert_eq!(matrix(&patched), expected, "{query}");
        assert_eq!(patched.len(), plain.len(), "{query}: the size does not change");
    }
    // The sound track is not turned: its tkhd is the second.
    let turned = init(&router, "rotate=90&mp4=flac").await;
    let second = turned.windows(4).enumerate().filter(|(_, w)| *w == b"tkhd").nth(1).unwrap().0 + 4 + 40;
    assert_eq!(u32::from_be_bytes(turned[second..second + 4].try_into().unwrap()), 0x0001_0000);
}

#[tokio::test]
async fn scale_sets_the_pixel_aspect_ratio() {
    let router = router();
    let plain = init(&router, "").await;
    let scaled = init(&router, "scale=4:3").await;
    assert_eq!(scaled.len(), plain.len() + 16, "the pasp box is added: go2rtc's has one already");
    let at = scaled.windows(4).position(|w| w == b"pasp").unwrap();
    assert_eq!(&scaled[at - 4..at + 12], &[0, 0, 0, 16, b'p', b'a', b's', b'p', 0, 0, 0, 4, 0, 0, 0, 3][..]);
    for odd in ["scale=4", "scale=0:3", "scale=a:b"] {
        assert_eq!(init(&router, odd).await.len(), plain.len(), "{odd}: go2rtc patches nothing");
    }
    // Both at once.
    let both = init(&router, "rotate=90&scale=16:9").await;
    assert_eq!(matrix(&both)[1], 0x0001_0000);
    assert!(both.windows(4).any(|w| w == b"pasp"));
}

#[tokio::test]
async fn safari_is_redirected_to_hls_and_the_others_are_not() {
    let router = router();
    let response = get(&router, "/api/stream.mp4?src=cam", Some(SAFARI)).await;
    assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(response.headers()[header::LOCATION], "/api/stream.m3u8?src=cam&mp4");
    let response = get(&router, "/api/stream.mp4?src=cam&mp4=flac&video=h264", Some(SAFARI)).await;
    assert_eq!(response.headers()[header::LOCATION], "/api/stream.m3u8?src=cam&mp4=flac&video=h264");
    // The redirect is to a playlist this server answers, with the same credential.
    let master = get(&router, "/api/stream.m3u8?src=cam&mp4", Some(SAFARI)).await;
    assert_eq!(master.status(), StatusCode::OK);
    // A named recording (duration) is served, as is every other agent, and Chrome says Safari too.
    for (uri, agent) in [
        ("/api/stream.mp4?src=cam&duration=1", Some(SAFARI)),
        ("/api/stream.mp4?src=cam", Some(CHROME)),
        ("/api/stream.mp4?src=cam", Some("VLC/3.0.20 LibVLC/3.0.20")),
        ("/api/stream.mp4?src=cam", None),
    ] {
        let response = get(&router, uri, agent).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri} {agent:?}");
        assert_eq!(response.headers()[header::CONTENT_TYPE].to_str().unwrap().split(';').next().unwrap(), "video/mp4");
    }
    // The credential is asked first: no redirect for a caller with none.
    let anonymous = router
        .clone()
        .oneshot(
            Request::get("/api/stream.mp4?src=cam").header(header::USER_AGENT, SAFARI).body(Body::empty()).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
}
