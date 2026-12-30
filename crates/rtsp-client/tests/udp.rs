//! F13C2: a camera read over UDP unicast, against a scripted camera that does
//! to its packets what a bad network does (drops, repeats and delays them) and
//! knows exactly what it did. Needs no external binary; the real servers are
//! `udp_real.rs`.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::udp_camera::{Announce, Impair, SSRC, UdpCamera, frame_index, media, rtp_packet};
use oxrtc_core::{ConsumerTag, Event, SourceDetail, Stream, Want};
use oxrtc_rtsp_client::{RtspClientConfig, UdpSettings};

const PACE: Duration = Duration::from_millis(2);

/// A subscription to the stream's picture, asked again while the source has
/// not listed its tracks yet.
async fn subscribe(stream: &Arc<Stream>) -> oxrtc_core::Subscription {
    let want = Want::from_query("video").unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match tokio::time::timeout_at(deadline, stream.subscribe(&want, ConsumerTag::new("t"))).await {
            Ok(Ok(sub)) => return sub,
            Ok(Err(_)) if tokio::time::Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(50)).await,
            other => panic!("no subscription: {:?}", other.map(|r| r.err())),
        }
    }
}

/// Plays a camera of `frames` access units through a UDP source, and returns
/// the indexes of the P slices that came out, in order, with the number of
/// keyframes, and the stream.
async fn run(
    camera: &UdpCamera,
    fragment: &str,
    config: RtspClientConfig,
    expect_frames: usize,
) -> (Vec<usize>, usize, Arc<Stream>) {
    let hub = common::hub_with(config);
    let stream = hub.upsert("cam", &[camera.url(fragment)]).unwrap();
    let mut sub = subscribe(&stream).await;
    let (mut indexes, mut keys) = (Vec::new(), 0);
    while indexes.len() + keys < expect_frames {
        match tokio::time::timeout(Duration::from_secs(10), sub.recv()).await {
            Ok(Ok(Event::Frame { frame, .. })) if frame.keyframe => keys += 1,
            Ok(Ok(Event::Frame { frame, .. })) => {
                let nals: Vec<&[u8]> = frame.nal_units().collect();
                indexes.push(frame_index(nals[0]).expect("a P slice of the camera"));
            }
            Ok(Ok(_)) => {}
            other => panic!("after {} P slices and {keys} keyframes: {other:?}", indexes.len()),
        }
    }
    // Leak the hub into the stream's life: it ends with the test.
    std::mem::forget(hub);
    (indexes, keys, stream)
}

fn detail(stream: &Stream) -> SourceDetail {
    stream.snapshot().sources[0].detail.clone().expect("a connected source has a detail")
}

/// The packet index of the `n`th P slice of `media(frames)`.
fn nth_p_slice(frames: usize, n: usize) -> usize {
    media(frames).iter().enumerate().filter(|(_, (_, _, nal))| frame_index(nal).is_some()).nth(n).unwrap().0
}

#[tokio::test]
async fn a_udp_source_plays_and_says_what_it_is() {
    let camera = UdpCamera::start(Announce::Exact, media(40), PACE, Impair::default()).await;
    let (indexes, keys, stream) = run(&camera, "#transport=udp", RtspClientConfig::default(), 40).await;
    assert_eq!(keys, 4);
    let expected: Vec<usize> = (0..40).filter(|f| f % 10 != 0).collect();
    assert_eq!(indexes, expected, "the frames out are the frames in");
    let d = detail(&stream);
    assert_eq!((d.protocol.as_deref(), d.transport.as_deref()), (Some("rtsp+udp"), Some("udp")));
    assert_eq!((d.lost, d.udp.unwrap().reordered, d.udp.unwrap().duplicate), (0, 0, 0));
    assert!(d.packets >= 40, "{d:?}");
    // The hole punch reached both of the camera's ports.
    let seen = camera.seen.lock().unwrap();
    assert!(seen.rtp_in.iter().any(|p| p.len() == 12 && p[0] == 0x80), "{:?}", seen.rtp_in);
    assert!(seen.rtcp_in.iter().any(|p| p.len() == 8 && p[1] == 201), "{:?}", seen.rtcp_in);
    let setup = seen.requests.iter().find(|r| r.starts_with("SETUP ")).unwrap();
    assert!(setup.contains("RTP/AVP/UDP;unicast;client_port="), "{setup}");
}

#[tokio::test]
async fn the_file_default_reads_over_udp_too() {
    let camera = UdpCamera::start(Announce::Exact, media(12), PACE, Impair::default()).await;
    let config = RtspClientConfig { transport: oxrtc_rtsp_client::ClientTransport::Udp, ..RtspClientConfig::default() };
    let (indexes, _, stream) = run(&camera, "", config, 12).await;
    assert_eq!(indexes.len(), 10);
    assert_eq!(detail(&stream).transport.as_deref(), Some("udp"));
}

