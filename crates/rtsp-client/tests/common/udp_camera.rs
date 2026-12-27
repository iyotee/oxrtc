//! A scripted RTSP camera that sends its video over UDP unicast on 127.0.0.1,
//! with the impairments of a bad network applied where it sends: packets
//! dropped, sent twice, or sent late. The camera knows exactly what it did,
//! so a test compares what the client counted with what was done to it.
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::task::JoinHandle;

/// What the camera's `server_port` says in its SETUP answer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Announce {
    /// The two ports it really sends from.
    Exact,
    /// Nothing.
    Omit,
    /// Two other ports than the ones it sends from.
    Wrong,
}

/// What happens to the packets of a run, by their index (0 is the first).
#[derive(Clone, Default)]
pub struct Impair {
    /// Never sent.
    pub drop: BTreeSet<usize>,
    /// Sent twice, one after the other.
    pub dup: BTreeSet<usize>,
    /// Sent after this many later packets.
    pub late: BTreeMap<usize, usize>,
}

/// What the camera was told and did.
#[derive(Default)]
pub struct Seen {
    /// The datagrams that reached its RTP port (the client's hole punch).
    pub rtp_in: Vec<Vec<u8>>,
    /// The datagrams that reached its RTCP port, receiver reports among them.
    pub rtcp_in: Vec<Vec<u8>>,
    /// The sequence numbers it was asked to drop, as sent.
    pub dropped: Vec<u16>,
    /// The packets it sent (not the dropped, a duplicate once more).
    pub sent: usize,
    /// The requests of the RTSP connection.
    pub requests: Vec<String>,
}

pub struct UdpCamera {
    pub port: u16,
    pub seen: Arc<Mutex<Seen>>,
    /// The camera's own RTP socket and where the client's RTP port is, once
    /// it played: for a test that sends the client what the camera never would.
    pub rtp_socket: Arc<UdpSocket>,
    pub client_rtp: Arc<Mutex<Option<SocketAddr>>>,
    done: Arc<AtomicBool>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for UdpCamera {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        for task in &self.tasks {
            task.abort();
        }
    }
}

const SDP: &str = "v=0\r\n\
o=- 0 0 IN IP4 127.0.0.1\r\n\
s=fake\r\n\
t=0 0\r\n\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n\
a=fmtp:96 packetization-mode=1\r\n\
a=control:trackID=1\r\n";

pub const SSRC: u32 = 0x00c0_ffee;
const SPS: &[u8] = &[
    0x67, 0x64, 0x00, 0x1e, 0xac, 0x2c, 0x6a, 0x82, 0xc0, 0xf6, 0x9b, 0x82, 0x80, 0x82, 0xa0, 0x00, 0x00, 0x03, 0x00,
    0x20, 0x00, 0x00, 0x03, 0x03, 0xd0, 0x80,
];
const PPS: &[u8] = &[0x68, 0xee, 0x31, 0xb2, 0x1b];

/// Two adjacent UDP sockets on 127.0.0.1, from a port nobody listens on.
pub async fn udp_pair() -> (UdpSocket, UdpSocket) {
    use std::hash::{BuildHasher, Hasher};
    for _ in 0..500 {
        let draw = std::collections::hash_map::RandomState::new().build_hasher().finish();
        let port = 22_000 + u16::try_from(draw % 2000).unwrap() * 2;
        let Ok(a) = UdpSocket::bind(("127.0.0.1", port)).await else { continue };
        let Ok(b) = UdpSocket::bind(("127.0.0.1", port + 1)).await else { continue };
        return (a, b);
    }
    panic!("no free UDP pair");
}

/// One RTP packet of the camera's video.
pub fn rtp_packet(seq: u16, timestamp: u32, marker: bool, nal: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80, if marker { 0x80 | 96 } else { 96 }];
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&timestamp.to_be_bytes());
    out.extend_from_slice(&SSRC.to_be_bytes());
    out.extend_from_slice(nal);
    out
}

/// The packets of `frames` access units: a keyframe (SPS, PPS, IDR) every ten
/// frames and a P slice, which says its own index, between. Each is
/// `(timestamp, marker, nal)`.
pub fn media(frames: usize) -> Vec<(u32, bool, Vec<u8>)> {
    let mut out = Vec::new();
    for frame in 0..frames {
        let ts = 3600 * u32::try_from(frame).unwrap();
        if frame % 10 == 0 {
            out.push((ts, false, SPS.to_vec()));
            out.push((ts, false, PPS.to_vec()));
            out.push((ts, true, vec![0x65, 0x88, 0x84, 0x00, 0x33, 0xff]));
        } else {
            let index = u16::try_from(frame).unwrap().to_be_bytes();
            out.push((ts, true, vec![0x41, 0x9a, index[0], index[1], 0x60]));
        }
    }
    out
}

/// The index a P slice made by [`media`] carries.
pub fn frame_index(nal: &[u8]) -> Option<usize> {
    (nal.first() == Some(&0x41) && nal.len() == 5).then(|| usize::from(u16::from_be_bytes([nal[2], nal[3]])))
}

impl UdpCamera {
    /// A camera that plays `packets` (see [`media`]) one every `pace`, with
    /// `impair` applied, repeating nothing: after the last it falls silent.
    pub async fn start(announce: Announce, packets: Vec<(u32, bool, Vec<u8>)>, pace: Duration, impair: Impair) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let done = Arc::new(AtomicBool::new(false));
        let (rtp_socket, rtcp_socket) = udp_pair().await;
        let (rtp_socket, rtcp_socket) = (Arc::new(rtp_socket), Arc::new(rtcp_socket));
        let server_port = rtp_socket.local_addr().unwrap().port();
        let mut tasks = Vec::new();
        let client_rtp = Arc::new(Mutex::new(None));

