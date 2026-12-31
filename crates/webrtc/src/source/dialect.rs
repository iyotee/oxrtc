//! The dialects of a pulled WebRTC source: how the SDP offer and answer of one
//! kind of peer travel (F29 WH1).
//!
//! The media engine is one thing ([`oxrtc_core::PeerSession`]); the way a peer
//! is asked for its stream is many. go2rtc's `webrtc:` source has eight, and
//! MediaMTX's `whep://` is one of them: a WHEP request over HTTP, go2rtc's own
//! WebSocket, Amazon Kinesis, the docker-wyze-bridge, OpenIPC, SwitchBot,
//! Milestone XProtect and Creality printers. A [`Dialect`] owns the signalling
//! of one of them and nothing else: it opens the session on the connector it
//! is given, runs the exchange, and hands back a [`DialectSession`] that the
//! driver supervises.
//!
//! The registry is keyed by what a source's text says before anything is
//! dialled: the signalling transport its URL names (`http` or `ws`) and the
//! `#format=` fragment, exactly the pair go2rtc's `streamsHandler` dispatches
//! on. A stream of the programme adds its dialects with one
//! [`DialectRegistry::register`] line and its own file, and edits no other.
//!
//! Nothing here does I/O or runs a task: a dialect does, when asked to
//! connect.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use oxrtc_core::{BoxFuture, CancellationToken, PeerConfig, PeerConnector, PeerError, PeerSession, ProducerSink};

use super::spec::PullOptions;

/// How a source's signalling travels, as its URL says: the scheme
/// go2rtc's `streamsHandler` switches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Signalling {
    /// `http://` and `https://` (and MediaMTX's `whep://` and `wheps://`).
    Http,
    /// `ws://` and `wss://`.
    Ws,
}

impl Signalling {
    /// Its name in the API (`http`, `ws`): the first half of go2rtc's
    /// `http+udp` protocol word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Ws => "ws",
        }
    }
}

/// What picks a dialect: the signalling transport and the `#format=`, `None`
/// for the default one of that transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DialectKey {
    /// `http` or `ws`.
    pub signalling: Signalling,
    /// The `#format=` value of a vendor's dialect; `None` for the plain one
    /// (WHEP over HTTP, go2rtc's WebSocket).
    pub format: Option<&'static str>,
}

impl DialectKey {
    /// The default dialect of a transport.
    pub const fn plain(signalling: Signalling) -> Self {
        Self { signalling, format: None }
    }

    /// A vendor's dialect.
    pub const fn vendor(signalling: Signalling, format: &'static str) -> Self {
        Self { signalling, format: Some(format) }
    }
}

impl fmt::Display for DialectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.format {
            Some(format) => write!(f, "{}#format={format}", self.signalling.as_str()),
            None => f.write_str(self.signalling.as_str()),
        }
    }
}

/// The `#format=` values go2rtc 1.9.15 dispatches on, with the signalling each
/// belongs to and the step of F29 that builds it. A format that is named here
/// and has no dialect registered is refused with that step (never played as
/// something else, which is what go2rtc does with an unknown one).
pub(crate) const FORMATS: [(&str, Signalling, &str); 6] = [
    ("kinesis", Signalling::Ws, "WS3"),
    ("openipc", Signalling::Ws, "WS5"),
    ("switchbot", Signalling::Ws, "WS5"),
    ("milestone", Signalling::Http, "WH3"),
    ("creality", Signalling::Http, "WH3"),
    ("wyze", Signalling::Http, "WS6"),
];

/// What a dialect is given to connect.
pub struct DialectRequest {
    /// The signalling address with its real scheme (`http`, `https`, `ws`,
    /// `wss`): `whep://` and `wheps://` are already `http` and `https`. May
    /// hold a credential: never log it, only [`Self::redacted`].
    pub url: String,
    /// The source's options.
    pub options: PullOptions,
    /// What the session is opened with: servers, policy, timeouts, filters.
    pub config: PeerConfig,
    /// Where the session publishes what it receives.
    pub sink: ProducerSink,
    /// Fires when the source is stopped. A dialect opens its session with a
    /// **child** of it: an engine session cancels the token it was given when
    /// it ends, and that must not stop the source.
    pub cancel: CancellationToken,
}

impl DialectRequest {
    /// The address with its credentials and secret query values hidden.
    pub fn redacted(&self) -> String {
        // The address no longer says `webrtc:`, which is what tells the
        // redaction that a signed query (`X-Amz-Signature`...) is a secret.
        let shown = oxrtc_core::spec::redact(&format!("webrtc:{}", self.url));
        shown.strip_prefix("webrtc:").map_or_else(|| shown.clone(), str::to_owned)
    }
}

impl fmt::Debug for DialectRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DialectRequest").field("url", &self.redacted()).finish_non_exhaustive()
    }
}

/// A signalled session: what a dialect hands back once the exchange is done
/// and the media is on its way. The driver waits for it to connect, lists its
/// numbers, and closes it.
pub trait DialectSession: Send + Sync + 'static {
    /// The media engine underneath.
    fn peer(&self) -> &dyn PeerSession;

    /// Ends the session at the peer (WHEP's `DELETE` of the resource): called
    /// once, bounded by the driver at [`CLOSE_BOUND`]. Never an error: a peer
    /// that is gone has nothing to close.
    fn close(&self) -> BoxFuture<'static, ()>;

    /// Resolves with the reason once the session is over, whether it never
    /// connected or dropped after it. A dialect backed by the engine returns
    /// the engine's own; one with nothing to say stays pending, and the
    /// source's stall timeout ends it.
    fn ended(&self) -> BoxFuture<'static, PeerError>;
}

