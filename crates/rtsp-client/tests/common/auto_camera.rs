//! A scripted camera for the automatic transport (F13C3): it serves any number
//! of connections, each over UDP or TCP interleaved as its SETUP asks, and
//! does to UDP what the test says: serve it, refuse it with a status, or accept
//! it and never send (a network that drops datagrams). It records every request
//! with its connection and the moment, so a test sees which carriers were
//! tried, in which order, and when.
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, WriteHalf};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::udp_camera::{SSRC, media, rtp_packet, udp_pair};

/// What the camera does with a UDP SETUP.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Udp {
    /// Answers it and sends the media.
    Serve,
    /// Answers this status (461 is the right one).
    Refuse(u16),
    /// Answers it and never sends a datagram.
    Silent,
}

#[derive(Clone, Copy, Debug)]
pub struct Behaviour {
    pub udp: Udp,
    /// The `timeout=` of its Session header, in seconds.
    pub session_timeout: u32,
    /// How long after PLAY the first packet goes out, over either carrier.
    pub first_media_after: Duration,
    /// One packet every `pace`.
    pub pace: Duration,
    /// Over this many connections at once, the next is answered 503 to its
    /// SETUP (a camera that rations its sessions); `None` never.
    pub session_limit: Option<usize>,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            udp: Udp::Serve,
            session_timeout: 60,
            first_media_after: Duration::ZERO,
            pace: Duration::from_millis(4),
            session_limit: None,
        }
    }
}

/// One request the camera received.
#[derive(Clone, Debug)]
pub struct Request {
    /// The connection, from 0 in the order they were accepted.
    pub conn: usize,
    pub at: Instant,
    /// Its first line (the method and the URL).
    pub line: String,
    /// Its `Transport:` header, for a SETUP.
    pub transport: Option<String>,
}

pub struct AutoCamera {
    pub port: u16,
    pub requests: Arc<Mutex<Vec<Request>>>,
    pub started: Instant,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
    accept: JoinHandle<()>,
}

impl Drop for AutoCamera {
    fn drop(&mut self) {
        self.accept.abort();
        for task in self.tasks.lock().unwrap().iter() {
            task.abort();
        }
    }
}

const SDP: &str = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=fake\r\nt=0 0\r\nm=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\na=fmtp:96 packetization-mode=1\r\na=control:trackID=1\r\n";

impl AutoCamera {
    pub async fn start(behaviour: Behaviour) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let tasks = Arc::new(Mutex::new(Vec::new()));
        let open = Arc::new(AtomicUsize::new(0));
        let (seen, spawned) = (requests.clone(), tasks.clone());
        let accept = tokio::spawn(async move {
            let mut conn = 0;
            while let Ok((socket, peer)) = listener.accept().await {
                let task = tokio::spawn(serve(socket, peer, conn, behaviour, seen.clone(), open.clone(), port));
                spawned.lock().unwrap().push(task);
                conn += 1;
            }
        });
        Self { port, requests, started: Instant::now(), tasks, accept }
    }

    pub fn url(&self, fragment: &str) -> String {
        format!("rtsp://127.0.0.1:{}/cam{fragment}", self.port)
    }

    /// The requests of one method, in order.
    pub fn of(&self, method: &str) -> Vec<Request> {
        self.requests.lock().unwrap().iter().filter(|r| r.line.starts_with(method)).cloned().collect()
    }

    /// The transports the SETUPs asked for, in order, by connection: `udp` or `tcp`.
    pub fn setups(&self) -> Vec<(usize, &'static str)> {
        self.of("SETUP")
            .into_iter()
            .map(|r| (r.conn, if r.transport.as_deref().is_some_and(|t| t.contains("TCP")) { "tcp" } else { "udp" }))
            .collect()
    }

    /// Closes every connection now (the network, or the camera, drops them).
    pub fn cut(&self) {
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
    }

    pub fn connections(&self) -> usize {
        self.requests.lock().unwrap().iter().map(|r| r.conn + 1).max().unwrap_or(0)
    }
}

/// Ends the task it holds when it goes, whatever the way.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How a connection sends its media.
enum Carrier {
    Tcp(Arc<tokio::sync::Mutex<WriteHalf<TcpStream>>>),
    Udp { socket: Arc<UdpSocket>, target: SocketAddr },
}

