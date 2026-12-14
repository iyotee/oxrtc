//! A WebRTC peer in memory (the `testing` feature): [`FakePeer`] is a
//! [`PeerConnector`] whose sessions follow a script, so the source layer
//! (F29's `whep` and `wsig` streams) and the vendor lanes (F28) are built and
//! tested against the contract of [`crate::peer`] before, and without, the
//! engine in `crates/webrtc/src/client`.
//!
//! What it keeps from the real engine, so a test of a caller means something:
//! the cap on sessions (and its [`PeerError::Busy`] naming the key), a place
//! freed when the session is dropped, the 64 KiB SDP bound, the candidate
//! bounds, one role per session, and the tracks announced before the first
//! frame. What it does not do: any network, any ICE, any DTLS.

// Test support: a check that fails panics, naming what it checked.
#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::channel::ProducerSink;
use crate::driver::BoxFuture;
use crate::frame::Frame;
use crate::media::TrackInfo;
use crate::peer::{
    LocalCandidate, LocalCandidates, MAX_CANDIDATES_PER_MESSAGE, MAX_CANDIDATES_PER_SESSION, MAX_SDP_BYTES, PeerConfig,
    PeerConnector, PeerDataChannel, PeerError, PeerMedia, PeerSession, PeerStats,
};
use crate::talk::Talker;

/// What a [`FakePeer`]'s sessions do.
#[derive(Clone)]
pub struct FakePeerScript {
    /// What [`PeerSession::offer`] returns.
    pub offer_sdp: String,
    /// What [`PeerSession::accept_offer`] returns.
    pub answer_sdp: String,
    /// Lines [`PeerSession::local_candidates`] yields before its end marker.
    pub local_candidates: Vec<String>,
    /// The tracks announced to the sink once negotiated.
    pub tracks: Vec<TrackInfo>,
    /// Frames published once connected, in order.
    pub frames: Vec<Frame>,
    /// How the session ends its connecting: `Ok` connects, an error fails
    /// [`PeerSession::connected`] with it.
    pub connect: Result<(), PeerError>,
    /// How long connecting takes once the negotiation is complete.
    pub connect_delay: Duration,
    /// The speaker [`PeerSession::audio_out`] hands over, if any.
    pub talker: Option<Arc<dyn Talker>>,
}

impl Default for FakePeerScript {
    fn default() -> Self {
        Self {
            offer_sdp: "v=0\r\ns=fake offer\r\n".to_owned(),
            answer_sdp: "v=0\r\ns=fake answer\r\n".to_owned(),
            local_candidates: vec!["candidate:1 1 UDP 2130706431 192.0.2.1 50000 typ host".to_owned()],
            tracks: Vec::new(),
            frames: Vec::new(),
            connect: Ok(()),
            connect_delay: Duration::ZERO,
            talker: None,
        }
    }
}

/// One thing a caller did to a [`FakePeer`], in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeCall {
    /// A session was opened.
    Open,
    /// [`PeerSession::offer`] with these lines.
    Offer(Vec<PeerMedia>),
    /// [`PeerSession::accept_offer`] with this SDP.
    AcceptOffer(String),
    /// [`PeerSession::accept_answer`] with this SDP.
    AcceptAnswer(String),
    /// [`PeerSession::remote_candidate`] with this line.
    RemoteCandidate(String),
    /// The session was dropped.
    Dropped,
}

struct Shared {
    script: FakePeerScript,
    max_sessions: usize,
    live: AtomicUsize,
    log: Mutex<Vec<FakeCall>>,
    configs: Mutex<Vec<PeerConfig>>,
}

impl Shared {
    fn record(&self, call: FakeCall) {
        self.log.lock().unwrap_or_else(PoisonError::into_inner).push(call);
    }
}

/// A [`PeerConnector`] that follows a [`FakePeerScript`].
#[derive(Clone)]
pub struct FakePeer {
    shared: Arc<Shared>,
}

impl FakePeer {
    /// A connector with the default script and the default cap.
    pub fn new() -> Self {
        Self::with_script(FakePeerScript::default())
    }

    /// A connector whose sessions follow `script`.
    pub fn with_script(script: FakePeerScript) -> Self {
        Self {
            shared: Arc::new(Shared {
                script,
                max_sessions: crate::peer::DEFAULT_MAX_PULL_SESSIONS,
                live: AtomicUsize::new(0),
                log: Mutex::new(Vec::new()),
                configs: Mutex::new(Vec::new()),
            }),
        }
    }

