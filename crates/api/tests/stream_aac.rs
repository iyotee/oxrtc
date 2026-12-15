//! `GET /api/stream.aac` (F14, TSOUT1): go2rtc's `audio/aac` ADTS stream of
//! the stream's AAC track, each frame behind the header its config says,
//! `duration` and `filename` as `stream.mp4`'s, a stream with no AAC
//! answered `404` with what it carries, the bounds it shares with the MP4
//! responses, the end of the subscription with the body, the server's stop,
//! a silent source and a slow reader.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use bytes::Bytes;
use common::*;
use futures_util::StreamExt;
use oxrtc_api::{ApiState, Mp4Limits, ServeLimits};
use oxrtc_core::{Codec, CodecParams, Hub, TrackInfo};
use oxrtc_mp4::fuzzing::{H264_PPS, H264_SPS, hex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tower::ServiceExt;

/// AAC-LC, 48 kHz, stereo.
const CONFIG: &[u8] = &[0x11, 0x90];
/// A frame of the fake source: 160 bytes of 0xd5, behind a 7-byte header.
const FRAME: usize = 167;

fn aac() -> TrackInfo {
    TrackInfo::audio(Codec::Aac, 48_000, 2).with_params(CodecParams::Aac { config: Bytes::from_static(CONFIG) })
}

fn h264() -> TrackInfo {
    TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) })
}

/// `cam`: H.264 and AAC; `sound`: AAC alone; `slow`: AAC alone with 8 KB frames;
/// `few`: 15 frames; `alaw`, `opus`, `video`: no AAC; `odd`: AAC at an explicit
/// rate, which ADTS cannot name; `bare`: AAC with no config.
fn setup(limits: Mp4Limits) -> (ApiState, Arc<Hub>) {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::tracks(vec![h264(), aac()], 10_000));
    factory.add("sound", Script::tracks(vec![aac()], 10_000));
    factory.add(
        "slow",
        Script { audio_bytes: 8000, interval: Duration::from_millis(2), ..Script::tracks(vec![aac()], 100_000) },
    );
    factory.add("few", Script::tracks(vec![aac()], 15));
    factory.add("alaw", Script::tracks(vec![h264(), TrackInfo::audio(Codec::Pcma, 8000, 1)], 10_000));
    factory.add("opus", Script::tracks(vec![TrackInfo::audio(Codec::Opus, 48_000, 2)], 10_000));
    factory.add("video", Script::tracks(vec![h264()], 10_000));
    let odd = TrackInfo::audio(Codec::Aac, 48_000, 2)
        .with_params(CodecParams::Aac { config: Bytes::from_static(&[0x17, 0x80, 0x5d, 0xc0, 0x10]) });
    factory.add("odd", Script::tracks(vec![odd], 10_000));
    factory.add("bare", Script::tracks(vec![TrackInfo::audio(Codec::Aac, 48_000, 2)], 10_000));
    let hub = hub(factory);
    for name in ["cam", "sound", "slow", "few", "alaw", "opus", "video", "odd", "bare"] {
        hub.upsert(name, &[&format!("fake:{name}")]).unwrap();
    }
    (ApiState::new(hub.clone(), "1.9.15", auth()).with_mp4_limits(limits), hub)
}

fn get(uri: &str) -> Request<Body> {
    Request::get(uri).header(header::AUTHORIZATION, basic(USER, PASS)).body(Body::empty()).unwrap()
}

/// A response's status, headers, and its body chunk by chunk.
struct Streamed {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: axum::body::BodyDataStream,
}

impl Streamed {
    async fn of(router: &axum::Router, uri: &str) -> Self {
        let response = router.clone().oneshot(get(uri)).await.unwrap();
        let (parts, body) = response.into_parts();
        Self { status: parts.status, headers: parts.headers, body: body.into_data_stream() }
    }

    fn header(&self, name: header::HeaderName) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }

    async fn chunk(&mut self) -> Option<Bytes> {
        tokio::time::timeout(Duration::from_secs(5), self.body.next()).await.unwrap().map(Result::unwrap)
    }

    /// Every chunk to the end of the body.
    async fn all(&mut self) -> Vec<Bytes> {
        let mut chunks = Vec::new();
        while let Some(chunk) = self.chunk().await {
            chunks.push(chunk);
        }
        chunks
    }
}

