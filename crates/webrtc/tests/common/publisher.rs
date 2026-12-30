//! A str0m client that publishes: the browser or the camera on the far side of WHIP.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use oxrtc_core::{Ingest, PublishRequest};
use oxrtc_webrtc::{Answered, PublishOfferError, WebRtcServer};
use str0m::change::SdpAnswer;
use str0m::format::Codec as RtcCodec;
use str0m::media::{Direction, Frequency, MediaKind as RtcKind, MediaTime};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc, RtcConfig};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot};

/// One unit to send: on the `line`th line of the offer, `at` after the send command.
pub struct Unit {
    pub line: usize,
    pub codec: RtcCodec,
    pub data: Vec<u8>,
    pub time: u64,
    pub at: Duration,
}

enum Command {
    Send(Vec<Unit>),
    Close,
    Vanish,
    Restart(oneshot::Sender<String>),
    Restarted(String, oneshot::Sender<()>),
}

/// What the client sees of the server.
#[derive(Default)]
pub struct Seen {
    pub connected: AtomicBool,
    /// RTCP picture-loss and full-intra requests the server sent.
    pub keyframe_requests: AtomicU64,
    /// What the network between the camera and the server does to the datagrams the camera sends:
    /// a share of them lost (a percent, drawn from a fixed sequence so a run repeats), or all of
    /// them while `blackout` is set.
    pub loss_percent: AtomicU32,
    pub blackout: AtomicBool,
    /// Datagrams the camera sent, and those the network above lost.
    pub sent: AtomicU64,
    pub lost: AtomicU64,
    /// How late, in milliseconds, each line's units leave the camera after they were captured
    /// (the sender reports say when they were captured): index 0 is the first line.
    pub lag_ms: [AtomicU64; 4],
}

pub struct PublisherClient {
    commands: mpsc::Sender<Command>,
    pub local: SocketAddr,
    pub answered: Answered,
    pub seen: Arc<Seen>,
}

impl PublisherClient {
    pub async fn send(&self, units: Vec<Unit>) {
        self.commands.send(Command::Send(units)).await.unwrap();
    }

    /// Hangs up properly (DTLS close_notify, RTCP BYE).
    pub async fn hang_up(&self) {
        let _ = self.commands.send(Command::Close).await;
    }

    /// Loses its network and finds another: a new socket, new ICE credentials. Returns the
    /// `application/trickle-ice-sdpfrag` it sends by `PATCH` (RFC 9725), for [`Self::restarted`].
    pub async fn restart(&self) -> String {
        let (tx, rx) = oneshot::channel();
        self.commands.send(Command::Restart(tx)).await.unwrap();
        rx.await.unwrap()
    }

    /// Takes the server's fragment: its new credentials and its candidates.
    pub async fn restarted(&self, fragment: &str) {
        let (tx, rx) = oneshot::channel();
        self.commands.send(Command::Restarted(fragment.to_owned(), tx)).await.unwrap();
        rx.await.unwrap();
    }

    /// Stops answering, as a camera that lost power.
    pub async fn vanish(&self) {
        let _ = self.commands.send(Command::Vanish).await;
    }
}

/// The offer of a publisher whose `lines` all send, as a str0m client makes it.
pub type Offered = (Rtc, String, str0m::change::SdpPendingOffer, Vec<str0m::media::Mid>);

