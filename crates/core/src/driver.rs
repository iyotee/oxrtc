//! The contract between the core and the protocol crates that produce media.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::channel::ProducerSink;
use crate::error::SpecError;
use crate::hub::Hub;
use crate::info::SourceDetail;
use crate::local::{Alias, LocalFactory};
use crate::media::{Codec, MediaKind};
use crate::spec::SourceSpec;

/// A boxed, sendable future.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What a source will produce, known without connecting to it.
pub type Declared = Vec<(MediaKind, Codec)>;

/// Why a source run ended.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SourceError {
    /// The peer could not be reached or refused the session.
    #[error("unreachable: {0}")]
    Unreachable(String),
    /// The peer was rejected our credentials.
    #[error("authentication refused")]
    Auth,
    /// The peer answered and turned the request down with a client error (an
    /// HTTP or RTSP 4XX: no such stream, no such track, a method it will not
    /// take): it is up, and asking again at once gets the same answer. Retried
    /// on a slower backoff while the source has not delivered since its demand
    /// began (`Limits::declined_backoff_initial`).
    #[error("declined: {0}")]
    Declined(String),
    /// The peer answered and refused the session with a status that says
    /// neither that our credentials are wrong nor that the stream is missing
    /// (RTSP 453, 461 or a 5XX, HTTP 403, 429 or a 5XX): it is up, and it
    /// rations its sessions or asks to be asked less often. Retried on the
    /// backoff, never on the short cadence of a source that dropped
    /// (`Limits::quick_retry`): an XM camera answers 461 to a session past its
    /// limit and cuts after it (measured on the owner's cameras, 2026-11-05).
    #[error("busy: {0}")]
    Busy(String),
    /// The peer spoke the protocol wrongly.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The source asks for something this build cannot do; retrying will not help.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// No frame arrived within the connect timeout.
    #[error("no media within the connect timeout")]
    NoMedia,
    /// No frame arrived within the stall timeout.
    #[error("no media within the stall timeout")]
    Stalled,
    /// A source that was delivering went silent for longer than its own
    /// cadence allows ([`crate::cadence`]), sooner than its stall timeout.
    #[error(
        "no media for {silent_ms} ms, beyond the {allowed_ms} ms its cadence allows (longest gap {longest_gap_ms} ms)"
    )]
    Silent {
        /// How long it had been silent.
        silent_ms: u64,
        /// The silence its cadence allows ([`crate::cadence`]).
        allowed_ms: u64,
        /// The longest gap it had shown between two frames.
        longest_gap_ms: u64,
    },
    /// The source ended by itself.
    #[error("source ended")]
    Ended,
    /// The core refused what the source published.
    #[error("refused media: {0}")]
    Refused(String),
}

impl SourceError {
    /// Whether reconnecting may help.
    pub fn is_retryable(&self) -> bool {
        !matches!(self, Self::Unsupported(_))
    }
}

