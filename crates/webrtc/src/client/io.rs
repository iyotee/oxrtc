//! The task of one pulled session: it owns the engine and the session's own
//! UDP socket, and turns commands, datagrams and timers into calls on the
//! engine. One task, one socket, one `Rtc`; it ends when the session is
//! dropped, cancelled, closed by the peer or timed out, and then the socket
//! and the place are free.
//!
//! The clock is read again at every wake and given to str0m with whatever
//! woke the task (R48: a clock left at the previous wake makes the DTLS
//! stack resend its flight).

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use oxrtc_core::{CancellationToken, KeyframeRequests, PeerError};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};

use super::engine::Engine;
use super::session::Command;
use crate::candidates::arrival_address;
use crate::socket::{ERROR_PAUSE, RECV_BUFFER, per_datagram};

pub(crate) struct Task {
    pub(crate) engine: Engine,
    pub(crate) commands: mpsc::Receiver<Command>,
    pub(crate) socket: UdpSocket,
    pub(crate) hosts: Vec<SocketAddr>,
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
        for transmit in self.engine.out.drain(..) {
            if transmit.proto != str0m::net::Protocol::Udp {
                continue;
            }
            if let Err(error) = self.socket.send_to(&transmit.contents, transmit.destination).await {
                tracing::debug!(%error, destination = %transmit.destination, "udp send failed");
            }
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
            let wake = tokio::time::Instant::from_std(next.map_or(now + IDLE, |at| at.max(now)));
            let step = tokio::select! {
                biased;
                () = self.cancel.cancelled() => return PeerError::Unreachable("closed".to_owned()),
                command = self.commands.recv() => match command {
                    Some(command) => self.command(command).await,
                    None => return PeerError::Unreachable("the session was dropped".to_owned()),
                },
                Some(()) = self.requests.next() => {
                    self.engine.want_pictures(Instant::now(), true);
                    Ok(())
                },
                received = self.socket.recv_from(&mut buf) => match received {
                    Ok((len, source)) => {
                        let destination = arrival_address(bound, &self.hosts, source);
                        match buf.get(..len) {
                            Some(data) => self.engine.receive(Instant::now(), source, destination, data),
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
        let now = Instant::now();
        match command {
            Command::Offer { media, reply } => {
                let _ = reply.send(self.engine.offer(&media));
            }
            Command::AcceptOffer { sdp, reply } => {
                let _ = reply.send(self.engine.accept_offer(&sdp, now));
            }
            Command::AcceptAnswer { sdp, reply } => {
                let _ = reply.send(self.engine.accept_answer(&sdp, now));
            }
            Command::Remote(line) => {
                if let Err(error) = self.engine.remote_candidate(&line) {
                    tracing::debug!(%error, "a remote candidate was refused");
                }
            }
        }
        Ok(())
    }
}
