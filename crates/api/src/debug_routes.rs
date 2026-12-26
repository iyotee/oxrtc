//! `/debug/pprof` and `GET /api/v1/profile` (F21D2, D152): what
//! `go tool pprof` asks of MediaMTX 1.21.3's `pprofAddress`, answered from
//! oxrtc's span profiler ([`oxrtc_diag`]) and its memory accounts
//! ([`crate::debug_heap`]).
//!
//! * `profile?seconds=N`: the span profile of N seconds, or, with
//!   `profiling.sampler: native` in a build that has it (Linux and macOS,
//!   F21D3), the native sampler's profile of every thread's stack: the
//!   workspace forbids the `unsafe` a sampler needs, the `pprof` crate holds
//!   it.
//! * `heap`: `inuse_space` by owner, the bytes each budget holds.
//! * `threadcreate`, `cmdline` (the program's name, never its arguments),
//!   `symbol` (nothing to symbolize); `allocs`, `goroutine`, `block`,
//!   `mutex`, `trace` say what oxrtc has instead.
//!
//! One capture at a time (a second asks `429` and `Retry-After`), longer than
//! `profiling.max_seconds` is `400`, a capture cut by the shutdown or by the
//! client leaving ends cleanly, and every capture is a line of the log.
//! The routes have their own credential ([`crate::config::ProfilingSection`]),
//! on the API's listener or a listener of their own.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use oxrtc_core::CancellationToken;
use tower_http::timeout::TimeoutLayer;

use crate::debug_heap::{ProcessProbe, collect};
use crate::debug_query::{Capture, Format};
use crate::routes::{Fail, Query, Reply, text};
use crate::{ApiState, Auth};

/// How much longer than a capture its request may take: the merge and the
/// encoding, a slow reader.
const GRACE: Duration = Duration::from_secs(10);

/// What an API with a profiler holds.
pub(crate) struct Profiler {
    auth: Auth,
    max_seconds: u64,
    /// `Some(hz)`: `profile` samples natively at this rate.
    native_hz: OnceLock<u32>,
    process: Option<Arc<dyn ProcessProbe>>,
    shutdown: CancellationToken,
    /// Whether the routes are on a listener of their own.
    pub(crate) dedicated: bool,
    /// When the running capture ends, for `Retry-After`.
    until: Mutex<Option<Instant>>,
}

impl std::fmt::Debug for Profiler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Profiler")
            .field("max_seconds", &self.max_seconds)
            .field("native_hz", &self.native_hz.get())
            .field("dedicated", &self.dedicated)
            .finish()
    }
}

impl ApiState {
    /// Serves the profiler's routes: on this API when `dedicated` is false,
    /// else through [`crate::profiler_router`] on a listener of their own.
    /// `auth` is the profiler's own credential, `max_seconds` its longest
    /// capture, `shutdown` what ends a capture early.
    #[must_use]
    pub fn with_profiling(
        mut self,
        auth: Auth,
        max_seconds: usize,
        dedicated: bool,
        process: Option<Arc<dyn ProcessProbe>>,
        shutdown: CancellationToken,
    ) -> Self {
        let max_seconds = u64::try_from(max_seconds).unwrap_or(60).clamp(1, 60);
        self.profiling = Some(Arc::new(Profiler {
            auth,
            max_seconds,
            native_hz: OnceLock::new(),
            process,
            shutdown,
            dedicated,
            until: Mutex::new(None),
        }));
        self
    }

    /// Makes `profile` sample natively at `hz` (`profiling.sampler: native`,
    /// F21D3); a no-op without [`Self::with_profiling`]. The caller checks
    /// [`oxrtc_diag::native_available`] first and refuses the start.
    #[must_use]
    pub fn with_native_sampler(self, hz: u32) -> Self {
        if let Some(profiler) = &self.profiling {
            let _ = profiler.native_hz.set(hz);
        }
        self
    }
}

/// A running capture: its end is what a second request is told to wait for.
struct Running<'a>(&'a Profiler);