/// Runs one source. A driver is built once per stream from its spec and run
/// again at each (re)connection.
pub trait SourceDriver: Send + Sync + 'static {
    /// What the source will produce, when that is known without connecting
    /// (an `ffmpeg:` transcode to H.264 knows its output). `None` makes the
    /// first consumer that needs to know start the source to find out.
    fn declared(&self) -> Option<Declared> {
        None
    }

    /// How long this source may stay silent before it is restarted, when it
    /// differs from [`crate::Limits::stall_timeout`] (a camera URL's
    /// `#timeout=N`). Also stretches the connect timeout to at least this.
    fn stall_timeout(&self) -> Option<std::time::Duration> {
        None
    }

    /// How long the source may take to deliver its first frame, when that is
    /// longer than [`crate::Limits::connect_timeout`] and its stall timeout
    /// (an `ffmpeg:` transcode probes its input, 20 s for a camera that sends
    /// a picture a second, before it encodes one). Past it, the run is
    /// restarted.
    fn start_timeout(&self) -> Option<std::time::Duration> {
        None
    }

    /// Whether the source reads this server itself (another stream, a relay
    /// over the loopback, a transcode of one of its streams). Its failure is
    /// then this server's own answer, which an immediate retry repeats: it is
    /// given up at once, where a camera, which may refuse one connection and
    /// take the next, keeps its chance until the probe deadline.
    fn local(&self) -> bool {
        false
    }

    /// Whether an attempt that fails at once costs nothing but a connection
    /// refused or answered (a protocol client: RTSP, HTTP), so that a source
    /// that dropped may be tried again on a short cadence for a while
    /// ([`crate::Limits::quick_retry`]). Not a driver whose attempt starts a
    /// process (FFmpeg): its refusals keep the backoff.
    fn cheap_attempts(&self) -> bool {
        false
    }

    /// Whether a run of the source is a process of its own that decodes and
    /// encodes (an `ffmpeg:` transcode): the expensive kind, kept running for
    /// [`crate::Limits::transcode_idle_grace`] after its last consumer left
    /// instead of [`crate::Limits::idle_grace`] (D36).
    fn transcodes(&self) -> bool {
        false
    }

    /// The stream of this server whose pictures this source makes again (an
    /// encode of them). What is measured of that stream's pictures and lost
    /// in the encode is read from it: a late keyframe of the camera is a late
    /// picture of the encode, rarely a keyframe of its own (W8).
    fn remakes(&self) -> Option<&str> {
        None
    }

    /// Whether the source is another stream of this hub ([`crate::local`]):
    /// the hub then reads that stream's own sources in its place, resolved at
    /// each selection, and never runs this driver.
    fn alias(&self) -> Option<&Alias> {
        None
    }

    /// The source's speaker, when it has one (an RTSP camera with a
    /// backchannel): reached on demand and never through a running source
    /// ([`crate::talk`]).
    fn talker(&self) -> Option<Arc<dyn crate::talk::Talker>> {
        None
    }

    /// What the source says of its connection right now (its peer, its
    /// transport, its packet counters), polled each time the stream is listed:
    /// a cheap read of what the run keeps, never I/O. `None` when it is not
    /// connected or has nothing to say.
    fn detail(&self) -> Option<SourceDetail> {
        None
    }

    /// Whether the source is **passive**: a client publishes into it
    /// ([`crate::publisher`], taken through [`crate::Ingest`]) and nothing
    /// here runs it. A demand never starts a passive source and no watchdog
    /// judges it; it offers its media only while a client holds it.
    fn passive(&self) -> bool {
        false
    }

    /// Connects and publishes into `sink` until the source ends, fails, or
    /// `cancel` fires. Dropping the returned future must also stop it.
    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>>;
}

/// How many sources may be built one inside the other ([`FactoryCtx::child`]):
/// a `hass:` camera that resolves to an `rtsp:` URL is one level. A chain of
/// resolvers is refused past this, whatever it names.
pub const MAX_CHILD_DEPTH: u8 = 3;

/// What a factory may use to build a driver.
///
/// `Debug` shows the depth and how many sources are above it, never a spec:
/// the chain is kept as hashes so that a resolved address with a password in
/// it cannot reach a log through this type.
#[derive(Debug, Clone)]
pub struct FactoryCtx {
    pub(crate) hub: Weak<Hub>,
    pub(crate) stream: String,
    depth: u8,
    lineage: Vec<u64>,
}

impl FactoryCtx {
    /// A context for building a driver outside [`Hub::upsert`] (a factory's own tests).
    pub fn new(hub: Weak<Hub>, stream: impl Into<String>) -> Self {
        Self { hub, stream: stream.into(), depth: 0, lineage: Vec::new() }
    }

    /// The hub, for sources that read other streams.
    pub fn hub(&self) -> Weak<Hub> {
        self.hub.clone()
    }

    /// The name of the stream the source belongs to.
    pub fn stream_name(&self) -> &str {
        &self.stream
    }

    /// How many sources are built inside this one (0 for a source of a stream).
    pub fn depth(&self) -> u8 {
        self.depth
    }

