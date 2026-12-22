//! WHIP end to end, without a browser: a str0m client offers its camera, the
//! server answers, and the media it sends reaches the stream's readers over
//! real UDP on 127.0.0.1.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::publisher::{PublisherClient, Unit, annex_b, connect_publisher};
use common::*;
use oxrtc_core::{
    CancellationToken, CodecParams, ConsumerTag, Event, Hub, Ingest, IngestConfig, MediaKind, PublishPolicy,
    PublishRefusal, StaticAuthorizer, Stream, Want,
};
use oxrtc_webrtc::{PublishConfig, PublishOfferError, WebRtcConfig, WebRtcServer};
use str0m::RtcConfig;
use str0m::format::Codec as RtcCodec;
use str0m::media::MediaKind as RtcKind;

fn camera() -> RtcConfig {
    RtcConfig::new().clear_codecs().enable_vp8(true).enable_h264(true).enable_opus(true, false)
}

fn ingest_of(hub: &Arc<Hub>, override_publisher: bool) -> Arc<Ingest> {
    let config = IngestConfig { override_publisher, ..IngestConfig::default() }.with_policy("whip", PublishPolicy::Any);
    Ingest::builder(hub.clone())
        .config(config)
        .authorizer(Arc::new(StaticAuthorizer::new().loopback_free(true)))
        .build()
}

async fn whip_server(publish: PublishConfig, max_sessions: usize) -> WebRtcServer {
    let config = WebRtcConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        max_sessions,
        max_sessions_per_ip: max_sessions,
        publish,
        ..WebRtcConfig::default()
    };
    WebRtcServer::bind(config, CancellationToken::new()).await.unwrap()
}

/// A real clip's pictures (or the synthetic ones) as Annex B units a camera sends, 40 ms apart, and
/// Opus packets 20 ms apart, for `groups` runs of the clip.
async fn camera_units(groups: usize) -> Vec<Unit> {
    let (params, frames) = match ffmpeg_h264().await {
        Some(clip) => clip,
        None => synthetic_h264(),
    };
    let CodecParams::H264 { sps, pps } = &params else { panic!("H.264 parameters") };
    let mut units = Vec::new();
    let mut n = 0u64;
    for _ in 0..groups {
        for frame in &frames {
            let sets = frame.keyframe.then_some((sps.as_ref(), pps.as_ref()));
            units.push(Unit {
                line: 0,
                codec: RtcCodec::H264,
                data: annex_b(&frame.data, sets),
                time: 90_000 + n * 3600,
                at: Duration::from_millis(n * 40),
            });
            for half in 0..2u64 {
                units.push(Unit {
                    line: 1,
                    codec: RtcCodec::Opus,
                    data: vec![0xf8, 0xff, 0xfe],
                    time: 48_000 + (n * 2 + half) * 960,
                    at: Duration::from_millis(n * 40 + half * 20),
                });
            }
            n += 1;
        }
    }
    units
}