async fn serve(
    socket: TcpStream,
    peer: SocketAddr,
    conn: usize,
    behaviour: Behaviour,
    requests: Arc<Mutex<Vec<Request>>>,
    open: Arc<AtomicUsize>,
    port: u16,
) {
    struct Open(Arc<AtomicUsize>);
    impl Drop for Open {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::Relaxed);
        }
    }
    open.fetch_add(1, Ordering::Relaxed);
    let _open = Open(open.clone());
    let (mut read, write) = tokio::io::split(socket);
    let write = Arc::new(tokio::sync::Mutex::new(write));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut chosen: Option<Carrier> = None;
    let mut udp_sockets: Option<(Arc<UdpSocket>, UdpSocket)> = None;
    let mut media_task: Option<AbortOnDrop> = None;
    loop {
        let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
            match read.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
            continue;
        };
        let request = String::from_utf8_lossy(&buf[..end]).into_owned();
        buf.drain(..end + 4);
        let header = |name: &str| {
            request.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
            })
        };
        let cseq = header("CSeq").unwrap_or_default();
        let line = request.lines().next().unwrap_or_default().to_owned();
        let method = line.split(' ').next().unwrap_or_default().to_owned();
        requests.lock().unwrap().push(Request { conn, at: Instant::now(), line, transport: header("Transport") });
        let reply = match method.as_str() {
            "OPTIONS" => format!(
                "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nPublic: OPTIONS, DESCRIBE, SETUP, PLAY, GET_PARAMETER, TEARDOWN\r\n\r\n"
            ),
            "DESCRIBE" => format!(
                "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nContent-Base: rtsp://127.0.0.1:{port}/cam/\r\n\
                 Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{SDP}",
                SDP.len()
            ),
            "SETUP" => {
                let transport = header("Transport").unwrap_or_default();
                let tcp = transport.contains("TCP");
                if behaviour.session_limit.is_some_and(|limit| open.load(Ordering::Relaxed) > limit) {
                    format!("RTSP/1.0 503 Service Unavailable\r\nCSeq: {cseq}\r\n\r\n")
                } else if tcp {
                    chosen = Some(Carrier::Tcp(write.clone()));
                    let channels = transport.split("interleaved=").nth(1).unwrap_or("0-1").split(';').next().unwrap();
                    format!(
                        "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: 87654321;timeout={}\r\n\
                         Transport: RTP/AVP/TCP;unicast;interleaved={channels};ssrc={SSRC:08X}\r\n\r\n",
                        behaviour.session_timeout
                    )
                } else if let Udp::Refuse(status) = behaviour.udp {
                    format!("RTSP/1.0 {status} Unsupported Transport\r\nCSeq: {cseq}\r\n\r\n")
                } else {
                    let ports: (u16, u16) = transport
                        .split("client_port=")
                        .nth(1)
                        .and_then(|t| t.split([';', ',']).next())
                        .and_then(|t| t.split_once('-'))
                        .map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap()))
                        .unwrap();
                    let (rtp, rtcp) = udp_pair().await;
                    let server = rtp.local_addr().unwrap().port();
                    let rtp = Arc::new(rtp);
                    chosen = Some(Carrier::Udp { socket: rtp.clone(), target: SocketAddr::new(peer.ip(), ports.0) });
                    udp_sockets = Some((rtp, rtcp));
                    format!(
                        "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: 87654321;timeout={}\r\n\
                         Transport: RTP/AVP;unicast;client_port={}-{};server_port={server}-{};ssrc={SSRC:08X}\r\n\r\n",
                        behaviour.session_timeout,
                        ports.0,
                        ports.1,
                        server + 1
                    )
                }
            }
            _ => format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: 87654321\r\n\r\n"),
        };
        if write.lock().await.write_all(reply.as_bytes()).await.is_err() {
            break;
        }
        if method == "PLAY"
            && let Some(carrier) = chosen.take()
        {
            let silent = matches!(carrier, Carrier::Udp { .. }) && behaviour.udp == Udp::Silent;
            if !silent {
                media_task = Some(AbortOnDrop(tokio::spawn(play(carrier, behaviour))));
            }
        }
    }
    drop((media_task, udp_sockets));
}

/// Sends the video, a keyframe every ten frames, until the connection ends.
async fn play(carrier: Carrier, behaviour: Behaviour) {
    tokio::time::sleep(behaviour.first_media_after).await;
    let (mut seq, mut round) = (1000_u16, 0_u32);
    loop {
        for (timestamp, marker, nal) in media(10) {
            let rtp = rtp_packet(seq, timestamp.wrapping_add(round.wrapping_mul(36_000)), marker, &nal);
            seq = seq.wrapping_add(1);
            match &carrier {
                Carrier::Tcp(write) => {
                    let mut framed = vec![b'$', 0];
                    framed.extend_from_slice(&u16::try_from(rtp.len()).unwrap().to_be_bytes());
                    framed.extend_from_slice(&rtp);
                    if write.lock().await.write_all(&framed).await.is_err() {
                        return;
                    }
                }
                Carrier::Udp { socket, target } => {
                    let _ = socket.send_to(&rtp, *target).await;
                }
            }
            tokio::time::sleep(behaviour.pace).await;
        }
        round = round.wrapping_add(1);
    }
}
