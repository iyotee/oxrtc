//! The driver of an `onvif://` source (`OVB2`): at each run it asks the
//! camera where the stream is, then runs the source that address makes.
//!
//! go2rtc resolves at each connection (`streamOnvif`), so a camera that
//! restarted on another profile token or another RTSP port is found again on
//! the backoff; this driver does the same, and `#resolve=once` keeps the
//! first answer instead. The media path is the inner driver's: this one adds
//! no frame of its own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use oxrtc_core::{BoxFuture, CancellationToken, FactoryCtx, ProducerSink, SourceDetail, SourceDriver, SourceError};

use crate::quirks;
use crate::source::{Delegate, Resolved, Resolver};
use crate::spec::{OnvifTarget, ResolveMode};
use crate::uri;

/// The most one resolve may take, the SOAP deadlines of every step of the
/// ladder included. Past it the run fails and the backoff decides.
pub const RESOLVE_DEADLINE: Duration = Duration::from_secs(45);

/// The inner driver of the last resolve, and the answer it was made from.
struct Kept {
    inner: Arc<dyn SourceDriver>,
    answer: Resolved,
    at: Instant,
}

/// An `onvif://` source.
pub struct OnvifDriver {
    target: OnvifTarget,
    ctx: FactoryCtx,
    resolver: Arc<dyn Resolver>,
    delegate: Arc<dyn Delegate>,
    /// The inner driver of the last resolve: kept for `#resolve=once`, and
    /// asked what the connection is while it runs.
    current: Mutex<Option<Kept>>,
    said_host: AtomicBool,
}

impl OnvifDriver {
    /// A driver for `target`.
    #[must_use]
    pub fn new(target: OnvifTarget, ctx: FactoryCtx, resolver: Arc<dyn Resolver>, delegate: Arc<dyn Delegate>) -> Self {
        Self { target, ctx, resolver, delegate, current: Mutex::new(None), said_host: AtomicBool::new(false) }
    }

    fn current(&self) -> Option<Arc<dyn SourceDriver>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|kept| kept.inner.clone())
    }

    /// The inner driver of the last answer, when that answer may be played
    /// again: not one the camera said holds for a single connection, and not
    /// past its `Timeout` ([`quirks::reusable`]).
    fn reusable(&self) -> Option<Arc<dyn SourceDriver>> {
        let kept = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = kept.as_ref()?;
        quirks::reusable(&kept.answer, kept.at.elapsed()).then(|| kept.inner.clone())
    }

    fn remember(&self, inner: Arc<dyn SourceDriver>, answer: Resolved) {
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = Some(Kept { inner, answer, at: Instant::now() });
    }

    /// The inner driver for this run: the kept one under `#resolve=once`,
    /// else one built from a fresh answer of the camera. `None` when
    /// `cancel` fired first.
    async fn inner(&self, cancel: &CancellationToken) -> Result<Option<Arc<dyn SourceDriver>>, SourceError> {
        if self.target.resolve == ResolveMode::Once
            && let Some(kept) = self.reusable()
        {
            return Ok(Some(kept));
        }
        let asked = tokio::time::timeout(RESOLVE_DEADLINE, self.resolver.resolve(&self.target, cancel));
        let answered = tokio::select! {
            () = cancel.cancelled() => return Ok(None),
            answered = asked => answered
                .map_err(|_| SourceError::Unreachable("the camera did not answer the request for its stream address".into()))??,
        };
        let finished = uri::finish(&self.target, &answered)?;
        if finished.host_replaced && !self.said_host.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                stream = self.ctx.stream_name(),
                device = %self.target.device_url().host_str().unwrap_or_default(),
                "stream URI named another host: the device's own is used (#host=keep trusts the camera's)"
            );
        }
        tracing::debug!(stream = self.ctx.stream_name(), source = %finished.spec.redacted(), "onvif resolved");
        let inner = self
            .delegate
            .build(&finished.spec, &self.ctx)
            .map_err(|e| SourceError::Protocol(format!("the camera's stream address cannot be played: {e}")))?;
        self.remember(inner.clone(), answered);
        Ok(Some(inner))
    }
}

impl SourceDriver for OnvifDriver {
    fn stall_timeout(&self) -> Option<Duration> {
        self.target.timeout
    }

    fn cheap_attempts(&self) -> bool {
        true
    }

    fn detail(&self) -> Option<SourceDetail> {
        self.current().and_then(|inner| inner.detail())
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            match self.inner(&cancel).await? {
                Some(inner) => inner.run(sink, cancel).await,
                None => Ok(()),
            }
        })
    }
}
