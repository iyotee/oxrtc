//! The HLS engine (HSEN3) against a stand-in origin that moves with the clock:
//! a live window over fragmented MP4 segments written by the segment layer's
//! own builders, each picture naming its segment and place, so that a picture
//! lost, repeated or out of order is seen.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{Reply, Server, failure_of, hub, ok, status};
use oxrtc_core::{Codec, ConsumerTag, Event, Stream, Subscription, Want};
use oxrtc_hls_media::build::{avc_track, init};
use oxrtc_hls_media::build_frag::{DELTA, KEY, Smp, Traf, access_unit, fragment};

/// Pictures of a segment, one every 200 ms: segments of one second.
const PER_SEGMENT: usize = 5;
const MPEGURL: &str = "application/vnd.apple.mpegurl";

fn map() -> Vec<u8> {
    init(&[avc_track(1)], 1, &[])
}

/// Segment `number`: its pictures carry `number` and their place in it.
fn segment(number: u64) -> Vec<u8> {
    let samples = (0..PER_SEGMENT)
        .map(|i| {
            let (flags, kind) = if i == 0 { (KEY, 5) } else { (DELTA, 1) };
            let tag = u8::try_from(number % 40).unwrap() * 5 + u8::try_from(i).unwrap();
            Smp { duration: 18_000, cts: 0, flags, data: access_unit(&[kind], 40, 4, tag + 1) }
        })
        .collect();
    let time = number * 90_000;
    fragment(u32::try_from(number + 1).unwrap(), &[Traf::new(1, Some(time), samples)])
}

/// The number of a picture: segment times five plus its place.
fn number_of(picture: &[u8]) -> u64 {
    u64::from(*picture.last().unwrap()) - 1
}

fn playlist(first: u64, count: u64, ended: bool) -> String {
    let mut text = format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:{first}\n\
         #EXT-X-MAP:URI=\"init.mp4\"\n"
    );
    for n in first..first + count {
        text.push_str(&format!("#EXTINF:1.000,\nseg{n}.m4s\n"));
    }
    if ended {
        text.push_str("#EXT-X-ENDLIST\n");
    }
    text
}

fn etagged(tag: &str, body: &str, request: &common::Req) -> Reply {
    if request.header("if-none-match") == Some(tag) {
        return Reply::Raw(status(304, &[&format!("ETag: {tag}")]));
    }
    let head =
        format!("HTTP/1.1 200 OK\r\nContent-Type: {MPEGURL}\r\nETag: {tag}\r\nContent-Length: {}\r\n\r\n", body.len());
    Reply::Raw([head.as_bytes(), body.as_bytes()].concat())
}

/// The segment a path names.
fn named(path: &str) -> Option<u64> {
    path.strip_prefix("/seg")?.strip_suffix(".m4s")?.parse().ok()
}

/// What the live origin does wrong.
#[derive(Clone, Copy, Default)]
struct Faults {
    /// This segment is `404`.
    gone: Option<u64>,
    /// This segment fails once with `503`.
    flaky: Option<u64>,
    /// The sequence starts again at 0 this long after the start.
    restarts_after: Option<Duration>,
}

/// A live origin: a window of six segments, one more every second.
async fn live(faults: Faults) -> Server {
    let started = Instant::now();
    let failed = Arc::new(AtomicUsize::new(0));
    Server::start(move |request| {
        let path = request.path.split('?').next().unwrap();
        let elapsed = started.elapsed();
        match path {
            "/index.m3u8" => {
                let edge = match faults.restarts_after {
                    Some(after) if elapsed >= after => (elapsed - after).as_secs() + 2,
                    _ => elapsed.as_secs() + 100,
                };
                let first = edge.saturating_sub(5);
                etagged(&format!("\"{first}-{edge}\""), &playlist(first, edge - first + 1, false), request)
            }
            "/init.mp4" => Reply::Raw(ok("video/mp4", &map())),
            _ => match named(path) {
                Some(n) if faults.gone == Some(n) => Reply::Raw(status(404, &[])),
                Some(n) if faults.flaky == Some(n) && failed.fetch_add(1, Ordering::Relaxed) == 0 => {
                    Reply::Raw(status(503, &[]))
                }
                Some(n) => Reply::Raw(ok("video/mp4", &segment(n))),
                None => Reply::Raw(status(404, &[])),
            },
        }
    })
    .await
}

