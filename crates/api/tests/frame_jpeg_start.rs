//! `GET /api/frame.jpeg?start=next` (D60): the snapshotter asked for the
//! first keyframe after the request instead of the cached one; never served
//! from `cache` but filling it; the route's own deadline (the wait for a
//! keyframe of `frame.mp4`, and the quick deadline to encode it), the same
//! for the default; an MP4 response's slot while it waits; the server's stop
//! ending it at once.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use bytes::Bytes;
use common::*;
use oxrtc_api::{ApiState, Mp4Limits, ServeLimits};
use oxrtc_core::{Codec, Start};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn api(snapshotter: Arc<FakeSnapshotter>, limits: Mp4Limits) -> Api {
    let api = Api::build(|s| s.with_snapshots(snapshotter).with_mp4_limits(limits));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    api
}

fn jpeg() -> Arc<FakeSnapshotter> {
    FakeSnapshotter::new(Ok(Bytes::from_static(b"\xff\xd8jpeg\xff\xd9")))
}

#[tokio::test]
async fn start_next_asks_for_the_next_keyframe_and_anything_else_for_the_cached_one() {
    let snapshotter = jpeg();
    let api = api(snapshotter.clone(), Mp4Limits::default());
    api.call(Method::PUT, "/api/streams?name=cam&src=fake:cam1").await;
    let asked = [
        ("", Start::Cached),
        ("&start=cache", Start::Cached),
        ("&start=next", Start::NextKeyframe),
        ("&start=next&w=320", Start::NextKeyframe),
        ("&start=now", Start::Cached),
        ("&start=next&start=cache", Start::Cached),
    ];
    for (query, _) in asked {
        let reply = api.call(Method::GET, &format!("/api/frame.jpeg?src=cam{query}")).await;
        assert_eq!(reply.status, StatusCode::OK, "{query}: as go2rtc, which has no such key, never refused");
        assert_eq!(&reply.body[..], b"\xff\xd8jpeg\xff\xd9", "{query}");
    }
    let starts = snapshotter.starts.lock().unwrap().clone();
    assert_eq!(starts, asked.map(|(_, start)| start).to_vec());
}

#[tokio::test(start_paused = true)]
async fn start_next_is_never_served_from_the_cache_but_fills_it() {
    let snapshotter = jpeg();
    let api = api(snapshotter.clone(), Mp4Limits::default());
    api.call(Method::PUT, "/api/streams?name=cam&src=fake:cam1").await;
    let made = || snapshotter.starts.lock().unwrap().len();
    api.call(Method::GET, "/api/frame.jpeg?src=cam&cache=10s").await;
    assert_eq!(made(), 1);
    api.call(Method::GET, "/api/frame.jpeg?src=cam&cache=10s&start=next").await;
    assert_eq!(made(), 2, "a picture taken after the request, not the one kept");
    tokio::time::advance(Duration::from_secs(1)).await;
    api.call(Method::GET, "/api/frame.jpeg?src=cam&cache=1500ms").await;
    assert_eq!(made(), 2, "the one start=next made, a second old, kept for a later cache");
}

#[tokio::test(start_paused = true)]
async fn the_default_and_start_next_both_wait_for_a_keyframe() {
    let limits = Mp4Limits::default();
    let api = api(FakeSnapshotter::slow(Duration::from_secs(3600)), limits);
    api.call(Method::PUT, "/api/streams?name=cam&src=fake:cam1").await;
    // A source still starting (Home Assistant's mirrored camera took 12 to
    // 14 s) has no keyframe for the default either: go2rtc 1.9.15 waits.
    for (query, deadline) in
        [("", limits.frame_timeout.as_secs() + 10), ("&start=next", limits.frame_timeout.as_secs() + 10)]
    {
        let start = tokio::time::Instant::now();
        let reply = api.call(Method::GET, &format!("/api/frame.jpeg?src=cam{query}")).await;
        assert_eq!(reply.status, StatusCode::REQUEST_TIMEOUT, "{query}");
        assert_eq!(start.elapsed().as_secs(), deadline, "{query}");
    }
    // A camera whose keyframe comes 20 s on: both answer it, as go2rtc.
    let api = api_slow(Duration::from_secs(20));
    let reply = api.call(Method::GET, "/api/frame.jpeg?src=cam&start=next").await;
    assert_eq!(reply.status, StatusCode::OK);
    let reply = api.call(Method::GET, "/api/frame.jpeg?src=cam").await;
    assert_eq!(reply.status, StatusCode::OK, "the default too: a source still starting has no keyframe yet");
}

fn api_slow(delay: Duration) -> Api {
    let api = api(FakeSnapshotter::slow(delay), Mp4Limits::default());
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    api
}

