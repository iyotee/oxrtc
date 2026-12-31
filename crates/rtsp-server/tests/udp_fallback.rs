//! What a `SETUP` over UDP that was refused leaves behind, and what the
//! server's own programs may do whatever `rtsp.transports` lists (F13S3
//! review).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use common::{Client, Clip, Factory, Running, config, hub, start};
use oxrtc_core::{Codec, ConsumerTag, Event, MediaKind, ProducerSink, Want};
use oxrtc_rtsp_server::{LowerTransport, RtspServerConfig, UdpSettings};
use tokio::io::AsyncWriteExt;
use tokio::net::UdpSocket;

const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;

const SDP: &str = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=test\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
m=audio 0 RTP/AVP 8\r\na=rtpmap:8 PCMA/8000\r\na=control:streamid=0\r\n";

fn udp_config(transports: Vec<LowerTransport>) -> RtspServerConfig {
    RtspServerConfig { transports, udp: Some(UdpSettings::new(SocketAddr::from((LOCAL, 0)))), ..config() }
}

fn clip_server_hub() -> Arc<oxrtc_core::Hub> {
    let factory = Arc::new(Factory::default());
    factory.clip("cam", Clip::synthetic());
    let hub = hub(factory);
    hub.upsert("cam", &["clip:cam"]).unwrap();
    hub
}

/// Describes `cam` on a new connection and returns the base to set up on.
async fn describe(server: &Running) -> (Client, String) {
    let mut client = Client::connect(server.addr).await;
    let d = client.request("DESCRIBE", &server.url("cam"), &[], "").await.unwrap();
    assert_eq!(d.status, 200, "{d:?}");
    let base = d.header("Content-Base").unwrap();
    (client, base)
}

/// A port no socket holds now, to name in a `client_port` pair.
async fn some_port() -> u16 {
    let socket = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    socket.local_addr().unwrap().port().min(65_000)
}