async fn subscribe(stream: &Arc<Stream>) -> Subscription {
    tokio::time::timeout(Duration::from_secs(10), stream.subscribe(&Want::all(), ConsumerTag::new("t")))
        .await
        .unwrap()
        .unwrap()
}

/// The next `count` pictures: their numbers and when they came.
async fn pictures(sub: &mut Subscription, count: usize) -> Vec<(u64, Instant)> {
    let mut got = Vec::new();
    while got.len() < count {
        match tokio::time::timeout(Duration::from_secs(10), sub.recv()).await.unwrap().unwrap() {
            Event::Frame { frame, .. } => got.push((number_of(&frame.data), Instant::now())),
            Event::Tracks(tracks) => assert_eq!(tracks[0].codec, Codec::H264),
            Event::Discontinuity => {}
        }
    }
    got
}

fn numbers(got: &[(u64, Instant)]) -> Vec<u64> {
    got.iter().map(|g| g.0).collect()
}

/// The numbers of the pictures of these segments.
fn of_segments(segments: impl IntoIterator<Item = u64>) -> Vec<u64> {
    segments.into_iter().flat_map(|s| (0..5).map(move |i| (s % 40) * 5 + i)).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_live_playlist_is_joined_near_its_edge_and_played_at_media_speed() {
    let origin = live(Faults { flaky: Some(101), ..Faults::default() }).await;
    let hub = hub();
    let stream = hub.upsert("cam", &[origin.url("/index.m3u8")]).unwrap();
    let mut sub = subscribe(&stream).await;
    let got = pictures(&mut sub, 25).await;
    // The edge was 100: the two newest segments of the window, then each new one
    // once, the segment that failed once included.
    assert_eq!(numbers(&got), of_segments(99..104), "{:?}", numbers(&got));
    // 25 pictures 200 ms apart are 4.8 s: released at media speed, not in bursts.
    let span = got[24].1 - got[0].1;
    assert!(span >= Duration::from_millis(4_400), "{span:?}");
    let closest = got.windows(2).skip(2).map(|w| w[1].1 - w[0].1).filter(|d| *d < Duration::from_millis(50)).count();
    assert!(closest <= 2, "{closest} pictures came together");
    let requests = origin.requests();
    let asked = |path: &str| requests.iter().filter(|r| r.path == path).count();
    assert_eq!(asked("/seg101.m4s"), 2, "asked again after 503");
    assert_eq!(asked("/seg99.m4s"), 1);
    assert_eq!(asked("/seg98.m4s"), 0, "older than the join point");
    assert_eq!(asked("/init.mp4"), 1, "the init segment once");
    assert!(requests.iter().any(|r| r.header("if-none-match").is_some()), "a conditional reload");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_segment_that_is_gone_is_passed_over() {
    let origin = live(Faults { gone: Some(100), ..Faults::default() }).await;
    let hub = hub();
    let stream = hub.upsert("cam", &[origin.url("/index.m3u8")]).unwrap();
    let mut sub = subscribe(&stream).await;
    let got = pictures(&mut sub, 15).await;
    assert_eq!(numbers(&got), of_segments([99, 101, 102]));
    assert_eq!(origin.requests().iter().filter(|r| r.path == "/seg100.m4s").count(), 1, "not asked twice");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_origin_that_starts_over_is_followed() {
    let origin = live(Faults { restarts_after: Some(Duration::from_millis(2_500)), ..Faults::default() }).await;
    let hub = hub();
    let stream = hub.upsert("cam", &[origin.url("/index.m3u8")]).unwrap();
    let mut sub = subscribe(&stream).await;
    let got = numbers(&pictures(&mut sub, 40).await);
    // The new numbering is read: segments 1 and on of the second life.
    assert!(of_segments(3..5).iter().all(|n| got.contains(n)), "{got:?}");
    assert!(got.starts_with(&of_segments(99..101)), "{got:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_playlist_that_has_ended_plays_from_its_start_and_ends() {
    let origin = Server::start(|request| match request.path.as_str() {
        "/vod.m3u8" => Reply::Raw(ok(MPEGURL, playlist(0, 3, true).as_bytes())),
        "/init.mp4" => Reply::Raw(ok("video/mp4", &map())),
        path => Reply::Raw(ok("video/mp4", &segment(named(path).unwrap()))),
    })
    .await;
    let hub = hub();
    let stream = hub.upsert("cam", &[origin.url("/vod.m3u8")]).unwrap();
    let mut sub = subscribe(&stream).await;
    let got = pictures(&mut sub, 15).await;
    assert_eq!(numbers(&got), of_segments(0..3));
    assert!(got[14].1 - got[0].1 >= Duration::from_millis(2_400), "at media speed");
    assert_eq!(failure_of(&stream, Duration::from_secs(5)).await, "source ended");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_master_names_the_variant_and_a_playlist_is_known_by_what_it_says() {
    // No `.m3u8` in the URL: the type of the answer, or its first line, says it.
    for content_type in ["application/x-mpegURL", "text/plain", "application/octet-stream"] {
        let origin = Server::start(move |request| match request.path.as_str() {
            "/play?id=1" => {
                let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=100000\nlow/media.m3u8\n";
                Reply::Raw(ok(content_type, master.as_bytes()))
            }
            "/low/media.m3u8" => Reply::Raw(ok(MPEGURL, playlist(0, 2, true).as_bytes())),
            "/low/init.mp4" => Reply::Raw(ok("video/mp4", &map())),
            path => match path.strip_prefix("/low").and_then(named) {
                Some(n) => Reply::Raw(ok("video/mp4", &segment(n))),
                None => Reply::Raw(status(404, &[])),
            },
        })
        .await;
        let hub = hub();
        let stream = hub.upsert("cam", &[origin.url("/play?id=1")]).unwrap();
        let mut sub = subscribe(&stream).await;
        assert_eq!(numbers(&pictures(&mut sub, 10).await), of_segments(0..2), "{content_type}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_not_read_yet_is_said_at_once() {
    let origin = Server::start(|request| match request.path.as_str() {
        "/index.m3u8" => {
            Reply::Raw(ok(MPEGURL, b"#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\na.ts\n#EXT-X-ENDLIST\n"))
        }
        _ => {
            let mut packets = vec![0u8; 188 * 4];
            packets.iter_mut().step_by(188).for_each(|b| *b = 0x47);
            Reply::Raw(ok("video/mp2t", &packets))
        }
    })
    .await;
    let hub = hub();
    let stream = hub.upsert("cam", &[origin.url("/index.m3u8")]).unwrap();
    let error = failure_of(&stream, Duration::from_secs(10)).await;
    assert!(error.contains("MPEG-TS segments are not read yet"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_playlist_that_stops_growing_is_a_stall() {
    let origin = Server::start(|request| match request.path.as_str() {
        "/index.m3u8" => Reply::Raw(ok(MPEGURL, playlist(0, 1, false).as_bytes())),
        "/init.mp4" => Reply::Raw(ok("video/mp4", &map())),
        path => Reply::Raw(ok("video/mp4", &segment(named(path).unwrap()))),
    })
    .await;
    let hub = hub();
    let stream = hub.upsert("cam", &[format!("{}#timeout=2", origin.url("/index.m3u8"))]).unwrap();
    let began = Instant::now();
    // Three target durations and ten seconds.
    let error = failure_of(&stream, Duration::from_secs(20)).await;
    assert!(error.contains("stall"), "{error}");
    assert!(began.elapsed() >= Duration::from_secs(12), "{:?}", began.elapsed());
}
