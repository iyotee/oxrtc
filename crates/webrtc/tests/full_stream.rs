//! A stream at `max_consumers_per_stream` whose places are held by offers
//! nobody completes (X01: 332 offers from sixteen addresses in a minute held
//! all 64 places of the stream, and an RTSP reader's DESCRIBE was answered
//! `503`, though a new WHEP offer still got in).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use oxrtc_core::{Codec, ConsumerTag, Limits, SubscribeError, Want};
use str0m::media::{Direction, MediaKind as RtcKind};

fn reader() -> ConsumerTag {
    ConsumerTag::new("rtsp").with_remote("127.0.0.1:40000").evictable()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_takes_the_place_of_a_session_nobody_heard_from_on_a_full_stream() {
    let (params, video) = synthetic_h264();
    let factory = FakeFactory::default().with("cam", av_script(Codec::H264, params, video, true));
    let limits = Limits { max_consumers_per_stream: 2, ..Limits::default() };
    let stream = hub_with(factory, limits).upsert("cam", &["fake:cam"]).unwrap();
    let server = server(8, Duration::from_secs(30), WAIT).await;
    // A viewer that plays, and an offer whose peer never sends a packet.
    let mut client = connect(&server, stream.clone(), browser(false)).await.unwrap();
    assert_video(&mut client, 3).await;
    let mut rtc = browser(false).build(Instant::now());
    let mut api = rtc.sdp_api();
    api.add_media(RtcKind::Video, Direction::RecvOnly, None, None, None);
    let (offer, _pending) = api.apply().unwrap();
    server.answer(stream.clone(), &offer.to_sdp_string(), None).await.unwrap();
    // Its answer is only just made: its viewer may still be on the way.
    assert_eq!(stream.subscribe(&Want::all(), reader()).await.unwrap_err(), SubscribeError::TooManyConsumers);
    tokio::time::sleep(Duration::from_millis(2300)).await;
    let read = stream.subscribe(&Want::all(), reader()).await.expect("the unheard session did not give its place");
    assert!(eventually(WAIT, || server.session_count() == 1).await, "the session nobody heard from did not end");
    assert_eq!(stream.snapshot().consumers.len(), 2);
    // The viewer that was heard keeps its place and its pictures: pictures
    // that arrived after the place was taken, not the ones already queued.
    let since = Instant::now();
    for _ in 0..3 {
        let later = |e: &ClientEvent| matches!(e, ClientEvent::Media { kind: RtcKind::Video, at, .. } if *at > since);
        assert!(client.wait_for(WAIT, later).await.is_some(), "the viewer got no picture after the eviction");
    }
    drop(read);
}
