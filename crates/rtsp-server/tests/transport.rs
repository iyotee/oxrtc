//! The Transport header of a SETUP against a raw client: the offer taken, the
//! answer written, and the bounds (D78).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{Answer, Client, Clip, Factory, config, hub, start};
use oxrtc_core::Hub;
use oxrtc_rtsp_server::{LowerTransport, RtspServerConfig};

fn synthetic_hub() -> Arc<Hub> {
    let factory = Arc::new(Factory::default());
    factory.clip("cam", Clip::synthetic());
    let hub = hub(factory);
    hub.upsert("cam", &["clip:cam"]).unwrap();
    hub
}

/// A server, a client that has described stream "cam", and the base URL.
async fn described(config: RtspServerConfig) -> (common::Running, Client, String) {
    let server = start(synthetic_hub(), config).await;
    let mut client = Client::connect(server.addr).await;
    let d = client.request("DESCRIBE", &server.url("cam"), &["Accept: application/sdp"], "").await.unwrap();
    assert_eq!(d.status, 200, "{d:?}");
    let base = d.header("Content-Base").unwrap();
    (server, client, base)
}

async fn setup(client: &mut Client, base: &str, track: u8, transport: &str) -> Answer {
    let header = format!("Transport: {transport}");
    client.request("SETUP", &format!("{base}trackID={track}"), &[header.as_str()], "").await.unwrap()
}

#[tokio::test]
async fn the_first_offer_in_the_clients_order_that_runs_is_taken() {
    let (_server, mut c, base) = described(config()).await;
    // FFmpeg's default order: UDP, then TCP.
    let a =
        setup(&mut c, &base, 0, "RTP/AVP/UDP;unicast;client_port=5000-5001, RTP/AVP/TCP;unicast;interleaved=4-5").await;
    assert_eq!(a.status, 200, "{a:?}");
    let t = a.header("Transport").unwrap();
    assert!(t.starts_with("RTP/AVP/TCP;unicast;interleaved=4-5;ssrc="), "{t}");
    assert!(t.ends_with(";mode=play"), "{t}");
    // Multicast, then UDP, then TCP: still the TCP one.
    let a = setup(
        &mut c,
        &base,
        1,
        "RTP/AVP;multicast, RTP/AVP;unicast;client_port=6000-6001, RTP/AVP/TCP;interleaved=6-7",
    )
    .await;
    assert_eq!(a.status, 200, "{a:?}");
    assert!(a.header("Transport").unwrap().contains("interleaved=6-7"));
}

#[tokio::test]
async fn an_offer_none_of_which_runs_is_461() {
    let (_server, mut c, base) = described(config()).await;
    for offer in [
        "RTP/AVP;unicast;client_port=5000-5001",
        "RTP/AVP;multicast;destination=239.1.2.3;port=5000-5001",
        "RTP/AVP/UDP;unicast;client_port=5000-5001, RTP/AVP;multicast",
        // SRTP and AVPF are not answered yet.
        "RTP/SAVP/TCP;unicast;interleaved=0-1",
        "RTP/AVPF/TCP;unicast;interleaved=0-1",
        // A reader does not RECORD.
        "RTP/AVP/TCP;unicast;interleaved=0-1;mode=record",
        // Not RTP at all.
        "SCTP/TCP;unicast",
    ] {
        let a = setup(&mut c, &base, 0, offer).await;
        assert_eq!(a.status, 461, "{offer}: {a:?}");
    }
    // The connection is alive and the track still free.
    assert_eq!(setup(&mut c, &base, 0, "RTP/AVP/TCP;unicast;interleaved=0-1").await.status, 200);
}

#[tokio::test]
async fn a_request_with_no_transport_is_461() {
    let (_server, mut c, base) = described(config()).await;
    let a = c.request("SETUP", &format!("{base}trackID=0"), &[], "").await.unwrap();
    assert_eq!(a.status, 461, "{a:?}");
}

#[tokio::test]
async fn rtsp_transports_decides_what_is_taken() {
    // A set without TCP still gives it to a peer on this machine (the
    // server's own FFmpeg): a LAN peer's refusal is in `transport_tests.rs`.
    for allowed in [vec![LowerTransport::Udp], vec![LowerTransport::Multicast]] {
        let (_server, mut c, base) = described(RtspServerConfig { transports: allowed.clone(), ..config() }).await;
        let udp = setup(&mut c, &base, 0, "RTP/AVP;unicast;client_port=5000-5001").await;
        assert_eq!(udp.status, 461, "{allowed:?}: {udp:?}");
        let tcp = setup(&mut c, &base, 0, "RTP/AVP/TCP;unicast;interleaved=0-1").await;
        assert_eq!(tcp.status, 200, "{allowed:?}: {tcp:?}");
    }
    // UDP in the set does not make the server answer one: TCP is still the run one.
    let both = vec![LowerTransport::Udp, LowerTransport::Tcp];
    let (_server, mut c, base) = described(RtspServerConfig { transports: both, ..config() }).await;
    let a = setup(&mut c, &base, 0, "RTP/AVP;unicast;client_port=5000-5001, RTP/AVP/TCP;unicast;interleaved=0-1").await;
    assert_eq!(a.status, 200, "{a:?}");
    assert!(a.header("Transport").unwrap().starts_with("RTP/AVP/TCP;"));
}

