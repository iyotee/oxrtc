//! RTP over UDP to the readers of the RTSP server (F13S2, D-number in
//! docs/DECISIONS.md): a raw client on real sockets, then FFmpeg 8.0.1,
//! MediaMTX 1.21.3 and go2rtc 1.9.15 reading a stream of this server over UDP.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use common::reference::{DEFAULT_GO2RTC, DEFAULT_MEDIAMTX, Reference, binary, free_port};
use common::tools::{copied_frames, encode, ffmpeg, try_copied_frames};
use common::{Client, Clip, Factory, Running, config, hub, start};
use oxrtc_core::{Codec, Hub};
use oxrtc_rtsp_server::{LowerTransport, RtspServerConfig, UdpSettings};
use tokio::net::UdpSocket;

const LOCAL: std::net::Ipv4Addr = std::net::Ipv4Addr::LOCALHOST;

fn udp_config() -> RtspServerConfig {
    RtspServerConfig {
        transports: vec![LowerTransport::Tcp, LowerTransport::Udp],
        udp: Some(UdpSettings::new(SocketAddr::from((LOCAL, 0)))),
        ..config()
    }
}

fn synthetic_hub() -> Arc<Hub> {
    let factory = Arc::new(Factory::default());
    factory.clip("cam", Clip::synthetic());
    let hub = hub(factory);
    hub.upsert("cam", &["clip:cam"]).unwrap();
    hub
}

struct Reader {
    server: Running,
    client: Client,
    rtp: UdpSocket,
    rtcp: UdpSocket,
    base: String,
    ssrc: u32,
    server_ports: (u16, u16),
}

fn param(transport: &str, name: &str) -> String {
    transport.split(';').find_map(|p| p.trim().strip_prefix(&format!("{name}=")).map(str::to_owned)).unwrap()
}

fn pair(text: &str) -> (u16, u16) {
    let (a, b) = text.split_once('-').unwrap();
    (a.parse().unwrap(), b.parse().unwrap())
}

/// Two sockets on consecutive ports, RTP then RTCP, as a client's
/// `client_port=a-b` names them (the system hands out ascending ports on
/// Windows and random ones on Linux, so a free neighbour is looked for).
async fn client_pair() -> (UdpSocket, UdpSocket) {
    for _ in 0..200 {
        let rtp = UdpSocket::bind((LOCAL, 0)).await.unwrap();
        let next = rtp.local_addr().unwrap().port().wrapping_add(1);
        if next > 1024
            && let Ok(rtcp) = UdpSocket::bind((LOCAL, next)).await
        {
            return (rtp, rtcp);
        }
    }
    panic!("no two consecutive free UDP ports");
}

/// A client that has described `cam` and set up its track over UDP, ports
/// of its own (not yet playing).
async fn set_up(config: RtspServerConfig, extra: &str) -> Reader {
    let server = start(synthetic_hub(), config).await;
    let (rtp, rtcp) = client_pair().await;
    let ports = (rtp.local_addr().unwrap().port(), rtcp.local_addr().unwrap().port());
    let mut client = Client::connect(server.addr).await;
    let d = client.request("DESCRIBE", &server.url("cam"), &["Accept: application/sdp"], "").await.unwrap();
    assert_eq!(d.status, 200, "{d:?}");
    let base = d.header("Content-Base").unwrap();
    let header = format!("Transport: RTP/AVP;unicast;client_port={}-{}{extra}", ports.0, ports.1);
    let a = client.request("SETUP", &format!("{base}trackID=0"), &[header.as_str()], "").await.unwrap();
    assert_eq!(a.status, 200, "{a:?}");
    let answer = a.header("Transport").unwrap();
    assert!(answer.starts_with("RTP/AVP;unicast;client_port="), "{answer}");
    assert_eq!(pair(&param(&answer, "client_port")), ports, "{answer}");
    let server_ports = pair(&param(&answer, "server_port"));
    let ssrc = u32::from_str_radix(&param(&answer, "ssrc"), 16).unwrap();
    Reader { server, client, rtp, rtcp, base, ssrc, server_ports }
}

impl Reader {
    async fn play(&mut self) {
        let p = self.client.request("PLAY", &self.base, &[], "").await.unwrap();
        assert_eq!(p.status, 200, "{p:?}");
    }

