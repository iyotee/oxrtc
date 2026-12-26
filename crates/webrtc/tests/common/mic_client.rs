//! A str0m client that talks: the browser with its microphone open.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxrtc_core::Stream;
use oxrtc_webrtc::{Answered, WebRtcServer, WhepError};
use str0m::change::SdpAnswer;
use str0m::format::Codec as RtcCodec;
use str0m::media::{Direction, Frequency, MediaKind as RtcKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Input, Output, Rtc, RtcConfig};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

use super::client::{ClientEvent, client_event};

/// One media line of the client's offer.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub kind: RtcKind,
    pub direction: Direction,
}

pub const VIEW_VIDEO: Line = Line { kind: RtcKind::Video, direction: Direction::RecvOnly };
pub const VIEW_AUDIO: Line = Line { kind: RtcKind::Audio, direction: Direction::RecvOnly };
pub const MIC: Line = Line { kind: RtcKind::Audio, direction: Direction::SendOnly };

/// What the client says on its microphone.
pub struct Say {
    pub codec: RtcCodec,
    pub packets: usize,
    pub payload: Vec<u8>,
    /// RTP timestamp of the first packet.
    pub start: u64,
    /// Timestamp step between packets.
    pub step: u64,
    pub spacing: Duration,
}

impl Say {
    /// `packets` packets of Opus, 20 ms each, a packet every `spacing`.
    pub fn opus(packets: usize, spacing: Duration) -> Self {
        Self { codec: RtcCodec::Opus, packets, payload: vec![0xf8, 0xff, 0xfe], start: 1_000_000, step: 960, spacing }
    }

    /// The same of A-law, 160 bytes a packet.
    pub fn pcma(packets: usize, spacing: Duration) -> Self {
        Self { codec: RtcCodec::PCMA, packets, payload: vec![0xd5; 160], start: 5_000, step: 160, spacing }
    }
}

enum Command {
    Say(Say),
    Close,
    Vanish,
}

pub struct MicClient {
    pub events: mpsc::Receiver<ClientEvent>,
    commands: mpsc::Sender<Command>,
    pub local: SocketAddr,
    pub answered: Answered,
}

impl MicClient {
    pub async fn say(&self, say: Say) {
        self.commands.send(Command::Say(say)).await.unwrap();
    }

    pub async fn hang_up(&self) {
        self.commands.send(Command::Close).await.unwrap();
    }

    pub async fn vanish(&self) {
        self.commands.send(Command::Vanish).await.unwrap();
    }

    pub async fn wait_for(&mut self, within: Duration, mut f: impl FnMut(&ClientEvent) -> bool) -> Option<ClientEvent> {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            match tokio::time::timeout_at(deadline, self.events.recv()).await {
                Ok(Some(event)) if f(&event) => return Some(event),
                Ok(Some(_)) => continue,
                _ => return None,
            }
        }
    }
}

/// Offers `lines` (in that order), applies the answer, and drives the client.
pub async fn connect_mic(
    server: &WebRtcServer,
    stream: Arc<Stream>,
    config: RtcConfig,
    lines: &[Line],
) -> Result<MicClient, WhepError> {
    connect_mic_with(server, stream, config, lines, None).await
}

/// [`connect_mic`], the microphone switched off for this offer by `mic_off`
/// (what `api.allow_talk: false` does at the API).
pub async fn connect_mic_with(
    server: &WebRtcServer,
    stream: Arc<Stream>,
    config: RtcConfig,
    lines: &[Line],
    mic_off: Option<&str>,
) -> Result<MicClient, WhepError> {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let local = socket.local_addr().unwrap();
    let mut rtc = config.build(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp").unwrap());
    let mut api = rtc.sdp_api();
    let mut mics = Vec::new();
    for line in lines {
        let sending = matches!(line.direction, Direction::SendOnly | Direction::SendRecv);
        let ids = sending.then(|| ("mic".to_owned(), "mictrack".to_owned()));
        let mid = api.add_media(line.kind, line.direction, ids.as_ref().map(|i| i.0.clone()), ids.map(|i| i.1), None);
        if sending && line.kind == RtcKind::Audio {
            mics.push(mid);
        }
    }
    let (offer, pending) = api.apply().unwrap();
    let answered = server.answer_resource_with(stream, &offer.to_sdp_string(), Some(local), None, mic_off).await?;
    rtc.sdp_api().accept_answer(pending, SdpAnswer::from_sdp_string(&answered.sdp).unwrap()).unwrap();
    let (events_tx, events) = mpsc::channel(4096);
    let (commands, commands_rx) = mpsc::channel(16);
    tokio::spawn(drive(rtc, socket, events_tx, commands_rx, mics.first().copied()));
    Ok(MicClient { events, commands, local, answered })
}

struct Scheduled {
    due: Instant,
    codec: RtcCodec,
    payload: Vec<u8>,
    time: u64,
}

async fn drive(
    mut rtc: Rtc,
    socket: UdpSocket,
    events: mpsc::Sender<ClientEvent>,
    mut commands: mpsc::Receiver<Command>,
    mic: Option<Mid>,
) {
    let local = socket.local_addr().unwrap();
    let mut buf = vec![0u8; 2048];
    let mut queue: VecDeque<Scheduled> = VecDeque::new();
    loop {
        // What is due goes out.
        while let Some(next) = queue.front() {
            if next.due > Instant::now() {
                break;
            }
            let Some(next) = queue.pop_front() else { break };
            let Some(mid) = mic else { continue };
            let pt =
                rtc.writer(mid).and_then(|w| w.payload_params().find(|p| p.spec().codec == next.codec).map(|p| p.pt()));
            if let (Some(pt), Some(writer)) = (pt, rtc.writer(mid)) {
                let freq = if next.codec == RtcCodec::Opus { Frequency::FORTY_EIGHT_KHZ } else { Frequency::EIGHT_KHZ };
                let _ = writer.write(pt, Instant::now(), MediaTime::new(next.time, freq), next.payload);
            }
        }
        let mut timeout = loop {
            match rtc.poll_output() {
                Ok(Output::Timeout(t)) => break t,
                Ok(Output::Transmit(t)) => {
                    let _ = socket.send_to(&t.contents, t.destination).await;
                }
                Ok(Output::Event(event)) => {
                    if let Some(e) = client_event(event) {
                        let _ = events.try_send(e);
                    }
                }
                Err(_) => return,
            }
        };
        if let Some(next) = queue.front() {
            timeout = timeout.min(next.due);
        }
        if !rtc.is_alive() {
            return;
        }
        // str0m has work due at once (it takes one queued packet a call): done
        // now, not at the timer's next tick, which on Windows is up to 15.6 ms
        // away and would send a burst no faster than a few times real time.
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
                Some(Command::Say(say)) => {
                    let mut due = Instant::now();
                    for n in 0..say.packets {
                        queue.push_back(Scheduled {
                            due,
                            codec: say.codec,
                            payload: say.payload.clone(),
                            time: say.start + say.step * n as u64,
                        });
                        due += say.spacing;
                    }
                }
                Some(Command::Close) => {
                    let _ = rtc.close();
                    for _ in 0..64 {
                        match rtc.poll_output() {
                            Ok(Output::Transmit(t)) => { let _ = socket.send_to(&t.contents, t.destination).await; }
                            Ok(Output::Event(_)) => {}
                            _ => break,
                        }
                    }
                    return;
                }
                Some(Command::Vanish) | None => return,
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