async fn publish(
    server: &WebRtcServer,
    ingest: &Arc<Ingest>,
    name: &str,
) -> Result<PublisherClient, PublishOfferError> {
    connect_publisher(server, ingest, name, camera(), &[RtcKind::Video, RtcKind::Audio]).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_publisher_is_answered_in_our_order_and_its_picture_and_sound_reach_a_reader() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    // The answer lists H.264 though the offer listed VP8 first.
    let answer = client.answered.sdp.to_ascii_lowercase();
    let video = answer.split("m=video").nth(1).and_then(|m| m.split("\r\nm=").next()).unwrap();
    assert!(video.contains("h264") && !video.contains("vp8"), "{video}");
    assert_eq!(client.answered.resource.len(), 32);
    client.send(camera_units(2).await).await;
    assert!(eventually(WAIT, || client.seen.connected.load(Ordering::SeqCst)).await);
    let stream = hub.get("cam").expect("the publisher made its stream");
    let mut sub =
        tokio::time::timeout(WAIT, stream.subscribe(&Want::all(), ConsumerTag::new("test"))).await.unwrap().unwrap();
    let (mut video, mut audio, mut first_keyframe) = (0, 0, None);
    let mut kinds: Vec<MediaKind> = Vec::new();
    while video < 10 || audio < 10 {
        match tokio::time::timeout(WAIT, sub.recv()).await.expect("media within the wait").unwrap() {
            Event::Tracks(list) => {
                assert!(
                    list.iter().any(|t| t.kind == MediaKind::Video && matches!(t.params, CodecParams::H264 { .. }))
                );
                kinds = list.iter().map(|t| t.kind).collect();
            }
            Event::Frame { track, frame } => match kinds.get(track).copied() {
                Some(MediaKind::Video) => {
                    first_keyframe.get_or_insert(frame.keyframe);
                    video += 1;
                }
                Some(MediaKind::Audio) => audio += 1,
                _ => {}
            },
            _ => {}
        }
    }
    assert_eq!(first_keyframe, Some(true), "a reader starts at a keyframe");
    assert!(client.seen.keyframe_requests.load(Ordering::SeqCst) >= 1, "the picture was asked for at once");
    assert_eq!(server.publisher_count(), 1);
    assert_eq!(server.session_count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_viewer_reads_what_a_publisher_sends_through_whep() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let publisher = publish(&server, &ingest, "cam").await.unwrap();
    publisher.send(camera_units(3).await).await;
    let stream: Arc<Stream> = hub.get("cam").unwrap();
    let mut viewer = connect(&server, stream, browser(false)).await.unwrap();
    assert_eq!(viewer.wait_for(WAIT, |e| *e == ClientEvent::Connected).await, Some(ClientEvent::Connected));
    let first = viewer.wait_for(WAIT, |e| matches!(e, ClientEvent::Media { kind: RtcKind::Video, .. })).await;
    let Some(ClientEvent::Media { codec, keyframe, .. }) = first else { panic!("no picture reached the viewer") };
    assert_eq!(codec, RtcCodec::H264);
    assert!(keyframe);
    assert!(viewer.wait_for(WAIT, |e| matches!(e, ClientEvent::Media { kind: RtcKind::Audio, .. })).await.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_offer_nothing_of_which_is_received_is_refused_and_takes_nothing() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let vp8 = RtcConfig::new().clear_codecs().enable_vp8(true);
    let refused = connect_publisher(&server, &ingest, "cam", vp8, &[RtcKind::Video]).await;
    let Err(PublishOfferError::NoUsableTrack(why)) = refused else { panic!("expected a codec mismatch") };
    assert!(why.starts_with("codecs not matched: video:VP8 => "), "{why}");
    assert!(hub.get("cam").is_none() && ingest.publishers().is_empty(), "a refused offer made no stream");
    assert_eq!((server.publisher_count(), server.session_count()), (0, 0));
    let off = Ingest::builder(hub.clone()).build();
    let refused = connect_publisher(&server, &off, "cam", camera(), &[RtcKind::Video]).await;
    assert!(matches!(refused, Err(PublishOfferError::Refused(PublishRefusal::Disabled))), "{:?}", refused.err());
    let huge = "v=0\r\n".repeat(oxrtc_webrtc::MAX_PUBLISH_OFFER_BYTES);
    let request = oxrtc_core::PublishRequest {
        protocol: "whip",
        path: "cam",
        peer: "127.0.0.1:9".parse().unwrap(),
        credentials: None,
    };
    assert!(matches!(server.accept_publisher(&ingest, &request, &huge, None).await, Err(PublishOfferError::TooLarge)));
    let lines = "m=video 9 UDP/TLS/RTP/SAVPF 96\r\n".repeat(9);
    assert!(matches!(
        server.accept_publisher(&ingest, &request, &lines, None).await,
        Err(PublishOfferError::BadOffer(_))
    ));
    assert!(matches!(
        server.accept_publisher(&ingest, &request, "hello", None).await,
        Err(PublishOfferError::BadOffer(_))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_publisher_replaces_the_first_unless_overriding_is_off() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let first = publish(&server, &ingest, "cam").await.unwrap();
    first.send(camera_units(1).await).await;
    assert!(eventually(WAIT, || first.seen.connected.load(Ordering::SeqCst)).await);
    let second = publish(&server, &ingest, "cam").await.unwrap();
    assert!(eventually(WAIT, || server.publisher_count() == 1).await);
    assert_eq!(server.publisher_count(), 1, "the first publisher's session ended when it was replaced");
    // A hang-up before the handshake says nothing the server hears: it waits for its own bound.
    assert!(eventually(WAIT, || second.seen.connected.load(Ordering::SeqCst)).await);
    second.hang_up().await;
    assert!(eventually(WAIT, || server.publisher_count() == 0).await);
    assert_eq!(server.publisher_count(), 0);

    let keep = ingest_of(&hub, false);
    let held = publish(&server, &keep, "keep").await.unwrap();
    let busy = publish(&server, &keep, "keep").await;
    assert!(matches!(busy, Err(PublishOfferError::Refused(PublishRefusal::AlreadyPublishing))), "{:?}", busy.err());
    assert_eq!(server.publisher_count(), 1, "the refused one holds no place");
    drop(held);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_ends_the_session_and_the_stream_goes_with_its_publisher() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    assert!(hub.get("cam").is_some());
    server.close(&client.answered.resource).await.unwrap();
    assert_eq!(server.publisher_count(), 0);
    assert!(hub.get("cam").is_none(), "a stream the publisher made is removed with it");
    assert!(server.close(&client.answered.resource).await.is_err(), "the resource is gone");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publishers_are_counted_apart_from_viewers() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let publish_limits = PublishConfig { max_publishers: 1, ..PublishConfig::default() };
    let server = whip_server(publish_limits, 1).await;
    let first = publish(&server, &ingest, "cam").await.unwrap();
    let again = publish(&server, &ingest, "other").await;
    let Err(PublishOfferError::TooMany(key)) = again else { panic!("a second publisher must be refused") };
    assert_eq!(key, "webrtc.max_publishers");
    // max_sessions is 1 and the publisher is not counted in it: a viewer still fits.
    first.send(camera_units(1).await).await;
    let stream = hub.get("cam").unwrap();
    let viewer = connect(&server, stream, browser(false)).await;
    assert!(viewer.is_ok(), "{:?}", viewer.err());
    assert_eq!(server.publisher_count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_publisher_that_never_connects_gives_the_stream_back() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let quick = PublishConfig { handshake_timeout: Duration::from_millis(400), ..PublishConfig::default() };
    let server = whip_server(quick, 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    client.vanish().await;
    assert!(eventually(Duration::from_secs(5), || server.publisher_count() == 0 && hub.get("cam").is_none()).await);
    assert_eq!(server.publisher_count(), 0, "the handshake bound ended the session");
    assert!(ingest.publishers().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_that_asks_for_a_picture_makes_the_publisher_send_a_keyframe_request() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    client.send(camera_units(1).await).await;
    assert!(eventually(WAIT, || client.seen.connected.load(Ordering::SeqCst)).await);
    assert!(eventually(WAIT, || client.seen.keyframe_requests.load(Ordering::SeqCst) >= 1).await, "asked at once");
    // Once its picture has started the publisher is left alone, until a reader needs one.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let before = client.seen.keyframe_requests.load(Ordering::SeqCst);
    let stream = hub.get("cam").unwrap();
    stream.request_keyframe();
    assert!(
        eventually(WAIT, || client.seen.keyframe_requests.load(Ordering::SeqCst) > before).await,
        "a reader's request reached the publisher: {before} requests before"
    );
}
