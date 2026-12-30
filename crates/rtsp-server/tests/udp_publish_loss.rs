//! A UDP publication that loses datagrams (F13S3, D240), with FFmpeg 8.0.1:
//! one RTP datagram in a hundred is dropped on the way, by a relay that takes
//! the publisher's RTSP connection and puts its own ports in each `Transport`
//! line. The publication keeps playing and the reports it is sent count the loss.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use common::tools::{ffmpeg, run};
use common::{Factory, Running, config, hub, start};
use oxrtc_core::{ConsumerTag, Event, Hub, Ingest, IngestConfig, PublishPolicy, StaticAuthorizer, Subscription, Want};
use oxrtc_rtsp_server::{LowerTransport, RtspServerConfig, UdpSettings};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

/// The relay's address and what it saw.
struct Relay {
    addr: SocketAddr,
    dropped: Arc<AtomicU32>,
    /// The cumulative loss of the last receiver report that had a block.
    reported_lost: Arc<AtomicU32>,
}

async fn socket() -> Arc<UdpSocket> {
    Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap())
}

/// Two sockets, the lower port first: a `Transport` range runs upwards, and
/// Linux hands ports out in no order.
async fn pair() -> (Arc<UdpSocket>, Arc<UdpSocket>) {
    let (a, b) = (socket().await, socket().await);
    if port(&a) < port(&b) { (a, b) } else { (b, a) }
}

fn port(socket: &UdpSocket) -> u16 {
    socket.local_addr().unwrap().port()
}

/// The two ports of `name=a-b` in a `Transport` line.
fn ports(line: &str, name: &str) -> (u16, u16) {
    let value = line.split(';').find_map(|p| p.trim().strip_prefix(name)?.strip_prefix('=')).unwrap();
    let (a, b) = value.split_once('-').unwrap();
    (a.trim().parse().unwrap(), b.trim().parse().unwrap())
}

fn with_ports(line: &str, name: &str, (a, b): (u16, u16)) -> String {
    let (old_a, old_b) = ports(line, name);
    line.replace(&format!("{name}={old_a}-{old_b}"), &format!("{name}={a}-{b}"))
}