fn consumers(hub: &Hub, stream: &str) -> Vec<oxrtc_core::ConsumerSnapshot> {
    hub.get(stream).unwrap().snapshot().consumers
}

/// The ADTS frames of `chunks`: each header read back, its payload's length.
fn frames(chunks: &[Bytes]) -> Vec<usize> {
    let bytes: Vec<u8> = chunks.iter().flat_map(|c| c.iter().copied()).collect();
    let mut at = 0;
    let mut lengths = Vec::new();
    while at < bytes.len() {
        let head = &bytes[at..at + 7];
        assert_eq!((head[0], head[1] & 0xF6), (0xFF, 0xF0), "a syncword at {at}");
        let length = ((usize::from(head[3]) & 3) << 11) | (usize::from(head[4]) << 3) | (usize::from(head[5]) >> 5);
        assert!(length > 7 && at + length <= bytes.len(), "a whole frame at {at}: {length}");
        lengths.push(length - 7);
        at += length;
    }
    lengths
}

#[tokio::test]
async fn go2rtcs_headers_then_one_adts_frame_a_chunk_from_the_aac_track() {
    let (state, hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    for src in ["sound", "cam"] {
        let mut streamed = Streamed::of(&router, &format!("/api/stream.aac?src={src}")).await;
        assert_eq!(streamed.status, StatusCode::OK, "{src}");
        assert_eq!(streamed.header(header::CONTENT_TYPE), "audio/aac");
        assert_eq!(streamed.header(header::CONTENT_LENGTH), "", "a progressive body has no length: chunked");
        assert_eq!(streamed.header(header::CONTENT_DISPOSITION), "");
        let first = streamed.chunk().await.unwrap();
        // The header of an AAC-LC 48 kHz stereo frame of 167 bytes, then its payload as it came.
        assert_eq!(&first[..7], &[0xFF, 0xF1, 0x4C, 0x80, 0x14, 0xFF, 0xFC], "{src}");
        assert_eq!(&first[7..], &[0xd5; 160]);
        let mut chunks = vec![first];
        for _ in 0..30 {
            chunks.push(streamed.chunk().await.unwrap());
        }
        assert!(chunks.iter().all(|c| c.len() == FRAME));
        assert_eq!(frames(&chunks), vec![160; 31]);
        let listed = consumers(&hub, src);
        assert_eq!((listed.len(), listed[0].kind.as_str(), listed[0].class.as_str()), (1, "aac", "live"));
        drop(streamed);
        assert!(eventually(Duration::from_millis(300), || consumers(&hub, src).is_empty()).await, "dropped, it ends");
    }
}

#[tokio::test]
async fn ten_readers_each_read_the_same_frames_and_one_that_leaves_frees_its_slot() {
    let (state, hub) = setup(Mp4Limits { max_responses: 11, ..Mp4Limits::default() });
    let router = oxrtc_api::router(state);
    let mut readers = Vec::new();
    for _ in 0..10 {
        readers.push(Streamed::of(&router, "/api/stream.aac?src=sound").await);
    }
    assert_eq!(consumers(&hub, "sound").len(), 10);
    for reader in &mut readers {
        let mut chunks = Vec::new();
        for _ in 0..10 {
            chunks.push(reader.chunk().await.unwrap());
        }
        assert_eq!(frames(&chunks), vec![160; 10]);
    }
    readers.truncate(9);
    assert!(eventually(Duration::from_millis(500), || consumers(&hub, "sound").len() == 9).await);
    assert_eq!(Streamed::of(&router, "/api/stream.aac?src=sound").await.status, StatusCode::OK, "a slot freed");
}

#[tokio::test]
async fn the_query_filters_and_start_are_read_as_go2rtc_and_the_other_routes_read_them() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    // go2rtc reads no filter: the route is the AAC track, whatever `audio` says.
    for query in ["", "&video", "&audio=pcma", "&mp4=all", "&queue=recorder", "&start=next", "&start=cache"] {
        let streamed = Streamed::of(&router, &format!("/api/stream.aac?src=cam{query}")).await;
        assert_eq!(streamed.status, StatusCode::OK, "{query}");
        assert_eq!(streamed.header(header::CONTENT_TYPE), "audio/aac", "{query}");
    }
    for (query, text) in [("&queue=fast", "queue"), ("&start=later", "start")] {
        let reply = router.clone().oneshot(get(&format!("/api/stream.aac?src=cam{query}"))).await.unwrap();
        assert_eq!(reply.status(), StatusCode::BAD_REQUEST, "{query}");
        let body = axum::body::to_bytes(reply.into_body(), 4096).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains(text), "{query}");
    }
}

