//! `GET /api/stream.ts` (F14, TSOUT2): the stream as endless MPEG-TS, the
//! tables first and again before every keyframe and every 100 ms, a clock
//! reference on each picture, go2rtc's query, the bounds it shares with the
//! MP4 responses, the end of the subscription with the body, the server's
//! stop and a silent source.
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

const PMT_PID: u16 = 0x1000;
const VIDEO_PID: u16 = 0x100;

fn aac() -> TrackInfo {
    TrackInfo::audio(Codec::Aac, 48_000, 2).with_params(CodecParams::Aac { config: Bytes::from_static(&[0x11, 0x90]) })
}

fn h264() -> TrackInfo {
    TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) })
}

/// `cam`: H.264 and AAC; `picture`: H.264 alone; `sound`: AAC alone; `alaw`:
/// H.264 and G.711; `opus`: Opus alone; `few`: 15 frames.
fn setup(limits: Mp4Limits) -> (ApiState, Arc<Hub>) {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::tracks(vec![h264(), aac()], 10_000));
    factory.add("picture", Script::tracks(vec![h264()], 10_000));
    factory.add("sound", Script::tracks(vec![aac()], 10_000));
    factory.add("alaw", Script::tracks(vec![h264(), TrackInfo::audio(Codec::Pcma, 8000, 1)], 10_000));
    factory.add("opus", Script::tracks(vec![TrackInfo::audio(Codec::Opus, 48_000, 2)], 10_000));
    factory.add("few", Script::tracks(vec![h264()], 15));
    // The sound at 44.1 kHz after 60 frames: the same codecs, a new track list.
    let aac44 = TrackInfo::audio(Codec::Aac, 44_100, 2)
        .with_params(CodecParams::Aac { config: Bytes::from_static(&[0x12, 0x10]) });
    factory
        .add("back", Script { retrack: Some((60, vec![h264(), aac44])), ..Script::tracks(vec![h264(), aac()], 160) });
    let hub = hub(factory);
    for name in ["cam", "picture", "sound", "alaw", "opus", "few", "back"] {
        hub.upsert(name, &[&format!("fake:{name}")]).unwrap();
    }
    (ApiState::new(hub.clone(), "1.9.15", auth()).with_mp4_limits(limits), hub)
}

fn get(uri: &str) -> Request<Body> {
    Request::get(uri).header(header::AUTHORIZATION, basic(USER, PASS)).body(Body::empty()).unwrap()
}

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

    async fn all(&mut self) -> Vec<Bytes> {
        let mut chunks = Vec::new();
        while let Some(chunk) = self.chunk().await {
            chunks.push(chunk);
        }
        chunks
    }

    /// Chunks until at least `bytes` have come.
    async fn at_least(&mut self, bytes: usize) -> Vec<Bytes> {
        let mut chunks = Vec::new();
        let mut have = 0;
        while have < bytes {
            let chunk = self.chunk().await.unwrap();
            have += chunk.len();
            chunks.push(chunk);
        }
        chunks
    }
}

fn consumers(hub: &Hub, stream: &str) -> Vec<oxrtc_core::ConsumerSnapshot> {
    hub.get(stream).unwrap().snapshot().consumers
}

/// One transport packet read back.
#[derive(Debug, Clone, Copy)]
struct Packet {
    pid: u16,
    start: bool,
    pcr: bool,
    random_access: bool,
}

/// The packets of `chunks`, each a whole number of 188-byte packets that
/// start on a sync byte.
fn packets(chunks: &[Bytes]) -> Vec<Packet> {
    let mut out = Vec::new();
    for chunk in chunks {
        assert_eq!(chunk.len() % 188, 0, "a chunk of whole packets: {}", chunk.len());
        for packet in chunk.chunks(188) {
            assert_eq!(packet[0], 0x47, "a sync byte");
            let adaptation = packet[3] & 0x20 != 0 && packet[4] > 0;
            out.push(Packet {
                pid: (u16::from(packet[1] & 0x1F) << 8) | u16::from(packet[2]),
                start: packet[1] & 0x40 != 0,
                pcr: adaptation && packet[5] & 0x10 != 0,
                random_access: adaptation && packet[5] & 0x40 != 0,
            });
        }
    }
    out
}