async fn setup(client: &mut Client, base: &str, transport: &str) -> u16 {
    let header = format!("Transport: {transport}");
    client.request("SETUP", &format!("{base}trackID=0"), &[header.as_str()], "").await.unwrap().status
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_whose_udp_setup_was_refused_plays_over_tcp() {
    let server = start(clip_server_hub(), udp_config(vec![LowerTransport::Tcp, LowerTransport::Udp])).await;
    let port = some_port().await;
    let udp = format!("RTP/AVP;unicast;client_port={port}-{}", port + 1);
    let (mut first, base) = describe(&server).await;
    assert_eq!(setup(&mut first, &base, &udp).await, 200);
    // The second asks for the same ports, is refused, and turns to TCP on
    // the same connection.
    let (mut second, base) = describe(&server).await;
    assert_eq!(setup(&mut second, &base, &udp).await, 400);
    assert_eq!(setup(&mut second, &base, "RTP/AVP/TCP;unicast;interleaved=0-1").await, 200);
    let p = second.request("PLAY", &base, &[], "").await.unwrap();
    assert_eq!(p.status, 200, "{p:?}");
    let got = tokio::time::timeout(Duration::from_secs(5), second.interleaved()).await;
    assert!(matches!(got, Ok(Some(_))), "no media came on the TCP connection: {got:?}");
}

/// A server with one hand-off stream per name, each with a sink to publish into.
struct Publishable {
    server: Running,
    sinks: Vec<ProducerSink>,
    hub: Arc<oxrtc_core::Hub>,
    subs: Vec<oxrtc_core::Subscription>,
}

async fn publishable(names: &[&str], config: RtspServerConfig) -> Publishable {
    let factory = Arc::new(Factory::default());
    let mut receivers: Vec<_> =
        names.iter().map(|name| factory.handoff(name, vec![(MediaKind::Audio, Codec::Pcma)])).collect();
    let hub = hub(factory);
    let streams: Vec<_> =
        names.iter().map(|name| hub.upsert(name, &[format!("handoff:{name}").as_str()]).unwrap()).collect();
    let server = start(hub.clone(), config).await;
    let mut subs = Vec::new();
    let mut sinks = Vec::new();
    for (stream, receiver) in streams.iter().zip(&mut receivers) {
        subs.push(stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap());
        sinks.push(tokio::time::timeout(Duration::from_secs(5), receiver.recv()).await.unwrap().unwrap());
    }
    Publishable { server, sinks, hub, subs }
}

/// A connection that announced on `url`.
async fn announce(server: &Running, url: &str) -> Client {
    let mut client = Client::connect(server.addr).await;
    let a = client.request("ANNOUNCE", url, &["Content-Type: application/sdp"], SDP).await.unwrap();
    assert_eq!(a.status, 200, "{a:?}");
    client
}

async fn record_setup(client: &mut Client, url: &str, transport: &str) -> (u16, String) {
    let header = format!("Transport: {transport};mode=record");
    let s = client.request("SETUP", &format!("{url}/streamid=0"), &[header.as_str()], "").await.unwrap();
    let session = s.header("Session").unwrap_or_default();
    (s.status, format!("Session: {}", session.split(';').next().unwrap_or_default()))
}

/// Writes one PCMA packet of 160 samples on interleaved channel 0.
async fn send_interleaved(client: &mut Client, seq: u16) {
    let mut frame = vec![b'$', 0, 0, 172, 0x80, 8];
    frame.extend_from_slice(&seq.to_be_bytes());
    frame.extend_from_slice(&(u32::from(seq) * 160).to_be_bytes());
    frame.extend_from_slice(&0x1234_5678u32.to_be_bytes());
    frame.extend_from_slice(&[0xd5; 160]);
    client.stream.write_all(&frame).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_publisher_whose_udp_setup_was_refused_goes_on_over_tcp_past_the_udp_silence_time() {
    let mut p = publishable(&["one", "two"], udp_config(vec![LowerTransport::Tcp, LowerTransport::Udp])).await;
    let two = p.server.publishers.register(p.sinks.pop().unwrap());
    let one = p.server.publishers.register(p.sinks.pop().unwrap());
    let port = some_port().await;
    let udp = format!("RTP/AVP;unicast;client_port={port}-{}", port + 1);
    let mut first = announce(&p.server, &one.url()).await;
    assert_eq!(record_setup(&mut first, &one.url(), &udp).await.0, 200);
    let mut second = announce(&p.server, &two.url()).await;
    assert_eq!(record_setup(&mut second, &two.url(), &udp).await.0, 400);
    let (status, session) = record_setup(&mut second, &two.url(), "RTP/AVP/TCP;unicast;interleaved=0-1").await;
    assert_eq!(status, 200);
    let r = second.request("RECORD", &two.url(), &[session.as_str()], "").await.unwrap();
    assert_eq!(r.status, 200, "{r:?}");
    let mut sub = p.subs.pop().unwrap();
    // Read as they come: a live subscription keeps only the newest.
    let counted = tokio::spawn(async move {
        let mut frames = 0;
        while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_secs(2), sub.recv()).await {
            frames += usize::from(matches!(event, Event::Frame { .. }));
        }
        frames
    });
    // Longer than the ten seconds a UDP publisher may stay silent.
    for seq in 0..24u16 {
        send_interleaved(&mut second, seq).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    send_interleaved(&mut second, 24).await;
    assert_eq!(counted.await.unwrap(), 25, "the TCP publication was ended or lost frames");
    drop(p.hub);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_servers_own_programs_use_tcp_when_the_transports_list_only_udp() {
    // FFmpeg publishes its transcodes, and reads its inputs, over TCP on
    // loopback: a list without `tcp` is about the network, not about them.
    let mut p = publishable(&["one"], udp_config(vec![LowerTransport::Udp])).await;
    let one = p.server.publishers.register(p.sinks.pop().unwrap());
    let mut publisher = announce(&p.server, &one.url()).await;
    let (status, _) = record_setup(&mut publisher, &one.url(), "RTP/AVP/TCP;unicast;interleaved=0-1").await;
    assert_eq!(status, 200, "the transcoder's publication was refused");
    let server = start(clip_server_hub(), udp_config(vec![LowerTransport::Udp])).await;
    let (mut reader, base) = describe(&server).await;
    assert_eq!(setup(&mut reader, &base, "RTP/AVP/TCP;unicast;interleaved=0-1").await, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_udp_setup_after_play_is_455_and_not_a_track_that_is_never_sent() {
    let server = start(clip_server_hub(), udp_config(vec![LowerTransport::Tcp, LowerTransport::Udp])).await;
    let port = some_port().await;
    let (mut reader, base) = describe(&server).await;
    let udp = format!("RTP/AVP;unicast;client_port={port}-{}", port + 1);
    assert_eq!(setup(&mut reader, &base, &udp).await, 200);
    let p = reader.request("PLAY", &base, &[], "").await.unwrap();
    assert_eq!(p.status, 200, "{p:?}");
    assert_eq!(setup(&mut reader, &base, &udp).await, 455);
}
