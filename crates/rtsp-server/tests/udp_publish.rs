//! Publishers over UDP (F13S3): `RECORD` with `client_port=` on real sockets,
//! a raw client first (what is believed, what is dropped, what is sent back),
//! then FFmpeg 8.0.1 publishing H.264 over UDP and being read back.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use common::tools::{copied_frames, ffmpeg, run};
use common::{Client, Factory, Running, config, hub, start};
use oxrtc_core::{Codec, ConsumerTag, Event, Hub, MediaKind, ProducerSink, Subscription, Want};
use oxrtc_rtsp_server::{LowerTransport, RtspServerConfig, UdpSettings};
use tokio::net::UdpSocket;

const LOCAL: std::net::Ipv4Addr = std::net::Ipv4Addr::LOCALHOST;
const SSRC: u32 = 0x0BAD_CAFE;

const SDP: &str = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=test\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
m=audio 0 RTP/AVP 8\r\na=rtpmap:8 PCMA/8000\r\na=control:streamid=0\r\n";

fn udp_config() -> RtspServerConfig {
    RtspServerConfig {
        transports: vec![LowerTransport::Tcp, LowerTransport::Udp],
        udp: Some(UdpSettings::new(SocketAddr::from((LOCAL, 0)))),
        ..config()
    }
}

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

fn param(transport: &str, name: &str) -> String {
    transport.split(';').find_map(|p| p.trim().strip_prefix(&format!("{name}=")).map(str::to_owned)).unwrap()
}

fn pair(text: &str) -> (u16, u16) {
    let (a, b) = text.split_once('-').unwrap();
    (a.parse().unwrap(), b.parse().unwrap())
}

/// A PCMA packet of 160 samples.
fn packet(seq: u16, ts: u32, ssrc: u32) -> Vec<u8> {
    let mut p = vec![0x80, 8];
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ts.to_be_bytes());
    p.extend_from_slice(&ssrc.to_be_bytes());
    p.extend_from_slice(&[0xd5; 160]);
    p
}

struct Publishing {
    server: Running,
    client: Client,
    sub: Subscription,
    _handle: oxrtc_rtsp_server::PublishHandle,
    rtp: UdpSocket,
    rtcp: UdpSocket,
    to_rtp: SocketAddr,
    to_rtcp: SocketAddr,
    url: String,
    session: String,
    _hub: Arc<Hub>,
    _sink: Option<ProducerSink>,
}

async fn set_up(config: RtspServerConfig, transport_extra: &str) -> (Publishing, Result<(), u16>) {
    let factory = Arc::new(Factory::default());
    let mut sinks = factory.handoff("pub", vec![(MediaKind::Audio, Codec::Pcma)]);
    let hub = hub(factory);
    let stream = hub.upsert("pub", &["handoff:pub"]).unwrap();
    let server = start(hub.clone(), config).await;
    let sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    let sink = tokio::time::timeout(Duration::from_secs(5), sinks.recv()).await.unwrap().unwrap();
    let handle = server.publishers.register(sink);
    let url = handle.url();
    let (rtp, rtcp) = client_pair().await;
    let ports = (rtp.local_addr().unwrap().port(), rtcp.local_addr().unwrap().port());
    let mut client = Client::connect(server.addr).await;
    let a = client.request("ANNOUNCE", &url, &["Content-Type: application/sdp"], SDP).await.unwrap();
    assert_eq!(a.status, 200, "{a:?}");
    let header = format!("Transport: RTP/AVP;unicast;client_port={}-{};mode=record{transport_extra}", ports.0, ports.1);
    let s = client.request("SETUP", &format!("{url}/streamid=0"), &[header.as_str()], "").await.unwrap();
    let mut publishing = Publishing {
        to_rtp: SocketAddr::from((LOCAL, 0)),
        to_rtcp: SocketAddr::from((LOCAL, 0)),
        session: String::new(),
        server,
        client,
        sub,
        _handle: handle,
        rtp,
        rtcp,
        url,
        _hub: hub,
        _sink: None,
    };
    if s.status != 200 {
        return (publishing, Err(s.status));
    }
    let answer = s.header("Transport").unwrap();
    assert!(answer.starts_with("RTP/AVP;unicast;client_port="), "{answer}");
    assert!(answer.ends_with("mode=record"), "{answer}");
    assert_eq!(pair(&param(&answer, "client_port")), ports, "{answer}");
    let server_ports = pair(&param(&answer, "server_port"));
    publishing.to_rtp = SocketAddr::from((LOCAL, server_ports.0));
    publishing.to_rtcp = SocketAddr::from((LOCAL, server_ports.1));
    publishing.session = format!("Session: {}", s.header("Session").unwrap().split(';').next().unwrap());
    (publishing, Ok(()))
}

