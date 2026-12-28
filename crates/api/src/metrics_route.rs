//! `GET /metrics` (F21O3, D166): the Prometheus and OpenMetrics page, with a
//! credential of its own that reads this page and nothing else.
//!
//! * The page is built by the binary's [`MetricsSource`] (the hub's streams,
//!   sources and consumers, the limits) and by [`ApiState::collect_api`]
//!   (the API's requests), written by `oxrtc-metrics`, and shared between
//!   concurrent scrapes for `metrics.cache_ms` (one render at a time).
//! * On the API's listener at `metrics.path`, or on a listener of its own
//!   (`metrics.listen`, [`metrics_router`]) that serves the page and nothing
//!   else. Both carry the same authentication: `metrics.token` or
//!   `metrics.username` and `metrics.password`, never open unless the file
//!   says `allow_unauthenticated: true`. On the API's listener the API's own
//!   credential reads the page too (it can do more); the page's credential
//!   opens nothing else.
//! * A wrong credential is `401`, and from one address group at most five a
//!   minute (the web login's rule) before it is `429`: the credential a
//!   Prometheus holds is guessed no faster than the API's.
//! * `metrics.origin` lets pages of other origins read it
//!   ([`crate::cors::apply`]), a preflight answered `204` without a
//!   credential.

use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use oxrtc_metrics::cache::Scraper;
use oxrtc_metrics::negotiate::{format_for, wants_gzip};
use oxrtc_metrics::query::Query;
use oxrtc_metrics::{Builder, compat};
use tower_http::timeout::TimeoutLayer;

use crate::config::MetricsSection;
use crate::origins::OriginPolicy;
use crate::routes::text;
use crate::session::{Logins, address_group};
use crate::{ApiState, Auth, LoginLimits};

/// A page above this is compressed on a blocking thread, not on the worker
/// that answers.
const GZIP_OFF_THREAD: usize = 64 * 1024;

/// What the binary tells the page: the families of the hub and of what it
/// holds, and the sessions MediaMTX's families list.
pub trait MetricsSource: Send + Sync {
    /// Adds oxrtc's own families (`oxrtc_*`, `process_*`).
    fn collect(&self, out: &mut Builder);

    /// What MediaMTX's families are made from: the paths, and with
    /// `sessions` the sessions and connections too.
    fn compat(&self, sessions: bool) -> compat::Input;
}

/// What a metrics page holds: its settings, the cache and the failed
/// credentials of its readers.
pub(crate) struct Metrics {
    auth: Auth,
    path: String,
    /// Whether the page is on a listener of its own.
    pub(crate) dedicated: bool,
    compat: bool,
    sessions: bool,
    max_series: usize,
    gzip: bool,
    /// Who may read the page from another origin (`metrics.origin`).
    pub(crate) origin: OriginPolicy,
    scraper: Scraper,
    failures: Logins,
    source: Arc<dyn MetricsSource>,
}

impl std::fmt::Debug for Metrics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Metrics").field("path", &self.path).field("dedicated", &self.dedicated).finish()
    }
}

impl Metrics {
    /// The page's path.
    pub(crate) fn path(&self) -> &str {
        &self.path
    }
}

impl ApiState {
    /// The page: oxrtc's own families first, so that sessions a client makes
    /// in thousands are what the cap cuts, not the numbers that say a server
    /// is in trouble; then MediaMTX's.
    fn build_page(&self, metrics: &Metrics, query: &Query) -> oxrtc_metrics::Page {
        let mut out = Builder::new(metrics.max_series);
        if !query.is_filtered() {
            metrics.source.collect(&mut out);
            self.collect_api(&mut out);
        }
        if metrics.compat {
            compat::render(&metrics.source.compat(metrics.sessions), query, &mut out);
        }
        // A page that was filtered is MediaMTX's alone, with nothing of ours.
        if !query.is_filtered() {
            out.account_for_losses();
        }
        out.finish()
    }

    /// The page as text, as a scrape with no filter reads it (the support
    /// bundle's, F21D4); `None` when `metrics:` is off.
    pub(crate) async fn metrics_text(&self) -> Option<String> {
        let metrics = self.metrics.as_ref()?;
        let rendered =
            metrics.scraper.scrape(format_for(None), &Query::default(), |query| self.build_page(metrics, query)).await;
        Some(String::from_utf8_lossy(&rendered.body).into_owned())
    }