#[tokio::test]
async fn audio_starts_at_once_whatever_the_start() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    for start in ["cache", "next"] {
        let began = Instant::now();
        let mut streamed = Streamed::of(&router, &format!("/api/stream.aac?src=cam&start={start}")).await;
        streamed.chunk().await.unwrap();
        assert!(began.elapsed() < Duration::from_millis(500), "{start}: {:?}", began.elapsed());
    }
}

#[tokio::test]
async fn duration_ends_the_response_after_that_much_media() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    let began = Instant::now();
    let chunks = Streamed::of(&router, "/api/stream.aac?src=sound&duration=1").await.all().await;
    // The fake source stamps a frame every 3600 ticks of a 48 kHz clock: 75 ms.
    // A second of media is the frames at 0, 75 ... 975 ms.
    assert_eq!(frames(&chunks).len(), 14);
    assert!(began.elapsed() < Duration::from_millis(900), "ended on the media: {:?}", began.elapsed());
}

#[tokio::test]
async fn filename_gives_content_disposition() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    let streamed = Streamed::of(&router, "/api/stream.aac?src=sound&filename=radio.aac").await;
    assert_eq!(streamed.header(header::CONTENT_DISPOSITION), "attachment; filename=\"radio.aac\"");
    let streamed = Streamed::of(&router, "/api/stream.aac?src=sound&filename=a%22%0D%0Ab.aac").await;
    assert_eq!(streamed.header(header::CONTENT_DISPOSITION), "attachment; filename=\"a_b.aac\"");
}

#[tokio::test]
async fn a_stream_with_no_aac_is_a_404_that_says_what_it_carries() {
    let (logs, _guard) = Logs::capture();
    let (state, hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    for (uri, status, text) in [
        ("/api/stream.aac?src=nope", StatusCode::NOT_FOUND, "stream not found"),
        ("/api/stream.aac", StatusCode::BAD_REQUEST, "src is required"),
        ("/api/stream.aac?src=alaw", StatusCode::NOT_FOUND, "no AAC track (it carries h264, pcma)"),
        ("/api/stream.aac?src=opus", StatusCode::NOT_FOUND, "no AAC track (it carries opus)"),
        ("/api/stream.aac?src=video", StatusCode::NOT_FOUND, "no AAC track (it carries h264)"),
        ("/api/stream.aac?src=odd", StatusCode::INTERNAL_SERVER_ERROR, "cannot be written as ADTS"),
        ("/api/stream.aac?src=bare", StatusCode::INTERNAL_SERVER_ERROR, "AudioSpecificConfig"),
    ] {
        let reply = router.clone().oneshot(get(uri)).await.unwrap();
        assert_eq!(reply.status(), status, "{uri}");
        let body = axum::body::to_bytes(reply.into_body(), 4096).await.unwrap();
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains(text), "{uri}: {body}");
    }
    assert!(logs.text().contains("api: stream.aac refused"), "{}", logs.text());
    for name in ["alaw", "opus", "video", "odd", "bare"] {
        assert!(
            eventually(Duration::from_millis(500), || consumers(&hub, name).is_empty()).await,
            "{name}: a refused reader leaves no consumer"
        );
    }
}