    async fn packet(socket: &UdpSocket) -> Vec<u8> {
        let mut buffer = vec![0u8; 2048];
        let (n, _) =
            tokio::time::timeout(Duration::from_secs(5), socket.recv_from(&mut buffer)).await.unwrap().unwrap();
        buffer.truncate(n);
        buffer
    }
}

/// An RTCP receiver report from `reporter` about `source`.
fn receiver_report(reporter: u32, source: u32) -> Vec<u8> {
    let mut packet = vec![0x81, 201, 0, 7];
    packet.extend_from_slice(&reporter.to_be_bytes());
    packet.extend_from_slice(&source.to_be_bytes());
    packet.extend_from_slice(&[0; 20]);
    packet
}

fn goodbye(source: u32) -> Vec<u8> {
    let mut packet = vec![0x81, 203, 0, 1];
    packet.extend_from_slice(&source.to_be_bytes());
    packet
}

#[tokio::test(flavor = "multi_thread")]
async fn the_media_arrives_on_the_clients_ports_from_the_servers_pair() {
    let mut r = set_up(udp_config(), "").await;
    let ports = r.server.udp.as_ref().unwrap().ports();
    assert_eq!(r.server_ports, ports);
    assert_eq!(ports.0 % 2, 0);
    assert_eq!(ports.1, ports.0 + 1);
    r.play().await;
    let rtp = Reader::packet(&r.rtp).await;
    assert_eq!(rtp[0] >> 6, 2, "RTP version");
    assert_eq!(u32::from_be_bytes(rtp[8..12].try_into().unwrap()), r.ssrc, "the SSRC the answer promised");
    // The first thing on the RTCP port is the track's sender report.
    let report = Reader::packet(&r.rtcp).await;
    assert_eq!(report[1], 200);
    assert_eq!(u32::from_be_bytes(report[4..8].try_into().unwrap()), r.ssrc);
    // No byte of the media went through the TCP connection.
    assert!(!r.client.closed_within(Duration::from_millis(300)).await);
    assert!(r.server.udp.as_ref().unwrap().stats().sent > 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_destination_in_the_offer_is_not_followed() {
    // The datagrams go where the connection comes from, whatever the offer
    // says: this one names an address that is not the client's.
    let mut r = set_up(udp_config(), ";destination=203.0.113.9").await;
    r.play().await;
    Reader::packet(&r.rtp).await;
    let udp = r.server.udp.clone().unwrap();
    assert!(udp.stats().sent > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_client_cannot_take_ports_that_are_in_use_and_can_once_they_are_free() {
    let server = start(synthetic_hub(), udp_config()).await;
    let socket = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let mut sessions = Vec::new();
    for round in 0..2 {
        let mut client = Client::connect(server.addr).await;
        let d = client.request("DESCRIBE", &server.url("cam"), &[], "").await.unwrap();
        let base = d.header("Content-Base").unwrap();
        let header = format!("Transport: RTP/AVP;unicast;client_port={}-{}", port, port + 1);
        let a = client.request("SETUP", &format!("{base}trackID=0"), &[header.as_str()], "").await.unwrap();
        assert_eq!(a.status, if round == 0 { 200 } else { 400 }, "{a:?}");
        sessions.push(client);
    }
    // The first leaves: its ports are free again.
    sessions.remove(0);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut client = Client::connect(server.addr).await;
    let d = client.request("DESCRIBE", &server.url("cam"), &[], "").await.unwrap();
    let base = d.header("Content-Base").unwrap();
    let header = format!("Transport: RTP/AVP;unicast;client_port={}-{}", port, port + 1);
    let a = client.request("SETUP", &format!("{base}trackID=0"), &[header.as_str()], "").await.unwrap();
    assert_eq!(a.status, 200, "{a:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn udp_without_ports_to_send_to_is_400() {
    let server = start(synthetic_hub(), udp_config()).await;
    let mut client = Client::connect(server.addr).await;
    let d = client.request("DESCRIBE", &server.url("cam"), &[], "").await.unwrap();
    let base = d.header("Content-Base").unwrap();
    let a = client.request("SETUP", &format!("{base}trackID=0"), &["Transport: RTP/AVP;unicast"], "").await.unwrap();
    assert_eq!(a.status, 400, "{a:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn udp_is_461_unless_the_transports_list_it_and_its_sockets_are_bound() {
    for config in [
        // Allowed, no sockets.
        RtspServerConfig { udp: None, ..udp_config() },
        // Sockets, not allowed.
        RtspServerConfig { transports: vec![LowerTransport::Tcp], ..udp_config() },
    ] {
        let server = start(synthetic_hub(), config).await;
        let mut client = Client::connect(server.addr).await;
        let d = client.request("DESCRIBE", &server.url("cam"), &[], "").await.unwrap();
        let base = d.header("Content-Base").unwrap();
        let a = client
            .request("SETUP", &format!("{base}trackID=0"), &["Transport: RTP/AVP;unicast;client_port=6000-6001"], "")
            .await
            .unwrap();
        assert_eq!(a.status, 461, "{a:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_over_udp_is_kept_by_the_clients_reports_and_ends_without_them() {
    let mut r = set_up(RtspServerConfig { session_timeout: Duration::from_secs(2), ..udp_config() }, "").await;
    r.play().await;
    let to = (LOCAL, r.server_ports.1);
    // Nothing on the RTSP connection for 4.5 s, twice the timeout: the
    // reports alone keep the session.
    for _ in 0..9 {
        r.rtcp.send_to(&receiver_report(0x1234, r.ssrc), to).await.unwrap();
        assert!(!r.client.closed_within(Duration::from_millis(500)).await, "closed while it reported");
    }
    // A report about another stream, from the right port, keeps nothing.
    for _ in 0..3 {
        r.rtcp.send_to(&receiver_report(0x1234, r.ssrc ^ 1), to).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(r.client.closed_within(Duration::from_secs(5)).await, "the silent session was not closed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_goodbye_from_the_client_closes_the_session() {
    let mut r = set_up(udp_config(), "").await;
    r.play().await;
    let to = (LOCAL, r.server_ports.1);
    // A goodbye from nobody the session knows does nothing.
    r.rtcp.send_to(&goodbye(0x1234), to).await.unwrap();
    assert!(!r.client.closed_within(Duration::from_millis(400)).await);
    // RFC 3550: a goodbye travels in a compound that opens with a report.
    let mut compound = receiver_report(0x1234, r.ssrc);
    compound.extend(goodbye(0x1234));
    r.rtcp.send_to(&compound, to).await.unwrap();
    assert!(r.client.closed_within(Duration::from_secs(3)).await, "the goodbye did not end the session");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_from_another_socket_is_nobodys() {
    let mut r = set_up(RtspServerConfig { session_timeout: Duration::from_secs(1), ..udp_config() }, "").await;
    r.play().await;
    let impostor = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    let to = (LOCAL, r.server_ports.1);
    for _ in 0..6 {
        impostor.send_to(&receiver_report(0x1234, r.ssrc), to).await.unwrap();
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(r.client.closed_within(Duration::from_secs(3)).await, "an impostor kept the session alive");
    assert!(r.server.udp.as_ref().unwrap().stats().strangers >= 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_reads_over_udp() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let clip = Clip::from_annex_b(Codec::H264, &encode(&ffmpeg, Codec::H264, 4).await);
    let factory = Arc::new(Factory::default());
    factory.clip("cam", clip);
    let hub = hub(factory);
    hub.upsert("cam", &["clip:cam"]).unwrap();
    let server = start(hub, udp_config()).await;
    let url = server.url("cam?video");
    let (over_udp, errors) = copied_frames(&url, Some("udp"), 3).await;
    assert!(over_udp >= 60, "only {over_udp} frames over UDP: {errors}");
    assert!(errors.trim().is_empty(), "ffmpeg reported: {errors}");
    let (over_tcp, _) = copied_frames(&url, Some("tcp"), 3).await;
    assert!(over_tcp >= 60, "only {over_tcp} frames over TCP");
    // The same pictures: a three-second copy of one clip, either way.
    assert!(over_udp.abs_diff(over_tcp) <= 3, "{over_udp} frames over UDP, {over_tcp} over TCP");
    let stats = server.udp.as_ref().unwrap().stats();
    assert!(stats.sent >= 60, "{stats:?}");
    assert!(stats.reports > 0, "FFmpeg sent no receiver report: {stats:?}");
    // FFmpeg's default order tries UDP first: it is served there now.
    let (frames, errors) = copied_frames(&url, None, 2).await;
    assert!(frames >= 40, "{frames} frames: {errors}");
    assert!(!errors.contains("461"), "{errors}");
}

/// What a three-second copy through a relay must hold (see
/// `transport_clients.rs`).
const RELAYED_FRAMES: u64 = 50;

async fn clip_hub() -> Option<Arc<Hub>> {
    let ffmpeg = ffmpeg()?;
    let clip = Clip::from_annex_b(Codec::H264, &encode(&ffmpeg, Codec::H264, 4).await);
    let factory = Arc::new(Factory::default());
    factory.clip("cam", clip);
    let hub = hub(factory);
    hub.upsert("cam", &["clip:cam"]).unwrap();
    Some(hub)
}

/// go2rtc 1.9.15 pulls the stream with `#transport=udp`: its pair of sockets
/// and the hole-punch datagrams it sends to the RTP port are read and let
/// go, and what it relays is the stream.
#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_pulls_over_udp() {
    let Some(go2rtc) = binary("OXRTC_GO2RTC", DEFAULT_GO2RTC) else { return };
    let Some(hub) = clip_hub().await else { return };
    let server = start(hub, udp_config()).await;
    let [api, rtsp, webrtc, srtp] = [(); 4].map(|()| free_port());
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\nsrtp:\n  listen: \"127.0.0.1:{srtp}\"\n\
         streams:\n  cam: \"{}#transport=udp#timeout=10\"\n",
        server.url("cam")
    );
    let go2rtc =
        Reference::start(&go2rtc, |c| vec!["-config".into(), c.display().to_string()], "go2rtc.yaml", &text, rtsp)
            .await;
    let (mut frames, mut errors) = (0, String::new());
    for _ in 0..5 {
        (frames, errors) =
            try_copied_frames(&go2rtc.url("cam"), Some("tcp"), 3).await.unwrap_or_else(|refused| (0, refused));
        if frames >= RELAYED_FRAMES {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(frames >= RELAYED_FRAMES, "only {frames} frames through go2rtc over UDP: {errors}");
    let stats = server.udp.as_ref().unwrap().stats();
    assert!(stats.sent >= 50, "go2rtc was not served over UDP: {stats:?}");
}

/// MediaMTX 1.21.3 with `rtspTransport: udp` as its source.
#[tokio::test(flavor = "multi_thread")]
async fn mediamtx_pulls_over_udp() {
    let Some(mediamtx) = binary("OXRTC_MEDIAMTX", DEFAULT_MEDIAMTX) else { return };
    let Some(hub) = clip_hub().await else { return };
    let server = start(hub, udp_config()).await;
    let rtsp = free_port();
    let text = format!(
        r#"{{"logLevel": "info", "api": false, "metrics": false, "pprof": false, "playback": false, "rtmp": false,
        "hls": false, "srt": false, "moq": false, "webrtc": false, "rtsp": true, "rtspTransports": ["tcp"],
        "rtspEncryption": "no", "rtspAddress": "127.0.0.1:{rtsp}", "authMethod": "internal",
        "authInternalUsers": [{{"user": "any", "pass": "", "ips": ["127.0.0.1/32"],
        "permissions": [{{"action": "publish"}}, {{"action": "read"}}]}}],
        "paths": {{"cam": {{"source": "{}", "sourceOnDemand": false, "rtspTransport": "udp"}}}}}}"#,
        server.url("cam")
    );
    let mediamtx = Reference::start(&mediamtx, |c| vec![c.display().to_string()], "mediamtx.yml", &text, rtsp).await;
    let (mut frames, mut errors) = (0, String::new());
    for _ in 0..5 {
        (frames, errors) =
            try_copied_frames(&mediamtx.url("cam"), Some("tcp"), 3).await.unwrap_or_else(|refused| (0, refused));
        if frames >= RELAYED_FRAMES {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(frames >= RELAYED_FRAMES, "only {frames} frames through MediaMTX over UDP: {errors}");
    let stats = server.udp.as_ref().unwrap().stats();
    assert!(stats.sent >= 50, "MediaMTX was not served over UDP: {stats:?}");
    // gortsplib punches the RTP port first, then reports every 10 s (its first
    // report, with no block to say what it received yet, is read and not
    // believed as a sign of life).
    assert!(stats.punches + stats.reports + stats.foreign > 0, "MediaMTX sent nothing back: {stats:?}");
}
