//! `POST /api/reload[?check]` and `GET /api/reload` (PLAN-F22-CONFIG.md,
//! F22RL1): the configuration file read again, applied per component,
//! without stopping anything a change does not touch. The engine itself
//! (`apps/oxrtc/src/reload/`) is owned by the binary, which also has
//! `Hub`, the FFmpeg factory and the protocol servers a component may need
//! to touch; this crate only carries the request to it and answers with
//! what it reports - the same division `POST /api/restart`'s `Command`
//! channel uses, with a reply instead of a stop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{StatusCode, Uri, header};
use axum::response::IntoResponse;
use serde::Serialize;

use crate::ApiState;
use crate::routes::{Query, Reply, json, text};
use crate::streams::forbidden;

/// Default `app.reload_min_interval_ms` (PLAN-F22-CONFIG.md 4.5): at most
/// one `POST /api/reload` runs per interval, the rest are answered `429`.
pub const DEFAULT_MIN_RELOAD_INTERVAL: Duration = Duration::from_millis(1000);

/// How long `POST /api/reload` waits for the engine's report (4.2's "the
/// answer is the report, awaited up to 30 s").
const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// One component's refusal: the keys it was asked about and why, redacted
/// (never a value, 4.2's "report... key paths only, never a value" - an
/// error message is text, not a value, but is still passed through
/// [`oxrtc_core::spec::redact`] by whoever builds it, as every other
/// refusal in this crate is).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReloadFailure {
    /// The component's name (`streams`, `log`), or `load` when the candidate
    /// itself was refused: a plain string here, so that this crate need not
    /// know the engine's trait.
    pub component: String,
    /// The key paths it was asked about, or the one it refused.
    pub keys: Vec<String>,
    /// Why, redacted.
    pub error: String,
}

/// One source file's stamp in a report.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReloadSourceStamp {
    /// The file.
    pub path: String,
    /// Whether it had changed since the last time it was loaded.
    pub changed: bool,
}

/// `POST /api/reload` and `GET /api/reload`'s answer (PLAN-F22-CONFIG.md
/// 4.2): key paths only, never a value.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct ReloadReport {
    /// Unix milliseconds.
    pub at: u64,
    /// `"signal"`, `"api"`, `"watch"` or `"api-config"`
    /// (`oxrtc::reload::Trigger`).
    pub trigger: String,
    /// `?check`: nothing was committed; `applied` lists what would be.
    pub check: bool,
    /// Whether nothing failed: the candidate loaded and every component
    /// took its share. A component's refusal is in `failed` and the others
    /// still took effect.
    pub ok: bool,
    /// How long the attempt took.
    pub elapsed_ms: u64,
    /// The key paths some component applied.
    pub applied: Vec<String>,
    /// The key paths the file says differently from what the server started
    /// with, and that nothing applies live: they wait for a restart, named,
    /// never applied halfway.
    pub pending_restart: Vec<String>,
    /// Which components refused, and why.
    pub failed: Vec<ReloadFailure>,
    /// Unknown-key and similar warnings from parsing the candidate.
    pub warnings: Vec<String>,
    /// The file sources looked at.
    pub sources: Vec<ReloadSourceStamp>,
}

/// What `POST /api/reload` asks of the engine, and where the engine's
/// report goes once it ran.
pub struct ReloadAsk {
    /// `?check`: run everything but never commit.
    pub check: bool,
    /// The report, once the engine ran.
    pub reply: tokio::sync::oneshot::Sender<ReloadReport>,
}

/// Where `POST /api/reload` sends its [`ReloadAsk`] and what `GET
/// /api/reload` reads: one task in the binary owns the engine and drains
/// this channel (SIGHUP included); this handle only ever touches the
/// channel and the shared, lock-protected bookkeeping a plain HTTP request
/// needs (busy, the last time one started, the kept reports) - never the
/// engine itself, which this crate does not depend on.
#[derive(Clone)]
pub struct ReloadHandle {
    ask: tokio::sync::mpsc::Sender<ReloadAsk>,
    busy: Arc<AtomicBool>,
    last_started: Arc<Mutex<Option<Instant>>>,
    reports: Arc<Mutex<std::collections::VecDeque<ReloadReport>>>,
    min_interval: Duration,
}

/// At most this many reports kept.
pub const REPORTS_KEPT: usize = 16;

