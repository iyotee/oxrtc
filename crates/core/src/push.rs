//! Outbound pushes: a stream of this server published to a destination.
//!
//! A push is `{stream, destination}`. A protocol crate registers a
//! [`PushDriver`] per scheme in [`crate::Drivers`], beside its source
//! factories, and the hub supervises each push as it supervises a source
//! ([`crate::push_task`]): one task a push, run again after a backoff, listed
//! with its state and its last error ([`PushSnapshot`]), bounded in number
//! ([`PushLimits`]) and stopped one by one ([`crate::Hub::remove_push`]). The
//! core knows no protocol: what a run writes is the driver's.
//!
//! **Who holds the camera.** A driver connects to its destination first and
//! asks for the media then ([`PushSession::subscribe`]): the push is a consumer
//! of the stream (listed, counted in `max_consumers_per_stream`, holding the
//! demand on its sources) while its destination takes it, and a destination
//! that is down does not keep an on-demand camera running.
//!
//! **What a push follows.** Its stream's **name**: replacing the stream's
//! sources changes nothing for it. Removing the stream ends a push added while
//! the server runs; one the configuration declares waits for the name to come
//! back ([`PushOrigin`]).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use thiserror::Error;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::driver::BoxFuture;
use crate::error::{SpecError, SubEnd, SubscribeError};
use crate::spec::SourceSpec;
use crate::stream::{ConsumerTag, Stream};
use crate::subscription::Subscription;
use crate::want::Want;

/// The bounds and the cadence of pushes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PushLimits {
    /// Pushes of one stream (`publish.max_per_stream`).
    pub max_per_stream: usize,
    /// Pushes of the server (`publish.max_total`).
    pub max_total: usize,
    /// The wait before the first retry of a push that failed.
    pub retry_initial: Duration,
    /// The longest wait between two retries.
    pub retry_max: Duration,
    /// How long a driver has to say goodbye to its destination when its push
    /// is stopped, before its run is dropped.
    pub goodbye: Duration,
}

impl Default for PushLimits {
    fn default() -> Self {
        Self {
            max_per_stream: 8,
            max_total: 64,
            retry_initial: Duration::from_millis(500),
            retry_max: Duration::from_secs(30),
            goodbye: Duration::from_secs(2),
        }
    }
}

/// Why a run of a push ended.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PushError {
    /// The destination could not be reached.
    #[error("unreachable: {0}")]
    Unreachable(String),
    /// The destination refused our credentials: retried on the slow
    /// authentication backoff (a service locks an account that insists).
    #[error("authentication refused")]
    Auth,
    /// The destination answered and refused the publication (a bad stream
    /// name, a publisher already there): retried on the declined backoff.
    #[error("refused by the destination: {0}")]
    Rejected(String),
    /// The stream has nothing the destination takes: retried on the declined
    /// backoff.
    #[error("{0}")]
    Media(String),
    /// The stream gave no media (its camera is down, or it is at its consumer
    /// limit).
    #[error("no media from the stream: {0}")]
    NoMedia(String),
    /// The destination spoke the protocol wrongly.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The destination stopped reading.
    #[error("the destination stopped reading")]
    Stalled,
    /// The destination closed the connection.
    #[error("the destination ended the push")]
    Ended,
}

impl From<SubEnd> for PushError {
    fn from(end: SubEnd) -> Self {
        match end {
            SubEnd::Closed => Self::NoMedia("the stream ended".into()),
            SubEnd::NoTracks => Self::NoMedia("no source delivered a wanted track".into()),
        }
    }
}

impl From<SubscribeError> for PushError {
    fn from(error: SubscribeError) -> Self {
        Self::NoMedia(error.to_string())
    }
}

/// Pushes to the destinations of one or more schemes.
pub trait PushDriver: Send + Sync + 'static {
    /// The schemes handled (`rtmp`, `rtmps`...), the first one naming the
    /// protocol in the listings.
    fn schemes(&self) -> &[&'static str];

    /// Why `destination` cannot be used, if it cannot. Must not do I/O: it is
    /// asked when the push is added, so that a bad address is said at once.
    fn check(&self, destination: &SourceSpec) -> Result<(), SpecError> {
        let _ = destination;
        Ok(())
    }

    /// One connection to the destination: connects, says so
    /// ([`PushSession::connected`]), subscribes and writes until the
    /// destination or the stream ends it. It watches
    /// [`PushSession::cancelled`] **first** (`select!` with `biased`), says
    /// goodbye and returns: a push that is stopped sees its subscription end
    /// at the same time. The future is dropped [`PushLimits::goodbye`] later
    /// at the latest.
    fn run(self: Arc<Self>, session: PushSession) -> BoxFuture<'static, Result<(), PushError>>;
}

/// Where a push stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushState {
    /// The configuration declares it and its stream does not exist.
    Waiting,
    /// Its driver is connecting to the destination.
    Connecting,
    /// The destination takes it.
    Sending,
    /// Waiting before the next attempt.
    Retrying,
}

impl PushState {
    /// A one-word name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Connecting => "connecting",
            Self::Sending => "sending",
            Self::Retrying => "retrying",
        }
    }
}

