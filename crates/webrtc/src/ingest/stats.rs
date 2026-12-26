//! What a publisher's session counts, and the listing that reads it
//! ([`WebRtcServer::publishers`](crate::WebRtcServer::publishers)).
//!
//! The session task writes (atomics for the counters it moves per unit, one
//! small lock for what it refreshes once a second), the listing reads without
//! waiting on it. The reception counters are the pulled session's
//! ([`crate::client::stats::Reception`], str0m's statistics event): one
//! implementation of jitter, round trip and requests for both directions.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use oxrtc_core::{Codec, MediaKind};

use crate::client::session::Shared;

/// Where a publisher's session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublisherState {
    /// Answered; ICE and DTLS are not done.
    Connecting,
    /// Connected; no track announced to the stream's readers yet.
    Connected,
    /// Connected and its tracks are announced: media flows to the readers.
    Publishing,
}

impl PublisherState {
    /// The word the listings use.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Publishing => "publishing",
        }
    }
}

/// One media line of a publisher, as it has been received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackStats {
    /// The media line (`0`, `1`...: the offer's order).
    pub mid: String,
    /// Picture or sound.
    pub kind: MediaKind,
    /// What the line carries.
    pub codec: Codec,
    /// RTP packets received, including those that were later repaired.
    pub packets: u64,
    /// Payload bytes received.
    pub bytes: u64,
    /// Packets that never arrived, repairs included: what is missing after
    /// the reordering window and the retransmissions.
    pub lost: u64,
    /// The interarrival jitter, in milliseconds (RFC 3550).
    pub jitter_ms: u64,
    /// The round trip to the publisher, from its receiver reports.
    pub rtt_ms: u64,
    /// Retransmission requests this server sent for the line.
    pub nack: u64,
}

/// One publisher's session, as the API and the metrics list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublisherStats {
    /// The session's number in the server's own count (not the resource id: the id is a capability).
    pub id: u64,
    /// When the offer was answered.
    pub created: SystemTime,
    /// The caller's address, when the route knew it.
    pub remote: Option<SocketAddr>,
    /// What its request said it was, cut at 256 characters.
    pub user_agent: Option<String>,
    /// The stream it publishes into.
    pub stream: String,
    /// Where the session is.
    pub state: PublisherState,
    /// Payload bytes received, rate-dropped ones left out.
    pub bytes: u64,
    /// RTP packets received.
    pub packets: u64,
    /// Packets that never arrived (after the repairs).
    pub lost: u64,
    /// The worst line's jitter, in milliseconds.
    pub jitter_ms: u64,
    /// The worst line's round trip, in milliseconds.
    pub rtt_ms: u64,
    /// Retransmission requests this server sent.
    pub nack: u64,
    /// Picture-loss and full-intra requests this server sent.
    pub pli: u64,
    /// Keyframes published to the stream.
    pub keyframes: u64,
    /// The picture's size (0 until the first keyframe) and its rate over the last second.
    pub width: u32,
    /// See `width`.
    pub height: u32,
    /// Pictures a second published over the last second.
    pub fps: u32,
    /// Bits a second received over the last second.
    pub bitrate_bps: u64,
    /// Units not published: before a keyframe, after a break, over the frame bound or the byte rate.
    pub dropped: u64,
    /// Sender reports that moved a line's dates toward the publisher's clock, and those not believed
    /// (more than 2 s off the arrival dates).
    pub reports_taken: u64,
    /// See `reports_taken`.
    pub reports_refused: u64,
    /// The codecs of the tracks announced to the stream's readers.
    pub codecs: Vec<Codec>,
    /// Each media line, in the order its first unit came.
    pub tracks: Vec<TrackStats>,
}

/// What changes once a second.
#[derive(Default)]
struct Detail {
    codecs: Vec<Codec>,
    tracks: Vec<TrackStats>,
}

