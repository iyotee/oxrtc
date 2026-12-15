//! The task that owns the [`Engine`] for the life of one [`crate::App`]:
//! `POST /api/reload` (through the channel [`oxrtc_api::ReloadHandle`] holds
//! the sending end of) and SIGHUP on Unix both end up here, one reload at a
//! time, each recorded for `GET /api/reload` and logged on one line.

use std::sync::{Arc, Mutex, PoisonError};

use oxrtc_api::{ReloadAsk, ReloadHandle, ReloadReport};
use oxrtc_core::CancellationToken;
use tokio::sync::mpsc::Receiver;

use super::{Engine, Trigger};

/// How many key paths one log line names before it says how many more.
const LOGGED_KEYS: usize = 8;

/// Waits for SIGHUP, forever on a platform that has none (Windows has
/// `POST /api/reload` and the `--reload` of `F22LD5`).
#[cfg(unix)]
async fn hangup(signal: &mut Option<tokio::signal::unix::Signal>) {
    match signal {
        Some(signal) => {
            signal.recv().await;
        }
        None => std::future::pending::<()>().await,
    }
}

#[cfg(not(unix))]
async fn hangup(_: &mut Option<()>) {
    std::future::pending::<()>().await;
}

/// Runs reloads until `cancel`. `asks`: what `POST /api/reload` sends;
/// `handle`: where every report is recorded.
pub async fn serve(engine: Engine, mut asks: Receiver<ReloadAsk>, handle: ReloadHandle, cancel: CancellationToken) {
    let engine = Arc::new(Mutex::new(engine));
    #[cfg(unix)]
    let mut sighup = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()) {
        Ok(signal) => Some(signal),
        Err(error) => {
            tracing::warn!("reload: cannot listen for SIGHUP: {error}");
            None
        }
    };
    #[cfg(not(unix))]
    let mut sighup: Option<()> = None;
    loop {
        let (trigger, check, reply) = tokio::select! {
            () = cancel.cancelled() => return,
            () = hangup(&mut sighup) => (Trigger::Signal, false, None),
            ask = asks.recv() => match ask {
                Some(ReloadAsk { check, reply }) => (Trigger::Api, check, Some(reply)),
                None => return,
            },
        };
        let run = engine.clone();
        let report = match tokio::task::spawn_blocking(move || {
            run.lock().unwrap_or_else(PoisonError::into_inner).run(trigger, check)
        })
        .await
        {
            Ok(report) => report,
            Err(error) => {
                tracing::error!("reload: the engine panicked: {error}");
                return;
            }
        };
        tracing::info!("{}", line(&report));
        // A check changes nothing: it is answered, not kept as the last reload.
        if !report.check {
            handle.record(report.clone());
        }
        if let Some(reply) = reply {
            // The asker may have gone (a client that hung up): the reload ran.
            let _ = reply.send(report);
        }
    }
}

fn keys(keys: &[String]) -> String {
    let shown: Vec<&str> = keys.iter().take(LOGGED_KEYS).map(String::as_str).collect();
    match keys.len().saturating_sub(LOGGED_KEYS) {
        0 => format!("[{}]", shown.join(", ")),
        more => format!("[{}, +{more} more]", shown.join(", ")),
    }
}

/// The one line a reload leaves in the log: key paths, never a value.
pub(crate) fn line(report: &ReloadReport) -> String {
    let mut line = format!("reload ({}{}):", report.trigger, if report.check { ", check" } else { "" });
    if report.applied.is_empty() && report.pending_restart.is_empty() && report.failed.is_empty() {
        line.push_str(" nothing changed");
    }
    if !report.applied.is_empty() {
        line.push_str(&format!(" applied {}", keys(&report.applied)));
    }
    if !report.pending_restart.is_empty() {
        line.push_str(&format!(" pending restart {}", keys(&report.pending_restart)));
    }
    for failure in &report.failed {
        line.push_str(&format!(" FAILED {} {}: {}", failure.component, keys(&failure.keys), failure.error));
    }
    line.push_str(&format!(" in {} ms", report.elapsed_ms));
    line
}
