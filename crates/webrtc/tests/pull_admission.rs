//! The admission of a peer's candidates on the real path (F29 WP3, D188): a
//! hostile answer lists a loopback address where a listener of the test waits,
//! and the listener hears from the session only when the rule lets the
//! candidate through. The control cases show the listener is reachable and
//! that the session does dial what its rule admits, so the silence of the
//! hostile cases is the rule's doing. An SDP whose lines end in a lone CR is
//! tried too: str0m refuses it, and the listener still hears nothing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use common::pulled::pulled;
use oxrtc_core::peer::{PeerConnector, PeerMedia};
use oxrtc_core::{CancellationToken, Codec, MediaKind, PeerConfig};
use oxrtc_webrtc::WebRtcClient;
use tokio::net::UdpSocket;

fn camera() -> Vec<PeerMedia> {
    vec![PeerMedia::recv(MediaKind::Video, vec![Codec::H264])]
}

/// The session's own offer turned into the answer of a sending peer, every
/// line ended by `end`, with `candidate` listed behind the `a=mid:` line.
fn answer_of(offer: &str, candidate: &str, end: &str) -> String {
    let mut out = String::new();
    for line in offer.lines().filter(|l| !l.starts_with("a=candidate:")) {
        let line = line.replace("a=setup:actpass", "a=setup:passive").replace("a=recvonly", "a=sendonly");
        out.push_str(&line);
        out.push_str(end);
        if line.starts_with("a=mid:") {
            out.push_str(candidate);
            out.push_str(end);
        }
    }
    out
}

/// Whether a datagram reaches a listener on loopback within three seconds of
/// an answer that lists it, for a session whose signalling host is
/// `signalling`; and whether the session took the answer.
async fn dialled(signalling: &str, any: bool, end: &str) -> (bool, bool) {
    let trap = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = trap.local_addr().unwrap().port();
    let pull = pulled("admission-real").await;
    let mut config = PeerConfig::default();
    config.address_filters.loopback = Some(true);
    config.signalling_ip = Some(signalling.parse().unwrap());
    config.candidates_any = any;
    let session = WebRtcClient::default().open(config, pull.sink.clone(), CancellationToken::new()).unwrap();
    let offer = session.offer(&camera()).await.unwrap();
    let answer = answer_of(&offer, &format!("a=candidate:9 1 UDP 2130706431 127.0.0.1 {port} typ host"), end);
    let taken = session.accept_answer(&answer).await.is_ok();
    let mut buf = [0u8; 1500];
    let heard = tokio::time::timeout(Duration::from_secs(3), trap.recv_from(&mut buf)).await.is_ok();
    (heard, taken)
}

#[tokio::test]
async fn a_loopback_candidate_is_never_dialled_for_a_public_peer() {
    let (heard, taken) = dialled("93.184.216.34", false, "\r\n").await;
    assert!(taken, "the answer was a good one: only its candidate was refused");
    assert!(!heard, "a public peer made this server probe loopback");
}

#[tokio::test]
async fn a_lone_cr_hides_nothing_from_the_rule() {
    let (heard, _) = dialled("93.184.216.34", false, "\r").await;
    assert!(!heard, "a public peer made this server probe loopback behind a lone CR");
}

#[tokio::test]
async fn the_same_answer_is_dialled_when_the_rule_allows_it() {
    let (heard, taken) = dialled("127.0.0.1", false, "\r\n").await;
    assert!(taken && heard, "a loopback peer's loopback candidate was not dialled (taken {taken})");
    let (heard, taken) = dialled("93.184.216.34", true, "\r\n").await;
    assert!(taken && heard, "#candidates=any did not lift the class rule (taken {taken})");
}