    /// Serves `/metrics`: on this API when `dedicated` is false, else
    /// through [`metrics_router`] on a listener of its own. `auth` is the
    /// page's own credential ([`MetricsSection::auth`]).
    #[must_use]
    pub fn with_metrics(
        mut self,
        section: &MetricsSection,
        auth: Auth,
        dedicated: bool,
        source: Arc<dyn MetricsSource>,
    ) -> Self {
        self.metrics = Some(Arc::new(Metrics {
            auth,
            path: section.path.clone(),
            dedicated,
            compat: section.compat,
            sessions: section.sessions,
            max_series: section.max_series,
            gzip: section.gzip,
            origin: section.origin.clone(),
            scraper: Scraper::new(section.cache_ms),
            failures: Logins::new(LoginLimits::default()),
            source,
        }));
        self
    }

    /// Whether `headers` hold the page's credential, or, on the API's own
    /// listener, the API's.
    fn may_scrape(&self, metrics: &Metrics, headers: &HeaderMap) -> bool {
        let settings = self.settings();
        metrics.auth.allows(headers)
            || (!metrics.dedicated && *settings.auth != Auth::Unauthenticated && settings.auth.allows(headers))
    }
}

/// The route on the API's own listener: nothing unless `metrics:` is on and
/// has no listener of its own.
pub(crate) fn route(state: &ApiState) -> Router<ApiState> {
    match state.metrics.as_ref() {
        Some(metrics) if !metrics.dedicated => page_router(metrics, state),
        _ => Router::new(),
    }
}

fn page_router(metrics: &Metrics, state: &ApiState) -> Router<ApiState> {
    Router::new()
        .route(metrics.path(), get(page))
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, state.timeouts.request()))
}

/// The router of a listener that serves the page and nothing else
/// (`metrics.listen`), with the page's cross-origin rule.
pub fn metrics_router(state: ApiState) -> Router {
    let Some(metrics) = state.metrics.clone() else { return Router::new() };
    let policy = metrics.origin.clone();
    page_router(&metrics, &state)
        .fallback(|| async { text(StatusCode::NOT_FOUND, "not found") })
        .layer(axum::middleware::from_fn_with_state(policy, crate::cors::layer))
        .with_state(state)
}

fn challenge(auth: &Auth) -> HeaderValue {
    HeaderValue::from_static(if auth.has_basic() {
        "Basic realm=\"oxrtc metrics\""
    } else {
        "Bearer realm=\"oxrtc metrics\""
    })
}

/// A request that holds no credential the page accepts: `401`, and `429`
/// once its address group has failed too often in the window.
fn refuse(metrics: &Metrics, request: &Request) -> Response {
    let group = address_group(crate::mp4::remote(request.extensions()).map(|peer| peer.ip()));
    match metrics.failures.begin(group, Instant::now()) {
        Ok(attempt) => {
            // A guess is a failure until a credential says otherwise: it
            // stays counted.
            drop(attempt);
            tracing::debug!("metrics: unauthorized scrape");
            let mut response = (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
            response.headers_mut().insert(header::WWW_AUTHENTICATE, challenge(&metrics.auth));
            response
        }
        Err(wait) => {
            let mut fail = text(StatusCode::TOO_MANY_REQUESTS, "too many refused credentials; try again later");
            fail.retry_after = Some(wait.as_secs().saturating_add(1));
            fail.into_response()
        }
    }
}

async fn page(State(state): State<ApiState>, request: Request) -> Response {
    let Some(metrics) = state.metrics.clone() else { return StatusCode::NOT_FOUND.into_response() };
    if !state.may_scrape(&metrics, request.headers()) {
        return refuse(&metrics, &request);
    }
    let query = match Query::parse(request.uri().query().unwrap_or("")) {
        Ok(query) => query,
        Err(error) => return text(StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    };
    // Read here, in a block of their own: a request is not `Sync`, and
    // nothing of it may be held across the awaits below.
    let (format, compress) = {
        let header_of = |name: header::HeaderName| request.headers().get(name).and_then(|v| v.to_str().ok());
        (format_for(header_of(header::ACCEPT)), metrics.gzip && wants_gzip(header_of(header::ACCEPT_ENCODING)))
    };
    drop(request);
    let rendered = metrics.scraper.scrape(format, &query, |query| state.build_page(&metrics, query)).await;
    let mut response = Response::new(Body::empty());
    let mut zipped = false;
    if compress {
        if rendered.body.len() > GZIP_OFF_THREAD {
            let again = Arc::clone(&rendered);
            // The first caller pays, the others find it made.
            let _ = tokio::task::spawn_blocking(move || again.gzip().is_some()).await;
        }
        if let Some(bytes) = rendered.gzip() {
            *response.body_mut() = Body::from(bytes.to_vec());
            zipped = true;
        }
    }
    if !zipped {
        *response.body_mut() = Body::from(rendered.body.clone());
    }
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(rendered.content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::VARY, HeaderValue::from_static("Accept, Accept-Encoding"));
    if zipped {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    response
}
