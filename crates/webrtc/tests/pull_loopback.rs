//! The WebRTC client engine on the real path: oxrtc's own `WebRtcServer`
//! answers a stream fed by a real FFmpeg H.264 clip and Opus, and the
//! client offers (F29 WP1). Every access unit that goes in comes out; the
//! tracks, the keyframe rule, the roles of DTLS, the bounds and the leak
//! tests are here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::time::Duration;

use common::pulled::{loopback_config, pulled};
use common::*;
use oxrtc_core::frame::{AnnexBUnits, avcc_to_annex_b, h264_nal_type};
use oxrtc_core::peer::{PeerConnector, PeerError, PeerMedia};
use oxrtc_core::{CancellationToken, Codec, Event, MediaKind};
use oxrtc_webrtc::WebRtcClient;

fn camera() -> Vec<PeerMedia> {
    vec![
        PeerMedia::recv(MediaKind::Video, vec![Codec::H264, Codec::H265]),
        PeerMedia::recv(MediaKind::Audio, vec![Codec::Opus, Codec::Pcma, Codec::Pcmu]),
    ]
}

const CLIENT: &str = "127.0.0.1:9";

/// The video units of a frame without its parameter sets and delimiters: what
/// must be equal between what the camera sent and what the pull received.
fn picture_units(annex_b: &[u8]) -> Vec<Vec<u8>> {
    AnnexBUnits::new(annex_b).filter(|n| !matches!(h264_nal_type(n), Some(7..=9))).map(<[u8]>::to_vec).collect()
}

#[tokio::test]
async fn every_access_unit_the_camera_sends_comes_out_of_the_pull() {
    let Some((params, clip)) = ffmpeg_h264().await else { return };
    let sent: Vec<Vec<Vec<u8>>> = clip.iter().map(|f| picture_units(&avcc_to_annex_b(&f.data))).collect();
    let script = av_script(Codec::H264, params, clip.clone(), true);
    let server = server(4, Duration::from_secs(30), Duration::from_secs(10)).await;
    let camera_stream = hub(FakeFactory::default().with("cam", script)).upsert("cam", &["fake:cam"]).unwrap();

    let pull = pulled("pulled").await;
    let client = WebRtcClient::new(16);
    let session = client.open(loopback_config(), pull.sink.clone(), CancellationToken::new()).unwrap();
    let offer = session.offer(&camera()).await.unwrap();
    let mut candidates = session.local_candidates();
    assert!(candidates.recv().await.is_some(), "the offer's host candidates are also trickled");
    let answer = server.answer_as(camera_stream, &offer, Some(CLIENT.parse().unwrap()), None).await.unwrap();
    session.accept_answer(&answer).await.unwrap();
    tokio::time::timeout(WAIT, session.connected()).await.expect("connects").unwrap();

    let mut subscription = tokio::time::timeout(WAIT, pull.subscription).await.expect("tracks").unwrap();
    let Event::Tracks(tracks) = subscription.recv().await.unwrap() else { panic!("tracks first") };
    assert_eq!(tracks.len(), 2, "picture and sound");
    let video = tracks.iter().position(|t| t.kind == MediaKind::Video).unwrap();
    assert_eq!(tracks[video].codec, Codec::H264);
    assert!(matches!(tracks[video].params, oxrtc_core::CodecParams::H264 { .. }), "the sets came from the stream");
    assert!(tracks.iter().any(|t| t.codec == Codec::Opus));

    let (mut pictures, mut sounds, mut first_picture) = (0, 0, true);
    let deadline = tokio::time::Instant::now() + WAIT;
    while pictures < 40 && tokio::time::Instant::now() < deadline {
        let Ok(Ok(Event::Frame { track, frame })) =
            tokio::time::timeout(Duration::from_secs(2), subscription.recv()).await
        else {
            continue;
        };
        if track == video {
            if first_picture {
                assert!(frame.keyframe, "the first picture is a keyframe");
                first_picture = false;
            }
            let units = picture_units(&frame.to_annex_b());
            assert!(sent.contains(&units), "a picture the camera never sent ({} units)", units.len());
            pictures += 1;
        } else {
            assert_eq!(&frame.data[..], &[0xf8, 0xff, 0xfe], "the sound is the camera's own");
            sounds += 1;
        }
    }
    assert!(pictures >= 40, "{pictures} pictures");
    assert!(sounds > 40, "{sounds} sounds");
    let stats = session.stats();
    assert!(stats.packets > 0 && stats.bytes > 0 && stats.peer.is_some(), "{stats:?}");
    // A picture is asked for as soon as the peer's stream is known; a peer
    // that sends its keyframe first (this one does) is not asked at all, and
    // one that is never needs more than a request or two.
    assert!(stats.pli_sent + stats.fir_sent <= 2, "{stats:?}");
    drop(pull.stream);
}