    /// The same connector with a different cap on sessions.
    #[must_use]
    pub fn with_max_sessions(self, max_sessions: usize) -> Self {
        let Ok(mut shared) = Arc::try_unwrap(self.shared) else {
            panic!("with_max_sessions is for a connector nothing has opened yet");
        };
        shared.max_sessions = max_sessions;
        Self { shared: Arc::new(shared) }
    }

    /// Everything callers did so far, in order.
    pub fn calls(&self) -> Vec<FakeCall> {
        self.shared.log.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The configs the sessions were opened with, in order.
    pub fn configs(&self) -> Vec<PeerConfig> {
        self.shared.configs.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Sessions open now (opened and not yet dropped).
    pub fn live(&self) -> usize {
        self.shared.live.load(Ordering::SeqCst)
    }
}

impl Default for FakePeer {
    fn default() -> Self {
        Self::new()
    }
}

impl PeerConnector for FakePeer {
    fn open(
        &self,
        config: PeerConfig,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> Result<Box<dyn PeerSession>, PeerError> {
        let shared = &self.shared;
        let reserved =
            shared.live.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < shared.max_sessions).then_some(n + 1));
        if reserved.is_err() {
            return Err(PeerError::Busy(format!(
                "{} pulled sessions are open, the most webrtc.max_pull_sessions allows",
                shared.max_sessions
            )));
        }
        shared.configs.lock().unwrap_or_else(PoisonError::into_inner).push(config);
        shared.record(FakeCall::Open);
        let (candidates_tx, candidates_rx) = mpsc::channel(MAX_CANDIDATES_PER_SESSION + 1);
        for line in shared.script.local_candidates.iter().take(MAX_CANDIDATES_PER_SESSION) {
            // The channel holds every line plus the marker: this cannot fail.
            let _ = candidates_tx.try_send(LocalCandidate::Line(line.clone()));
        }
        let _ = candidates_tx.try_send(LocalCandidate::End);
        let (state_tx, state_rx) = watch::channel(None);
        Ok(Box::new(FakeSession {
            shared: shared.clone(),
            sink,
            cancel: cancel.child_token(),
            candidates: Mutex::new(Some(candidates_rx)),
            state_tx,
            state_rx,
            role: Mutex::new(Role::None),
            remote_candidates: AtomicUsize::new(0),
            published: Arc::new(AtomicUsize::new(0)),
            started: AtomicBool::new(false),
        }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    None,
    Offerer,
    Answerer,
}

struct FakeSession {
    shared: Arc<Shared>,
    sink: ProducerSink,
    cancel: CancellationToken,
    candidates: Mutex<Option<LocalCandidates>>,
    state_tx: watch::Sender<Option<Result<(), PeerError>>>,
    state_rx: watch::Receiver<Option<Result<(), PeerError>>>,
    role: Mutex<Role>,
    remote_candidates: AtomicUsize,
    published: Arc<AtomicUsize>,
    started: AtomicBool,
}

impl FakeSession {
    fn take_role(&self, wanted: Role) -> Result<(), PeerError> {
        let mut role = self.role.lock().unwrap_or_else(PoisonError::into_inner);
        if *role != Role::None && *role != wanted {
            return Err(PeerError::Protocol("this session already took the other role".to_owned()));
        }
        *role = wanted;
        Ok(())
    }

    /// The negotiation is complete: connect, announce the tracks, publish.
    fn start(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let script = self.shared.script.clone();
        let sink = self.sink.clone();
        let cancel = self.cancel.clone();
        let state = self.state_tx.clone();
        let published = self.published.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = cancel.cancelled() => {
                    state.send_replace(Some(Err(PeerError::Unreachable("closed".to_owned()))));
                    return;
                }
                () = tokio::time::sleep(script.connect_delay) => {}
            }
            if let Err(error) = script.connect {
                state.send_replace(Some(Err(error)));
                return;
            }
            if !script.tracks.is_empty() && sink.set_tracks(script.tracks).is_err() {
                state.send_replace(Some(Err(PeerError::Protocol("tracks refused by the sink".to_owned()))));
                return;
            }
            state.send_replace(Some(Ok(())));
            for frame in script.frames {
                if cancel.is_cancelled() || sink.publish(frame).is_err() {
                    return;
                }
                published.fetch_add(1, Ordering::SeqCst);
            }
        });
    }
}

fn check_sdp(sdp: &str) -> Result<(), PeerError> {
    if sdp.len() > MAX_SDP_BYTES {
        return Err(PeerError::Protocol(format!("the SDP is {} bytes, the most is {MAX_SDP_BYTES}", sdp.len())));
    }
    Ok(())
}

impl PeerSession for FakeSession {
    fn offer(&self, media: &[PeerMedia]) -> BoxFuture<'static, Result<String, PeerError>> {
        let result = self.take_role(Role::Offerer).map(|()| {
            self.shared.record(FakeCall::Offer(media.to_vec()));
            self.shared.script.offer_sdp.clone()
        });
        Box::pin(async move { result })
    }