impl<'a> Running<'a> {
    fn new(profiler: &'a Profiler, seconds: u64) -> Self {
        *profiler.until.lock().unwrap_or_else(PoisonError::into_inner) =
            Instant::now().checked_add(Duration::from_secs(seconds));
        Self(profiler)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        *self.0.until.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

fn profiler(state: &ApiState) -> Result<&Arc<Profiler>, Fail> {
    state.profiling.as_ref().ok_or_else(|| text(StatusCode::NOT_FOUND, "profiling is not enabled"))
}

/// The routes with the profiler's own authentication, to merge outside the
/// API's.
pub(crate) fn pprof(state: &ApiState) -> Router<ApiState> {
    let Some(profiler) = state.profiling.as_ref() else { return Router::new() };
    let timeout =
        TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, Duration::from_secs(profiler.max_seconds) + GRACE);
    Router::new()
        .route("/debug/pprof", get(without_slash))
        .route("/debug/pprof/", get(index))
        .route("/debug/pprof/profile", get(profile))
        .route("/debug/pprof/heap", get(heap))
        .route("/debug/pprof/threadcreate", get(threads))
        .route("/debug/pprof/cmdline", get(cmdline))
        .route("/debug/pprof/symbol", get(symbol))
        .route("/debug/pprof/allocs", get(instead_of_allocs))
        .route("/debug/pprof/goroutine", get(instead_of_goroutine))
        .route("/debug/pprof/block", get(instead_of_locks))
        .route("/debug/pprof/mutex", get(instead_of_locks))
        .route("/debug/pprof/trace", get(instead_of_trace))
        .layer(timeout)
        .layer(axum::middleware::from_fn_with_state(state.clone(), require))
}

/// `GET /api/v1/profile`, behind the API's own authentication.
pub(crate) fn extra(state: &ApiState) -> Router<ApiState> {
    let Some(profiler) = state.profiling.as_ref() else { return Router::new() };
    let timeout =
        TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, Duration::from_secs(profiler.max_seconds) + GRACE);
    Router::new().route("/api/v1/profile", get(v1_profile)).layer(timeout)
}

/// The router of a listener that serves the profiler and nothing else
/// (`profiling.listen`).
pub fn profiler_router(state: ApiState) -> Router {
    pprof(&state).fallback(|| async { text(StatusCode::NOT_FOUND, "not found") }).with_state(state)
}

async fn require(State(state): State<ApiState>, request: Request, next: Next) -> Response {
    let Some(profiler) = state.profiling.as_ref() else { return StatusCode::NOT_FOUND.into_response() };
    if profiler.auth.allows(request.headers()) {
        return next.run(request).await;
    }
    tracing::debug!(path = crate::resource::loggable(request.uri().path()), "api: unauthorized profiler request");
    let mut response = (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    let challenge =
        if profiler.auth.has_basic() { "Basic realm=\"oxrtc profiler\"" } else { "Bearer realm=\"oxrtc profiler\"" };
    response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(challenge));
    response
}

fn busy(profiler: &Profiler) -> Fail {
    let left = profiler
        .until
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .map_or(1, |until| until.saturating_duration_since(Instant::now()).as_secs().saturating_add(1));
    let mut fail = text(StatusCode::TOO_MANY_REQUESTS, "a capture is already running");
    fail.retry_after = Some(left);
    fail
}

/// Runs one capture of `seconds`, and logs it.
async fn run(profiler: &Profiler, seconds: u64, who: &str) -> Result<(oxrtc_diag::SpanTable, Duration), Fail> {
    if let Some(&hz) = profiler.native_hz.get() {
        return run_native(profiler, hz, seconds, who).await;
    }
    let guard = oxrtc_diag::start().map_err(|_| busy(profiler))?;
    let _running = Running::new(profiler, seconds);
    tracing::info!(seconds, who, "api: profile capture started");
    tokio::select! {
        () = tokio::time::sleep(Duration::from_secs(seconds)) => {}
        () = profiler.shutdown.cancelled() => {}
    }
    let (table, elapsed) = guard.stop();
    tracing::info!(seconds = elapsed.as_secs_f32(), spans = table.len(), who, "api: profile capture finished");
    Ok((table, elapsed))
}

/// The native sampler's capture: the same shape as [`run`], with the lookup
/// of function names on a blocking thread.
async fn run_native(
    profiler: &Profiler,
    hz: u32,
    seconds: u64,
    who: &str,
) -> Result<(oxrtc_diag::SpanTable, Duration), Fail> {
    let capture = oxrtc_diag::start_native(hz).map_err(|e| native_fail(profiler, &e))?;
    let _running = Running::new(profiler, seconds);
    tracing::info!(seconds, hz, who, "api: native profile capture started");
    tokio::select! {
        () = tokio::time::sleep(Duration::from_secs(seconds)) => {}
        () = profiler.shutdown.cancelled() => {}
    }
    let stopped = tokio::task::spawn_blocking(move || capture.stop())
        .await
        .map_err(|_| text(StatusCode::INTERNAL_SERVER_ERROR, "the native sampler's thread failed"))?;
    let (table, elapsed) = stopped.map_err(|e| native_fail(profiler, &e))?;
    tracing::info!(seconds = elapsed.as_secs_f32(), stacks = table.len(), who, "api: native profile capture finished");
    Ok((table, elapsed))
}

fn native_fail(profiler: &Profiler, error: &oxrtc_diag::SamplerError) -> Fail {
    match error {
        oxrtc_diag::SamplerError::Busy => busy(profiler),
        oxrtc_diag::SamplerError::Unavailable(_) => text(StatusCode::NOT_IMPLEMENTED, error.to_string()),
        oxrtc_diag::SamplerError::Rate | oxrtc_diag::SamplerError::Backend(_) => {
            text(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
        }
    }
}

fn now_nanos() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

fn parsed(state: &ApiState, uri: &axum::http::Uri, formats: bool) -> Result<Capture, Fail> {
    let profiler = profiler(state)?;
    let query = Query::of(uri)?;
    crate::debug_query::parse(query.pairs(), profiler.max_seconds, formats)
        .map_err(|refused| text(refused.status(), refused.0))
}

fn who(request: &Request) -> String {
    crate::mp4::remote(request.extensions()).map_or_else(|| "unknown".into(), |peer| peer.ip().to_string())
}

fn attachment(body: Vec<u8>, name: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        body,
    )
        .into_response()
}