    /// Builds the driver of another source, for a driver that resolves to a
    /// normal address while it runs (contract C-CHILD): a Home Assistant camera
    /// that is an `rtsp:` URL in a file, a vendor camera whose URL carries a
    /// token that changes. The child is a source like any other - the same
    /// factory, the same checks, `exec:` cannot come out of a file here because
    /// no factory is registered for it - and the parent runs it with its own
    /// sink and its own cancellation, so the child's failure is the parent's
    /// and a cancelled parent cancels it. Call it at each run to follow a
    /// changed address; the child is built without I/O.
    ///
    /// Refused: more than [`MAX_CHILD_DEPTH`] levels, a spec already being built
    /// above this one (a cycle), a `stream:` or any other alias (the hub never
    /// runs one), a scheme with no factory, and a hub that is gone. The errors
    /// name the redacted spec, never its text.
    pub fn child(&self, spec: &SourceSpec) -> Result<Arc<dyn SourceDriver>, SpecError> {
        if self.depth >= MAX_CHILD_DEPTH {
            return Err(SpecError::Invalid(format!(
                "sources nest more than {MAX_CHILD_DEPTH} deep: {} is one too many",
                spec.redacted()
            )));
        }
        let key = lineage_key(spec);
        if self.lineage.contains(&key) {
            return Err(SpecError::Invalid(format!("{} resolves to itself", spec.redacted())));
        }
        let hub = self.hub.upgrade().ok_or_else(|| SpecError::Invalid("the server is stopping".to_owned()))?;
        let mut lineage = self.lineage.clone();
        lineage.push(key);
        let inner = Self { hub: self.hub.clone(), stream: self.stream.clone(), depth: self.depth + 1, lineage };
        let driver = hub.drivers().build(spec, &inner)?;
        if driver.alias().is_some() {
            return Err(SpecError::Invalid(format!(
                "{} reads another stream and cannot be the address of a source",
                spec.redacted()
            )));
        }
        Ok(driver)
    }
}

fn lineage_key(spec: &SourceSpec) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    spec.expose().hash(&mut hasher);
    hasher.finish()
}

/// Builds drivers for one or more schemes.
pub trait SourceFactory: Send + Sync + 'static {
    /// The schemes handled (`rtsp`, `rtsps`...).
    fn schemes(&self) -> &[&'static str];

    /// Builds a driver, or says why the spec is unusable. Must not do I/O.
    fn build(&self, spec: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError>;
}

/// The registry of factories, by scheme. Starts with the built-in `stream:`
/// scheme, which reads another stream of the same hub, and `publisher:`, a
/// source a client publishes into.
#[derive(Clone)]
pub struct Drivers {
    by_scheme: HashMap<String, Arc<dyn SourceFactory>>,
    /// Where a stream can be pushed to, by scheme ([`crate::push`]).
    pushes: HashMap<String, Arc<dyn crate::push::PushDriver>>,
}

impl Default for Drivers {
    fn default() -> Self {
        let mut drivers = Self { by_scheme: HashMap::new(), pushes: HashMap::new() };
        drivers.register(Arc::new(LocalFactory));
        drivers.register(Arc::new(crate::publisher::PublisherFactory));
        drivers
    }
}

impl Drivers {
    /// A registry with the built-in schemes only.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a factory for its schemes, replacing any earlier one.
    pub fn register(&mut self, factory: Arc<dyn SourceFactory>) {
        for scheme in factory.schemes() {
            self.by_scheme.insert(scheme.to_ascii_lowercase(), factory.clone());
        }
    }

    /// Registers a push driver for its schemes, replacing any earlier one.
    pub fn register_push(&mut self, driver: Arc<dyn crate::push::PushDriver>) {
        for scheme in driver.schemes() {
            self.pushes.insert(scheme.to_ascii_lowercase(), driver.clone());
        }
    }

    /// The driver that pushes to destinations of `scheme`.
    pub(crate) fn push_driver(&self, scheme: &str) -> Option<Arc<dyn crate::push::PushDriver>> {
        self.pushes.get(scheme).cloned()
    }

    /// Every scheme a factory is registered for, sorted (`GET /api/schemes`).
    pub fn schemes(&self) -> Vec<String> {
        let mut schemes: Vec<String> = self.by_scheme.keys().cloned().collect();
        schemes.sort_unstable();
        schemes
    }

    /// Whether a scheme has a factory.
    pub fn supports(&self, scheme: &str) -> bool {
        self.by_scheme.contains_key(&scheme.to_ascii_lowercase())
    }

    pub(crate) fn build(&self, spec: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let factory =
            self.by_scheme.get(spec.scheme()).ok_or_else(|| SpecError::UnknownScheme(spec.scheme().to_owned()))?;
        factory.build(spec, ctx)
    }
}