#[tokio::test]
async fn go2rtcs_headers_then_the_tables_and_the_first_picture() {
    let (state, hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    let mut streamed = Streamed::of(&router, "/api/stream.ts?src=cam").await;
    assert_eq!(streamed.status, StatusCode::OK);
    assert_eq!(streamed.header(header::CONTENT_TYPE), "video/mp2t");
    assert_eq!(streamed.header(header::CONTENT_LENGTH), "", "a live body has no length: chunked");
    assert_eq!(streamed.header(header::CACHE_CONTROL), "no-store");
    assert_eq!(streamed.header(header::CONTENT_DISPOSITION), "");
    let chunks = streamed.at_least(20_000).await;
    let seen = packets(&chunks);
    assert_eq!((seen[0].pid, seen[1].pid), (0, PMT_PID), "the PAT and the PMT come first");
    let first_video = seen.iter().position(|p| p.pid == VIDEO_PID).unwrap();
    assert_eq!(first_video, 2, "the picture follows the tables at once");
    assert!(seen[first_video].start && seen[first_video].pcr && seen[first_video].random_access);
    let listed = consumers(&hub, "cam");
    assert_eq!((listed.len(), listed[0].kind.as_str(), listed[0].class.as_str()), (1, "ts", "live"));
    drop(streamed);
    assert!(eventually(Duration::from_millis(300), || consumers(&hub, "cam").is_empty()).await, "dropped, it ends");
}

#[tokio::test]
async fn the_tables_come_again_before_every_keyframe_and_within_100_ms() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    let mut streamed = Streamed::of(&router, "/api/stream.ts?src=picture").await;
    let seen = packets(&streamed.at_least(60_000).await);
    let keyframes: Vec<usize> = seen
        .iter()
        .enumerate()
        .filter(|(_, p)| p.pid == VIDEO_PID && p.start && p.random_access)
        .map(|(i, _)| i)
        .collect();
    assert!(keyframes.len() >= 3, "{} keyframes", keyframes.len());
    for at in keyframes {
        assert_eq!((seen[at - 2].pid, seen[at - 1].pid), (0, PMT_PID), "tables before the keyframe at {at}");
    }
    // The fake source stamps a picture every 40 ms: the tables are at most
    // three pictures apart (100 ms), whatever the keyframes.
    let table_at: Vec<usize> = (0..seen.len()).filter(|&i| seen[i].pid == 0).collect();
    let pictures_at: Vec<usize> = (0..seen.len()).filter(|&i| seen[i].pid == VIDEO_PID && seen[i].start).collect();
    for pair in table_at.windows(2) {
        let between = pictures_at.iter().filter(|&&p| p > pair[0] && p < pair[1]).count();
        assert!(between <= 3, "{between} pictures without tables between packets {} and {}", pair[0], pair[1]);
    }
    assert!(seen.iter().filter(|p| p.pid == VIDEO_PID && p.start).all(|p| p.pcr), "a clock reference on each picture");
}

#[tokio::test]
async fn the_query_filters_choose_the_tracks_as_go2rtc_reads_them() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    // The tracks written: a PID each, after the two tables'.
    for (uri, tracks) in [
        ("/api/stream.ts?src=cam", 2),
        ("/api/stream.ts?src=cam&video", 1),
        ("/api/stream.ts?src=cam&audio", 1),
        ("/api/stream.ts?src=cam&video=h264&audio=aac", 2),
        ("/api/stream.ts?src=alaw", 1),
        ("/api/stream.ts?src=cam&queue=recorder&start=next&mp4=all", 2),
    ] {
        let mut streamed = Streamed::of(&router, uri).await;
        assert_eq!(streamed.status, StatusCode::OK, "{uri}");
        let seen = packets(&streamed.at_least(30_000).await);
        let mut pids: Vec<u16> = seen.iter().map(|p| p.pid).filter(|&pid| pid != 0 && pid != PMT_PID).collect();
        pids.sort_unstable();
        pids.dedup();
        assert_eq!(pids.len(), tracks, "{uri}: {pids:?}");
    }
    for (query, text) in [("&queue=fast", "queue"), ("&start=later", "start")] {
        let reply = router.clone().oneshot(get(&format!("/api/stream.ts?src=cam{query}"))).await.unwrap();
        assert_eq!(reply.status(), StatusCode::BAD_REQUEST, "{query}");
        let body = axum::body::to_bytes(reply.into_body(), 4096).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains(text), "{query}");
    }
}

