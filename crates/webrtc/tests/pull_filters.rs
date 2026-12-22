//! The filters of a pulled session take effect on the real path (F29 WP3,
//! D188): the candidate lines of its offer name only the addresses and the
//! ports the configuration allows, and the admission of the peer's
//! candidates refuses what a peer must not make this server dial.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::IpAddr;

use common::pulled::pulled;
use oxrtc_core::peer::{PeerConnector, PeerMedia};
use oxrtc_core::{AddressFilters, CancellationToken, Codec, MediaKind, PeerConfig};
use oxrtc_webrtc::WebRtcClient;

fn camera() -> Vec<PeerMedia> {
    vec![PeerMedia::recv(MediaKind::Video, vec![Codec::H264])]
}

/// The `a=candidate:` addresses and ports of an SDP.
fn candidates(sdp: &str) -> Vec<(IpAddr, u16)> {
    sdp.lines()
        .filter(|l| l.starts_with("a=candidate:"))
        .map(|l| {
            let fields: Vec<&str> = l.split_whitespace().collect();
            (fields[4].parse().unwrap(), fields[5].parse().unwrap())
        })
        .collect()
}

async fn offer_with(config: PeerConfig) -> String {
    let pull = pulled("filters").await;
    let session = WebRtcClient::default().open(config, pull.sink.clone(), CancellationToken::new()).unwrap();
    session.offer(&camera()).await.unwrap()
}

#[tokio::test]
async fn the_offer_names_only_the_addresses_and_the_ports_the_filters_allow() {
    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let config = PeerConfig {
        udp_ports: Some((port, port)),
        address_filters: AddressFilters {
            ips: vec!["127.0.0.1".parse().unwrap()],
            loopback: Some(true),
            networks: vec!["udp4".to_owned()],
            ..AddressFilters::default()
        },
        ..PeerConfig::default()
    };
    let found = candidates(&offer_with(config).await);
    assert_eq!(found, vec![("127.0.0.1".parse().unwrap(), port)], "one address, the one port of the range");
}

#[tokio::test]
async fn a_default_offer_has_no_loopback_candidate_unless_the_signalling_host_is_loopback() {
    let plain = candidates(&offer_with(PeerConfig::default()).await);
    assert!(plain.iter().all(|(ip, _)| !ip.is_loopback()), "{plain:?}");
    let mut local = PeerConfig::default();
    local.address_filters.allow_loopback = true;
    let with_loopback = candidates(&offer_with(local).await);
    assert!(with_loopback.iter().any(|(ip, _)| ip.is_loopback()), "{with_loopback:?}");
}

#[tokio::test]
async fn an_answer_whose_candidates_are_not_for_this_server_to_dial_connects_to_none_of_them() {
    // A peer reached over a public address that lists a loopback and a
    // private candidate and the metadata address: none is taken, and the
    // session says how many it refused.
    let pull = pulled("admission").await;
    let mut config = PeerConfig::default();
    config.address_filters.loopback = Some(true);
    config.signalling_ip = Some("93.184.216.34".parse().unwrap());
    let session = WebRtcClient::default().open(config, pull.sink.clone(), CancellationToken::new()).unwrap();
    let offer = session.offer(&camera()).await.unwrap();
    let own: String = offer.lines().filter(|l| !l.starts_with("a=candidate:")).map(|l| format!("{l}\r\n")).collect();
    let answer = own
        .replace("a=setup:actpass", "a=setup:passive")
        .replace("a=sendrecv", "a=sendonly")
        .replace("a=recvonly", "a=sendonly");
    let hostile = [
        "a=candidate:9 1 UDP 2130706431 127.0.0.1 6379 typ host",
        "a=candidate:8 1 UDP 2130706431 192.168.1.1 80 typ host",
        "a=candidate:7 1 UDP 2130706431 169.254.169.254 80 typ host",
        "a=candidate:6 1 UDP 2130706431 3f2a9c1e-77ab.local 9 typ host",
    ];
    let mut with_candidates = String::new();
    let mut listed = false;
    for line in answer.lines() {
        with_candidates.push_str(line);
        with_candidates.push_str("\r\n");
        if line.starts_with("a=mid:") && !listed {
            listed = true;
            for candidate in hostile {
                with_candidates.push_str(candidate);
                with_candidates.push_str("\r\n");
            }
        }
    }
    // The session reads the answer (it may or may not be a usable one); what
    // matters is that no hostile candidate was taken.
    let _ = session.accept_answer(&with_candidates).await;
    assert_eq!(session.stats().candidates_refused, 4, "all four were refused");
}