#[tokio::test(start_paused = true)]
async fn a_still_waiting_for_the_next_keyframe_holds_an_mp4_response_s_slot() {
    let limits = Mp4Limits { max_responses_per_ip: 2, ..Mp4Limits::default() };
    let api = api(FakeSnapshotter::slow(Duration::from_secs(5)), limits);
    api.call(Method::PUT, "/api/streams?name=cam&src=fake:cam1").await;
    let router = api.router.clone();
    let waiting: Vec<_> = (0..2)
        .map(|_| {
            let api = Api { router: router.clone(), hub: api.hub.clone(), factory: api.factory.clone() };
            tokio::spawn(async move { api.call(Method::GET, "/api/frame.jpeg?src=cam&start=next").await.status })
        })
        .collect();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let reply = api.call(Method::GET, "/api/frame.jpeg?src=cam&start=next").await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE, "{}", reply.text());
    assert!(reply.text().contains("too many mp4 responses"));
    let reply = api.call(Method::GET, "/api/frame.mp4?src=cam").await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE, "the slots frame.mp4 counts in");
    let reply = api.call(Method::GET, "/api/frame.jpeg?src=cam").await;
    assert_eq!(reply.status, StatusCode::OK, "the cached keyframe holds no slot, as before");
    for waiting in waiting {
        assert_eq!(waiting.await.unwrap(), StatusCode::OK);
    }
    let reply = api.call(Method::GET, "/api/frame.jpeg?src=cam&start=next").await;
    assert_eq!(reply.status, StatusCode::OK, "the slots given back");
}

#[tokio::test]
async fn the_servers_stop_ends_a_still_that_waits_at_once() {
    let snapshotter = FakeSnapshotter::slow(Duration::from_secs(3600));
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam1", Script::video(Codec::H264, 0));
    let hub = hub(factory);
    hub.upsert("cam", &["fake:cam1"]).unwrap();
    let state = ApiState::new(hub, "1.9.15", auth()).with_snapshots(snapshotter.clone());
    let server = common::ws::serve(state, ServeLimits::default()).await;
    let mut stream = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    let request = format!(
        "GET /api/frame.jpeg?src=cam&start=next HTTP/1.1\r\nHost: x\r\nAuthorization: {}\r\n\r\n",
        basic(USER, PASS)
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    assert!(eventually(Duration::from_secs(2), || snapshotter.starts.lock().unwrap().len() == 1).await);
    server.cancel.cancel();
    let mut answer = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(1), stream.read_to_end(&mut answer)).await;
    assert!(read.is_ok(), "answered within 1 s of the stop");
    let answer = String::from_utf8_lossy(&answer);
    assert!(answer.is_empty() || answer.starts_with("HTTP/1.1 503"), "{answer}");
}

/// A client that goes while its still waits for the next keyframe gives its
/// MP4 response's slot back at once (as `frame.mp4`'s head does): asking,
/// leaving and asking again from one address never wears its slots out.
#[tokio::test]
async fn a_client_gone_while_its_still_waits_gives_its_slot_back_at_once() {
    let snapshotter = FakeSnapshotter::slow(Duration::from_secs(3600));
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam1", Script::video(Codec::H264, 0));
    let hub = hub(factory);
    hub.upsert("cam", &["fake:cam1"]).unwrap();
    let limits = Mp4Limits { max_responses_per_ip: 1, ..Mp4Limits::default() };
    let state = ApiState::new(hub, "1.9.15", auth()).with_snapshots(snapshotter.clone()).with_mp4_limits(limits);
    let server = common::ws::serve(state, ServeLimits::default()).await;
    let request = format!(
        "GET /api/frame.jpeg?src=cam&start=next HTTP/1.1\r\nHost: x\r\nAuthorization: {}\r\n\r\n",
        basic(USER, PASS)
    );
    let ask = || async {
        let mut stream = tokio::net::TcpStream::connect(server.addr).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        stream
    };
    let asked = || snapshotter.starts.lock().unwrap().len();
    let first = ask().await;
    assert!(eventually(Duration::from_secs(2), || asked() == 1).await);
    // While it waits, the address has no slot left.
    let mut second = ask().await;
    let mut head = [0; 12];
    tokio::time::timeout(Duration::from_secs(2), second.read_exact(&mut head)).await.unwrap().unwrap();
    assert_eq!(&head, b"HTTP/1.1 503");
    drop(first);
    // Its slot given back: the next one waits for its keyframe, not refused.
    let _third = ask().await;
    assert!(eventually(Duration::from_millis(1000), || asked() == 2).await, "the slot of a client gone");
}
