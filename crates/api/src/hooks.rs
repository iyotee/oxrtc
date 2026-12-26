//! The hooks engine's surface (F23 HKB1): `GET /api/hooks` (every endpoint's
//! state and counters), `GET /api/hooks/deliveries` (the ring, newest first),
//! `GET /api/hooks/catalog` (every kind of event), `POST /api/hooks/test` (a
//! synthetic delivery to one configured endpoint) and `POST /api/hooks/flush`
//! (drops what waits).
//!
//! All five sit behind the router's authentication, loopback included. The
//! engine is behind [`crate::HooksBackend`], which the binary implements: a
//! server with no `hooks:` section answers `GET /api/hooks` with
//! `{"enabled": false}` and the others `501`.
//!
//! What a backend says is never trusted to be clean: an endpoint's URL is cut
//! to its scheme, host and port (a webhook URL is a secret in its path), and
//! every text is redacted and bounded again here.
//!
//! `test` sends only to an endpoint the file configures, at most
//! [`TEST_INTERVAL`] apart and [`TEST_IN_FLIGHT`] at once, and answers `403`
//! unless the file says `api.allow_hooks_test: true`. `flush` drops events
//! the operator may want, so it asks `api.allow_kick` as the other routes that
//! end something do.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::Response;
use axum::routing::{get, post};
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::hooks_model::{
    CatalogEntry, DeliveryView, EndpointStatus, HooksError, HooksStatus, HooksTotals, TestRequest,
};
use crate::routes::{Fail, Query, Reply, text};
use crate::streams::forbidden;
use crate::{ApiState, HooksBackend};

/// Most deliveries one `GET /api/hooks/deliveries` answers.
pub const MAX_DELIVERIES: usize = 200;
/// Deliveries answered when `limit` is not given.
const DEFAULT_DELIVERIES: usize = 50;
/// Synthetic deliveries under way at once; more answer `429`.
pub const TEST_IN_FLIGHT: usize = 8;
/// The least time between two `POST /api/hooks/test`.
const TEST_INTERVAL: Duration = Duration::from_secs(1);
/// Longest endpoint, event or stream name taken from a query, in bytes.
const MAX_NAME_BYTES: usize = 256;
/// Longest text of a backend that an answer repeats, in characters.
const MAX_TEXT_CHARS: usize = 256;
/// Longest excerpt of a receiver's answer, in characters.
const MAX_EXCERPT_CHARS: usize = 1024;

/// The five routes, merged into [`crate::routes::router`] by one line.
pub(crate) fn router() -> Router<ApiState> {
    Router::new()
        .route("/api/hooks", get(status))
        .route("/api/hooks/deliveries", get(deliveries))
        .route("/api/hooks/catalog", get(catalog))
        .route("/api/hooks/test", post(test))
        .route("/api/hooks/flush", post(flush))
}

/// The pace of `POST /api/hooks/test`: one a second and eight at once, in all
/// (the routes send to the operator's own receivers, not to a caller's).
#[derive(Debug)]
pub(crate) struct TestPace {
    last: Mutex<Option<Instant>>,
    in_flight: Arc<Semaphore>,
}

/// Why a test was not made.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Slow {
    /// [`TEST_IN_FLIGHT`] deliveries are under way.
    Busy,
    /// The last one was under [`TEST_INTERVAL`] ago.
    Fast,
}

impl TestPace {
    pub(crate) fn new() -> Self {
        Self { last: Mutex::new(None), in_flight: Arc::new(Semaphore::new(TEST_IN_FLIGHT)) }
    }

    /// A permit to hold while the delivery is under way, or why not; counts
    /// the test at `now` only when it is made.
    pub(crate) fn admit(&self, now: Instant) -> Result<OwnedSemaphorePermit, Slow> {
        let permit = self.in_flight.clone().try_acquire_owned().map_err(|_| Slow::Busy)?;
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_some_and(|at| now.saturating_duration_since(at) < TEST_INTERVAL) {
            return Err(Slow::Fast);
        }
        *last = Some(now);
        Ok(permit)
    }
}

