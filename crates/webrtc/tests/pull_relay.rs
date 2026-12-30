//! A pulled session through a TURN relay (F29 WP4): the tests' TURN server
//! over UDP, TCP and TLS, the answerer a second session of the engine that the
//! puller, with `ice=relay`, can reach through the relay only.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::WAIT;
use common::pulled::{loopback_config, pulled};
use common::turn_server::TurnServer;
use oxrtc_core::peer::{PeerConnector, PeerMedia};
use oxrtc_core::{CancellationToken, Codec, IcePolicy, IceServer, MediaKind, PeerConfig, PeerError, Secret};
use oxrtc_webrtc::WebRtcClient;

fn relay_only(url: String) -> PeerConfig {
    let mut config = loopback_config();
    config.ice_policy = IcePolicy::Relay;
    config.ice_servers = vec![IceServer::new(vec![url]).with_credential("user", Secret::new("pass"))];
    config
}

/// Connects a relay-only offerer to a loopback answerer and returns how the
/// offerer says its selected pair is carried, with the relayed line it listed.
async fn through_the_relay(client: &WebRtcClient, config: PeerConfig) -> (Option<String>, String) {
    let (pull, other) = (pulled("relay").await, pulled("relay-answer").await);
    pull.subscription.abort();
    other.subscription.abort();
    let session = client.open(config, pull.sink.clone(), CancellationToken::new()).unwrap();
    let answerer = client.open(loopback_config(), other.sink.clone(), CancellationToken::new()).unwrap();
    let offer = session.offer(&[PeerMedia::recv(MediaKind::Video, vec![Codec::H264])]).await.unwrap();
    let lines: Vec<&str> = offer.lines().filter(|l| l.starts_with("a=candidate:")).collect();
    assert_eq!(lines.len(), 1, "the relayed candidate alone: {lines:?}");
    let answer = answerer.accept_offer(&offer).await.unwrap();
    session.accept_answer(&answer).await.unwrap();
    tokio::time::timeout(WAIT, session.connected()).await.expect("connects").unwrap();
    tokio::time::timeout(WAIT, answerer.connected()).await.expect("connects").unwrap();
    (session.stats().transport, lines[0].to_owned())
}

#[tokio::test]
async fn a_session_is_carried_by_a_relay_over_udp_and_over_tcp() {
    let server = TurnServer::start("user", "pass").await;
    for url in [format!("turn:{}", server.addr), format!("turn:{}?transport=tcp", server.tcp_addr)] {
        let (transport, line) = through_the_relay(&WebRtcClient::default(), relay_only(url.clone())).await;
        assert_eq!(transport.as_deref(), Some("relay"), "{url}");
        assert!(line.contains("typ relay"), "{line}");
    }
}

#[tokio::test]
async fn relay_only_without_a_turn_server_is_refused_at_once() {
    let pull = pulled("no-relay").await;
    pull.subscription.abort();
    let mut config = relay_only("stun:127.0.0.1:9".to_owned());
    config.ice_servers[0].username = None;
    let opened = WebRtcClient::default().open(config, pull.sink.clone(), CancellationToken::new());
    let Err(PeerError::Unsupported(why)) = opened else { panic!("must be refused") };
    assert!(why.contains("turn:"), "{why}");
}

/// TLS in front of the test's TURN server over TCP, with a certificate of its
/// own for `localhost`: its port and the certificate.
async fn tls_front(server: std::net::SocketAddr) -> (u16, Vec<u8>) {
    let key = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let cert = key.cert.der().clone();
    let private = rustls::pki_types::PrivateKeyDer::try_from(key.signing_key.serialize_der()).unwrap();
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], private)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut outside) = acceptor.accept(stream).await else { return };
                let Ok(mut inside) = tokio::net::TcpStream::connect(server).await else { return };
                let _ = tokio::io::copy_bidirectional(&mut outside, &mut inside).await;
            });
        }
    });
    (port, cert.to_vec())
}

#[tokio::test]
async fn a_session_is_carried_by_a_relay_reached_over_tls_when_its_root_is_trusted() {
    let server = TurnServer::start("user", "pass").await;
    let (port, root) = tls_front(server.tcp_addr).await;
    let url = format!("turns:localhost:{port}");
    let client = WebRtcClient::default().trusting_turn_roots(vec![root]);
    let (transport, line) = through_the_relay(&client, relay_only(url)).await;
    assert_eq!(transport.as_deref(), Some("relay"));
    assert!(line.contains("typ relay"), "{line}");
}