        // What reaches the camera's two UDP ports.
        for (socket, rtcp) in [(rtp_socket.clone(), false), (rtcp_socket.clone(), true)] {
            let seen = seen.clone();
            tasks.push(tokio::spawn(async move {
                let mut buf = vec![0u8; 2048];
                while let Ok((n, _)) = socket.recv_from(&mut buf).await {
                    let mut seen = seen.lock().unwrap();
                    if rtcp { &mut seen.rtcp_in } else { &mut seen.rtp_in }.push(buf[..n].to_vec());
                }
            }));
        }

        let accept_seen = seen.clone();
        let (accept_rtp, accept_client) = (rtp_socket.clone(), client_rtp.clone());
        tasks.push(tokio::spawn(async move {
            let (mut socket, peer) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut client_ports = (0u16, 0u16);
            loop {
                let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                    match socket.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                    continue;
                };
                let request = String::from_utf8_lossy(&buf[..end]).into_owned();
                buf.drain(..end + 4);
                accept_seen.lock().unwrap().requests.push(request.clone());
                let header = |name: &str| {
                    request.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
                    })
                };
                let cseq = header("CSeq").unwrap_or_default();
                let method = request.split(' ').next().unwrap_or_default().to_owned();
                let reply = match method.as_str() {
                    "DESCRIBE" => format!(
                        "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nContent-Base: rtsp://127.0.0.1:{port}/cam/\r\n\
                         Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{SDP}",
                        SDP.len()
                    ),
                    "SETUP" => {
                        let transport = header("Transport").unwrap_or_default();
                        let ports = transport
                            .split("client_port=")
                            .nth(1)
                            .and_then(|t| t.split([';', ',']).next())
                            .and_then(|t| t.split_once('-'))
                            .map(|(a, b)| (a.parse::<u16>().unwrap(), b.parse::<u16>().unwrap()));
                        let Some(ports) = ports else {
                            let reply = format!("RTSP/1.0 461 Unsupported Transport\r\nCSeq: {cseq}\r\n\r\n");
                            let _ = socket.write_all(reply.as_bytes()).await;
                            continue;
                        };
                        client_ports = ports;
                        let announced = match announce {
                            Announce::Exact => format!(";server_port={}-{}", server_port, server_port + 1),
                            Announce::Omit => String::new(),
                            Announce::Wrong => format!(";server_port={}-{}", server_port + 100, server_port + 101),
                        };
                        format!(
                            "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: 87654321;timeout=60\r\n\
                             Transport: RTP/AVP;unicast;client_port={}-{}{announced};ssrc={SSRC:08X}\r\n\r\n",
                            ports.0, ports.1
                        )
                    }
                    _ => format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: 87654321\r\n\r\n"),
                };
                if socket.write_all(reply.as_bytes()).await.is_err() {
                    return;
                }
                if method == "PLAY" {
                    let target = SocketAddr::new(peer.ip(), client_ports.0);
                    *accept_client.lock().unwrap() = Some(target);
                    let (sender, seen, packets, impair) =
                        (accept_rtp.clone(), accept_seen.clone(), packets.clone(), impair.clone());
                    tokio::spawn(async move {
                        play(sender, target, seen, packets, pace, impair).await;
                    });
                }
            }
        }));
        Self { port, seen, rtp_socket, client_rtp, done, tasks }
    }

    /// Sends the client's RTP port `datagram` from the camera's own socket.
    pub async fn inject(&self, datagram: &[u8]) {
        let target = self.client_rtp.lock().unwrap().expect("the client has not played yet");
        self.rtp_socket.send_to(datagram, target).await.unwrap();
    }

    pub fn url(&self, fragment: &str) -> String {
        format!("rtsp://127.0.0.1:{}/cam{fragment}", self.port)
    }
}

/// Sends the packets, with their fates.
async fn play(
    socket: Arc<UdpSocket>,
    target: SocketAddr,
    seen: Arc<Mutex<Seen>>,
    packets: Vec<(u32, bool, Vec<u8>)>,
    pace: Duration,
    impair: Impair,
) {
    // Late packets wait here, each with the number of packets still to pass.
    let mut waiting: Vec<(usize, Vec<u8>)> = Vec::new();
    for (index, (timestamp, marker, nal)) in packets.iter().enumerate() {
        let seq = u16::try_from(1000 + index).unwrap();
        let datagram = rtp_packet(seq, *timestamp, *marker, nal);
        let late = impair.late.get(&index).copied();
        if impair.drop.contains(&index) {
            seen.lock().unwrap().dropped.push(seq);
        } else if late.is_none() {
            let _ = socket.send_to(&datagram, target).await;
            if impair.dup.contains(&index) {
                let _ = socket.send_to(&datagram, target).await;
            }
            seen.lock().unwrap().sent += 1;
        }
        // The late ones that have waited their turn go out after this packet.
        let mut still = Vec::new();
        for (left, held) in waiting.drain(..) {
            if left <= 1 {
                let _ = socket.send_to(&held, target).await;
                seen.lock().unwrap().sent += 1;
            } else {
                still.push((left - 1, held));
            }
        }
        waiting = still;
        if let (Some(after), false) = (late, impair.drop.contains(&index)) {
            waiting.push((after, datagram));
        }
        tokio::time::sleep(pace).await;
    }
    for (_, held) in waiting {
        let _ = socket.send_to(&held, target).await;
        seen.lock().unwrap().sent += 1;
    }
}