#[tokio::test]
async fn a_stream_with_nothing_the_writer_takes_answers_codecs_not_matched() {
    let (logs, _guard) = Logs::capture();
    let (state, hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    for (uri, status, text) in [
        ("/api/stream.ts?src=nope", StatusCode::NOT_FOUND, "stream not found"),
        ("/api/stream.ts", StatusCode::BAD_REQUEST, "src is required"),
        ("/api/stream.ts?src=opus", StatusCode::INTERNAL_SERVER_ERROR, "codecs not matched"),
        ("/api/stream.ts?src=cam&video=h265", StatusCode::INTERNAL_SERVER_ERROR, "codecs not matched"),
    ] {
        let reply = router.clone().oneshot(get(uri)).await.unwrap();
        assert_eq!(reply.status(), status, "{uri}");
        let body = axum::body::to_bytes(reply.into_body(), 4096).await.unwrap();
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains(text), "{uri}: {body}");
    }
    assert!(logs.text().contains("api: stream.ts failed"), "{}", logs.text());
    for name in ["opus", "cam"] {
        assert!(eventually(Duration::from_millis(500), || consumers(&hub, name).is_empty()).await, "{name}");
    }
}

#[tokio::test]
async fn opus_is_written_when_it_is_asked_for() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    let mut streamed = Streamed::of(&router, "/api/stream.ts?src=opus&audio=opus").await;
    assert_eq!(streamed.status, StatusCode::OK);
    let seen = packets(&streamed.at_least(2_000).await);
    assert!(seen.iter().any(|p| p.pid == VIDEO_PID && p.start), "an Opus PES");
}

#[tokio::test]
async fn duration_ends_the_response_after_that_much_media() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    let began = Instant::now();
    let chunks = Streamed::of(&router, "/api/stream.ts?src=picture&duration=1").await.all().await;
    let pictures = packets(&chunks).iter().filter(|p| p.pid == VIDEO_PID && p.start).count();
    // A picture every 40 ms: the ones at 0 to 960 ms.
    assert_eq!(pictures, 25);
    assert!(began.elapsed() < Duration::from_millis(1900), "ended on the media: {:?}", began.elapsed());
}

#[tokio::test]
async fn filename_gives_content_disposition() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    let streamed = Streamed::of(&router, "/api/stream.ts?src=picture&filename=cam.ts").await;
    assert_eq!(streamed.header(header::CONTENT_DISPOSITION), "attachment; filename=\"cam.ts\"");
}

#[tokio::test]
async fn ten_readers_each_have_the_tables_and_one_that_leaves_frees_its_slot() {
    let (state, hub) = setup(Mp4Limits { max_responses: 11, ..Mp4Limits::default() });
    let router = oxrtc_api::router(state);
    let mut readers = Vec::new();
    for _ in 0..10 {
        readers.push(Streamed::of(&router, "/api/stream.ts?src=picture").await);
    }
    assert_eq!(consumers(&hub, "picture").len(), 10);
    for reader in &mut readers {
        let seen = packets(&reader.at_least(5_000).await);
        assert_eq!((seen[0].pid, seen[1].pid), (0, PMT_PID));
    }
    readers.truncate(9);
    assert!(eventually(Duration::from_millis(500), || consumers(&hub, "picture").len() == 9).await);
    assert_eq!(Streamed::of(&router, "/api/stream.ts?src=picture").await.status, StatusCode::OK, "a slot freed");
}