#[tokio::test]
async fn the_seventeenth_session_is_refused_naming_the_key() {
    let client = WebRtcClient::default();
    let pull = pulled("p17").await;
    let mut open = Vec::new();
    for _ in 0..16 {
        open.push(client.open(loopback_config(), pull.sink.clone(), CancellationToken::new()).unwrap());
    }
    assert_eq!(client.live(), 16);
    let Err(PeerError::Busy(why)) = client.open(loopback_config(), pull.sink.clone(), CancellationToken::new()) else {
        panic!("the 17th session must be refused");
    };
    assert!(why.contains("webrtc.max_pull_sessions"), "{why}");
    open.pop();
    assert_eq!(client.live(), 15);
}

/// A UDP port free now (probed with a bind, then released).
fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

#[tokio::test]
async fn a_closed_session_leaves_no_socket_and_no_slot() {
    let client = WebRtcClient::new(1);
    let pull = pulled("leak").await;
    let port = free_udp_port();
    let mut config = loopback_config();
    config.udp_ports = Some((port, port));
    let cancel = CancellationToken::new();
    let session = client.open(config.clone(), pull.sink.clone(), cancel.clone()).unwrap();
    assert!(std::net::UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], port))).is_err(), "the session holds its port");
    assert!(matches!(client.open(config.clone(), pull.sink.clone(), cancel.clone()), Err(PeerError::Busy(_))));
    drop(session);
    assert_eq!(client.live(), 0, "the place is free the moment the handle is dropped");
    assert!(
        eventually(WAIT, || std::net::UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], port))).is_ok()).await,
        "the socket is closed once the task has seen the drop"
    );
    client.open(config, pull.sink.clone(), cancel).unwrap();
}

#[tokio::test]
async fn an_answer_past_the_sdp_bounds_is_refused_and_the_session_goes_on() {
    let client = WebRtcClient::default();
    let pull = pulled("bounds").await;
    let session = client.open(loopback_config(), pull.sink.clone(), CancellationToken::new()).unwrap();
    assert!(matches!(session.accept_answer("v=0\r\n").await, Err(PeerError::Protocol(_))), "an answer needs an offer");
    session.offer(&camera()).await.unwrap();
    let big = format!("v=0\r\n{}", "a=x\r\n".repeat(20_000));
    assert!(matches!(session.accept_answer(&big).await, Err(PeerError::Protocol(_))));
    let many = "m=audio 9 RTP/AVP 0\r\n".repeat(9);
    assert!(matches!(session.accept_answer(&many).await, Err(PeerError::Protocol(_))));
    assert!(matches!(session.accept_answer("not an sdp").await, Err(PeerError::Protocol(_))));
    assert!(matches!(session.offer(&camera()).await, Err(PeerError::Protocol(_))), "one role per session");
}

#[tokio::test]
async fn a_peer_that_never_answers_ice_fails_the_handshake_in_its_time() {
    let Some((params, clip)) = ffmpeg_h264().await else { return };
    let script = av_script(Codec::H264, params, clip, true);
    let server = server(4, Duration::from_secs(30), Duration::from_secs(10)).await;
    let camera_stream = hub(FakeFactory::default().with("cam", script)).upsert("cam", &["fake:cam"]).unwrap();
    let pull = pulled("dead").await;
    let mut config = loopback_config();
    config.timeouts.handshake = Duration::from_millis(600);
    let session =
        PeerConnector::open(&WebRtcClient::default(), config, pull.sink.clone(), CancellationToken::new()).unwrap();
    let offer = session.offer(&camera()).await.unwrap();
    let answer = server.answer_as(camera_stream, &offer, Some(CLIENT.parse().unwrap()), None).await.unwrap();
    // The same answer with the server's candidates moved to a port nobody holds.
    let dead = free_udp_port();
    let answer: String = answer
        .lines()
        .map(|l| {
            if l.starts_with("a=candidate:") {
                let mut parts: Vec<&str> = l.split(' ').collect();
                let port = dead.to_string();
                parts[5] = &port;
                parts.join(" ")
            } else {
                l.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n")
        + "\r\n";
    session.accept_answer(&answer).await.unwrap();
    let started = std::time::Instant::now();
    let Err(PeerError::Unreachable(why)) = tokio::time::timeout(WAIT, session.connected()).await.unwrap() else {
        panic!("the handshake must fail as unreachable");
    };
    assert!(why.contains("did not connect"), "{why}");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert!(matches!(session.ended().await, PeerError::Unreachable(_)));
}
