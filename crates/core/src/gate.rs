//! The gate of a source: what is asked before a source starts and said after
//! it stopped (HKC1, D128).
//!
//! A battery camera, a hub-woken stream and a stream whose address a server
//! answers at each dial need something done in the world before the source
//! can connect. MediaMTX does it with `runOnDemand` (a command) and go2rtc
//! with an `echo:` or `expr:` source; oxrtc does it with a [`SourceGate`], an
//! application's own object (the web-hook engine's, `oxrtc-hooks`), so that
//! this crate stays free of I/O and no command is ever run.
//!
//! The supervisor of a source ([`crate::slot`]) awaits
//! [`SourceGate::before_start`] before each attempt of the source's driver,
//! once the demand is there, and calls [`SourceGate::after_stop`] once the
//! supervisor has ended. [`SourceGate::policy`] replaces, for the readers and
//! the sources of that stream, the probe and first-track timeouts and the idle
//! grace.

use std::sync::Arc;
use std::time::Duration;

use crate::driver::BoxFuture;

/// The longest the supervisor holds an attempt for its gate, whatever the gate
/// says: a gate that never answers cannot hold a source for ever. The gate's
/// own step timeout is shorter (`hooks.gates.*.before_start.timeout_ms`).
pub const MAX_WAIT: Duration = Duration::from_secs(60);

/// What a gate is told about the attempt it is asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateCtx {
    /// The stream the source belongs to.
    pub stream: String,
    /// The source's place in the stream's list, from 0.
    pub source_index: usize,
    /// Failed attempts since the demand began (0 is the first attempt): a
    /// retry wakes again.
    pub attempt: u32,
    /// The text after the first `?` of the source's address, or empty. May
    /// hold a secret: a gate scrubs it before it logs it.
    pub query: String,
}

/// A gate's answer to `before_start`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Start the source.
    Go,
    /// Do not start it: the attempt fails like a refused connection (it is
    /// retried on the backoff). The text is shown to the operator as the
    /// source's last error and holds nothing secret.
    Fail(String),
}

/// What a gate changes for one stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GatePolicy {
    /// Whether the stream has a gate at all: an ungated stream's sources are
    /// started at once and never show `waking`.
    pub gated: bool,
    /// How long a reader waits for the stream's tracks, in place of
    /// [`crate::Limits::probe_timeout`] and
    /// [`crate::Limits::first_track_timeout`] (MediaMTX's
    /// `runOnDemandStartTimeout`).
    pub start_timeout: Option<Duration>,
    /// How long a source of the stream stays up with no reader, in place of
    /// [`crate::Limits::idle_grace`] and its transcode counterpart
    /// (MediaMTX's `runOnDemandCloseAfter`).
    pub close_after: Option<Duration>,
}

/// What an application puts before its sources ([`crate::Hub::set_gate`]).
pub trait SourceGate: Send + Sync + 'static {
    /// Asked before each attempt of a source of a gated stream. The supervisor
    /// drops the future when the demand is gone or the stream closed (the
    /// request must be cancel-safe) and gives it at most [`MAX_WAIT`].
    fn before_start(&self, ctx: GateCtx) -> BoxFuture<'_, Verdict>;

    /// Said once the supervisor of a source that was asked has ended (after
    /// the idle grace, a stream removed, a failure that is not retried).
    /// Fire-and-forget: it returns at once and does its work on its own task.
    fn after_stop(&self, ctx: GateCtx);

    /// What the gate changes for `stream` (default: nothing).
    fn policy(&self, stream: &str) -> GatePolicy;
}

/// A source's tie to its gate, set once by the hub when it builds the slot.
pub(crate) struct GateLink {
    pub(crate) gate: Arc<dyn SourceGate>,
    pub(crate) stream: String,
    pub(crate) index: usize,
    pub(crate) query: String,
}

impl GateLink {
    pub(crate) fn new(gate: Arc<dyn SourceGate>, stream: &str, index: usize, target: &str) -> Self {
        let query = target.split_once('?').map(|(_, query)| query.to_owned()).unwrap_or_default();
        Self { gate, stream: stream.to_owned(), index, query }
    }

    pub(crate) fn policy(&self) -> GatePolicy {
        self.gate.policy(&self.stream)
    }

    pub(crate) fn ctx(&self, attempt: u32) -> GateCtx {
        GateCtx { stream: self.stream.clone(), source_index: self.index, attempt, query: self.query.clone() }
    }
}
