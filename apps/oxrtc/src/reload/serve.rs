//! The task that owns the [`Engine`] for the life of one [`crate::App`]:
//! `POST /api/reload` (through the channel [`oxrtc_api::ReloadHandle`] holds
//! the sending end of) and SIGHUP on Unix both end up here, one reload at a
//! time, each recorded for `GET /api/reload` and logged on one line.

use std::sync::{Arc, Mutex, PoisonError};

use oxrtc_api::{ReloadAsk, ReloadHandle, ReloadReport};
use oxrtc_core::CancellationToken;
use tokio::sync::mpsc::Receiver;

use super::watch::{Poll, Snapshot, WatchSettings, Watcher};
use super::{Engine, Trigger};

/// The file watcher and the settings it runs on (moved by the component that
/// claims `app.watch*`).
pub struct Watching {
    /// What looks at the files.
    pub watcher: Watcher,
    /// `app.watch`, the poll and the settle time, live.
    pub settings: tokio::sync::watch::Receiver<WatchSettings>,
}

/// One look at the files, off the runtime's workers (a stat on a network
/// file system can block).
async fn look(watcher: &Arc<Mutex<Watcher>>, settings: WatchSettings) -> Option<Snapshot> {
    let watcher = watcher.clone();
    let poll =
        tokio::task::spawn_blocking(move || watcher.lock().unwrap_or_else(PoisonError::into_inner).poll(&settings))
            .await;
    match poll {
        Ok(Poll::Reload(snapshot)) => Some(snapshot),
        Ok(Poll::Nothing) => None,
        Err(error) => {
            tracing::error!("reload: the watcher panicked: {error}");
            None
        }
    }
}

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
/// `handle`: where every report is recorded; `watching`: the file watcher,
/// whose changes are reloads like the others.
pub async fn serve(
    engine: Engine,
    mut asks: Receiver<ReloadAsk>,
    handle: ReloadHandle,
    watching: Option<Watching>,
    cancel: CancellationToken,
) {
    let engine = Arc::new(Mutex::new(engine));
    let (watcher, mut settings) = match watching {
        Some(Watching { watcher, settings }) => (Some(Arc::new(Mutex::new(watcher))), Some(settings)),
        None => (None, None),
    };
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
        let now = settings.as_mut().map(|s| *s.borrow_and_update());
        let watched = watcher.as_ref().zip(now).filter(|(_, now)| now.watch);
        let (trigger, check, reply, snapshot) = tokio::select! {
            () = cancel.cancelled() => return,
            () = hangup(&mut sighup) => (Trigger::Signal, false, None, None),
            ask = asks.recv() => match ask {
                Some(ReloadAsk { check, reply }) => (Trigger::Api, check, Some(reply), None),
                None => return,
            },
            // The settings moved: look at them again before anything else.
            Some(()) = changed(settings.as_mut()) => continue,
            snapshot = async {
                match watched {
                    Some((watcher, now)) => {
                        tokio::time::sleep(now.poll).await;
                        look(watcher, now).await
                    }
                    None => std::future::pending().await,
                }
            } => match snapshot {
                Some(snapshot) => {
                    tracing::info!("reloading configuration (file changed)");
                    (Trigger::Watch, false, None, Some(snapshot))
                }
                None => continue,
            },
        };
        let run = engine.clone();
        let files = watcher.clone();
        let report = match tokio::task::spawn_blocking(move || {
            // What the files are BEFORE they are read: a write that lands
            // while the reload reads is then a change at the next look.
            let snapshot = snapshot
                .or_else(|| files.as_ref().map(|w| w.lock().unwrap_or_else(PoisonError::into_inner).snapshot()));
            let report = run.lock().unwrap_or_else(PoisonError::into_inner).run(trigger, check);
            if !check && let (Some(files), Some(snapshot)) = (&files, snapshot) {
                files.lock().unwrap_or_else(PoisonError::into_inner).adopt(snapshot);
            }
            report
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

/// Resolves when the watcher's settings move; never when there are none.
async fn changed(settings: Option<&mut tokio::sync::watch::Receiver<WatchSettings>>) -> Option<()> {
    match settings {
        Some(settings) => settings.changed().await.ok(),
        None => std::future::pending().await,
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