/// A publisher's session as the registry holds it.
pub(crate) struct Publication {
    id: u64,
    created: SystemTime,
    remote: Option<SocketAddr>,
    user_agent: Option<String>,
    stream: String,
    /// The reception counters the pulled session keeps too.
    pub(crate) shared: Shared,
    connected: AtomicBool,
    announced: AtomicBool,
    keyframes: AtomicU64,
    dropped: AtomicU64,
    width: AtomicU32,
    height: AtomicU32,
    fps: AtomicU32,
    reports: (AtomicU64, AtomicU64),
    detail: Mutex<Detail>,
}

/// What a once-a-second refresh brings.
pub(crate) struct Refresh {
    pub(crate) keyframes: u64,
    pub(crate) dropped: u64,
    pub(crate) announced: bool,
    pub(crate) size: (u32, u32),
    pub(crate) fps: u32,
    /// Sender reports taken and refused.
    pub(crate) reports: (u64, u64),
    pub(crate) codecs: Vec<Codec>,
    pub(crate) tracks: Vec<TrackStats>,
}

impl Publication {
    pub(crate) fn new(id: u64, remote: Option<SocketAddr>, user_agent: Option<&str>, stream: &str) -> Self {
        Self {
            id,
            created: SystemTime::now(),
            remote,
            user_agent: user_agent.map(|agent| agent.chars().take(256).collect()),
            stream: stream.to_owned(),
            shared: Shared::default(),
            connected: AtomicBool::new(false),
            announced: AtomicBool::new(false),
            keyframes: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            width: AtomicU32::new(0),
            height: AtomicU32::new(0),
            fps: AtomicU32::new(0),
            reports: (AtomicU64::new(0), AtomicU64::new(0)),
            detail: Mutex::new(Detail::default()),
        }
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn connected(&self) {
        self.connected.store(true, Ordering::Relaxed);
    }

    pub(crate) fn refresh(&self, now: Refresh) {
        self.keyframes.store(now.keyframes, Ordering::Relaxed);
        self.dropped.store(now.dropped, Ordering::Relaxed);
        self.announced.store(now.announced, Ordering::Relaxed);
        self.width.store(now.size.0, Ordering::Relaxed);
        self.height.store(now.size.1, Ordering::Relaxed);
        self.fps.store(now.fps, Ordering::Relaxed);
        self.reports.0.store(now.reports.0, Ordering::Relaxed);
        self.reports.1.store(now.reports.1, Ordering::Relaxed);
        let mut detail = self.detail.lock().unwrap_or_else(PoisonError::into_inner);
        detail.codecs = now.codecs;
        detail.tracks = now.tracks;
    }

    pub(crate) fn snapshot(&self) -> PublisherStats {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        let state = match (self.connected.load(Ordering::Relaxed), self.announced.load(Ordering::Relaxed)) {
            (false, _) => PublisherState::Connecting,
            (true, false) => PublisherState::Connected,
            (true, true) => PublisherState::Publishing,
        };
        let detail = self.detail.lock().unwrap_or_else(PoisonError::into_inner);
        let shared = &self.shared;
        PublisherStats {
            id: self.id,
            created: self.created,
            remote: self.remote,
            user_agent: self.user_agent.clone(),
            stream: self.stream.clone(),
            state,
            bytes: load(&shared.bytes),
            packets: load(&shared.packets),
            lost: load(&shared.lost),
            jitter_ms: load(&shared.jitter_ms),
            rtt_ms: load(&shared.rtt_ms),
            nack: load(&shared.nack_sent),
            pli: load(&shared.pli_sent).saturating_add(load(&shared.fir_sent)),
            keyframes: load(&self.keyframes),
            width: self.width.load(Ordering::Relaxed),
            height: self.height.load(Ordering::Relaxed),
            fps: self.fps.load(Ordering::Relaxed),
            bitrate_bps: load(&shared.bitrate_bps),
            dropped: load(&self.dropped),
            reports_taken: load(&self.reports.0),
            reports_refused: load(&self.reports.1),
            codecs: detail.codecs.clone(),
            tracks: detail.tracks.clone(),
        }
    }
}

#[cfg(test)]
#[path = "stats_tests.rs"]
mod tests;