fn plain(body: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

async fn profile(State(state): State<ApiState>, request: Request) -> Reply {
    let capture = parsed(&state, request.uri(), false)?;
    let (table, elapsed) = run(profiler(&state)?, capture.seconds, &who(&request)).await?;
    let nanos = i64::try_from(elapsed.as_nanos()).unwrap_or(i64::MAX);
    Ok(attachment(oxrtc_diag::pprof::encode(&table, now_nanos().saturating_sub(nanos), nanos), "profile"))
}

async fn v1_profile(State(state): State<ApiState>, request: Request) -> Reply {
    let capture = parsed(&state, request.uri(), true)?;
    let (table, elapsed) = run(profiler(&state)?, capture.seconds, &who(&request)).await?;
    let nanos = i64::try_from(elapsed.as_nanos()).unwrap_or(i64::MAX);
    Ok(match capture.format {
        Format::Pprof => {
            attachment(oxrtc_diag::pprof::encode(&table, now_nanos().saturating_sub(nanos), nanos), "profile")
        }
        Format::Folded => plain(oxrtc_diag::collapsed::render(&table)),
        Format::Top => plain(oxrtc_diag::top::render(&table)),
    })
}

async fn heap(State(state): State<ApiState>, uri: axum::http::Uri) -> Reply {
    let profiler = profiler(&state)?;
    let query = Query::of(&uri)?;
    let held = collect(&state, profiler.process.as_ref().and_then(|p| p.resident_bytes()));
    Ok(if query.first("debug").is_some_and(|d| d != "0") {
        plain(held.render())
    } else {
        attachment(held.encode(now_nanos()), "heap")
    })
}

async fn threads(State(state): State<ApiState>) -> Reply {
    let rows = profiler(&state)?
        .process
        .as_ref()
        .and_then(|p| p.threads())
        .ok_or_else(|| text(StatusCode::NOT_IMPLEMENTED, "this system does not list the process's threads"))?;
    let total: u64 = rows.iter().map(|(_, n)| *n).sum();
    let mut body = format!("threadcreate profile: total {total}\n");
    for (name, count) in rows {
        body.push_str(&format!("{count} {}\n", name.chars().filter(|c| !c.is_control()).take(64).collect::<String>()));
    }
    Ok(plain(body))
}

/// The program's name, never its arguments: they may carry a password.
async fn cmdline() -> Response {
    let program = std::env::args_os()
        .next()
        .map(std::path::PathBuf::from)
        .and_then(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    plain(program)
}

/// `go tool pprof` asks whether the server symbolizes: nothing to look up
/// (the profiles name spans, not addresses).
async fn symbol() -> Response {
    plain("num_symbols: 0\n".into())
}

/// `/debug/pprof` is `/debug/pprof/`, as Go redirects it: relative, so that a
/// `base_path` in front stays.
async fn without_slash() -> Response {
    (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, "pprof/")]).into_response()
}

async fn index(State(state): State<ApiState>) -> Reply {
    profiler(&state)?;
    let body = "<html><head><title>/debug/pprof/</title></head><body>/debug/pprof/<br><p>Profiles:</p><ul>\
<li><a href=\"profile?seconds=30\">profile</a>: the CPU profile for N seconds (one capture at a time): busy time per span path, or the stacks of the native sampler when profiling.sampler is native</li>\
<li><a href=\"heap?debug=1\">heap</a>: bytes held by each owner (the output memory budget, the group-of-pictures caches, the readers' queues, the log ring, the stills cache), and the process's resident memory</li>\
<li><a href=\"threadcreate\">threadcreate</a>: the process's threads by name</li>\
<li><a href=\"cmdline\">cmdline</a>: the program's name</li>\
</ul><p>allocs, goroutine, block, mutex and trace answer what oxrtc has instead.</p></body></html>\n";
    Ok(([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], body)
        .into_response())
}

async fn instead_of_allocs() -> Fail {
    text(StatusCode::NOT_FOUND, "oxrtc has no allocator profile: /debug/pprof/heap says which owner holds the memory")
}

async fn instead_of_goroutine() -> Fail {
    text(StatusCode::NOT_FOUND, "oxrtc has no goroutines: /debug/pprof/threadcreate lists its threads")
}

async fn instead_of_locks() -> Fail {
    text(StatusCode::NOT_FOUND, "oxrtc has no lock profile: /debug/pprof/profile says where the time is spent")
}

async fn instead_of_trace() -> Fail {
    text(StatusCode::NOT_FOUND, "oxrtc has no execution trace: /debug/pprof/profile?seconds=N is its profile")
}