/// `GET /api/hooks` answers with the engine's status; `enabled` says whether
/// there is an engine.
#[derive(Serialize)]
struct StatusAnswer {
    enabled: bool,
    #[serde(flatten)]
    status: HooksStatus,
}

fn answer<T: Serialize>(value: &T) -> Response {
    let mut response = crate::routes::json(value);
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn backend(state: &ApiState) -> Result<Arc<dyn HooksBackend>, Fail> {
    state.hooks.clone().ok_or_else(|| text(StatusCode::NOT_IMPLEMENTED, "hooks are not enabled"))
}

fn refusal(error: &HooksError) -> Fail {
    let status = match error {
        HooksError::UnknownEndpoint => StatusCode::NOT_FOUND,
        HooksError::UnknownEvent(_) | HooksError::Invalid(_) => StatusCode::BAD_REQUEST,
        HooksError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    text(status, bounded(&error.to_string(), MAX_TEXT_CHARS))
}

/// `text` redacted, without control characters, cut to `max` characters.
fn bounded(raw: &str, max: usize) -> String {
    let clean: String = oxrtc_core::spec::redact(raw).chars().filter(|c| !c.is_control()).take(max).collect();
    clean
}

/// A URL as an answer may show it: scheme, host and port, `/...` when there
/// was more (path, query, fragment); the user information is gone.
fn host_only(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return "(not a URL)".to_owned() };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let more = rest.len() > authority.len();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let scheme: String = scheme.chars().filter(char::is_ascii_alphanumeric).take(16).collect();
    format!("{scheme}://{}{}", bounded(host, 128), if more { "/..." } else { "" })
}

fn clean_map(map: std::collections::BTreeMap<String, u64>) -> std::collections::BTreeMap<String, u64> {
    map.into_iter().map(|(k, v)| (bounded(&k, 64), v)).collect()
}

fn clean_endpoint(mut endpoint: EndpointStatus) -> EndpointStatus {
    endpoint.name = bounded(&endpoint.name, 64);
    endpoint.url = host_only(&endpoint.url);
    endpoint.events = endpoint.events.iter().map(|e| bounded(e, 64)).collect();
    endpoint.streams = endpoint.streams.iter().map(|s| bounded(s, MAX_NAME_BYTES)).collect();
    endpoint.outcomes = clean_map(endpoint.outcomes);
    endpoint.drops = clean_map(endpoint.drops);
    endpoint.last_error_class = endpoint.last_error_class.map(|c| bounded(&c, 64));
    endpoint
}

fn clean_status(status: HooksStatus) -> HooksStatus {
    let totals = HooksTotals {
        outcomes: clean_map(status.totals.outcomes),
        drops: clean_map(status.totals.drops),
        ..status.totals
    };
    HooksStatus { endpoints: status.endpoints.into_iter().map(clean_endpoint).collect(), totals }
}

fn clean_delivery(mut delivery: DeliveryView) -> DeliveryView {
    delivery.id = bounded(&delivery.id, 64);
    delivery.endpoint = bounded(&delivery.endpoint, 64);
    delivery.event = bounded(&delivery.event, 64);
    delivery.stream = delivery.stream.map(|s| bounded(&s, MAX_NAME_BYTES));
    delivery.outcome = bounded(&delivery.outcome, 64);
    delivery.error_class = delivery.error_class.map(|c| bounded(&c, 64));
    delivery.excerpt = delivery.excerpt.map(|e| bounded(&e, MAX_EXCERPT_CHARS));
    delivery
}

fn clean_catalog(mut entry: CatalogEntry) -> CatalogEntry {
    entry.name = bounded(&entry.name, 64);
    entry.mediamtx = entry.mediamtx.map(|m| bounded(&m, 64));
    entry.variables = entry.variables.iter().map(|v| bounded(v, 64)).collect();
    entry.fired_by = bounded(&entry.fired_by, MAX_TEXT_CHARS);
    entry
}

/// A name taken from the query: at most [`MAX_NAME_BYTES`] bytes, no control
/// character.
fn name<'a>(query: &'a Query, key: &str) -> Result<Option<&'a str>, Fail> {
    match query.first(key) {
        Some(value) if value.len() > MAX_NAME_BYTES || value.chars().any(char::is_control) => {
            Err(text(StatusCode::BAD_REQUEST, format!("{key} is not a name")))
        }
        other => Ok(other),
    }
}