#[tokio::test]
async fn aac_responses_share_the_bound_of_the_mp4_ones() {
    let (logs, _guard) = Logs::capture();
    let limits = Mp4Limits { max_responses_per_ip: 2, ..Mp4Limits::default() };
    let (state, _hub) = setup(limits);
    let router = oxrtc_api::router(state);
    let first = Streamed::of(&router, "/api/stream.aac?src=sound").await;
    let _second = Streamed::of(&router, "/api/stream.mp4?src=cam").await;
    let third = Streamed::of(&router, "/api/stream.aac?src=sound").await;
    assert_eq!(third.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(logs.text().contains("api: per-address aac response limit reached, refusing"), "{}", logs.text());
    let mp4 = router.clone().oneshot(get("/api/stream.mp4?src=cam")).await.unwrap();
    assert_eq!(mp4.status(), StatusCode::SERVICE_UNAVAILABLE, "stream.mp4 meets the same bound");
    drop(first);
    assert_eq!(Streamed::of(&router, "/api/stream.aac?src=sound").await.status, StatusCode::OK, "a slot freed");
    let total = Mp4Limits { max_responses: 1, ..Mp4Limits::default() };
    let router = oxrtc_api::router(setup(total).0);
    let _held = Streamed::of(&router, "/api/stream.aac?src=sound").await;
    let refused = router.clone().oneshot(get("/api/stream.aac?src=sound")).await.unwrap();
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(refused.into_body(), 4096).await.unwrap();
    assert_eq!(&body[..], b"too many aac responses");
}

#[tokio::test]
async fn a_silent_source_ends_the_response() {
    let limits = Mp4Limits { silence: Duration::from_millis(300), ..Mp4Limits::default() };
    let (state, _hub) = setup(limits);
    let router = oxrtc_api::router(state);
    let began = Instant::now();
    let chunks = Streamed::of(&router, "/api/stream.aac?src=few").await.all().await;
    assert_eq!(frames(&chunks).len(), 15);
    assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
}

#[tokio::test]
async fn a_slow_reader_loses_frames_and_goes_on_with_whole_ones() {
    let (logs, _guard) = Logs::capture();
    let (state, hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    let mut streamed = Streamed::of(&router, "/api/stream.aac?src=slow").await;
    streamed.chunk().await.unwrap();
    // 4 MB/s, not read for longer than a live reader's queue holds (2 s).
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let mut got = Vec::new();
    for _ in 0..1500 {
        got.push(streamed.chunk().await.unwrap());
    }
    assert!(consumers(&hub, "slow")[0].dropped > 0, "the stream's listing counts the loss");
    assert_eq!(frames(&got).len(), 1500, "every chunk a whole ADTS frame");
    assert!(eventually(Duration::from_secs(2), || logs.text().contains("aac reader fell behind the stream")).await);
}

/// `GET path` over `stream` with the API's credential: the response head.
async fn head_over(stream: &mut TcpStream, path: &str) -> String {
    let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\nAuthorization: {}\r\n\r\n", basic(USER, PASS));
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    String::from_utf8(head).unwrap()
}

#[tokio::test]
async fn over_tcp_it_is_chunked_and_ends_with_its_client() {
    let (state, hub) = setup(Mp4Limits::default());
    let server = common::ws::serve(state, ServeLimits::default()).await;
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    let local = stream.local_addr().unwrap();
    let head = head_over(&mut stream, "/api/stream.aac?src=sound").await.to_ascii_lowercase();
    assert!(head.starts_with("http/1.1 200") && head.contains("transfer-encoding: chunked"), "{head}");
    assert!(head.contains("content-type: audio/aac"), "{head}");
    let mut some = vec![0; 2048];
    stream.read_exact(&mut some).await.unwrap();
    assert_eq!(consumers(&hub, "sound")[0].remote, Some(local.to_string()));
    drop(stream);
    assert!(eventually(Duration::from_millis(300), || consumers(&hub, "sound").is_empty()).await, "its client gone");
}

#[tokio::test]
async fn the_servers_stop_ends_the_body_at_once() {
    let (state, hub) = setup(Mp4Limits::default());
    let server = common::ws::serve(state, ServeLimits::default()).await;
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    head_over(&mut stream, "/api/stream.aac?src=sound").await;
    let stopped = Instant::now();
    server.cancel.cancel();
    let mut rest = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut rest)).await;
    assert!(read.is_ok(), "the response ended");
    assert!(rest.ends_with(b"0\r\n\r\n"), "a complete chunked body");
    tokio::time::timeout(Duration::from_secs(2), server.task).await.unwrap().unwrap().unwrap();
    assert!(stopped.elapsed() < oxrtc_api::SHUTDOWN_GRACE, "before the grace: {:?}", stopped.elapsed());
    assert!(eventually(Duration::from_millis(300), || consumers(&hub, "sound").is_empty()).await);
}

#[tokio::test]
async fn it_asks_for_a_credential_as_every_route_does() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    let reply = router.oneshot(Request::get("/api/stream.aac?src=sound").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
}
