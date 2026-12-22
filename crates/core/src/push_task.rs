//! The supervision of one push: run it, say how it ended, wait, run it again.
//!
//! The waits are the sources' own ([`crate::retry`]), with the ceiling of
//! [`crate::push::PushLimits::retry_max`]: a quick first retry, then doubling
//! with jitter; refused credentials on the authentication backoff; a refused
//! publication, and a stream the destination cannot take, on the declined one.
//! A run that sent media to a destination that held it for
//! [`crate::Limits::healthy_after`] starts them over. go2rtc 1.9.15 starts a push again every 5 s whatever the destination
//! answered, and gives it up for good when its stream gives it no media (D87).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use crate::driver::SourceError;
use crate::hub::Hub;
use crate::limits::Limits;
use crate::push::{PushError, PushSession, PushState};
use crate::push_registry::PushEntry;
use crate::retry::{Retry, RunEnd};
use crate::stream::Stream;

/// The stream of the push, waiting for it if the push is configured. `None`
/// ends the push: it was stopped, its hub is gone, or it was added to a stream
/// that no longer exists.
async fn stream_of(hub: &Weak<Hub>, appeared: &mut watch::Receiver<u64>, entry: &PushEntry) -> Option<Arc<Stream>> {
    loop {
        if entry.cancel.is_cancelled() {
            return None;
        }
        appeared.borrow_and_update();
        {
            let hub = hub.upgrade()?;
            if let Some(stream) = hub.get(&entry.stream).filter(|stream| !stream.is_closed()) {
                return Some(stream);
            }
            if !entry.configured.load(Ordering::Relaxed) {
                if hub.remove_push(entry.id) {
                    tracing::info!(stream = %entry.stream, push = entry.id, "push: ended with its stream");
                }
                return None;
            }
        }
        entry.status.set(PushState::Waiting);
        tokio::select! {
            () = entry.cancel.cancelled() => return None,
            changed = appeared.changed() => changed.ok()?,
        }
    }
}

/// One run of the driver, and how long the destination had taken it when it
/// ended, if media was sent to it. A push that is stopped, or whose stream is removed, gives the driver
/// the goodbye time and has no error.
async fn run(entry: &PushEntry, stream: Arc<Stream>, goodbye: Duration) -> (Option<PushError>, Option<Duration>) {
    let cancel = entry.cancel.child_token();
    let closed = stream.closed_token();
    entry.status.set(PushState::Connecting);
    let session = PushSession {
        stream,
        destination: entry.destination.clone(),
        protocol: entry.protocol,
        status: entry.status.clone(),
        cancel: cancel.clone(),
    };
    let sent = entry.status.bytes.load(Ordering::Relaxed);
    let mut running = entry.driver.clone().run(session);
    let ended = tokio::select! {
        biased;
        () = entry.cancel.cancelled() => None,
        () = closed.cancelled() => None,
        ended = &mut running => Some(ended),
    };
    let error = match ended {
        Some(ended) => Some(ended.err().unwrap_or(PushError::Ended)),
        None => {
            cancel.cancel();
            let _ = tokio::time::timeout(goodbye, running).await;
            None
        }
    };
    let delivered = entry.status.bytes.load(Ordering::Relaxed) > sent;
    let taken = entry.status.lock().since.filter(|_| delivered).map(|since| since.elapsed());
    (error, taken)
}

/// The delay before the attempt that follows a run ending with `error`.
fn delay(retry: &mut Retry, error: &PushError, healthy: bool, ran: Duration) -> Duration {
    if healthy {
        retry.reset();
    }
    let said = error.to_string();
    let as_source = match error {
        PushError::Auth => SourceError::Auth,
        PushError::Rejected(_) | PushError::Media(_) => SourceError::Declined(said),
        _ => SourceError::Ended,
    };
    // Never "delivered before": a destination that refuses after it took the
    // push is asked on the slow schedule all the same.
    retry.delay(&as_source, RunEnd { delivered: false, healthy: false, ever_delivered: false, ran })
}

/// Supervises one push until it is stopped.
pub(crate) async fn supervise(hub: Weak<Hub>, mut appeared: watch::Receiver<u64>, entry: Arc<PushEntry>) {
    let Some(limits) = hub.upgrade().map(|hub| hub.limits().clone()) else { return };
    let push = limits.push;
    let waits = Limits { backoff_initial: push.retry_initial, backoff_max: push.retry_max, ..(*limits).clone() };
    let mut retry = Retry::new(&waits, false);
    let mut attempts = 0u64;
    let mut said = None;
    while let Some(stream) = stream_of(&hub, &mut appeared, &entry).await {
        let closed = stream.closed_token();
        entry.status.lock().restarts = attempts;
        attempts += 1;
        let started = Instant::now();
        let (error, taken) = run(&entry, stream, push.goodbye).await;
        let Some(error) = error else {
            // Stopped, or the stream went: a stream made again starts afresh.
            retry = Retry::new(&waits, false);
            continue;
        };
        let healthy = taken.is_some_and(|taken| taken >= limits.healthy_after);
        let wait = delay(&mut retry, &error, healthy, started.elapsed());
        let error = crate::secrets::scrub(&error.to_string(), &entry.destination);
        {
            let mut progress = entry.status.lock();
            progress.state = PushState::Retrying;
            progress.since = None;
            progress.remote = None;
            progress.error = Some(error.clone());
        }
        // One warning per distinct reason; a destination down for a night is
        // not a line every half minute.
        if said.as_ref() != Some(&error) || healthy {
            tracing::warn!(stream = %entry.stream, push = entry.id, destination = %entry.destination,
                "push: {error}; trying again in {wait:?}");
            said = Some(error);
        } else {
            tracing::debug!(stream = %entry.stream, push = entry.id, "push: {error}; trying again in {wait:?}");
        }
        tokio::select! {
            () = entry.cancel.cancelled() => return,
            () = closed.cancelled() => {}
            () = tokio::time::sleep(wait) => {}
        }
    }
}
