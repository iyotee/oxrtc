//! RTSPS (`rtsp.tls_listen`, D62) and the PROXY protocol of
//! `rtsp.trusted_proxies`: the same readers, bounds and authentication as the
//! plain listener, a TLS handshake bounded in time, and a client address that
//! is the one a trusted proxy names and nobody else's word.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use oxrtc_net::proxy_protocol::{encode_v1, encode_v2};
use oxrtc_net::testing::{Identity, client, identity};
use oxrtc_net::{ServerTls, TrustedProxies};
use oxrtc_rtsp_server::{RtspServer, RtspServerConfig, TlsListener};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

struct Both {
    plain: SocketAddr,
    tls: SocketAddr,
    id: Identity,
    cancel: oxrtc_core::CancellationToken,
}

impl Drop for Both {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn synthetic_hub() -> Arc<oxrtc_core::Hub> {
    let factory = Arc::new(Factory::default());
    factory.clip("cam", Clip::synthetic());
    let hub = hub(factory);
    hub.upsert("cam", &["clip:cam"]).unwrap();
    hub
}

async fn serve(config: RtspServerConfig) -> Both {
    let id = identity(&["localhost", "127.0.0.1"]);
    let server = ServerTls::load(&id.cert_pem, &id.key_pem, &[]).unwrap();
    let config =
        RtspServerConfig { tls: Some(TlsListener { listen: SocketAddr::from(([127, 0, 0, 1], 0)), server }), ..config };
    let server = RtspServer::bind(config, synthetic_hub()).await.unwrap();
    let (plain, tls) = (server.local_addr(), server.tls_addr().unwrap());
    let cancel = oxrtc_core::CancellationToken::new();
    tokio::spawn(server.run(cancel.clone()));
    Both { plain, tls, id, cancel }
}

/// One request on any connection and the answer's head and body.
async fn ask<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S, request: &str) -> Option<String> {
    stream.write_all(request.as_bytes()).await.ok()?;
    let mut got = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await.ok()?.ok()?;
        if n == 0 {
            break;
        }
        got.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&got);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let wanted = head
                .lines()
                .find_map(|l| l.strip_prefix("Content-Length:").and_then(|v| v.trim().parse::<usize>().ok()))
                .unwrap_or(0);
            if body.len() >= wanted {
                break;
            }
        }
    }
    Some(String::from_utf8_lossy(&got).into_owned())
}

async fn secure(server: &Both) -> tokio_rustls::client::TlsStream<TcpStream> {
    let socket = TcpStream::connect(server.tls).await.unwrap();
    client(&server.id.cert_der).connect(ServerName::try_from("localhost").unwrap(), socket).await.unwrap()
}

trait Closed {
    /// Whether the server ends the connection within a few seconds.
    async fn closed_after_the_answer(&mut self) -> bool;
}

impl Closed for TcpStream {
    async fn closed_after_the_answer(&mut self) -> bool {
        let mut chunk = [0u8; 4096];
        loop {
            match tokio::time::timeout(Duration::from_secs(3), self.read(&mut chunk)).await {
                Err(_) => return false,
                Ok(Ok(0) | Err(_)) => return true,
                Ok(Ok(_)) => {}
            }
        }
    }
}

const OPTIONS: &str = "OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n\r\n";

#[tokio::test]
async fn an_rtsps_reader_describes_a_stream_as_a_plain_one_does() {
    let server = serve(config()).await;
    let url = format!("rtsps://localhost:{}/cam", server.tls.port());
    let describe = format!("DESCRIBE {url} RTSP/1.0\r\nCSeq: 2\r\nAccept: application/sdp\r\n\r\n");
    let mut tls = secure(&server).await;
    let options = ask(&mut tls, OPTIONS).await.unwrap();
    assert!(options.starts_with("RTSP/1.0 200"), "{options}");
    let answer = ask(&mut tls, &describe).await.unwrap();
    assert!(answer.starts_with("RTSP/1.0 200"), "{answer}");
    assert!(answer.contains("m=video"), "{answer}");
    // The same request on the plain listener gives the same description.
    let mut plain = TcpStream::connect(server.plain).await.unwrap();
    let plain_answer = ask(&mut plain, &describe).await.unwrap();
    let sdp = |a: &str| a.split_once("\r\n\r\n").map(|(_, b)| b.lines().filter(|l| l.starts_with("m=")).count());
    assert_eq!(sdp(&answer), sdp(&plain_answer));
}