/// Who asked for a push.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOrigin {
    /// The running server (`POST /api/streams?src=&dst=`): ends with its
    /// stream.
    Api,
    /// The configuration (`publish:`): waits for its stream while the stream
    /// does not exist.
    Configured,
}

/// Why a push cannot be added.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PushRefusal {
    /// No driver pushes to this scheme.
    #[error("this server cannot push to {0}: destinations")]
    NoDriver(String),
    /// The destination cannot be used.
    #[error("{0}")]
    Spec(#[from] SpecError),
    /// The name is no stream name.
    #[error("invalid stream name")]
    BadName,
    /// There is no such stream.
    #[error("stream not found")]
    NoStream,
    /// The stream has all the pushes it may have.
    #[error("the stream already has {0} pushes (publish.max_per_stream)")]
    TooManyForStream(usize),
    /// The server has all the pushes it may have.
    #[error("the server already has {0} pushes (publish.max_total)")]
    TooMany(usize),
}

/// One push, as it is listed.
#[derive(Debug, Clone)]
pub struct PushSnapshot {
    /// Unique within the hub, for [`crate::Hub::remove_push`].
    pub id: u64,
    /// The stream pushed.
    pub stream: String,
    /// The destination, redacted.
    pub url: String,
    /// The protocol of the driver (`rtmp`).
    pub protocol: &'static str,
    /// Where it stands.
    pub state: PushState,
    /// Why the last attempt failed, until one is taken again; redacted.
    pub error: Option<String>,
    /// The destination's address as connected, while it takes the push.
    pub remote: Option<String>,
    /// Bytes written to the destination since the push was added.
    pub bytes: u64,
    /// How long the destination has taken the current connection.
    pub uptime: Option<Duration>,
    /// Attempts after the first.
    pub restarts: u64,
    /// Whether the configuration declares it.
    pub configured: bool,
}

#[derive(Debug)]
pub(crate) struct Progress {
    pub(crate) state: PushState,
    pub(crate) error: Option<String>,
    pub(crate) remote: Option<String>,
    /// When the destination took the current connection.
    pub(crate) since: Option<Instant>,
    pub(crate) restarts: u64,
}

/// What a push says of itself, written by its task and its driver.
#[derive(Debug)]
pub(crate) struct PushStatus {
    progress: Mutex<Progress>,
    pub(crate) bytes: AtomicU64,
    /// Taken by its destination, nothing sent yet.
    silent: AtomicBool,
}

impl PushStatus {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            progress: Mutex::new(Progress {
                state: PushState::Connecting,
                error: None,
                remote: None,
                since: None,
                restarts: 0,
            }),
            bytes: AtomicU64::new(0),
            silent: AtomicBool::new(false),
        })
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The push is in `state`, no destination taking it.
    pub(crate) fn set(&self, state: PushState) {
        let mut progress = self.lock();
        progress.state = state;
        progress.since = None;
        progress.remote = None;
    }
}

/// What a driver's run works with.
pub struct PushSession {
    pub(crate) stream: Arc<Stream>,
    pub(crate) destination: SourceSpec,
    pub(crate) protocol: &'static str,
    pub(crate) status: Arc<PushStatus>,
    pub(crate) cancel: CancellationToken,
}

impl std::fmt::Debug for PushSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushSession")
            .field("stream", &self.stream.name())
            .field("destination", &self.destination)
            .finish()
    }
}

impl PushSession {
    /// Where to push. Its [`SourceSpec::expose`] is for the connection only.
    pub fn destination(&self) -> &SourceSpec {
        &self.destination
    }

    /// The stream pushed (for a driver that reads one derived from it).
    pub fn stream(&self) -> &Arc<Stream> {
        &self.stream
    }

    /// Cancelled when the push is stopped, its stream removed, or the server
    /// ends: say goodbye to the destination and return.
    pub fn cancelled(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// The destination took the publication: the push is listed as sending,
    /// its uptime running. Its last error stays until media is sent: a stream
    /// that gives none is not forgotten by a destination that answers.
    pub fn connected(&self, remote: Option<&str>) {
        let mut progress = self.status.lock();
        progress.state = PushState::Sending;
        progress.since = Some(Instant::now());
        progress.remote = remote.map(str::to_owned);
        self.status.silent.store(true, Ordering::Relaxed);
    }

    /// `bytes` more were written to the destination.
    pub fn sent(&self, bytes: u64) {
        self.status.bytes.fetch_add(bytes, Ordering::Relaxed);
        if bytes > 0 && self.status.silent.swap(false, Ordering::Relaxed) {
            self.status.lock().error = None;
        }
    }

    /// Reads the stream: from now to the drop of the subscription the push is
    /// one of the stream's consumers, listed under its protocol with the
    /// destination's address and redacted URL.
    pub async fn subscribe(&self, want: &Want) -> Result<Subscription, PushError> {
        let remote = self.status.lock().remote.clone();
        let mut tag = ConsumerTag::new(self.protocol).with_destination(self.protocol, &self.destination).pooled();
        if let Some(remote) = remote {
            tag = tag.with_remote(remote);
        }
        Ok(self.stream.subscribe(want, tag).await?)
    }
}