#[tokio::test]
async fn lost_repeated_and_delayed_packets_are_counted_and_the_order_is_put_back() {
    let frames = 120;
    // The dropped ones last: what follows a packet that never comes is held for
    // the whole window, and a late one that arrives meanwhile is not counted.
    let [e, f, c, d, a, b] = [3, 10, 20, 30, 40, 50].map(|n| nth_p_slice(frames, n));
    let impair = Impair {
        drop: [a, b].into(),
        dup: [c, d].into(),
        // Two packets that arrive 3 and 5 packets (6 and 10 ms) late.
        late: [(e, 3), (f, 5)].into(),
    };
    let camera = UdpCamera::start(Announce::Exact, media(frames), PACE, impair).await;
    // The last frames are the ones to wait for: the camera ends with them.
    // A window no pause of a loaded machine outlasts: this is about the order
    // and the counters, not about how long a gap is waited for.
    let config = RtspClientConfig {
        udp: UdpSettings { reorder_ms: 1000, ..UdpSettings::default() },
        ..RtspClientConfig::default()
    };
    let (indexes, keys, stream) = run(&camera, "#transport=udp", config, frames - 2).await;
    let wanted: Vec<usize> = media(frames)
        .iter()
        .filter_map(|(_, _, nal)| frame_index(nal))
        .filter(|i| ![a, b].iter().any(|d| frame_index(&media(frames)[*d].2) == Some(*i)))
        .collect();
    assert!(indexes.windows(2).all(|w| w[0] < w[1]), "delivered out of order: {indexes:?}");
    assert!(indexes.iter().all(|i| wanted.contains(i)), "a frame that was never sent: {indexes:?}");
    // Every frame sent, except the two dropped, came out, the late ones too.
    let missing: Vec<&usize> = wanted.iter().filter(|i| !indexes.contains(i) && **i < frames - 3).collect();
    assert!(missing.is_empty(), "{missing:?} never came out of {indexes:?} ({keys} keyframes)");
    let d = detail(&stream);
    let udp = d.udp.unwrap();
    assert!((1..=3).contains(&d.lost), "two packets were dropped, the client counted {}", d.lost);
    assert_eq!((udp.reordered, udp.duplicate, udp.late), (2, 2, 0), "{d:?}");
}

#[tokio::test]
async fn without_a_reorder_window_a_late_packet_is_lost() {
    let frames = 40;
    let late = nth_p_slice(frames, 5);
    let impair = Impair { late: [(late, 3)].into(), ..Impair::default() };
    let camera = UdpCamera::start(Announce::Exact, media(frames), PACE, impair).await;
    let config = RtspClientConfig {
        udp: UdpSettings { reorder_ms: 0, ..UdpSettings::default() },
        ..RtspClientConfig::default()
    };
    let (indexes, _, stream) = run(&camera, "#transport=udp", config, frames - 2).await;
    let late_frame = frame_index(&media(frames)[late].2).unwrap();
    assert!(!indexes.contains(&late_frame), "frame {late_frame} came out without a buffer to put it back");
    let d = detail(&stream);
    assert_eq!((d.lost, d.udp.unwrap().late), (1, 1), "{d:?}");
}

#[tokio::test]
async fn the_local_ports_come_from_the_range_and_an_exhausted_range_is_a_clear_error() {
    let camera = UdpCamera::start(Announce::Exact, media(12), PACE, Impair::default()).await;
    let ports = (30_400, 30_419);
    let config =
        RtspClientConfig { udp: UdpSettings { ports, ..UdpSettings::default() }, ..RtspClientConfig::default() };
    run(&camera, "#transport=udp", config, 12).await;
    let setup = camera.seen.lock().unwrap().requests.iter().find(|r| r.starts_with("SETUP ")).cloned().unwrap();
    let rtp: u16 = setup.split("client_port=").nth(1).unwrap().split('-').next().unwrap().parse().unwrap();
    assert!((ports.0..ports.1).contains(&rtp) && rtp.is_multiple_of(2), "{setup}");

    // A range whose only pair is taken.
    let _held = (
        tokio::net::UdpSocket::bind(("127.0.0.1", 30_500)).await.unwrap(),
        tokio::net::UdpSocket::bind(("127.0.0.1", 30_501)).await.unwrap(),
    );
    let camera = UdpCamera::start(Announce::Exact, media(12), PACE, Impair::default()).await;
    let config = RtspClientConfig {
        udp: UdpSettings { ports: (30_500, 30_501), ..UdpSettings::default() },
        ..RtspClientConfig::default()
    };
    let hub = common::hub_with(config);
    let stream = hub.upsert("cam", &[camera.url("#transport=udp")]).unwrap();
    let viewer = common::camera::demand(&stream);
    let error = common::retry_error(&stream, Duration::from_secs(10)).await;
    viewer.abort();
    assert!(error.contains("no free even/odd UDP port pair in 30500-30501"), "{error}");
}

