//! `GET /api/stream.aac` (P7): a stream's AAC as ADTS over a chunked body,
//! one header per access unit; the errors go2rtc gives a stream with no AAC;
//! the response bounds it shares with `stream.mp4`; the end of the subscription
//! with the body.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::*;
use futures_util::StreamExt;
use oxrtc_api::{ApiState, Mp4Limits};
use oxrtc_core::{Codec, CodecParams, Hub, TrackInfo};
use tower::ServiceExt;

fn aac(config: &'static [u8], rate: u32, channels: u16) -> TrackInfo {
    TrackInfo::audio(Codec::Aac, rate, channels)
        .with_params(CodecParams::Aac { config: bytes::Bytes::from_static(config) })
}

/// `music`: AAC-LC 48 kHz stereo; `mono`: 16 kHz mono; `cam`: H.264 and A-law;
/// `silent`: H.264 alone; `both`: H.264 and AAC.
fn setup(limits: Mp4Limits) -> (axum::Router, Arc<Hub>) {
    let factory = Arc::new(FakeFactory::default());
    factory.add("music", Script::tracks(vec![aac(&[0x11, 0x90], 48_000, 2)], 100_000));
    factory.add("mono", Script::tracks(vec![aac(&[0x14, 0x08], 16_000, 1)], 100_000));
    factory
        .add("cam", Script::tracks(vec![TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Pcma, 8000, 1)], 1000));
    factory.add("silent", Script::tracks(vec![TrackInfo::video(Codec::H264)], 1000));
    factory.add("both", Script::tracks(vec![TrackInfo::video(Codec::H264), aac(&[0x11, 0x90], 48_000, 2)], 100_000));
    let hub = hub(factory);
    for name in ["music", "mono", "cam", "silent", "both"] {
        hub.upsert(name, &[&format!("fake:{name}")]).unwrap();
    }
    (oxrtc_api::router(ApiState::new(hub.clone(), "1.9.15", auth()).with_mp4_limits(limits)), hub)
}

async fn get(router: &axum::Router, uri: &str) -> axum::response::Response {
    let request = Request::get(uri).header(header::AUTHORIZATION, basic(USER, PASS)).body(Body::empty()).unwrap();
    router.clone().oneshot(request).await.unwrap()
}

/// (object type, rate index, channels, length) of an ADTS header.
fn header_of(frame: &[u8]) -> (u8, u8, u8, usize) {
    assert_eq!(&frame[..2], &[0xFF, 0xF1], "ADTS sync, MPEG-4, no CRC");
    let length = (usize::from(frame[3] & 3) << 11) | (usize::from(frame[4]) << 3) | usize::from(frame[5] >> 5);
    ((frame[2] >> 6) + 1, (frame[2] >> 2) & 0xF, ((frame[2] & 1) << 2) | (frame[3] >> 6), length)
}

async fn chunk(body: &mut axum::body::BodyDataStream) -> bytes::Bytes {
    tokio::time::timeout(Duration::from_secs(5), body.next()).await.unwrap().unwrap().unwrap()
}

#[tokio::test]
async fn the_streams_aac_is_written_as_adts_one_header_an_access_unit() {
    let (router, _hub) = setup(Mp4Limits::default());
    for (src, expected) in [("music", (2, 3, 2)), ("mono", (2, 8, 1)), ("both", (2, 3, 2))] {
        let response = get(&router, &format!("/api/stream.aac?src={src}")).await;
        assert_eq!(response.status(), StatusCode::OK, "{src}");
        assert_eq!(response.headers()[header::CONTENT_TYPE], "audio/aac");
        assert!(!response.headers().contains_key(header::CONTENT_LENGTH), "chunked");
        let mut body = response.into_body().into_data_stream();
        for _ in 0..5 {
            let unit = chunk(&mut body).await;
            let (profile, rate, channels, length) = header_of(&unit);
            assert_eq!((profile, rate, channels), expected, "{src}");
            assert_eq!(length, unit.len(), "{src}: the header counts its access unit");
            assert_eq!(&unit[7..], &[0xd5; 160][..]);
        }
    }
}

#[tokio::test]
async fn a_stream_with_no_aac_is_go2rtcs_error() {
    let (router, _hub) = setup(Mp4Limits::default());
    // go2rtc: 500 "streams: codecs not matched"; here the encode of the sound is FFmpeg's, which these tests have not.
    for src in ["cam", "silent"] {
        let response = get(&router, &format!("/api/stream.aac?src={src}")).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR, "{src}");
        let text =
            String::from_utf8(axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
        assert!(text.contains("codecs not matched"), "{src}: {text}");
    }
    assert_eq!(get(&router, "/api/stream.aac?src=nothing").await.status(), StatusCode::NOT_FOUND);
    assert_eq!(get(&router, "/api/stream.aac").await.status(), StatusCode::BAD_REQUEST);
    let anonymous =
        router.clone().oneshot(Request::get("/api/stream.aac?src=music").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_response_bounds_are_stream_mp4s_and_the_subscription_ends_with_the_body() {
    let limits = Mp4Limits { max_responses_per_ip: 1, ..Mp4Limits::default() };
    let (router, hub) = setup(limits);
    let consumers = || hub.get("music").unwrap().snapshot().consumers.len();
    let first = get(&router, "/api/stream.aac?src=music").await;
    assert_eq!(first.status(), StatusCode::OK);
    let mut body = first.into_body().into_data_stream();
    chunk(&mut body).await;
    assert_eq!(consumers(), 1);
    let kinds: Vec<String> = hub.get("music").unwrap().snapshot().consumers.iter().map(|c| c.kind.clone()).collect();
    assert_eq!(kinds, ["adts"], "listed as go2rtc lists it");
    // One address, one slot: the second is refused, as stream.mp4's.
    assert_eq!(get(&router, "/api/stream.aac?src=music").await.status(), StatusCode::SERVICE_UNAVAILABLE);
    drop(body);
    assert!(eventually(Duration::from_secs(5), || consumers() == 0).await, "the subscription goes with the body");
    // The slot is free again.
    assert_eq!(get(&router, "/api/stream.aac?src=music").await.status(), StatusCode::OK);
}
