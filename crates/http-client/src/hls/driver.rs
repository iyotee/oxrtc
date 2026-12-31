//! The HLS source as the core sees it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use oxrtc_core::{
    BoxFuture, CancellationToken, Declared, ProducerSink, SourceDriver, SourceError, SourceSpec, SpecError,
};

use super::{Settings, Shared, run, stall_window};
use crate::{ClientOptions, HttpFactory};

/// Runs one HLS source.
pub(crate) struct HlsDriver {
    factory: HttpFactory,
    spec: SourceSpec,
    url: url::Url,
    settings: Settings,
    timeout: Duration,
    /// What the last run found, for the viewers that ask before this one has.
    declared: Mutex<Option<Declared>>,
    /// The target duration of the last run, in milliseconds.
    target_ms: AtomicU64,
}

impl HlsDriver {
    pub(crate) fn new(
        factory: HttpFactory,
        spec: &SourceSpec,
        url: url::Url,
        timeout: Duration,
    ) -> Result<Self, SpecError> {
        Ok(Self {
            factory,
            spec: spec.clone(),
            url,
            settings: Settings::from_spec(spec)?,
            timeout,
            declared: Mutex::new(None),
            target_ms: AtomicU64::new(0),
        })
    }

    /// One run: a client of its own, so that the connections close with it.
    pub(crate) async fn session(&self, sink: &ProducerSink) -> Result<(), SourceError> {
        let options = ClientOptions { budget: self.factory.budget.clone(), ..ClientOptions::default() };
        let client =
            self.factory.client(&self.spec, options, None).map_err(|e| SourceError::Unsupported(e.to_string()))?;
        let shared = Shared::default();
        let result = run(&client, &self.url, &self.settings, &shared, self.timeout, sink).await;
        if let Some(tracks) = sink.tracks() {
            let found = tracks.iter().map(|t| (t.kind, t.codec)).collect();
            *self.declared.lock().unwrap_or_else(PoisonError::into_inner) = Some(found);
        }
        let target = u64::try_from(shared.target().as_millis()).unwrap_or(u64::MAX);
        if target > 0 {
            self.target_ms.store(target, Ordering::Relaxed);
        }
        result
    }

    /// The target duration the last run saw; ten seconds, the longest in
    /// common use, before any. The core's stall clock is set before a run has
    /// read a playlist, so it is generous: the pacer's, which knows the target,
    /// is the one that ends a run.
    fn target(&self) -> Duration {
        match self.target_ms.load(Ordering::Relaxed) {
            0 => Duration::from_secs(10),
            millis => Duration::from_millis(millis),
        }
    }
}

impl SourceDriver for HlsDriver {
    fn declared(&self) -> Option<Declared> {
        self.declared.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn stall_timeout(&self) -> Option<Duration> {
        Some(stall_window(self.timeout, self.target()))
    }

    /// The master, the media playlist, the init segment and a first segment.
    fn start_timeout(&self) -> Option<Duration> {
        Some(Duration::from_secs(20).saturating_add(self.target().saturating_mul(2)))
    }

    /// A refused attempt is one request answered.
    fn cheap_attempts(&self) -> bool {
        true
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Ok(()),
                result = self.session(&sink) => result,
            }
        })
    }
}
