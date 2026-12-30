//! The task of one pulled session: it owns the engine, the session's own UDP
//! socket and its ICE-TCP connections, and turns commands, datagrams, frames
//! and timers into calls on the engine. One task, one `Rtc`; it ends when the
//! session is dropped, cancelled, closed by the peer or timed out, and then
//! the sockets and the place are free.
//!
//! The clock is read again at every wake and given to str0m with whatever
//! woke the task (R48: a clock left at the previous wake makes the DTLS
//! stack resend its flight).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxrtc_core::{CancellationToken, KeyframeRequests, PeerError};
use str0m::net::{Protocol, Transmit};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};

use super::engine::Engine;
use super::relay::{Relayed, Servers};
use super::session::Command;
use super::tcp_active::{TcpEvent, TcpLinks};
use crate::candidates::arrival_address;
use crate::socket::{ERROR_PAUSE, RECV_BUFFER, per_datagram};

pub(crate) struct Task {
    pub(crate) engine: Engine,
    pub(crate) commands: mpsc::Receiver<Command>,
    pub(crate) socket: Arc<UdpSocket>,
    pub(crate) hosts: Vec<SocketAddr>,
    /// The TURN and STUN servers, when any is configured.
    pub(crate) servers: Option<Servers>,
    /// `webrtc.pull_stun_timeout_ms`: how long the SDP waits for them.
    pub(crate) gather_for: Duration,
    /// ICE-TCP, when the networks allow it.
    pub(crate) tcp: Option<TcpLinks>,
    /// `pull_networks` names no UDP: nothing is waited for before TCP.
    pub(crate) tcp_only: bool,
    /// `webrtc.pull_tcp_after_ms`.
    pub(crate) tcp_after: Duration,
    /// The pair str0m sends media and feedback on: its transport and ends.
    pub(crate) selected: Option<(Protocol, SocketAddr, SocketAddr)>,
    /// Consumers of the pulled stream asking for a picture.
    pub(crate) requests: KeyframeRequests,
    pub(crate) cancel: CancellationToken,
    pub(crate) ended: watch::Sender<Option<PeerError>>,
}

/// A wake far enough away to mean "when something happens".
const IDLE: Duration = Duration::from_secs(3600);

pub(crate) async fn run(mut task: Task) {
    let reason = task.drive().await;
    let published = task.engine.publisher.stats();
    tracing::debug!(
        %reason,
        frames = published.frames,
        bytes = published.bytes,
        dropped = published.dropped,
        refused = published.refused,
        "pulled webrtc session ended"
    );
    task.engine.close();
    task.flush().await;
    let failure = reason.clone();
    task.engine.connected.send_if_modified(|state| state.is_none().then(|| *state = Some(Err(failure))).is_some());
    task.ended.send_replace(Some(reason));
}

impl Task {
    async fn flush(&mut self) {
        let mut out = std::mem::take(&mut self.engine.out);
        for transmit in out.drain(..) {
            self.note_selected(&transmit);
            if transmit.proto == Protocol::Udp
                && let Some(servers) = &self.servers
                && servers.send(transmit.source, transmit.destination, &transmit.contents).await
            {
                continue;
            }
            if transmit.proto != Protocol::Udp {
                if let Some(tcp) = &self.tcp {
                    tcp.send(transmit.source, transmit.destination, &transmit.contents);
                }
                continue;
            }
            if let Err(error) = self.socket.send_to(&transmit.contents, transmit.destination).await {
                tracing::debug!(%error, destination = %transmit.destination, "udp send failed");
            }
        }
        self.engine.out = out;
    }

    /// STUN checks go on every pair; DTLS, RTP and RTCP (a first byte of 20
    /// and up, RFC 7983) only on the one ICE selected.
    fn note_selected(&mut self, transmit: &Transmit) {
        if transmit.contents.first().is_none_or(|byte| *byte < 4) {
            return;
        }
        let pair = (transmit.proto, transmit.source, transmit.destination);
        if self.selected == Some(pair) {
            return;
        }
        self.selected = Some(pair);
        let relayed = self.servers.as_ref().is_some_and(|s| s.relayed().contains(&transmit.source));
        let transport = match transmit.proto {
            _ if relayed => "relay",
            Protocol::Udp => "udp",
            _ => "tcp",
        };
        *self.engine.shared.peer.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((transmit.destination, transport));
    }

    /// Says when the TCP connections are due, once the SDP is exchanged: at
    /// once when nothing goes over UDP on either side, else after
    /// `pull_tcp_after_ms` without a connection.
    fn arm_tcp(&mut self) {
        let Some(tcp) = &mut self.tcp else { return };
        if !self.engine.connecting() {
            return;
        }
        let remotes = &self.engine.remotes;
        let no_udp = self.tcp_only || (!remotes.udp && !remotes.tcp.is_empty());
        let wait = if no_udp { Duration::ZERO } else { self.tcp_after };
        tcp.arm(Instant::now() + wait);
    }

