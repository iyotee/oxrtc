//! A WHEP pull by hand-written HTTP with the client engine, against a
//! reference server with a real FFmpeg camera behind it.

use std::time::Duration;

use oxrtc_core::peer::{PeerConnector, PeerMedia, PeerStats};
use oxrtc_core::{CancellationToken, Codec, CodecParams, Event, MediaKind, PeerConfig};
use oxrtc_webrtc::WebRtcClient;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::WAIT;
use super::pulled::pulled;
use super::refs::decode;

/// `POST path` with `offer` as `application/sdp`; the status and the body.
async fn post_sdp(port: u16, path: &str, offer: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "POST {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{offer}",
        offer.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(30), stream.read_to_end(&mut response)).await.unwrap().ok();
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_owned()).unwrap_or_default();
    (status, body)
}

/// The camera takes some seconds to publish, longer than a consumer waits for
/// its tracks: the server is asked with throwaway offers until it answers.
async fn wait_for_camera(port: u16, path: &str) {
    let probe = pulled("probe").await;
    probe.subscription.abort();
    let client = WebRtcClient::default();
    let session = client.open(PeerConfig::default(), probe.sink.clone(), CancellationToken::new()).unwrap();
    let offer = session.offer(&[PeerMedia::recv(MediaKind::Video, vec![Codec::H264])]).await.unwrap();
    for _ in 0..120 {
        if matches!(post_sdp(port, path, &offer).await.0, 200 | 201) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("the server never answered an offer");
}

/// Pulls `path` from the WHEP server on `port` with the engine and checks
/// what comes out; returns how many pictures were decoded and what
/// the session said of itself.
pub async fn pull_and_decode(config: PeerConfig, port: u16, path: &str) -> (usize, PeerStats) {
    wait_for_camera(port, path).await;
    let pull = pulled("reference").await;
    let session = WebRtcClient::default().open(config, pull.sink.clone(), CancellationToken::new()).unwrap();
    let media = vec![
        PeerMedia::recv(MediaKind::Video, vec![Codec::H264, Codec::H265]),
        PeerMedia::recv(MediaKind::Audio, vec![Codec::Opus, Codec::Pcma, Codec::Pcmu]),
    ];
    let offer = session.offer(&media).await.unwrap();
    let (status, answer) = post_sdp(port, path, &offer).await;
    assert!(status == 200 || status == 201, "{status} {answer}");
    session.accept_answer(&answer).await.unwrap();
    tokio::time::timeout(WAIT, session.connected()).await.expect("connects").unwrap();
    let mut subscription = tokio::time::timeout(WAIT, pull.subscription).await.expect("tracks").unwrap();
    let Event::Tracks(tracks) = subscription.recv().await.unwrap() else { panic!("tracks first") };
    let video = tracks.iter().position(|t| t.kind == MediaKind::Video).expect("a video track");
    assert_eq!(tracks[video].codec, Codec::H264);
    assert!(matches!(tracks[video].params, CodecParams::H264 { .. }));
    assert!(tracks.iter().any(|t| t.codec == Codec::Opus), "the sound is Opus: {tracks:?}");

    let mut annex_b = Vec::new();
    let (mut pictures, mut first) = (0, true);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while pictures < 60 && tokio::time::Instant::now() < deadline {
        let Ok(Ok(Event::Frame { track, frame })) =
            tokio::time::timeout(Duration::from_secs(3), subscription.recv()).await
        else {
            continue;
        };
        if track != video {
            continue;
        }
        assert!(!first || frame.keyframe, "the first picture is a keyframe");
        first = false;
        annex_b.extend_from_slice(&frame.to_annex_b());
        pictures += 1;
    }
    assert!(pictures >= 60, "only {pictures} pictures in 20 s");
    let stats = session.stats();
    assert!(stats.packets > 0 && stats.peer.is_some(), "{stats:?}");
    eprintln!("pulled: {stats:?}");
    (decode(&annex_b).await, stats)
}