/// Datagrams of `from` sent out of `out` to `to`; every `every`th is dropped
/// when `dropped` counts them.
fn forward(
    from: Arc<UdpSocket>,
    out: Arc<UdpSocket>,
    to: u16,
    loss: Option<(u32, Arc<AtomicU32>)>,
    seen_loss: Option<Arc<AtomicU32>>,
) {
    tokio::spawn(async move {
        let mut buffer = vec![0u8; 65536];
        let mut count = 0u32;
        while let Ok((n, _)) = from.recv_from(&mut buffer).await {
            count += 1;
            if let Some((every, dropped)) = &loss
                && count % every == every / 2
            {
                dropped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            // A receiver report with one block: its cumulative loss.
            if let Some(seen) = &seen_loss
                && n >= 32
                && buffer[0] & 0x1f == 1
                && buffer[1] == 201
            {
                let word = u32::from_be_bytes(buffer[12..16].try_into().unwrap());
                seen.store(word & 0x00ff_ffff, Ordering::Relaxed);
            }
            let _ = out.send_to(&buffer[..n], (Ipv4Addr::LOCALHOST, to)).await;
        }
    });
}

/// Relays one connection to `server`, dropping one RTP datagram in `every`.
async fn relay(server: SocketAddr, every: u32) -> Relay {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let relay = Relay {
        addr: listener.local_addr().unwrap(),
        dropped: Arc::new(AtomicU32::new(0)),
        reported_lost: Arc::new(AtomicU32::new(0)),
    };
    let (dropped, lost) = (relay.dropped.clone(), relay.reported_lost.clone());
    tokio::spawn(async move {
        let (client, _) = listener.accept().await.unwrap();
        let (client_read, mut client_write) = client.into_split();
        let (server_read, mut server_write) = TcpStream::connect(server).await.unwrap().into_split();
        let (mut client_read, mut server_read) = (BufReader::new(client_read), BufReader::new(server_read));
        let (mut request, mut answer) = (String::new(), String::new());
        // The publisher's ports and the sockets of the track being set up.
        let mut asked = None;
        loop {
            tokio::select! {
                read = client_read.read_line(&mut request) => {
                    if !matches!(read, Ok(n) if n > 0) { return }
                    if !request.ends_with('\n') { continue }
                    if request.starts_with("Transport:") {
                        // Towards the server: RTP and RTCP; towards the publisher: the same.
                        let up = pair().await;
                        let down = pair().await;
                        asked = Some((ports(&request, "client_port"), up.clone(), down));
                        request = with_ports(&request, "client_port", (port(&up.0), port(&up.1)));
                    }
                    if server_write.write_all(request.as_bytes()).await.is_err() { return }
                    request.clear();
                }
                read = server_read.read_line(&mut answer) => {
                    if !matches!(read, Ok(n) if n > 0) { return }
                    if !answer.ends_with('\n') { continue }
                    if answer.starts_with("Transport:") {
                        let (publisher, up, down) = asked.take().unwrap();
                        let served = ports(&answer, "server_port");
                        forward(down.0.clone(), up.0.clone(), served.0, Some((every, dropped.clone())), None);
                        forward(down.1.clone(), up.1.clone(), served.1, None, None);
                        forward(up.1.clone(), down.1.clone(), publisher.1, None, Some(lost.clone()));
                        forward(up.0.clone(), down.0.clone(), publisher.0, None, None);
                        answer = with_ports(&answer, "client_port", publisher);
                        answer = with_ports(&answer, "server_port", (port(&down.0), port(&down.1)));
                    }
                    if client_write.write_all(answer.as_bytes()).await.is_err() { return }
                    answer.clear();
                }
            }
        }
    });
    relay
}

async fn serving(hub: &Arc<Hub>) -> Running {
    hub.upsert("cam", &["publisher:"]).unwrap();
    let ingest = Ingest::builder(hub.clone())
        .config(IngestConfig::default().with_policy("rtsp", PublishPolicy::Streams))
        .authorizer(Arc::new(StaticAuthorizer::new().loopback_free(true)))
        .build();
    let udp = UdpSettings::new(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
    let settings = RtspServerConfig {
        ingest: Some(ingest),
        udp: Some(udp),
        transports: vec![LowerTransport::Tcp, LowerTransport::Udp],
        ..config()
    };
    start(hub.clone(), settings).await
}

/// A reader of `cam`, once its publisher has published.
async fn reader(hub: &Hub) -> Subscription {
    // FFmpeg's start and its encoder's, on a machine that runs other tests.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(stream) = hub.get("cam")
            && let Ok(sub) = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await
        {
            return sub;
        }
        assert!(tokio::time::Instant::now() < deadline, "no publisher");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The pictures and keyframes read until there are `enough` or `limit` passes.
async fn count(sub: &mut Subscription, limit: Duration, enough: u32) -> (u32, u32) {
    let (mut frames, mut keyframes) = (0u32, 0u32);
    let deadline = tokio::time::Instant::now() + limit;
    while frames < enough {
        let Ok(Ok(event)) = tokio::time::timeout_at(deadline, sub.recv()).await else { break };
        if let Event::Frame { frame, .. } = event {
            frames += 1;
            keyframes += u32::from(frame.keyframe);
        }
    }
    (frames, keyframes)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_publication_that_loses_one_datagram_in_a_hundred_keeps_playing_and_the_loss_is_counted() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let hub = hub(Arc::new(Factory::default()));
    let server = serving(&hub).await;
    let relay = relay(server.addr, 100).await;
    let publish_url = format!("rtsp://{}/cam", relay.addr);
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
            "12",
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
            &publish_url,
        ];
        run(&ffmpeg, &args, Duration::from_secs(60)).await
    });
    let mut sub = reader(&hub).await;
    let (frames, keyframes) = count(&mut sub, Duration::from_secs(25), 270).await;
    let (ok, _, err) = publisher.await.unwrap();
    let dropped = relay.dropped.load(Ordering::Relaxed);
    let lost = relay.reported_lost.load(Ordering::Relaxed);
    println!("LOSS: {dropped} datagrams dropped, {lost} reported lost, {frames} pictures when the reader stopped");
    assert!(ok, "publisher failed: {err}");
    // A lost datagram costs its picture at most, never the publication.
    assert!(frames >= 270 - dropped, "{frames} frames after {dropped} drops, {err}");
    assert!(keyframes >= 6, "{keyframes} keyframes");
    assert!(dropped >= 3, "{dropped} dropped: the relay saw too little");
    // The last report precedes the last drops by at most one interval.
    assert!(lost >= 1 && lost <= dropped, "{lost} reported lost, {dropped} dropped");
}
