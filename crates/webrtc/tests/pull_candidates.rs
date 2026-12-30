//! A camera server's answer lists its candidates in its own order (F29 WQ3,
//! found with the impairment relay): go2rtc 1.9.15 writes
//! `... typ host ufrag X generation 0`, and str0m's SDP grammar reads a
//! candidate's extensions in one order only, so the whole line was ignored.
//! The pull then connected only if the camera happened to reach this server
//! first; a camera that only answers checks (ICE-lite here, the same as one
//! behind a forwarded port) was never dialled.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::pulled::{loopback_config, pulled};
use oxrtc_core::peer::{PeerConnector, PeerMedia};
use oxrtc_core::{CancellationToken, Codec, MediaKind};
use oxrtc_webrtc::WebRtcClient;
use str0m::change::SdpOffer;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Input, Output, RtcConfig};
use tokio::net::UdpSocket;

/// An ICE-lite camera: it takes `offer` and runs until dropped. It never
/// sends a check of its own. Returns its answer, its one candidate written
/// with `extensions`.
async fn lite_camera(offer: &str, extensions: &str) -> (String, tokio::task::JoinHandle<()>) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let local = socket.local_addr().unwrap();
    let mut rtc = RtcConfig::new().set_ice_lite(true).build(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp").unwrap());
    // The puller's candidates are taken out of the offer: the camera learns
    // where the puller is from its checks alone.
    let offer: String = offer.split_inclusive('\n').filter(|l| !l.starts_with("a=candidate:")).collect();
    let answer = rtc.sdp_api().accept_offer(SdpOffer::from_sdp_string(&offer).unwrap()).unwrap().to_sdp_string();
    let answer: String = answer
        .split_inclusive('\n')
        .map(|line| match line.starts_with("a=candidate:") {
            true => format!("{} {extensions}\r\n", line.trim_end()),
            false => line.to_owned(),
        })
        .collect();
    let task = tokio::spawn(async move {
        let mut buf = vec![0u8; 2048];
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
            tokio::select! {
                received = socket.recv_from(&mut buf) => {
                    let Ok((n, source)) = received else { continue };
                    let Ok(contents) = buf[..n].try_into() else { continue };
                    let input = Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: local, contents });
                    if rtc.handle_input(input).is_err() {
                        return;
                    }
                }
                () = tokio::time::sleep_until(tokio::time::Instant::from_std(timeout)) => {
                    if rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
                        return;
                    }
                }
            }
        }
    });
    (answer, task)
}

#[tokio::test]
async fn a_camera_whose_candidate_extensions_are_in_another_order_is_dialled() {
    // go2rtc 1.9.15's order, a browser's, and one with an unknown word first.
    for (name, extensions) in [
        ("go2rtc", "ufrag sMTjusas generation 0"),
        ("browser", "generation 0 ufrag sMTjusas network-id 1 network-cost 10"),
        ("unknown", "x-seen 1 generation 0"),
    ] {
        let pull = pulled(name).await;
        let session =
            WebRtcClient::default().open(loopback_config(), pull.sink.clone(), CancellationToken::new()).unwrap();
        let offer = session.offer(&[PeerMedia::recv(MediaKind::Video, vec![Codec::H264])]).await.unwrap();
        // A ufrag in a candidate names the ICE generation it belongs to.
        let (answer, camera) = lite_camera(&offer, extensions).await;
        let ufrag = answer.lines().find_map(|l| l.strip_prefix("a=ice-ufrag:")).unwrap().trim().to_owned();
        let answer = answer.replace("ufrag sMTjusas", &format!("ufrag {ufrag}"));
        session.accept_answer(&answer).await.unwrap();
        let connected = tokio::time::timeout(Duration::from_secs(8), session.connected()).await;
        assert!(matches!(connected, Ok(Ok(()))), "{name}: {connected:?}");
        camera.abort();
    }
}