pub fn offer_of(config: RtcConfig, lines: &[RtcKind], local: SocketAddr) -> Offered {
    let mut rtc = config.build(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp").unwrap());
    let mut api = rtc.sdp_api();
    let mut mids = Vec::new();
    for kind in lines {
        mids.push(api.add_media(*kind, Direction::SendOnly, Some("cam".into()), Some("track".into()), None));
    }
    let (offer, pending) = api.apply().unwrap();
    let sdp = offer.to_sdp_string();
    (rtc, sdp, pending, mids)
}

/// Offers `lines` (all sending) to `path` through `server`, applies the answer and drives the client.
pub async fn connect_publisher(
    server: &WebRtcServer,
    ingest: &Arc<Ingest>,
    path: &str,
    config: RtcConfig,
    lines: &[RtcKind],
) -> Result<PublisherClient, PublishOfferError> {
    connect_publisher_through(server, ingest, path, config, lines, str::to_owned).await
}

/// [`connect_publisher`] whose camera applies `network(answer)`: the paths its network leaves it
/// (a relayed candidate only, or a bridge to the ICE-TCP one).
pub async fn connect_publisher_through(
    server: &WebRtcServer,
    ingest: &Arc<Ingest>,
    path: &str,
    config: RtcConfig,
    lines: &[RtcKind],
    network: impl FnOnce(&str) -> String,
) -> Result<PublisherClient, PublishOfferError> {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let local = socket.local_addr().unwrap();
    let (mut rtc, sdp, pending, mids) = offer_of(config, lines, local);
    let request = PublishRequest { protocol: "whip", path, peer: local, credentials: None };
    let answered = server.accept_publisher(ingest, &request, &sdp, Some("test-publisher")).await?;
    let seen_answer = network(&answered.sdp);
    rtc.sdp_api().accept_answer(pending, SdpAnswer::from_sdp_string(&seen_answer).unwrap()).unwrap();
    let (commands, commands_rx) = mpsc::channel(16);
    let seen = Arc::new(Seen::default());
    tokio::spawn(drive(rtc, socket, mids, commands_rx, seen.clone(), answered.sdp.clone()));
    Ok(PublisherClient { commands, local, answered, seen })
}

/// A camera that is the OFFERER of a session whose signalling something else carries: a vendor gateway
/// that starts the exchange (Milestone XProtect). Its offer is [`Offerer::sdp`]; the answer it is given
/// starts the media.
pub struct Offerer {
    pub sdp: String,
    pub local: SocketAddr,
    rtc: Rtc,
    socket: UdpSocket,
    pending: str0m::change::SdpPendingOffer,
    mids: Vec<str0m::media::Mid>,
}

/// What an [`Offerer`] became once it was answered.
#[derive(Clone)]
pub struct OfferedPeer {
    commands: mpsc::Sender<Command>,
    pub seen: Arc<Seen>,
}

impl OfferedPeer {
    pub async fn send(&self, units: Vec<Unit>) {
        self.commands.send(Command::Send(units)).await.unwrap();
    }

    /// [`Self::send`] to a peer whose session may be gone.
    pub async fn try_send(&self, units: Vec<Unit>) {
        let _ = self.commands.send(Command::Send(units)).await;
    }

    pub async fn hang_up(&self) {
        let _ = self.commands.send(Command::Close).await;
    }
}

/// An offering camera with `lines` (all sending), bound to a loopback port.
pub async fn offerer(config: RtcConfig, lines: &[RtcKind]) -> Offerer {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let local = socket.local_addr().unwrap();
    let (rtc, sdp, pending, mids) = offer_of(config, lines, local);
    Offerer { sdp, local, rtc, socket, pending, mids }
}

impl Offerer {
    /// Applies the answer and starts driving the session. Must run inside the Tokio runtime.
    pub fn answered(self, answer_sdp: &str) -> Result<OfferedPeer, String> {
        let Offerer { mut rtc, socket, pending, mids, .. } = self;
        let answer = SdpAnswer::from_sdp_string(answer_sdp).map_err(|e| e.to_string())?;
        rtc.sdp_api().accept_answer(pending, answer).map_err(|e| e.to_string())?;
        let (commands, commands_rx) = mpsc::channel(16);
        let seen = Arc::new(Seen::default());
        tokio::spawn(drive(rtc, socket, mids, commands_rx, seen.clone(), answer_sdp.to_owned()));
        Ok(OfferedPeer { commands, seen })
    }
}

struct Scheduled {
    due: Instant,
    unit: Unit,
}

/// `answer` with the credentials and candidates of the server's restart fragment, as a WHIP
/// client rewrites its remote description.
fn restarted_answer(answer: &str, fragment: &str) -> String {
    let value = |sdp: &str, prefix: &str| sdp.lines().find_map(|l| l.strip_prefix(prefix).map(str::to_owned));
    let ufrag = value(fragment, "a=ice-ufrag:").unwrap();
    let pwd = value(fragment, "a=ice-pwd:").unwrap();
    let candidates: String =
        fragment.lines().filter(|l| l.starts_with("a=candidate:")).map(|l| format!("{l}\r\n")).collect();
    let mut out = String::new();
    let mut given = false;
    for line in answer.lines() {
        if line.starts_with("a=ice-ufrag:") {
            out += &format!("a=ice-ufrag:{ufrag}\r\n");
        } else if line.starts_with("a=ice-pwd:") {
            out += &format!("a=ice-pwd:{pwd}\r\n");
            if !std::mem::replace(&mut given, true) {
                out += &candidates;
            }
        } else if !line.starts_with("a=candidate:") {
            out += line;
            out += "\r\n";
        }
    }
    out
}

async fn drive(
    mut rtc: Rtc,
    mut socket: UdpSocket,
    mids: Vec<str0m::media::Mid>,
    mut commands: mpsc::Receiver<Command>,
    seen: Arc<Seen>,
    answer: String,
) {
    let mut local = socket.local_addr().unwrap();
    // The offer of an ICE restart waiting for its answer.
    let mut restarting = None;
    let mut buf = vec![0u8; 2048];
    let mut queue: VecDeque<Scheduled> = VecDeque::new();
    let mut draw = 0x2545_f491_4f6c_dd1du64;
    // Whether the network loses this datagram.
    let mut loses = |seen: &Seen| {
        draw ^= draw << 13;
        draw ^= draw >> 7;
        draw ^= draw << 17;
        seen.sent.fetch_add(1, Ordering::Relaxed);
        let lost =
            seen.blackout.load(Ordering::Relaxed) || draw % 100 < u64::from(seen.loss_percent.load(Ordering::Relaxed));
        if lost {
            seen.lost.fetch_add(1, Ordering::Relaxed);
        }
        lost
    };
    loop {
        while let Some(next) = queue.front() {
            if next.due > Instant::now() {
                break;
            }
            let Some(Scheduled { unit, .. }) = queue.pop_front() else { break };
            let Some(mid) = mids.get(unit.line).copied() else { continue };
            let pt =
                rtc.writer(mid).and_then(|w| w.payload_params().find(|p| p.spec().codec == unit.codec).map(|p| p.pt()));
            if let (Some(pt), Some(writer)) = (pt, rtc.writer(mid)) {
                let freq = if unit.codec == RtcCodec::H264 || unit.codec == RtcCodec::H265 {
                    Frequency::NINETY_KHZ
                } else if unit.codec == RtcCodec::Opus {
                    Frequency::FORTY_EIGHT_KHZ
                } else {
                    Frequency::EIGHT_KHZ
                };
                let lag = Duration::from_millis(seen.lag_ms.get(unit.line).map_or(0, |ms| ms.load(Ordering::Relaxed)));
                let captured = Instant::now().checked_sub(lag).unwrap_or_else(Instant::now);
                let _ = writer.write(pt, captured, MediaTime::new(unit.time, freq), unit.data);
            }
        }
        let mut timeout = loop {
            match rtc.poll_output() {
                Ok(Output::Timeout(t)) => break t,
                Ok(Output::Transmit(t)) => {
                    if !loses(&seen) {
                        let _ = socket.send_to(&t.contents, t.destination).await;
                    }
                }
                Ok(Output::Event(Event::Connected)) => seen.connected.store(true, Ordering::SeqCst),
                Ok(Output::Event(Event::KeyframeRequest(_))) => {
                    seen.keyframe_requests.fetch_add(1, Ordering::SeqCst);
                }
                Ok(Output::Event(_)) => {}
                Err(_) => return,
            }
        };
        if let Some(next) = queue.front() {
            timeout = timeout.min(next.due);
        }
        if !rtc.is_alive() {
            return;
        }
        if timeout <= Instant::now() {
            if rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
                return;
            }
            tokio::task::yield_now().await;
            continue;
        }
        let wait = tokio::time::Instant::from_std(timeout);
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Send(units)) => {
                    let now = Instant::now();
                    for unit in units {
                        queue.push_back(Scheduled { due: now + unit.at, unit });
                    }
                    queue.make_contiguous().sort_by_key(|s| s.due);
                }
                Some(Command::Close) => {
                    let _ = rtc.close();
                    for _ in 0..64 {
                        match rtc.poll_output() {
                            Ok(Output::Transmit(t)) => {
                                let _ = socket.send_to(&t.contents, t.destination).await;
                            }
                            Ok(Output::Event(_)) => {}
                            _ => break,
                        }
                    }
                    return;
                }
                Some(Command::Vanish) | None => return,
                Some(Command::Restart(reply)) => {
                    socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
                    local = socket.local_addr().unwrap();
                    let mut api = rtc.sdp_api();
                    api.ice_restart(false);
                    let (offer, pending) = api.apply().unwrap();
                    restarting = Some(pending);
                    let sdp = offer.to_sdp_string();
                    let value = |prefix: &str| sdp.lines().find(|l| l.starts_with(prefix)).unwrap().to_owned();
                    let candidate = Candidate::host(local, "udp").unwrap().to_sdp_string();
                    let _ = reply.send(format!(
                        "{}\r\n{}\r\nm=video 9 UDP/TLS/RTP/SAVPF 0\r\na=mid:0\r\na={}\r\n",
                        value("a=ice-ufrag:"),
                        value("a=ice-pwd:"),
                        candidate.trim_start_matches("a=")
                    ));
                }
                Some(Command::Restarted(fragment, done)) => {
                    let answer = SdpAnswer::from_sdp_string(&restarted_answer(&answer, &fragment)).unwrap();
                    rtc.sdp_api().accept_answer(restarting.take().unwrap(), answer).unwrap();
                    // The offer's restart dropped the candidates of before: the new socket's.
                    rtc.add_local_candidate(Candidate::host(local, "udp").unwrap());
                    let _ = done.send(());
                }
            },
            received = socket.recv_from(&mut buf) => {
                let Ok((n, source)) = received else { continue };
                let Ok(contents) = buf[..n].try_into() else { continue };
                let input = Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: local, contents });
                if rtc.handle_input(input).is_err() {
                    return;
                }
            }
            () = tokio::time::sleep_until(wait) => {
                if rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
                    return;
                }
            }
        }
    }
}

/// An AVCC access unit as Annex B, a keyframe preceded by its parameter sets.
pub fn annex_b(avcc: &[u8], params: Option<(&[u8], &[u8])>) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some((sps, pps)) = params {
        for set in [sps, pps] {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(set);
        }
    }
    let mut rest = avcc;
    while rest.len() >= 4 {
        let len = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        let Some(nal) = rest.get(4..4 + len) else { break };
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
        rest = &rest[4 + len..];
    }
    out
}