    fn accept_offer(&self, sdp: &str) -> BoxFuture<'static, Result<String, PeerError>> {
        let result = check_sdp(sdp).and_then(|()| self.take_role(Role::Answerer)).map(|()| {
            self.shared.record(FakeCall::AcceptOffer(sdp.to_owned()));
            self.start();
            self.shared.script.answer_sdp.clone()
        });
        Box::pin(async move { result })
    }

    fn accept_answer(&self, sdp: &str) -> BoxFuture<'static, Result<(), PeerError>> {
        let result = check_sdp(sdp).and_then(|()| {
            if *self.role.lock().unwrap_or_else(PoisonError::into_inner) != Role::Offerer {
                return Err(PeerError::Protocol("an answer without an offer".to_owned()));
            }
            self.shared.record(FakeCall::AcceptAnswer(sdp.to_owned()));
            self.start();
            Ok(())
        });
        Box::pin(async move { result })
    }

    fn remote_candidate(&self, line: &str) -> Result<(), PeerError> {
        if line.len() > MAX_SDP_BYTES || line.lines().count() > MAX_CANDIDATES_PER_MESSAGE {
            return Err(PeerError::Protocol("a candidate message past its bound".to_owned()));
        }
        let taken = self.remote_candidates.fetch_add(1, Ordering::SeqCst);
        if taken >= MAX_CANDIDATES_PER_SESSION {
            return Err(PeerError::Protocol(format!(
                "more than {MAX_CANDIDATES_PER_SESSION} candidates in one session"
            )));
        }
        self.shared.record(FakeCall::RemoteCandidate(line.to_owned()));
        Ok(())
    }

    fn local_candidates(&self) -> LocalCandidates {
        let taken = self.candidates.lock().unwrap_or_else(PoisonError::into_inner).take();
        taken.unwrap_or_else(|| mpsc::channel(1).1)
    }

    fn connected(&self) -> BoxFuture<'static, Result<(), PeerError>> {
        let mut state = self.state_rx.clone();
        Box::pin(async move {
            loop {
                if let Some(outcome) = state.borrow_and_update().clone() {
                    return outcome;
                }
                if state.changed().await.is_err() {
                    return Err(PeerError::Unreachable("the session ended".to_owned()));
                }
            }
        })
    }

    fn ended(&self) -> BoxFuture<'static, PeerError> {
        let mut state = self.state_rx.clone();
        let cancel = self.cancel.clone();
        Box::pin(async move {
            loop {
                if let Some(Err(error)) = state.borrow_and_update().clone() {
                    return error;
                }
                tokio::select! {
                    () = cancel.cancelled() => return PeerError::Unreachable("closed".to_owned()),
                    changed = state.changed() => {
                        if changed.is_err() {
                            return PeerError::Unreachable("the session ended".to_owned());
                        }
                    }
                }
            }
        })
    }

    fn audio_out(&self) -> Option<Arc<dyn Talker>> {
        self.shared.script.talker.clone()
    }

    fn data_channel(&self) -> Option<Arc<dyn PeerDataChannel>> {
        None
    }

    fn stats(&self) -> PeerStats {
        PeerStats { packets: self.published.load(Ordering::SeqCst) as u64, ..PeerStats::default() }
    }
}

impl Drop for FakeSession {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.shared.live.fetch_sub(1, Ordering::SeqCst);
        self.shared.record(FakeCall::Dropped);
    }
}