/// How long the driver gives a dialect's [`DialectSession::close`].
pub const CLOSE_BOUND: std::time::Duration = std::time::Duration::from_secs(2);

/// The usual [`DialectSession`]: an engine session and the one action that
/// ends it at the peer (a `DELETE` of the WHEP resource, a WebSocket close),
/// run once however many times [`DialectSession::close`] is called.
pub struct Signalled {
    peer: Box<dyn PeerSession>,
    closer: Mutex<Option<BoxFuture<'static, ()>>>,
}

impl Signalled {
    /// A session whose end at the peer is `close`.
    pub fn new(peer: Box<dyn PeerSession>, close: impl Future<Output = ()> + Send + 'static) -> Self {
        Self { peer, closer: Mutex::new(Some(Box::pin(close))) }
    }

    /// A session with nothing to tell the peer on close.
    pub fn without_close(peer: Box<dyn PeerSession>) -> Self {
        Self::new(peer, std::future::ready(()))
    }
}

impl DialectSession for Signalled {
    fn peer(&self) -> &dyn PeerSession {
        self.peer.as_ref()
    }

    fn close(&self) -> BoxFuture<'static, ()> {
        let closer = self.closer.lock().unwrap_or_else(PoisonError::into_inner).take();
        closer.unwrap_or_else(|| Box::pin(std::future::ready(())))
    }

    /// The engine's own: why the session is over.
    fn ended(&self) -> BoxFuture<'static, PeerError> {
        self.peer.ended()
    }
}

/// One way of signalling a pulled WebRTC session.
pub trait Dialect: Send + Sync + 'static {
    /// Its name in a message (`whep`, `go2rtc-ws`, `milestone`).
    fn name(&self) -> &'static str;

    /// The fragments this dialect reads besides the common ones, so that a
    /// source naming them is accepted and any other unknown one refused.
    fn fragments(&self) -> &'static [&'static str] {
        &[]
    }

    /// Whether the options are usable by this dialect, said at build, before
    /// anything is dialled (a required fragment missing, a value out of
    /// range). Must not do I/O.
    fn validate(&self, _options: &PullOptions) -> Result<(), oxrtc_core::SpecError> {
        Ok(())
    }

    /// Opens a session on `connector`, runs the exchange and returns it
    /// signalled, not yet connected. A failure is classed as every pulled
    /// source's is ([`PeerError`]).
    fn connect(
        &self,
        request: DialectRequest,
        connector: Arc<dyn PeerConnector>,
    ) -> BoxFuture<'static, Result<Arc<dyn DialectSession>, PeerError>>;
}

/// A dialect that is not built yet: accepted where the grammar is, refused
/// when it must connect, with the step that brings it. Registered for the two
/// plain dialects by [`DialectRegistry::standard`] until their steps land.
pub struct Pending {
    name: &'static str,
    step: &'static str,
}

impl Pending {
    /// A placeholder named `name`, built by `step`.
    pub const fn new(name: &'static str, step: &'static str) -> Self {
        Self { name, step }
    }
}

impl Dialect for Pending {
    fn name(&self) -> &'static str {
        self.name
    }

    fn connect(
        &self,
        _request: DialectRequest,
        _connector: Arc<dyn PeerConnector>,
    ) -> BoxFuture<'static, Result<Arc<dyn DialectSession>, PeerError>> {
        let message =
            format!("the {} signalling is built by step {} of F29 and is not in this build", self.name, self.step);
        Box::pin(async move { Err(PeerError::Unsupported(message)) })
    }
}

/// The dialects a source factory can use, by [`DialectKey`].
#[derive(Clone, Default)]
pub struct DialectRegistry {
    by_key: HashMap<DialectKey, Arc<dyn Dialect>>,
}

impl DialectRegistry {
    /// No dialect at all: for a test that registers its own.
    pub fn empty() -> Self {
        Self::default()
    }

    /// What this build has: WHEP, go2rtc's WebSocket, Amazon Kinesis, Creality's and Milestone's. The step that builds a
    /// dialect adds its line here.
    pub fn standard() -> Self {
        let mut registry = Self::empty();
        registry.register(DialectKey::plain(Signalling::Http), Arc::new(super::whep::Whep));
        registry.register(DialectKey::plain(Signalling::Ws), Arc::new(super::go2rtc_ws::Go2rtcWs));
        registry.register(DialectKey::vendor(Signalling::Ws, "kinesis"), Arc::new(super::kinesis::KinesisViewer));
        registry.register(DialectKey::vendor(Signalling::Http, "creality"), Arc::new(super::creality::Creality));
        registry.register(DialectKey::vendor(Signalling::Http, "milestone"), Arc::new(super::milestone::Milestone));
        registry
    }

    /// Registers `dialect` under `key`, replacing any earlier one.
    pub fn register(&mut self, key: DialectKey, dialect: Arc<dyn Dialect>) {
        self.by_key.insert(key, dialect);
    }

    /// The dialect of `key`, if one is registered.
    pub fn get(&self, key: DialectKey) -> Option<Arc<dyn Dialect>> {
        self.by_key.get(&key).cloned()
    }

    /// Every extra fragment name any registered dialect reads, sorted.
    pub fn fragments(&self) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = self.by_key.values().flat_map(|d| d.fragments().iter().copied()).collect();
        names.sort_unstable();
        names.dedup();
        names
    }
}

#[cfg(test)]
#[path = "dialect_tests.rs"]
mod tests;