#[tokio::test]
async fn a_server_that_omits_its_port_is_refused_and_read_with_any_port() {
    let camera = UdpCamera::start(Announce::Omit, media(12), PACE, Impair::default()).await;
    let hub = common::hub_with(RtspClientConfig::default());
    let stream = hub.upsert("cam", &[camera.url("#transport=udp")]).unwrap();
    let viewer = common::camera::demand(&stream);
    let error = common::retry_error(&stream, Duration::from_secs(10)).await;
    viewer.abort();
    assert!(error.contains("missing server_port") && error.contains("any_port"), "{error}");

    // The camera takes one connection: another, for the source that is read.
    let camera = UdpCamera::start(Announce::Omit, media(12), PACE, Impair::default()).await;
    let (indexes, _, stream) = run(&camera, "#transport=udp#any_port", RtspClientConfig::default(), 12).await;
    assert_eq!(indexes.len(), 10);
    assert_eq!(detail(&stream).udp.unwrap().dropped, 0);
}

#[tokio::test]
async fn a_server_that_announces_other_ports_than_it_sends_from_needs_any_port() {
    let camera = UdpCamera::start(Announce::Wrong, media(12), PACE, Impair::default()).await;
    let hub = common::hub_with(RtspClientConfig::default());
    let stream = hub.upsert("cam", &[camera.url("#transport=udp#timeout=2")]).unwrap();
    let viewer = common::camera::demand(&stream);
    let error = common::retry_error(&stream, Duration::from_secs(10)).await;
    viewer.abort();
    assert_eq!(error, "no media within the stall timeout", "the kernel drops what is from another port");

    let camera = UdpCamera::start(Announce::Wrong, media(12), PACE, Impair::default()).await;
    let (indexes, _, _) = run(&camera, "#transport=udp#any_port", RtspClientConfig::default(), 12).await;
    assert_eq!(indexes.len(), 10);
}

#[tokio::test]
async fn a_packet_that_is_not_the_stream_s_is_dropped_and_the_session_goes_on() {
    let camera = UdpCamera::start(Announce::Exact, media(60), Duration::from_millis(10), Impair::default()).await;
    let hub = common::hub_with(RtspClientConfig::default());
    let stream = hub.upsert("cam", &[camera.url("#transport=udp")]).unwrap();
    let mut sub = subscribe(&stream).await;
    // Wait for the first picture, then inject: another SSRC with the stream's
    // payload type (which TCP would end the session on), a packet shorter
    // than an RTP header, and one that is not version 2.
    loop {
        if let Ok(Ok(Event::Frame { .. })) = tokio::time::timeout(Duration::from_secs(10), sub.recv()).await {
            break;
        }
    }
    let mut stranger = rtp_packet(5000, 1, true, &[0x41, 0x9a, 0, 1, 0x60]);
    stranger[8..12].copy_from_slice(&(SSRC ^ 0xffff).to_be_bytes());
    camera.inject(&stranger).await;
    camera.inject(&[0x80, 96, 0]).await;
    camera.inject(&[0x00; 40]).await;
    let mut frames = 0;
    while frames < 30 {
        if let Ok(Ok(Event::Frame { .. })) = tokio::time::timeout(Duration::from_secs(10), sub.recv()).await {
            frames += 1;
        } else {
            panic!("the session did not go on after {frames} frames");
        }
    }
    let d = detail(&stream);
    assert_eq!(d.udp.unwrap().dropped, 3, "{d:?}");
    assert_eq!(stream.snapshot().sources[0].failures, 0, "the source never reconnected");
}

#[tokio::test]
async fn receiver_reports_tell_the_camera_the_loss_it_caused() {
    // One packet in ten dropped for about 9 s.
    let frames = 800;
    let drop: std::collections::BTreeSet<usize> = (0..media(frames).len()).filter(|i| i % 10 == 7).collect();
    let camera = UdpCamera::start(
        Announce::Exact,
        media(frames),
        Duration::from_millis(3),
        Impair { drop, ..Impair::default() },
    )
    .await;
    let hub = common::hub_with(RtspClientConfig::default());
    let stream = hub.upsert("cam", &[camera.url("#transport=udp")]).unwrap();
    let viewer = common::camera::demand(&stream);
    let report = loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let found = camera
            .seen
            .lock()
            .unwrap()
            .rtcp_in
            .iter()
            .find(|p| p.len() >= 32 && p[0] & 0xc0 == 0x80 && p[0] & 0x1f == 1 && p[1] == 201)
            .cloned();
        if let Some(found) = found {
            break found;
        }
    };
    viewer.abort();
    // RFC 3550 6.4.2: ssrc of the reporter, then the block: the camera's ssrc,
    // fraction lost (8 bits), cumulative lost (24 bits), highest sequence, jitter.
    assert_eq!(u32::from_be_bytes(report[8..12].try_into().unwrap()), SSRC, "the report is about the camera's stream");
    let fraction = report[12];
    let cumulative = u32::from_be_bytes([0, report[13], report[14], report[15]]);
    assert!(fraction > 0 && cumulative > 0, "fraction {fraction}, cumulative {cumulative}");
    // One in ten is 25/256 of the packets: within a wide margin of it.
    assert!((10..=60).contains(&fraction), "fraction lost {fraction}/256 for 1 in 10");
}