#[tokio::test]
async fn a_client_that_does_not_trust_the_certificate_or_speaks_no_tls_gets_nothing() {
    let server = serve(config()).await;
    let other = identity(&["localhost"]);
    let socket = TcpStream::connect(server.tls).await.unwrap();
    let refused = client(&other.cert_der).connect(ServerName::try_from("localhost").unwrap(), socket).await;
    assert!(refused.is_err(), "a certificate nobody trusts was accepted");
    let mut raw = TcpStream::connect(server.tls).await.unwrap();
    raw.write_all(OPTIONS.as_bytes()).await.unwrap();
    let mut got = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), raw.read_to_end(&mut got)).await;
    assert!(!String::from_utf8_lossy(&got).contains("RTSP/1.0 200"), "plain RTSP answered on the TLS port");
}

#[tokio::test]
async fn a_handshake_that_stalls_is_cut_after_its_time_and_frees_its_slot() {
    let config =
        RtspServerConfig { tls_handshake_timeout: Duration::from_millis(400), max_connections_per_ip: 1, ..config() };
    let server = serve(config).await;
    let mut stalled = TcpStream::connect(server.tls).await.unwrap();
    let started = tokio::time::Instant::now();
    let mut chunk = [0u8; 16];
    // Not one byte sent: the server closes it at its deadline.
    let read = tokio::time::timeout(Duration::from_secs(5), stalled.read(&mut chunk)).await.unwrap();
    assert!(matches!(read, Ok(0) | Err(_)));
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(350) && took < Duration::from_secs(3), "{took:?}");
    // The only slot of 127.0.0.1 is free again.
    let mut tls = secure(&server).await;
    assert!(ask(&mut tls, OPTIONS).await.unwrap().starts_with("RTSP/1.0 200"));
}

#[tokio::test]
async fn rtsps_connections_are_held_to_the_per_address_bound() {
    let server = serve(RtspServerConfig { max_connections_per_ip: 2, ..config() }).await;
    let mut a = secure(&server).await;
    let mut b = secure(&server).await;
    assert!(ask(&mut a, OPTIONS).await.unwrap().starts_with("RTSP/1.0 200"));
    assert!(ask(&mut b, OPTIONS).await.unwrap().starts_with("RTSP/1.0 200"));
    // The plain listener's connections count under the same address.
    let mut plain = TcpStream::connect(server.plain).await.unwrap();
    let mut got = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(3), plain.read_to_end(&mut got)).await;
    assert!(read.is_ok(), "a third connection from 127.0.0.1 was kept");
}

fn proxied(trusted: &[&str]) -> RtspServerConfig {
    let entries: Vec<String> = trusted.iter().map(|s| (*s).to_owned()).collect();
    RtspServerConfig {
        trusted_proxies: TrustedProxies::parse(&entries).unwrap(),
        max_connections_per_ip: 1,
        proxy_header_timeout: Duration::from_millis(500),
        ..config()
    }
}

async fn through_proxy(server: SocketAddr, header: &[u8]) -> (TcpStream, Option<String>) {
    let mut socket = TcpStream::connect(server).await.unwrap();
    socket.write_all(header).await.unwrap();
    let answer = ask(&mut socket, OPTIONS).await;
    (socket, answer)
}

#[tokio::test]
async fn the_per_address_bound_counts_each_client_behind_a_trusted_proxy() {
    let server = start(synthetic_hub(), proxied(&["127.0.0.1"])).await;
    let (a, b) = ("203.0.113.7:50000".parse().unwrap(), "203.0.113.8:50000".parse().unwrap());
    let to = server.addr;
    // Two clients, each with its own allowance of one, version 1 and version 2.
    let (_one, first) = through_proxy(to, &encode_v1(a, to)).await;
    let (_two, second) = through_proxy(to, &encode_v2(b, to, &[0x04, 0, 2, 9, 9])).await;
    assert!(first.unwrap().starts_with("RTSP/1.0 200"));
    assert!(second.unwrap().starts_with("RTSP/1.0 200"));
    // The first client again: its allowance is taken, and the proxy's own
    // address is not what it was counted under.
    let (mut third, answer) = through_proxy(to, &encode_v1(a, to)).await;
    assert!(answer.is_none(), "a second connection of one client was served");
    assert!(third.closed_after_the_answer().await);
}