#[tokio::test]
async fn ts_responses_share_the_bound_of_the_mp4_ones() {
    let (logs, _guard) = Logs::capture();
    let limits = Mp4Limits { max_responses_per_ip: 2, ..Mp4Limits::default() };
    let (state, _hub) = setup(limits);
    let router = oxrtc_api::router(state);
    let first = Streamed::of(&router, "/api/stream.ts?src=picture").await;
    let _second = Streamed::of(&router, "/api/stream.mp4?src=cam").await;
    let third = Streamed::of(&router, "/api/stream.ts?src=picture").await;
    assert_eq!(third.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(logs.text().contains("api: per-address ts response limit reached, refusing"), "{}", logs.text());
    drop(first);
    assert_eq!(Streamed::of(&router, "/api/stream.ts?src=picture").await.status, StatusCode::OK, "a slot freed");
    let total = Mp4Limits { max_responses: 1, ..Mp4Limits::default() };
    let router = oxrtc_api::router(setup(total).0);
    let _held = Streamed::of(&router, "/api/stream.ts?src=picture").await;
    let refused = router.clone().oneshot(get("/api/stream.ts?src=picture")).await.unwrap();
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(refused.into_body(), 4096).await.unwrap();
    assert_eq!(&body[..], b"too many ts responses");
}

/// The PIDs the PMT packets of `chunks` list, one list for each copy.
fn pmt_lists(chunks: &[Bytes]) -> Vec<Vec<u16>> {
    let mut lists = Vec::new();
    for packet in chunks.iter().flat_map(|c| c.chunks(188)) {
        if (u16::from(packet[1] & 0x1F) << 8 | u16::from(packet[2])) != PMT_PID || packet[1] & 0x40 == 0 {
            continue;
        }
        // No adaptation field: the pointer, then the section.
        let length = usize::from(packet[6] & 0x0F) << 8 | usize::from(packet[7]);
        let end = 5 + 3 + length - 4;
        let (mut at, mut pids) = (17, Vec::new());
        while at + 5 <= end {
            pids.push(u16::from(packet[at + 1] & 0x1F) << 8 | u16::from(packet[at + 2]));
            at += 5 + (usize::from(packet[at + 3] & 0x0F) << 8 | usize::from(packet[at + 4]));
        }
        lists.push(pids);
    }
    lists
}

#[tokio::test]
async fn a_source_that_comes_back_with_a_new_track_list_goes_on_in_the_same_response() {
    let limits = Mp4Limits { silence: Duration::from_millis(500), ..Mp4Limits::default() };
    let (state, _hub) = setup(limits);
    let router = oxrtc_api::router(state);
    let chunks = Streamed::of(&router, "/api/stream.ts?src=back").await.all().await;
    let seen = packets(&chunks);
    let count = |pid: u16| seen.iter().filter(|p| p.pid == pid && p.start).count();
    assert_eq!((count(VIDEO_PID), count(VIDEO_PID + 1)), (80, 80), "every frame, before and after the new list");
    let lists = pmt_lists(&chunks);
    assert!(lists.len() >= 2 && lists.iter().all(|l| *l == [VIDEO_PID, VIDEO_PID + 1]), "{lists:?}");
}

#[tokio::test]
async fn a_silent_source_ends_the_response() {
    let limits = Mp4Limits { silence: Duration::from_millis(300), ..Mp4Limits::default() };
    let (state, _hub) = setup(limits);
    let router = oxrtc_api::router(state);
    let began = Instant::now();
    let chunks = Streamed::of(&router, "/api/stream.ts?src=few").await.all().await;
    let pictures = packets(&chunks).iter().filter(|p| p.pid == VIDEO_PID && p.start).count();
    assert_eq!(pictures, 15);
    assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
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
    let head = head_over(&mut stream, "/api/stream.ts?src=picture").await.to_ascii_lowercase();
    assert!(head.starts_with("http/1.1 200") && head.contains("transfer-encoding: chunked"), "{head}");
    assert!(head.contains("content-type: video/mp2t") && head.contains("cache-control: no-store"), "{head}");
    let mut some = vec![0; 2048];
    stream.read_exact(&mut some).await.unwrap();
    assert_eq!(consumers(&hub, "picture")[0].remote, Some(local.to_string()));
    drop(stream);
    assert!(eventually(Duration::from_millis(300), || consumers(&hub, "picture").is_empty()).await, "client gone");
}

#[tokio::test]
async fn the_servers_stop_ends_the_body_at_once() {
    let (state, hub) = setup(Mp4Limits::default());
    let server = common::ws::serve(state, ServeLimits::default()).await;
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    head_over(&mut stream, "/api/stream.ts?src=picture").await;
    let stopped = Instant::now();
    server.cancel.cancel();
    let mut rest = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut rest)).await;
    assert!(read.is_ok(), "the response ended");
    assert!(rest.ends_with(b"0\r\n\r\n"), "a complete chunked body");
    tokio::time::timeout(Duration::from_secs(2), server.task).await.unwrap().unwrap().unwrap();
    assert!(stopped.elapsed() < oxrtc_api::SHUTDOWN_GRACE, "before the grace: {:?}", stopped.elapsed());
    assert!(eventually(Duration::from_millis(300), || consumers(&hub, "picture").is_empty()).await);
}

#[tokio::test]
async fn it_asks_for_a_credential_as_every_route_does() {
    let (state, _hub) = setup(Mp4Limits::default());
    let router = oxrtc_api::router(state);
    let reply = router.oneshot(Request::get("/api/stream.ts?src=picture").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
}