impl ReloadHandle {
    /// `ask`: the sender side of the channel the engine's task reads.
    /// `min_interval`: `app.reload_min_interval_ms`, [`DEFAULT_MIN_RELOAD_INTERVAL`]
    /// until it is a real key.
    pub fn new(ask: tokio::sync::mpsc::Sender<ReloadAsk>, min_interval: Duration) -> Self {
        Self {
            ask,
            busy: Arc::new(AtomicBool::new(false)),
            last_started: Arc::new(Mutex::new(None)),
            reports: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            min_interval,
        }
    }

    /// Keeps `report`, dropping the oldest past [`REPORTS_KEPT`]. Called by
    /// the task that owns the engine, after every attempt - including one
    /// SIGHUP started, which never goes through [`ReloadHandle::ask`].
    pub fn record(&self, report: ReloadReport) {
        let mut reports = self.reports.lock().unwrap_or_else(|e| e.into_inner());
        reports.push_back(report);
        while reports.len() > REPORTS_KEPT {
            reports.pop_front();
        }
    }

    /// The most recent report, if a reload ran yet.
    pub fn last(&self) -> Option<ReloadReport> {
        self.reports.lock().unwrap_or_else(|e| e.into_inner()).back().cloned()
    }

    /// The kept reports, oldest first.
    pub fn history(&self) -> Vec<ReloadReport> {
        self.reports.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }
}

/// `POST /api/reload[?check]`.
pub(crate) async fn reload(State(state): State<ApiState>, uri: Uri) -> Reply {
    if !state.settings().permissions.reload {
        return Err(forbidden("allow_reload"));
    }
    let Some(handle) = state.reloader.clone() else {
        return Err(text(StatusCode::NOT_IMPLEMENTED, "this server cannot be reloaded"));
    };
    let query = Query::of(&uri)?;
    let check = query.has("check");
    if handle.busy.swap(true, Ordering::AcqRel) {
        return Err(text(StatusCode::CONFLICT, "a reload is already running"));
    }
    struct Clear(Arc<AtomicBool>);
    impl Drop for Clear {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    let _clear = Clear(handle.busy.clone());
    {
        let mut last = handle.last_started.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(previous) = *last {
            let since = previous.elapsed();
            if since < handle.min_interval {
                let retry_after = (handle.min_interval - since).as_secs().max(1);
                let mut response = text(
                    StatusCode::TOO_MANY_REQUESTS,
                    format!("at most one reload per {:?}; retry after {retry_after}s", handle.min_interval),
                )
                .into_response();
                if let Ok(value) = header::HeaderValue::from_str(&retry_after.to_string()) {
                    response.headers_mut().insert(header::RETRY_AFTER, value);
                }
                return Ok(response);
            }
        }
        *last = Some(Instant::now());
    }
    let (reply, rx) = tokio::sync::oneshot::channel();
    if handle.ask.send(ReloadAsk { check, reply }).await.is_err() {
        return Err(text(StatusCode::NOT_IMPLEMENTED, "this server cannot be reloaded"));
    }
    match tokio::time::timeout(REPLY_TIMEOUT, rx).await {
        Ok(Ok(report)) => Ok(json(&report)),
        Ok(Err(_)) => Err(text(StatusCode::INTERNAL_SERVER_ERROR, "reload: the engine dropped the request")),
        Err(_) => Err(text(StatusCode::INTERNAL_SERVER_ERROR, "reload: no report within the deadline")),
    }
}

/// `GET /api/reload`: the most recent report (`null` before the first
/// reload), or with `?history` the kept ones, oldest first, without starting
/// anything (go2rtc has no equivalent; MediaMTX keeps no report at all).
pub(crate) async fn reload_status(State(state): State<ApiState>, uri: Uri) -> Reply {
    if !state.settings().permissions.reload {
        return Err(forbidden("allow_reload"));
    }
    let Some(handle) = state.reloader.clone() else {
        return Err(text(StatusCode::NOT_IMPLEMENTED, "this server cannot be reloaded"));
    };
    if Query::of(&uri)?.has("history") {
        return Ok(json(&handle.history()));
    }
    Ok(json(&handle.last()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_keeps_at_most_the_last_reports() {
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let handle = ReloadHandle::new(tx, DEFAULT_MIN_RELOAD_INTERVAL);
        for i in 0..(REPORTS_KEPT + 5) {
            handle.record(ReloadReport { at: i as u64, ..ReloadReport::default() });
        }
        assert_eq!(handle.reports.lock().unwrap().len(), REPORTS_KEPT);
        assert_eq!(handle.last().unwrap().at, (REPORTS_KEPT + 4) as u64);
    }
}