#[tokio::test]
async fn a_header_from_a_peer_that_is_not_trusted_is_not_read() {
    let server = start(synthetic_hub(), proxied(&["192.0.2.0/24"])).await;
    let forged = encode_v1("203.0.113.7:50000".parse().unwrap(), server.addr);
    let (mut socket, answer) = through_proxy(server.addr, &forged).await;
    // Those bytes are no RTSP request: refused, never taken as an address.
    assert!(answer.is_none_or(|a| !a.starts_with("RTSP/1.0 200")), "a forged header was answered as RTSP");
    assert!(socket.closed_after_the_answer().await, "the connection stayed open after a forged header");
    // The peer was counted under its own address, which its only slot is back
    // from: a plain request is served.
    let mut plain = TcpStream::connect(server.addr).await.unwrap();
    let options = ask(&mut plain, OPTIONS).await;
    assert!(options.is_some_and(|a| a.starts_with("RTSP/1.0 200")));
}

#[tokio::test]
async fn a_trusted_peer_that_sends_no_header_is_served_as_itself() {
    // MediaMTX 1.21.3 (go-proxyproto's USE policy) takes the header when a trusted peer
    // writes one and serves the peer as itself when it writes none: a program on the
    // proxy's own host (openIVR's readers beside an nginx listed as 127.0.0.1) keeps working.
    let server = start(synthetic_hub(), proxied(&["127.0.0.1"])).await;
    let mut socket = TcpStream::connect(server.addr).await.unwrap();
    let answer = ask(&mut socket, OPTIONS).await;
    assert!(answer.is_some_and(|a| a.starts_with("RTSP/1.0 200")), "a trusted peer with no header was refused");
    // It is counted under its own address, whose only slot is taken.
    let mut second = TcpStream::connect(server.addr).await.unwrap();
    assert!(ask(&mut second, OPTIONS).await.is_none(), "a second connection of the same address was served");
}

#[tokio::test]
async fn a_trusted_peer_that_sends_a_bad_header_or_nothing_is_closed() {
    let server = start(synthetic_hub(), proxied(&["127.0.0.1"])).await;
    let (mut bad, answer) = through_proxy(server.addr, b"PROXY NOPE 1 2 3 4\r\n").await;
    assert!(answer.is_none_or(|a| !a.starts_with("RTSP/1.0 200")), "a bad header was answered as RTSP");
    assert!(bad.closed_after_the_answer().await);
    // One that sends nothing at all is cut at the header's deadline.
    let mut silent = TcpStream::connect(server.addr).await.unwrap();
    let started = tokio::time::Instant::now();
    let read = tokio::time::timeout(Duration::from_secs(5), silent.read(&mut [0u8; 8])).await.unwrap();
    assert!(matches!(read, Ok(0) | Err(_)));
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn rtsps_behind_a_proxy_names_the_client_too() {
    let config = RtspServerConfig { trusted_proxies: proxied(&["127.0.0.1"]).trusted_proxies, ..config() };
    let server = serve(RtspServerConfig { max_connections_per_ip: 1, ..config }).await;
    let client_a: SocketAddr = "203.0.113.7:50000".parse().unwrap();
    let mut open = Vec::new();
    for client_address in [client_a, "203.0.113.8:50000".parse().unwrap()] {
        let mut socket = TcpStream::connect(server.tls).await.unwrap();
        socket.write_all(&encode_v1(client_address, server.tls)).await.unwrap();
        let mut tls =
            client(&server.id.cert_der).connect(ServerName::try_from("localhost").unwrap(), socket).await.unwrap();
        assert!(ask(&mut tls, OPTIONS).await.unwrap().starts_with("RTSP/1.0 200"));
        open.push(tls);
    }
    let mut socket = TcpStream::connect(server.tls).await.unwrap();
    socket.write_all(&encode_v1(client_a, server.tls)).await.unwrap();
    let mut got = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(3), socket.read_to_end(&mut got)).await;
    assert!(read.is_ok(), "the first client's second connection was kept");
}
