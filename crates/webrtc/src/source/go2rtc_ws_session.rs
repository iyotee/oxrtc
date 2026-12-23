//! The session go2rtc's WebSocket dialect hands the driver: an engine session
//! the socket's task shares (it hands the server's candidates to it), and the
//! one thing the socket can add to how the session ends, an `error` the server
//! wrote after it had answered.

use std::sync::Arc;

use oxrtc_core::{
    BoxFuture, CancellationToken, LocalCandidates, PeerDataChannel, PeerError, PeerMedia, PeerSession, PeerStats,
    Talker,
};
use tokio::sync::watch;

use super::dialect::DialectSession;

/// One engine session behind an `Arc`, so that the task of the socket and the
/// driver both reach it.
pub struct Shared(Arc<dyn PeerSession>);

impl Shared {
    pub fn new(session: Arc<dyn PeerSession>) -> Self {
        Self(session)
    }
}

impl PeerSession for Shared {
    fn offer(&self, media: &[PeerMedia]) -> BoxFuture<'static, Result<String, PeerError>> {
        self.0.offer(media)
    }

    fn accept_offer(&self, sdp: &str) -> BoxFuture<'static, Result<String, PeerError>> {
        self.0.accept_offer(sdp)
    }

    fn accept_answer(&self, sdp: &str) -> BoxFuture<'static, Result<(), PeerError>> {
        self.0.accept_answer(sdp)
    }

    fn remote_candidate(&self, line: &str) -> Result<(), PeerError> {
        self.0.remote_candidate(line)
    }

    fn local_candidates(&self) -> LocalCandidates {
        self.0.local_candidates()
    }

    fn connected(&self) -> BoxFuture<'static, Result<(), PeerError>> {
        self.0.connected()
    }

    fn ended(&self) -> BoxFuture<'static, PeerError> {
        self.0.ended()
    }

    fn audio_out(&self) -> Option<Arc<dyn Talker>> {
        self.0.audio_out()
    }

    fn data_channel(&self) -> Option<Arc<dyn PeerDataChannel>> {
        self.0.data_channel()
    }

    fn stats(&self) -> PeerStats {
        self.0.stats()
    }
}

/// A signalled session whose socket may still be open.
pub struct WsSession {
    peer: Shared,
    stop: CancellationToken,
    failure: watch::Receiver<Option<PeerError>>,
}

impl WsSession {
    pub fn new(peer: Shared, stop: CancellationToken, failure: watch::Receiver<Option<PeerError>>) -> Self {
        Self { peer, stop, failure }
    }
}

impl DialectSession for WsSession {
    fn peer(&self) -> &dyn PeerSession {
        &self.peer
    }

    /// Stops the socket's task, which closes the socket within its grace.
    fn close(&self) -> BoxFuture<'static, ()> {
        self.stop.cancel();
        Box::pin(std::future::ready(()))
    }

    /// The engine's own reason, or the server's `error` if it came first.
    fn ended(&self) -> BoxFuture<'static, PeerError> {
        let engine = self.peer.ended();
        let mut failure = self.failure.clone();
        Box::pin(async move {
            let reported = async {
                // The guard is copied out of before anything is awaited again.
                let found = failure.wait_for(Option::is_some).await.map(|error| error.clone());
                match found {
                    Ok(error) => error.unwrap_or_else(|| PeerError::Unreachable("the session failed".to_owned())),
                    // The task ended without a failure: the engine says why.
                    Err(_) => std::future::pending().await,
                }
            };
            tokio::select! {
                reason = engine => reason,
                error = reported => error,
            }
        })
    }
}
