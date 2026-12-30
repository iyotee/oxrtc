//! The handle a source driver holds of a pulled session: a
//! [`PeerSession`] whose every method is a message to the task that owns the
//! `Rtc` and its socket ([`super::io`]).

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use oxrtc_core::peer::MAX_CANDIDATES_PER_SESSION;
use oxrtc_core::{
    BoxFuture, CancellationToken, LocalCandidates, PeerDataChannel, PeerError, PeerMedia, PeerSession, PeerStats,
    Talker,
};
use tokio::sync::{mpsc, oneshot, watch};

use super::limits::Slot;
use super::offer::remote_lines;

/// Commands waiting for the task: signalling is a few messages and trickle a
/// few more; a driver that sends more than this without waiting is refused.
pub(crate) const COMMAND_QUEUE: usize = 32;

/// What the task counts and the handle reads without I/O.
#[derive(Default)]
pub(crate) struct Shared {
    pub(crate) packets: AtomicU64,
    pub(crate) bytes: AtomicU64,
    pub(crate) lost: AtomicU64,
    pub(crate) pli_sent: AtomicU64,
    pub(crate) fir_sent: AtomicU64,
    pub(crate) nack_sent: AtomicU64,
    pub(crate) jitter_ms: AtomicU64,
    pub(crate) rtt_ms: AtomicU64,
    pub(crate) bitrate_bps: AtomicU64,
    pub(crate) candidates_refused: AtomicU64,
    /// The address of the selected pair and how it is carried (`udp`, `tcp`,
    /// `relay`).
    pub(crate) peer: Mutex<Option<(SocketAddr, &'static str)>>,
}

pub(crate) enum Command {
    Offer { media: Vec<PeerMedia>, reply: oneshot::Sender<Result<String, PeerError>> },
    AcceptOffer { sdp: String, reply: oneshot::Sender<Result<String, PeerError>> },
    AcceptAnswer { sdp: String, reply: oneshot::Sender<Result<(), PeerError>> },
    Remote(String),
}

pub(crate) struct ClientSession {
    pub(crate) _slot: Slot,
    pub(crate) commands: mpsc::Sender<Command>,
    pub(crate) candidates: Mutex<Option<LocalCandidates>>,
    pub(crate) connected: watch::Receiver<Option<Result<(), PeerError>>>,
    pub(crate) ended: watch::Receiver<Option<PeerError>>,
    pub(crate) shared: Arc<Shared>,
    pub(crate) cancel: CancellationToken,
    pub(crate) remote_candidates: AtomicUsize,
}

fn gone() -> PeerError {
    PeerError::Unreachable("the session ended".to_owned())
}

async fn ask<T>(
    commands: mpsc::Sender<Command>,
    command: impl FnOnce(oneshot::Sender<Result<T, PeerError>>) -> Command,
) -> Result<T, PeerError> {
    let (reply, answer) = oneshot::channel();
    commands.send(command(reply)).await.map_err(|_| gone())?;
    answer.await.map_err(|_| gone())?
}

impl PeerSession for ClientSession {
    fn offer(&self, media: &[PeerMedia]) -> BoxFuture<'static, Result<String, PeerError>> {
        let (commands, media) = (self.commands.clone(), media.to_vec());
        Box::pin(ask(commands, move |reply| Command::Offer { media, reply }))
    }

    fn accept_offer(&self, sdp: &str) -> BoxFuture<'static, Result<String, PeerError>> {
        let (commands, sdp) = (self.commands.clone(), sdp.to_owned());
        Box::pin(ask(commands, move |reply| Command::AcceptOffer { sdp, reply }))
    }

    fn accept_answer(&self, sdp: &str) -> BoxFuture<'static, Result<(), PeerError>> {
        let (commands, sdp) = (self.commands.clone(), sdp.to_owned());
        Box::pin(ask(commands, move |reply| Command::AcceptAnswer { sdp, reply }))
    }

    fn remote_candidate(&self, line: &str) -> Result<(), PeerError> {
        let count = remote_lines(line)?.len();
        let taken = self.remote_candidates.fetch_add(count, Ordering::SeqCst);
        if taken + count > MAX_CANDIDATES_PER_SESSION {
            return Err(PeerError::Protocol(format!(
                "more than {MAX_CANDIDATES_PER_SESSION} candidates in one session"
            )));
        }
        self.commands
            .try_send(Command::Remote(line.to_owned()))
            .map_err(|_| PeerError::Busy("too many messages waiting for the session".to_owned()))
    }

    fn local_candidates(&self) -> LocalCandidates {
        let taken = self.candidates.lock().unwrap_or_else(PoisonError::into_inner).take();
        taken.unwrap_or_else(|| mpsc::channel(1).1)
    }

    fn connected(&self) -> BoxFuture<'static, Result<(), PeerError>> {
        let mut state = self.connected.clone();
        Box::pin(async move {
            loop {
                if let Some(outcome) = state.borrow_and_update().clone() {
                    return outcome;
                }
                if state.changed().await.is_err() {
                    return Err(gone());
                }
            }
        })
    }

    fn ended(&self) -> BoxFuture<'static, PeerError> {
        let mut state = self.ended.clone();
        Box::pin(async move {
            loop {
                if let Some(reason) = state.borrow_and_update().clone() {
                    return reason;
                }
                if state.changed().await.is_err() {
                    return gone();
                }
            }
        })
    }

    fn audio_out(&self) -> Option<Arc<dyn Talker>> {
        None
    }

    fn data_channel(&self) -> Option<Arc<dyn PeerDataChannel>> {
        None
    }

    fn stats(&self) -> PeerStats {
        let shared = &self.shared;
        let peer = *shared.peer.lock().unwrap_or_else(PoisonError::into_inner);
        PeerStats {
            transport: peer.map(|(_, transport)| transport.to_owned()),
            peer: peer.map(|(addr, _)| addr.to_string()),
            packets: shared.packets.load(Ordering::Relaxed),
            bytes: shared.bytes.load(Ordering::Relaxed),
            lost: shared.lost.load(Ordering::Relaxed),
            pli_sent: shared.pli_sent.load(Ordering::Relaxed),
            fir_sent: shared.fir_sent.load(Ordering::Relaxed),
            nack_sent: shared.nack_sent.load(Ordering::Relaxed),
            jitter_ms: shared.jitter_ms.load(Ordering::Relaxed),
            rtt_ms: shared.rtt_ms.load(Ordering::Relaxed),
            bitrate_bps: shared.bitrate_bps.load(Ordering::Relaxed),
            candidates_refused: shared.candidates_refused.load(Ordering::Relaxed),
        }
    }
}

impl Drop for ClientSession {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