    /// Waits for every ICE server's first answer or failure, `gather_for` at
    /// most, so that the SDP carries what they give.
    async fn gather(&mut self) -> Result<(), PeerError> {
        let Some(servers) = &self.servers else { return Ok(()) };
        let deadline = tokio::time::Instant::now() + self.gather_for;
        let changed = servers.changed.clone();
        let mut buf = vec![0u8; RECV_BUFFER];
        loop {
            let answered = changed.notified();
            tokio::pin!(answered);
            answered.as_mut().enable();
            if servers.settled() {
                break;
            }
            tokio::select! {
                () = self.cancel.cancelled() => return Err(PeerError::Unreachable("closed".to_owned())),
                () = answered => {}
                // The STUN servers answer on the session's own socket.
                received = self.socket.recv_from(&mut buf) => if let Ok((len, source)) = received
                    && let Some(data) = buf.get(..len)
                {
                    servers.probe_answer(source, data);
                },
                () = tokio::time::sleep_until(deadline) => break,
            }
        }
        // The socket's own address a STUN server saw it from: a host one.
        let base = self.hosts.iter().find(|h| !h.ip().is_loopback()).copied();
        let reflexive = base.map_or_else(Vec::new, |base| {
            servers.reflexive().into_iter().filter(|m| m.is_ipv4() == base.is_ipv4()).map(|m| (m, base)).collect()
        });
        self.engine.gathered(servers.relayed(), reflexive);
        Ok(())
    }

    fn tcp_event(&mut self, event: TcpEvent) -> Result<(), PeerError> {
        match event {
            TcpEvent::Open { local, .. } => {
                self.engine.tcp_open(local);
                Ok(())
            }
            TcpEvent::Frame { local, remote, data } => {
                self.engine.receive(Instant::now(), Protocol::Tcp, remote, local, &data)
            }
            // The media was on it: there is nothing to wait for.
            TcpEvent::Closed { local: Some(local), remote }
                if self.engine.is_connected() && self.selected == Some((Protocol::Tcp, local, remote)) =>
            {
                Err(PeerError::Unreachable("the ICE-TCP connection to the peer closed".to_owned()))
            }
            TcpEvent::Closed { .. } => Ok(()),
        }
    }

    async fn drive(&mut self) -> PeerError {
        let bound = match self.socket.local_addr() {
            Ok(bound) => bound,
            Err(error) => return PeerError::Unreachable(format!("the session's socket: {error}")),
        };
        let mut buf = vec![0u8; RECV_BUFFER];
        loop {
            let now = Instant::now();
            let next = match self.engine.poll(now) {
                Ok(next) => next,
                Err(error) => return error,
            };
            self.flush().await;
            let mut next = next;
            if let Some(tcp) = &mut self.tcp {
                if self.engine.is_connected() {
                    tcp.disarm();
                }
                tcp.connect(now, &self.engine.remotes.tcp);
                next = next.into_iter().chain(tcp.wake(now)).min();
            }
            let wake = tokio::time::Instant::from_std(next.map_or(now + IDLE, |at| at.max(now)));
            let step = tokio::select! {
                biased;
                () = self.cancel.cancelled() => return PeerError::Unreachable("closed".to_owned()),
                command = self.commands.recv() => match command {
                    Some(command) => self.command(command).await,
                    None => return PeerError::Unreachable("the session was dropped".to_owned()),
                },
                datagram = async {
                    match &mut self.servers {
                        Some(servers) => servers.recv().await,
                        None => std::future::pending().await,
                    }
                } => {
                    let Relayed { peer, relayed, data } = datagram;
                    self.engine.receive(Instant::now(), Protocol::Udp, peer, relayed, &data)
                },
                Some(()) = self.requests.next() => {
                    self.engine.want_pictures(Instant::now(), true);
                    Ok(())
                },
                received = self.socket.recv_from(&mut buf) => match received {
                    Ok((len, source)) if self.servers.as_ref().is_some_and(|s| {
                        buf.get(..len).is_some_and(|data| s.probe_answer(source, data))
                    }) => Ok(()),
                    Ok((len, source)) => {
                        let destination = arrival_address(bound, &self.hosts, source);
                        match buf.get(..len) {
                            Some(data) => self.engine.receive(Instant::now(), Protocol::Udp, source, destination, data),
                            None => Ok(()),
                        }
                    }
                    Err(error) if per_datagram(&error) => Ok(()),
                    Err(error) => {
                        tracing::debug!(%error, "udp receive failed");
                        tokio::time::sleep(ERROR_PAUSE).await;
                        Ok(())
                    }
                },
                event = async {
                    match &mut self.tcp {
                        Some(tcp) => tcp.event().await,
                        None => std::future::pending().await,
                    }
                } => self.tcp_event(event),
                () = tokio::time::sleep_until(wake) => self.engine.timeout(Instant::now()),
            };
            if let Err(error) = step {
                return error;
            }
        }
    }

    /// One command; a refused one is the caller's to hear about, not the
    /// session's end.
    async fn command(&mut self, command: Command) -> Result<(), PeerError> {
        if matches!(command, Command::AcceptOffer { .. } | Command::AcceptAnswer { .. })
            && let Some(name) = self.engine.signalling_name().map(str::to_owned)
            && let Some(ip) = crate::client::admit::resolve(&name).await
        {
            self.engine.set_signalling(ip);
        }
        if matches!(command, Command::Offer { .. } | Command::AcceptOffer { .. }) {
            self.gather().await?;
        }
        let now = Instant::now();
        match command {
            Command::Offer { media, reply } => {
                let _ = reply.send(self.engine.offer(&media));
            }
            Command::AcceptOffer { sdp, reply } => {
                let answer = self.engine.accept_offer(&sdp, now);
                self.arm_tcp();
                let _ = reply.send(answer);
            }
            Command::AcceptAnswer { sdp, reply } => {
                let accepted = self.engine.accept_answer(&sdp, now);
                self.arm_tcp();
                let _ = reply.send(accepted);
            }
            Command::Remote(line) => {
                if let Err(error) = self.engine.remote_candidate(&line) {
                    tracing::debug!(%error, "a remote candidate was refused");
                }
            }
        }
        // A relay passes only what it has a permission for.
        if let Some(servers) = &self.servers {
            servers.permit(&self.engine.remotes.take_new()).await;
        }
        Ok(())
    }
}