#[tokio::test]
async fn the_answer_holds_nothing_the_client_wrote() {
    let (_server, mut c, base) = described(config()).await;
    let hostile = "RTP/AVP/TCP;unicast;interleaved=0-1;destination=10.9.9.9;source=10.8.8.8;dest_addr=\":9\";\
        ttl=200;ssrc=DEADBEEF;mode=\"PLAY,evil\";foo=bar\\r\\nX-Injected: 1;append";
    let a = setup(&mut c, &base, 0, hostile).await;
    assert_eq!(a.status, 200, "{a:?}");
    let t = a.header("Transport").unwrap();
    assert!(
        !t.contains("10.9.9.9") && !t.contains("10.8.8.8") && !t.contains("evil") && !t.contains("DEADBEEF"),
        "{t}"
    );
    assert!(!a.head.contains("X-Injected"), "{}", a.head);
    // Exactly the grammar the server writes.
    let ok = t.strip_prefix("RTP/AVP/TCP;unicast;interleaved=0-1;ssrc=").and_then(|r| r.strip_suffix(";mode=play"));
    assert!(ok.is_some_and(|ssrc| ssrc.len() == 8 && ssrc.chars().all(|c| c.is_ascii_hexdigit())), "{t}");
}

#[tokio::test]
async fn offers_are_bounded_in_number_and_size() {
    let (_server, mut c, base) = described(config()).await;
    let junk = "RTP/AVP;unicast;client_port=5000-5001";
    // Eight offers: the last, a TCP one, is taken.
    let eight = format!("{}, RTP/AVP/TCP;interleaved=0-1", [junk; 7].join(", "));
    assert_eq!(setup(&mut c, &base, 0, &eight).await.status, 200);
    // Nine are refused.
    let nine = format!("{}, RTP/AVP/TCP;interleaved=2-3", [junk; 8].join(", "));
    assert_eq!(setup(&mut c, &base, 1, &nine).await.status, 400);
    // 512 bytes are read, 513 are not.
    let head = "RTP/AVP/TCP;unicast;interleaved=2-3;x=";
    let at = |n: usize| format!("{head}{}", "a".repeat(n - head.len()));
    assert_eq!(setup(&mut c, &base, 1, &at(512)).await.status, 200);
    assert_eq!(setup(&mut c, &base, 1, &at(513)).await.status, 400);
}

#[tokio::test]
async fn channels_that_are_no_pair_are_400() {
    for bad in [
        "interleaved=0-256",
        "interleaved=255",
        "interleaved=3-3",
        "interleaved=5-4",
        "interleaved=a-b",
        "interleaved=-1",
        "interleaved=",
        "client_port=0-1",
        "client_port=70000-70001",
        "client_port=65535",
        "server_port=9-9",
        "mode=\"PLAY",
        "dest_addr=\"",
    ] {
        let (_server, mut c, base) = described(config()).await;
        let a = setup(&mut c, &base, 0, &format!("RTP/AVP/TCP;unicast;{bad}")).await;
        assert_eq!(a.status, 400, "{bad}: {a:?}");
        // The connection goes on.
        let a = setup(&mut c, &base, 0, "RTP/AVP/TCP;unicast;interleaved=0-1").await;
        assert_eq!(a.status, 200, "after {bad}: {a:?}");
    }
}

#[tokio::test]
async fn a_track_is_set_up_once_and_channels_never_overlap() {
    let (_server, mut c, base) = described(config()).await;
    assert_eq!(setup(&mut c, &base, 0, "RTP/AVP/TCP;interleaved=0-1").await.status, 200);
    // The same track again, on other channels.
    assert_eq!(setup(&mut c, &base, 0, "RTP/AVP/TCP;interleaved=2-3").await.status, 400);
    // Another track on a channel of the first: either end of it.
    assert_eq!(setup(&mut c, &base, 1, "RTP/AVP/TCP;interleaved=1-2").await.status, 400);
    assert_eq!(setup(&mut c, &base, 1, "RTP/AVP/TCP;interleaved=0-0").await.status, 400);
    assert_eq!(setup(&mut c, &base, 1, "RTP/AVP/TCP;interleaved=0-9").await.status, 400);
    // Free channels, the last pair there is.
    let a = setup(&mut c, &base, 1, "RTP/AVP/TCP;interleaved=254-255").await;
    assert_eq!(a.status, 200, "{a:?}");
    assert!(a.header("Transport").unwrap().contains("interleaved=254-255"));
}

#[tokio::test]
async fn a_client_that_names_no_channels_is_given_free_ones() {
    let (_server, mut c, base) = described(config()).await;
    // The first track takes 2-3 by name; the second, naming none, must not take them.
    assert_eq!(setup(&mut c, &base, 0, "RTP/AVP/TCP;unicast;interleaved=2-3").await.status, 200);
    let a = setup(&mut c, &base, 1, "RTP/AVP/TCP;unicast").await;
    assert_eq!(a.status, 200, "{a:?}");
    let t = a.header("Transport").unwrap();
    assert!(t.contains("interleaved=0-1"), "{t}");
}
