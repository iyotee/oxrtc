//! The client engine in the answerer's role (F29 WP1): a str0m peer playing a
//! camera makes the offer, the engine answers (and is the DTLS server, str0m's
//! rule for an `actpass` offer; offering, it is the client); the
//! sound the camera sends is what the pulled stream carries.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::pulled::{loopback_config, pulled};
use common::*;
use oxrtc_core::peer::{PeerConnector, PeerError, PeerMedia};
use oxrtc_core::{CancellationToken, Codec, Event, MediaKind};
use oxrtc_webrtc::WebRtcClient;
use str0m::change::SdpAnswer;
use str0m::media::{Direction, Frequency, MediaKind as RtcKind, MediaTime};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Input, Output, RtcConfig};
use tokio::net::UdpSocket;

const PAYLOAD: [u8; 5] = [0xf8, 0xff, 0xfe, 0x01, 0x02];

/// A peer that offers one sending sound line and says [`PAYLOAD`] on it every
/// 20 ms once connected, until the task is dropped.
async fn camera_peer() -> (String, impl FnOnce(String) -> tokio::task::JoinHandle<()>) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let local = socket.local_addr().unwrap();
    let mut rtc = RtcConfig::new().clear_codecs().enable_opus(true, false).build(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp").unwrap());
    let mut api = rtc.sdp_api();
    let mid = api.add_media(RtcKind::Audio, Direction::SendOnly, Some("cam".into()), Some("mic".into()), None);
    let (offer, pending) = api.apply().unwrap();
    let start = move |answer: String| {
        rtc.sdp_api().accept_answer(pending, SdpAnswer::from_sdp_string(&answer).unwrap()).unwrap();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 2048];
            let (mut next, mut time) = (Instant::now(), 1_000_000u64);
            loop {
                let timeout = loop {
                    match rtc.poll_output() {
                        Ok(Output::Timeout(t)) => break t,
                        Ok(Output::Transmit(t)) => {
                            let _ = socket.send_to(&t.contents, t.destination).await;
                        }
                        Ok(Output::Event(_)) => {}
                        Err(_) => return,
                    }
                };
                if Instant::now() >= next {
                    let pt = rtc.writer(mid).and_then(|w| w.payload_params().next().map(|p| p.pt()));
                    if let (Some(pt), Some(writer)) = (pt, rtc.writer(mid)) {
                        let at = MediaTime::new(time, Frequency::FORTY_EIGHT_KHZ);
                        if writer.write(pt, Instant::now(), at, PAYLOAD.to_vec()).is_ok() {
                            time += 960;
                        }
                    }
                    next += Duration::from_millis(20);
                }
                let wake = tokio::time::Instant::from_std(timeout.min(next));
                tokio::select! {
                    received = socket.recv_from(&mut buf) => {
                        let Ok((n, source)) = received else { continue };
                        let Ok(contents) = buf[..n].try_into() else { continue };
                        let input = Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: local, contents });
                        if rtc.handle_input(input).is_err() {
                            return;
                        }
                    }
                    () = tokio::time::sleep_until(wake) => {
                        if rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
                            return;
                        }
                    }
                }
            }
        })
    };
    (offer.to_sdp_string(), start)
}

#[tokio::test]
async fn the_engine_answers_a_cameras_offer_in_the_other_dtls_role_and_receives_its_sound() {
    let (offer, start) = camera_peer().await;
    assert!(offer.contains("a=setup:actpass"), "the camera offers both DTLS roles");
    let pull = pulled("answerer").await;
    let client = WebRtcClient::default();
    let session = client.open(loopback_config(), pull.sink.clone(), CancellationToken::new()).unwrap();
    let answer = session.accept_offer(&offer).await.unwrap();
    // str0m's rule for an `actpass` offer: the answerer is the DTLS server (the
    // peer, the client), the other role from the one the engine has when it offers.
    assert!(answer.contains("a=setup:passive"), "{answer}");
    assert!(
        matches!(
            session.offer(&[PeerMedia::recv(MediaKind::Audio, vec![Codec::Opus])]).await,
            Err(PeerError::Protocol(_))
        ),
        "one role per session"
    );
    let camera = start(answer);
    tokio::time::timeout(WAIT, session.connected()).await.expect("connects").unwrap();

    let mut subscription = tokio::time::timeout(WAIT, pull.subscription).await.expect("tracks").unwrap();
    let Event::Tracks(tracks) = subscription.recv().await.unwrap() else { panic!("tracks first") };
    assert_eq!((tracks.len(), tracks[0].kind, tracks[0].codec), (1, MediaKind::Audio, Codec::Opus));
    let mut sounds = 0;
    while sounds < 25 {
        let Ok(Ok(Event::Frame { frame, .. })) = tokio::time::timeout(WAIT, subscription.recv()).await else {
            panic!("only {sounds} sounds came");
        };
        assert_eq!(&frame.data[..], &PAYLOAD, "the sound is the camera's own");
        sounds += 1;
    }
    camera.abort();
}

#[tokio::test]
async fn an_offer_without_a_media_line_is_refused() {
    let pull = pulled("empty").await;
    let session = WebRtcClient::default().open(loopback_config(), pull.sink.clone(), CancellationToken::new()).unwrap();
    assert!(matches!(session.accept_offer("v=0\r\ns=-\r\nt=0 0\r\n").await, Err(PeerError::Protocol(_))));
}
