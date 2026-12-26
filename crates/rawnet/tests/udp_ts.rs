//! `udp://` and `udp+mpegts://` through the hub with a transport stream made
//! here (no FFmpeg): the sender lock, the filter, the takeover, the bounds.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Duration;

use common::ts::{Sender, opus_ts};
use common::{free_udp_port, hub, next, subscribe};
use oxrtc_core::{Codec, Event, MediaKind, SourceDetail, SourceState, Stream, Subscription, Want};

fn detail(stream: &Arc<Stream>) -> SourceDetail {
    stream.snapshot().sources[0].detail.clone().expect("a running source has a detail")
}

/// Reads until `frames` frames came; their times on the way.
async fn frames(sub: &mut Subscription, frames: usize) -> (Vec<(MediaKind, Codec)>, Vec<i64>) {
    let (mut tracks, mut times) = (Vec::new(), Vec::new());
    while times.len() < frames {
        match next(sub).await {
            Event::Tracks(t) => tracks = t.iter().map(|t| (t.kind, t.codec)).collect(),
            Event::Frame { frame, .. } => times.push(frame.pts),
            Event::Discontinuity => {}
        }
    }
    (tracks, times)
}

async fn first_error(stream: &Arc<Stream>) -> String {
    loop {
        if let Some(error) = stream.snapshot().sources[0].last_error.clone() {
            return error;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transport_stream_pushed_at_a_port_becomes_a_stream() {
    for scheme in ["udp", "udp+mpegts"] {
        let port = free_udp_port();
        let hub = hub(8);
        let stream = hub.upsert("ts", &[format!("{scheme}://127.0.0.1:{port}")]).unwrap();
        let reading = tokio::spawn({
            let stream = stream.clone();
            async move {
                let mut sub = subscribe(&stream, &Want::all()).await;
                frames(&mut sub, 100).await
            }
        });
        let sender = Sender::start(opus_ts(300), port, 1316, Duration::from_millis(2));
        let (tracks, times) = reading.await.unwrap();
        assert_eq!(tracks, [(MediaKind::Audio, Codec::Opus)], "{scheme}");
        assert!(times.windows(2).all(|w| w[1] > w[0]), "{scheme}: times go forward");
        let detail = detail(&stream);
        assert_eq!(detail.protocol.as_deref(), Some("mpegts+udp"));
        assert_eq!(detail.transport.as_deref(), Some("udp"));
        assert!(detail.peer.as_deref().is_some_and(|p| p == format!("127.0.0.1:{}", sender.local_port)), "{detail:?}");
        assert!(detail.packets > 10, "{detail:?}");
        assert_eq!(detail.lost, 0, "{detail:?}");
        sender.finish();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_sender_is_counted_and_ignored_while_the_first_talks() {
    let port = free_udp_port();
    let hub = hub(8);
    let stream = hub.upsert("lock", &[format!("udp://127.0.0.1:{port}")]).unwrap();
    let reading = tokio::spawn({
        let stream = stream.clone();
        async move {
            let mut sub = subscribe(&stream, &Want::all()).await;
            frames(&mut sub, 500).await
        }
    });
    let sender = Sender::start(opus_ts(800), port, 1316, Duration::from_millis(5));
    tokio::time::sleep(Duration::from_millis(300)).await;
    // A stranger sends whole transport-stream packets of the stream's PIDs
    // with rubbish in them, and bytes that are no transport stream at all.
    let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut forged = opus_ts(200);
    for byte in forged.iter_mut().skip(7).step_by(5) {
        *byte ^= 0x5a;
    }
    for piece in forged.chunks(1316) {
        stranger.send_to(piece, ("127.0.0.1", port)).unwrap();
    }
    stranger.send_to(b"GET / HTTP/1.1\r\n\r\n", ("127.0.0.1", port)).unwrap();
    let (_, times) = reading.await.unwrap();
    assert!(times.windows(2).all(|w| w[1] > w[0]), "the legitimate stream was not disturbed");
    // The hub copies a driver's detail into its snapshot every so often.
    let mut said = detail(&stream);
    for _ in 0..60 {
        if said.udp.is_some_and(|u| u.dropped >= 20) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        said = detail(&stream);
    }
    let detail = said;
    assert!(detail.udp.unwrap().dropped >= 20, "{detail:?}");
    assert_eq!(detail.lost, 0, "the stranger's packets never reached the demuxer: {detail:?}");
    assert_eq!(detail.peer.as_deref(), Some(&*format!("127.0.0.1:{}", sender.local_port)));
    drop(sender);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sender_that_went_quiet_is_replaced_by_one_that_talks() {
    let port = free_udp_port();
    let hub = hub(8);
    let stream = hub.upsert("takeover", &[format!("udp://127.0.0.1:{port}")]).unwrap();
    let reading = tokio::spawn({
        let stream = stream.clone();
        async move {
            let mut sub = subscribe(&stream, &Want::all()).await;
            let first = frames(&mut sub, 40).await.1.len();
            let second = frames(&mut sub, 120).await.1.len();
            (first, second)
        }
    });
    let first = Sender::start(opus_ts(60), port, 1316, Duration::from_millis(3));
    // The first sender's stream is over after a few hundred ms; the second
    // starts after the lock's 2 s of silence.
    tokio::time::sleep(Duration::from_millis(2600)).await;
    first.finish();
    let second = Sender::start(opus_ts(300), port, 1316, Duration::from_millis(3));
    let (a, b) = reading.await.unwrap();
    assert!(a >= 40 && b >= 120);
    let detail = detail(&stream);
    assert_eq!(detail.peer.as_deref(), Some(&*format!("127.0.0.1:{}", second.local_port)), "{detail:?}");
    drop(second);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_port_that_is_taken_is_named_and_the_listener_count_is_bounded() {
    let hold = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = hold.local_addr().unwrap().port();
    let hub = hub(1);
    let stream = hub.upsert("busy", &[format!("udp://127.0.0.1:{port}")]).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), subscribe(&stream, &Want::all())).await;
    let error = first_error(&stream).await;
    assert!(error.contains(&port.to_string()), "{error}");
    drop(hold);
    let one = hub.upsert("one", &[format!("udp://127.0.0.1:{}", free_udp_port())]).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), subscribe(&one, &Want::all())).await;
    let two = hub.upsert("two", &[format!("udp+mpegts://127.0.0.1:{}", free_udp_port())]).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), subscribe(&two, &Want::all())).await;
    let error = first_error(&two).await;
    assert!(error.contains("listeners") || !matches!(two.snapshot().sources[0].state, SourceState::Running), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spec_that_is_not_one_is_refused_when_the_stream_is_made() {
    let hub = hub(8);
    for bad in ["udp://example.com:1234", "udp://127.0.0.1:1234#probe=1", "udp+mpegts://127.0.0.1:1234#format=h264"] {
        assert!(hub.upsert("bad", &[bad.to_owned()]).is_err(), "{bad}");
    }
}