/// `GET /api/hooks`.
async fn status(State(state): State<ApiState>) -> Response {
    let (enabled, status) = match &state.hooks {
        Some(hooks) => (true, clean_status(hooks.status())),
        None => (false, HooksStatus::default()),
    };
    answer(&StatusAnswer { enabled, status })
}

/// `GET /api/hooks/deliveries?endpoint=&limit=`.
async fn deliveries(State(state): State<ApiState>, uri: Uri) -> Reply {
    let hooks = backend(&state)?;
    let query = Query::of(&uri)?;
    let endpoint = name(&query, "endpoint")?;
    let limit = match query.first("limit") {
        None => DEFAULT_DELIVERIES,
        Some(raw) => raw.parse::<usize>().ok().filter(|n| (1..=MAX_DELIVERIES).contains(n)).ok_or_else(|| {
            text(StatusCode::BAD_REQUEST, format!("limit must be a number from 1 to {MAX_DELIVERIES}"))
        })?,
    };
    let found = hooks.deliveries(endpoint, limit).map_err(|e| refusal(&e))?;
    let items: Vec<DeliveryView> = found.into_iter().take(limit).map(clean_delivery).collect();
    Ok(answer(&items))
}

/// `GET /api/hooks/catalog`.
async fn catalog(State(state): State<ApiState>) -> Reply {
    let hooks = backend(&state)?;
    let entries: Vec<CatalogEntry> = hooks.catalog().into_iter().map(clean_catalog).collect();
    Ok(answer(&entries))
}

/// `POST /api/hooks/test?endpoint=&event=&stream=`.
async fn test(State(state): State<ApiState>, uri: Uri) -> Reply {
    if !state.settings().permissions.hooks_test {
        return Err(forbidden("allow_hooks_test"));
    }
    let hooks = backend(&state)?;
    let query = Query::of(&uri)?;
    let endpoint = name(&query, "endpoint")?.ok_or_else(|| text(StatusCode::BAD_REQUEST, "endpoint is required"))?;
    let request = TestRequest {
        endpoint: endpoint.to_owned(),
        event: name(&query, "event")?.map(str::to_owned),
        stream: name(&query, "stream")?.map(str::to_owned),
    };
    let _permit = state.hooks_test.admit(Instant::now()).map_err(|slow| match slow {
        Slow::Busy => text(StatusCode::TOO_MANY_REQUESTS, format!("too many tests: {TEST_IN_FLIGHT} are under way")),
        Slow::Fast => text(StatusCode::TOO_MANY_REQUESTS, "too many tests: at most one a second"),
    })?;
    let outcome = hooks.test(request).await.map_err(|e| refusal(&e))?;
    let mut outcome = outcome;
    outcome.id = bounded(&outcome.id, 64);
    outcome.outcome = bounded(&outcome.outcome, 64);
    outcome.error_class = outcome.error_class.map(|c| bounded(&c, 64));
    Ok(answer(&outcome))
}

/// `POST /api/hooks/flush?endpoint=`.
async fn flush(State(state): State<ApiState>, uri: Uri) -> Reply {
    if !state.settings().permissions.allow_kick {
        return Err(forbidden("allow_kick"));
    }
    let hooks = backend(&state)?;
    let query = Query::of(&uri)?;
    let endpoint = name(&query, "endpoint")?;
    let flushed = hooks.flush(endpoint).map_err(|e| refusal(&e))?;
    tracing::info!(dropped = flushed.dropped, "hooks: queue flushed through the API");
    Ok(answer(&flushed))
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