impl Publishing {
    async fn record(&mut self) {
        let r = self.client.request("RECORD", &self.url, &[self.session.as_str()], "").await.unwrap();
        assert_eq!(r.status, 200, "{r:?}");
    }

    /// The `n` next frames' timestamps, as the hub dates them.
    async fn frames(&mut self, n: usize) -> Vec<i64> {
        let mut got = Vec::new();
        while got.len() < n {
            match tokio::time::timeout(Duration::from_secs(5), self.sub.recv()).await.unwrap().unwrap() {
                Event::Frame { frame, .. } => {
                    assert_eq!(frame.data.len(), 160);
                    got.push(frame.pts);
                }
                Event::Tracks(_) | Event::Discontinuity => {}
            }
        }
        got
    }
}

fn goodbye(source: u32) -> Vec<u8> {
    // A sender report with nothing to say, then the goodbye.
    let mut p = vec![0x80, 200, 0, 6];
    for word in [source, 0, 0, 0, 0, 0] {
        p.extend_from_slice(&word.to_be_bytes());
    }
    p.extend_from_slice(&[0x81, 203, 0, 1]);
    p.extend_from_slice(&source.to_be_bytes());
    p
}

#[tokio::test(flavor = "multi_thread")]
async fn datagrams_from_the_announced_port_become_frames_in_order() {
    let (mut p, set) = set_up(udp_config(), "").await;
    set.unwrap();
    p.record().await;
    for i in 0..10u16 {
        p.rtp.send_to(&packet(i, u32::from(i) * 160, SSRC), p.to_rtp).await.unwrap();
    }
    let pts = p.frames(10).await;
    for (i, at) in pts.iter().enumerate() {
        assert_eq!(*at - pts[0], i as i64 * 160);
    }
    let stats = p.server.udp.as_ref().unwrap().stats();
    assert_eq!(stats.published, 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn packets_that_udp_swapped_come_out_in_sequence() {
    let (mut p, set) = set_up(udp_config(), "").await;
    set.unwrap();
    p.record().await;
    for i in [0u16, 2, 1, 3, 5, 4, 6, 7] {
        p.rtp.send_to(&packet(i, u32::from(i) * 160, SSRC), p.to_rtp).await.unwrap();
    }
    let pts = p.frames(8).await;
    for (i, at) in pts.iter().enumerate() {
        assert_eq!(*at - pts[0], i as i64 * 160, "frame {i} is out of place");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_and_another_ssrc_add_nothing_to_the_publication() {
    let (mut p, set) = set_up(udp_config(), "").await;
    set.unwrap();
    p.record().await;
    p.rtp.send_to(&packet(0, 0, SSRC), p.to_rtp).await.unwrap();
    // From another port of the same machine: not the publisher's announced one.
    let stranger = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    for i in 1..6u16 {
        stranger.send_to(&packet(i, u32::from(i) * 160, SSRC), p.to_rtp).await.unwrap();
    }
    // From the right port with another SSRC.
    for i in 1..6u16 {
        p.rtp.send_to(&packet(i, u32::from(i) * 160, SSRC ^ 0xff), p.to_rtp).await.unwrap();
    }
    p.rtp.send_to(&packet(1, 160, SSRC), p.to_rtp).await.unwrap();
    let pts = p.frames(2).await;
    assert_eq!(pts[1] - pts[0], 160);
    let stats = p.server.udp.as_ref().unwrap().stats();
    assert_eq!(stats.published, 2);
    assert_eq!(stats.published_foreign, 5);
    assert!(stats.strangers >= 5, "{stats:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_goodbye_over_rtcp_ends_the_publication_and_a_stranger_cannot() {
    let (mut p, set) = set_up(udp_config(), "").await;
    set.unwrap();
    p.record().await;
    p.rtp.send_to(&packet(0, 0, SSRC), p.to_rtp).await.unwrap();
    p.frames(1).await;
    let stranger = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    stranger.send_to(&goodbye(SSRC), p.to_rtcp).await.unwrap();
    assert!(!p.client.closed_within(Duration::from_millis(500)).await, "a stranger ended it");
    // Another SSRC's goodbye from the right port is not the stream's.
    p.rtcp.send_to(&goodbye(SSRC ^ 1), p.to_rtcp).await.unwrap();
    assert!(!p.client.closed_within(Duration::from_millis(500)).await);
    p.rtcp.send_to(&goodbye(SSRC), p.to_rtcp).await.unwrap();
    assert!(p.client.closed_within(Duration::from_secs(3)).await, "the goodbye did not end it");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_sends_a_receiver_report_with_the_loss_it_measured() {
    let (mut p, set) = set_up(udp_config(), "").await;
    set.unwrap();
    p.record().await;
    // At RECORD, before anything was sent: a report on nothing.
    let mut buffer = vec![0u8; 512];
    let (n, from) = tokio::time::timeout(Duration::from_secs(2), p.rtcp.recv_from(&mut buffer)).await.unwrap().unwrap();
    assert_eq!(from, p.to_rtcp);
    assert_eq!((buffer[0], buffer[1]), (0x80, 201), "an empty receiver report: {:?}", &buffer[..n]);
    // 20 packets sent, 4 never arrive.
    for i in (0..20u16).filter(|i| i % 5 != 2) {
        p.rtp.send_to(&packet(i, u32::from(i) * 160, SSRC), p.to_rtp).await.unwrap();
    }
    let (n, from) = tokio::time::timeout(Duration::from_secs(8), p.rtcp.recv_from(&mut buffer)).await.unwrap().unwrap();
    assert_eq!(from, p.to_rtcp, "the report comes from the RTCP socket the SETUP named");
    let report = &buffer[..n];
    assert_eq!(report[1], 201, "a receiver report");
    assert_eq!(u32::from_be_bytes(report[8..12].try_into().unwrap()), SSRC, "about the publisher's stream");
    let word = u32::from_be_bytes(report[12..16].try_into().unwrap());
    // 4 of the 20 expected: 51/256 of this interval, 4 in all.
    assert_eq!(word >> 24, 51, "fraction lost");
    assert_eq!(word & 0x00ff_ffff, 4, "cumulative lost");
    assert_eq!(u32::from_be_bytes(report[16..20].try_into().unwrap()), 19, "highest sequence number");
    assert_eq!(p.server.udp.as_ref().unwrap().stats().reports_sent, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_publisher_that_goes_silent_over_udp_ends_after_ten_seconds() {
    let (mut p, set) = set_up(udp_config(), "").await;
    set.unwrap();
    p.record().await;
    p.rtp.send_to(&packet(0, 0, SSRC), p.to_rtp).await.unwrap();
    p.frames(1).await;
    // Its control connection stays quiet too; the timeout of the session is
    // sixty seconds, so it is the silence that ends it.
    assert!(!p.client.closed_within(Duration::from_secs(8)).await);
    assert!(p.client.closed_within(Duration::from_secs(5)).await, "a silent UDP publisher was kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn udp_is_refused_when_it_is_not_offered_and_without_ports() {
    // Not in the transports: 461.
    let (_p, set) = set_up(config(), "").await;
    assert_eq!(set, Err(461));
    let (p, set) = set_up(udp_config(), "").await;
    set.unwrap();
    // UDP with no ports to send from is no offer.
    let mut bare = Client::connect(p.server.addr).await;
    let a = bare.request("ANNOUNCE", &p.url, &["Content-Type: application/sdp"], SDP).await.unwrap();
    assert_eq!(a.status, 200);
    let s = bare
        .request("SETUP", &format!("{}/streamid=0", p.url), &["Transport: RTP/AVP;unicast;mode=record"], "")
        .await
        .unwrap();
    assert!(matches!(s.status, 400 | 461), "{s:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_publishes_h264_over_udp_and_is_read_back_over_tcp_and_udp() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let factory = Arc::new(Factory::default());
    let mut sinks = factory.handoff("pub", vec![(MediaKind::Video, Codec::H264)]);
    let hub = hub(factory);
    let stream = hub.upsert("pub", &["handoff:pub"]).unwrap();
    let server = start(hub.clone(), udp_config()).await;
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    let sink = tokio::time::timeout(Duration::from_secs(5), sinks.recv()).await.unwrap().unwrap();
    let handle = server.publishers.register(sink);
    let url = handle.url();
    let publisher = tokio::spawn(async move {
        let args = [
            "-hide_banner",
            "-loglevel",
            "error",
            "-re",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=25",
            "-t",
            "8",
            "-c:v",
            "libx264",
            "-g",
            "25",
            "-bf",
            "0",
            "-f",
            "rtsp",
            "-rtsp_transport",
            "udp",
            &url,
        ];
        run(&ffmpeg, &args, Duration::from_secs(40)).await
    });
    let read_url = server.url("pub");
    let tcp_reader = {
        let url = read_url.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            copied_frames(&url, Some("tcp"), 3).await
        })
    };
    let udp_reader = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        copied_frames(&read_url, Some("udp"), 3).await
    });
    let (mut frames, mut keyframes) = (0u32, 0u32);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while frames < 150 {
        let Ok(event) = tokio::time::timeout_at(deadline, sub.recv()).await else { break };
        if let Event::Frame { frame, .. } = event.unwrap() {
            frames += 1;
            keyframes += u32::from(frame.keyframe);
        }
    }
    let (ok, _, err) = publisher.await.unwrap();
    assert!(frames >= 150, "{frames} frames; publisher ok={ok}, stderr: {err}");
    assert!(keyframes >= 4, "{keyframes} keyframes");
    assert!(ok, "publisher failed: {err}");
    let (tcp_frames, tcp_err) = tcp_reader.await.unwrap();
    let (udp_frames, udp_err) = udp_reader.await.unwrap();
    assert!(tcp_frames >= 50, "{tcp_frames} frames over TCP, {tcp_err}");
    assert!(udp_frames >= 50, "{udp_frames} frames over UDP, {udp_err}");
    let stats = server.udp.as_ref().unwrap().stats();
    assert!(stats.published > 150, "{stats:?}");
    assert_eq!(stats.published_foreign + stats.published_malformed + stats.published_full, 0, "{stats:?}");
    // Eight seconds of media: FFmpeg heard at least one report.
    assert!(stats.reports_sent >= 1, "{stats:?}");
    drop(handle);
}

/// The first frame of each track is the anchor of its timeline (D12). Dated
/// by arrival, FFmpeg's picture came 35 to 114 ms before its sound on this
/// machine (TCP and UDP alike, whatever the load put between them); dated by
/// its sender reports it is where FFmpeg put it, 21 ms after the first sound
/// frame (the AAC encoder's priming of 1024 samples is the sound's start).
#[tokio::test(flavor = "multi_thread")]
async fn the_first_picture_and_sound_are_placed_where_the_publishers_reports_put_them() {
    let Some(ffmpeg) = ffmpeg() else { return };
    for transport in ["udp", "tcp"] {
        let factory = Arc::new(Factory::default());
        let mut sinks = factory.handoff("pub", vec![(MediaKind::Video, Codec::H264), (MediaKind::Audio, Codec::Aac)]);
        let hub = hub(factory);
        let stream = hub.upsert("pub", &["handoff:pub"]).unwrap();
        let server = start(hub.clone(), udp_config()).await;
        let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
        let sink = tokio::time::timeout(Duration::from_secs(5), sinks.recv()).await.unwrap().unwrap();
        let handle = server.publishers.register(sink);
        let url = handle.url();
        let transport_owned = transport.to_owned();
        let ffmpeg = ffmpeg.clone();
        let publisher = tokio::spawn(async move {
            let args = [
                "-hide_banner",
                "-loglevel",
                "error",
                "-re",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=25",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "6",
                "-c:v",
                "libx264",
                "-g",
                "25",
                "-bf",
                "0",
                "-c:a",
                "aac",
                "-f",
                "rtsp",
                "-rtsp_transport",
                &transport_owned,
                &url,
            ];
            run(&ffmpeg, &args, Duration::from_secs(40)).await
        });
        let mut first: [Option<(i64, tokio::time::Instant)>; 2] = [None, None];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while first.iter().any(Option::is_none) {
            let Ok(event) = tokio::time::timeout_at(deadline, sub.recv()).await else { break };
            if let Event::Frame { frame, .. } = event.unwrap() {
                let slot = &mut first[usize::from(frame.track)];
                if slot.is_none() {
                    *slot = Some((frame.pts, frame.received));
                }
            }
        }
        let _ = publisher.await;
        if let [Some((_, video)), Some((_, audio))] = first {
            let skew = video
                .checked_duration_since(audio)
                .map(|d| d.as_millis() as i128)
                .unwrap_or_else(|| -(audio.duration_since(video).as_millis() as i128));
            println!("SKEW {transport}: the first picture is {skew} ms after the first sound frame");
            assert!((0..=45).contains(&skew), "{transport}: the picture is {skew} ms from the sound's start, not 21");
        } else {
            panic!("{transport}: a track gave no frame: {first:?}");
        }
        drop(handle);
    }
}
