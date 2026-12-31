//! The routes of the go2rtc-compatible API.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use oxrtc_core::{Stream, Want};
use serde::Serialize;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::timeout::TimeoutLayer;

use crate::ApiState;
use crate::backend::AnswerError;

/// Largest request body, SDP offers included.
pub const MAX_BODY_BYTES: usize = 64 * 1024;
/// Deadline of most requests.
pub const QUICK_TIMEOUT: Duration = Duration::from_secs(10);
/// Deadline of `/api/webrtc` and `/api/preload`, which wait for sources.
pub const SLOW_TIMEOUT: Duration = Duration::from_secs(60);
/// Most query parameters looked at in one request.
pub(crate) const MAX_QUERY_PAIRS: usize = 64;
/// Longest stream name an answer quotes back, in characters.
const MAX_NAME_SHOWN: usize = 64;
/// Widest snapshot that may be asked for: wider answers `400` here, before any
/// work. The binary pins it to the still maker's own cap with a test.
pub const MAX_SNAPSHOT_WIDTH: u32 = 7680;

pub(crate) type Reply = Result<Response, Fail>;

/// A failed request: its status and a plain-text reason. The reason is always
/// passed through [`oxrtc_core::spec::redact`]: a backend's message (an FFmpeg
/// error, a driver's refusal, a codec name taken from the query) may quote a
/// URL with its user information, and no response may carry one.
#[derive(Debug)]
pub(crate) struct Fail {
    status: StatusCode,
    message: String,
    /// Seconds a `429` or a `503` tells the client to wait (`Retry-After`).
    pub(crate) retry_after: Option<u64>,
}

impl Fail {
    /// The status.
    pub(crate) fn status(&self) -> StatusCode {
        self.status
    }

    /// The reason, redacted.
    pub(crate) fn message(&self) -> &str {
        &self.message
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        let retry_after = self.retry_after;
        let mut response = (self.status, self.message).into_response();
        if let Some(seconds) = retry_after {
            response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

pub(crate) fn text(status: StatusCode, message: impl AsRef<str>) -> Fail {
    Fail { status, message: oxrtc_core::spec::redact(message.as_ref()), retry_after: None }
}

pub(crate) fn json<T: Serialize>(value: &T) -> Response {
    match serde_json::to_vec(value) {
        Ok(body) => ([(header::CONTENT_TYPE, HeaderValue::from_static("application/json"))], body).into_response(),
        Err(_) => text(StatusCode::INTERNAL_SERVER_ERROR, "serialization failed").into_response(),
    }
}

/// The decoded query, at most [`MAX_QUERY_PAIRS`] pairs.
pub(crate) struct Query(Vec<(String, String)>);

impl Query {
    pub(crate) fn of(uri: &Uri) -> Result<Self, Fail> {
        let mut pairs = Vec::new();
        for (key, value) in form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes()) {
            if pairs.len() >= MAX_QUERY_PAIRS {
                return Err(text(StatusCode::BAD_REQUEST, "too many query parameters"));
            }
            pairs.push((key.into_owned(), value.into_owned()));
        }
        Ok(Self(pairs))
    }

    /// Every pair, in order.
    pub(crate) fn pairs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub(crate) fn first(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
    }

    pub(crate) fn all(&self, key: &str) -> Vec<&str> {
        self.0.iter().filter(|(k, _)| k == key).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty()).collect()
    }

    /// Whether the query holds `key`, with a value or not.
    pub(crate) fn has(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }

    /// Whether the query names a media (`video`, `audio`, `microphone`, with a
    /// value or not): go2rtc's probe of `GET /api/streams`.
    pub(crate) fn probes(&self) -> bool {
        self.0.iter().any(|(k, _)| matches!(k.as_str(), "video" | "audio" | "microphone"))
    }

    /// The media part of the query (`video`, `audio`), as go2rtc notation.
    pub(crate) fn media(&self) -> String {
        let parts: Vec<String> = self
            .0
            .iter()
            .filter(|(k, _)| k == "video" || k == "audio")
            .map(|(k, v)| if v.is_empty() { k.clone() } else { format!("{k}={v}") })
            .collect();
        parts.join("&")
    }

    pub(crate) fn stream(&self, state: &ApiState) -> Result<Arc<Stream>, Fail> {
        self.stream_or(state, |_| text(StatusCode::NOT_FOUND, "stream not found"))
    }

    /// The stream a media route reads for `request`: the one `src` names,
    /// made from its `paths:` entry when there is none (`crate::lookup`). A
    /// page of another site never makes one (`crate::cross_site`).
    pub(crate) fn stream_read(&self, state: &ApiState, request: &Request) -> Result<Arc<Stream>, Fail> {
        if crate::cross_site::sent_by_another_site(state, request.headers()) {
            return self.stream(state);
        }
        let src = self.first("src").ok_or_else(|| text(StatusCode::BAD_REQUEST, "src is required"))?;
        let peer = crate::mp4::remote(request.extensions()).map(|a| a.ip());
        crate::lookup::resolve(state, src, peer)?.ok_or_else(|| text(StatusCode::NOT_FOUND, "stream not found"))
    }

    /// [`Self::stream_read`], or go2rtc's `GetOrPatch` of `src` and `name`
    /// (`crate::streams::get_or_patch`), on the routes go2rtc does it on.
    pub(crate) fn stream_or_patch(&self, state: &ApiState, request: &Request) -> Result<Arc<Stream>, Fail> {
        if crate::cross_site::sent_by_another_site(state, request.headers()) {
            return self.stream(state);
        }
        let src = self.first("src").ok_or_else(|| text(StatusCode::BAD_REQUEST, "src is required"))?;
        let peer = crate::mp4::remote(request.extensions()).map(|a| a.ip());
        let found = match crate::lookup::resolve(state, src, peer)? {
            Some(stream) => Some(stream),
            None => crate::streams::get_or_patch(state, src, self.first("name")),
        };
        found.ok_or_else(|| text(StatusCode::NOT_FOUND, "stream not found"))
    }

    /// The stream `src` names; `missing` words the refusal when there is none
    /// (`src` itself absent is always `400`).
    fn stream_or(&self, state: &ApiState, missing: impl FnOnce(&str) -> Fail) -> Result<Arc<Stream>, Fail> {
        let name = self.first("src").ok_or_else(|| text(StatusCode::BAD_REQUEST, "src is required"))?;
        state.hub.get(name).ok_or_else(|| missing(name))
    }
}

/// The API's router: every route, behind authentication, body limit and
/// request deadline.
pub fn router(state: ApiState) -> Router {
    if *state.settings().auth == crate::Auth::Unauthenticated {
        tracing::warn!("api: authentication is disabled by configuration; any local process controls the server");
    }
    let (quick_timeout, slow_timeout) = (state.timeouts.request(), state.timeouts.slow());
    let quick = Router::new()
        .route("/api", get(crate::control::info))
        .route("/api/auth/whoami", get(crate::login::whoami))
        .route("/api/schemes", get(crate::control::schemes))
        .route("/api/openapi.yaml", get(crate::control::openapi))
        .route("/api/schema.json", get(crate::control::schema))
        .route("/schema.json", get(crate::control::schema))
        .route(
            "/api/streams",
            get(crate::streams::list)
                .put(crate::streams::put)
                .patch(crate::streams::patch)
                .post(crate::streams::post)
                .delete(crate::streams::delete),
        )
        .route("/api/streams.dot", get(crate::streams::dot))
        // The operator's maintenance slate (F24P3, D215).
        .route("/api/slate", post(crate::slate::post).delete(crate::slate::delete))
        .route("/api/publish", get(crate::publish::list).delete(crate::publish::delete))
        .route("/api/log", get(crate::control::log).delete(crate::control::clear_log))
        // The stack: tasks, threads, sources and processes (F21D4).
        .route("/api/stack", get(crate::stack::stack))
        .route("/api/restart", post(crate::control::restart))
        .route("/api/exit", post(crate::control::exit))
        .route("/api/webrtc/ice", put(crate::ice::put_ice_servers))
        .route("/api/webrtc/{id}", patch(crate::resource::patch).delete(crate::resource::delete))
        .route("/api/ws", get(crate::ws::upgrade))
        // The native control API (F21C1, D99).
        .merge(crate::control_v1::router())
        // The configuration through JSON, stream by stream (F21G3, D148).
        .merge(crate::config_v1::router())
        // MediaMTX's runtime paths, in its own notation (N-PATHS-REGEX PA1).
        .merge(crate::paths_routes::router())
        // The configuration of the paths, MediaMTX's semantics (PA2).
        .merge(crate::paths_config_routes::router())
        // The dry run of the path table (PA3).
        .merge(crate::paths_resolve_routes::router())
        // MediaMTX's control API, runtime side (F21C3), unless `api.v3` is off.
        .merge(if state.v3 { crate::v3::router() } else { Router::new() })
        // RTSPtoWeb's management routes, when `api.rtsp_to_web` allows (HASSHM1).
        .merge(crate::rtsptoweb::quick(&state))
        // The hooks engine's surface (F23 HKB1).
        .merge(crate::hooks::router())
        // What this server's FFmpeg is and what it can read (F16 FFAPI1, FFAPI2).
        .merge(crate::ffmpeg_routes::router())
        // The sounds playing on speakers, and the stop (F12C2).
        .merge(crate::talk_routes::quick())
        .merge(crate::talk_routes::stop())
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, quick_timeout));
    let slow = Router::new()
        // The support bundle: configuration, versions, stack, metrics, log (F21D4).
        .route("/api/v1/diagnostics", get(crate::diagnostics::get))
        .route("/api/preload", get(list_preloads).put(put_preload).delete(delete_preload))
        // `src` a viewer's offer, `dst` a publisher's (go2rtc's WHIP, F11).
        .route("/api/webrtc", post(webrtc).delete(crate::whip::delete_by_query).options(crate::whip::options))
        // MediaMTX's WebRTC URL layout, unless `api.mediamtx_routes` is off (F11 WHIPR3).
        .merge(crate::mediamtx_paths::router(&state))
        // Awaited up to 30 s for the engine's report (F22RL1, 4.2); the
        // quick group's 10 s would cut it short.
        .route("/api/reload", post(crate::reload_routes::reload).get(crate::reload_routes::reload_status))
        // Their head waits for the source as an answer does; the body of
        // `stream.mp4` and `stream.mjpeg` is under its own bounds (`mp4.rs`),
        // not a deadline.
        .route("/api/stream.mp4", get(crate::mp4::stream_mp4))
        .route("/api/frame.mp4", get(crate::mp4::frame_mp4))
        // Its deadline is its own (`snapshot.rs`): the wait for the keyframe
        // of a source still starting, then the quick one to encode it.
        .route("/api/frame.jpeg", get(crate::snapshot::frame_jpeg))
        .route("/api/stream.mjpeg", get(crate::mjpeg::stream_mjpeg))
        .route("/api/stream.aac", get(crate::aac::stream_aac))
        .route("/api/stream.ts", get(crate::ts::stream_ts))
        .route("/api/stream.y4m", get(crate::y4m::stream_y4m))
        // A session's first tracks, as an answer's.
        .route("/api/stream.m3u8", get(crate::hls::stream_m3u8))
        .route("/api/stream.mpd", get(crate::hls::stream_mpd))
        // The recordings (F19), MediaMTX's playback answers: a store is
        // read before the head, a recording sent under its own bounds.
        .route("/api/recordings", get(crate::recordings::streams))
        .route("/api/recordings/segments", get(crate::recordings::segments))
        .route("/api/recordings/list", get(crate::recordings::list))
        .route("/api/recordings/get", get(crate::recordings::get))
        // RTSPtoWeb's offer route, answered as `POST /api/webrtc` is (HASSHM1).
        .merge(crate::rtsptoweb::slow(&state))
        // The probes that start FFmpeg: the first call waits for processes (F16 FFAPI1).
        .merge(crate::ffmpeg_routes::slow())
        // Starts a sound on a speaker: the probe and the player's start wait (F12C2).
        .merge(crate::talk_routes::slow())
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, slow_timeout));
    // An HLS session's own routes are read with its id, which only an
    // authenticated `stream.m3u8` (or `/api/ws`) hands out (D47); a
    // blocking reload waits at most `HlsLimits::max_wait`.
    let sessions = crate::hls::router()
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, slow_timeout))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES));
    // The configuration file is larger than a request body elsewhere.
    let config = Router::new()
        .route(
            "/api/config",
            get(crate::config_file::get).post(crate::config_file::post).patch(crate::config_file::patch),
        )
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, quick_timeout))
        .layer(DefaultBodyLimit::max(crate::config::MAX_CONFIG_BYTES))
        .layer(RequestBodyLimitLayer::new(crate::config::MAX_CONFIG_BYTES));
    // The senders that push media in the body of a POST (F14 TSOUT3): the
    // route's own idle, rate and count bounds (`ingest.rs`) replace them.
    let ingest = Router::new()
        .route("/api/stream.ts", post(crate::ingest::post_ts))
        .route("/api/stream", post(crate::ingest::post_any));
    // The web interface (D50): files of the binary, under the same
    // authentication and cross-site rule as the API itself.
    // Always mounted: `api.web_ui` and `api.frame_ancestors` are read at
    // each request, so that a reload moves them (F22RL3).
    let web =
        crate::web::router(false).layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, quick_timeout));
    // The login page and what it needs, read without a credential (D58).
    let public = crate::web::router(true);
    // The login and the logout, outside authentication: they check the
    // credential themselves (D58).
    let login = Router::new()
        .route("/api/login", get(crate::login::status).post(crate::login::login))
        .route("/api/logout", post(crate::login::logout))
        .merge(public)
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, quick_timeout))
        .layer(DefaultBodyLimit::max(crate::login::MAX_LOGIN_BODY))
        .layer(RequestBodyLimitLayer::new(crate::login::MAX_LOGIN_BODY));
    let routed = quick
        .merge(slow)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .merge(config)
        // HTTP ingest (F14 TSOUT3): a body that lasts as long as its sender
        // writes, so under neither the deadlines nor the size bound above.
        .merge(ingest)
        // `GET /api/v1/profile`, when `profiling:` is on (F21D2).
        .merge(crate::debug_routes::extra(&state))
        .merge(web)
        // A name with slashes in MediaMTX's layout, else `404` (N-PATHS-REGEX PE3).
        .fallback(crate::mediamtx_deep::fallback)
        .layer(axum::middleware::from_fn_with_state(state.clone(), crate::cross_site::guard))
        .layer(axum::middleware::from_fn_with_state(state.clone(), crate::auth::require))
        .merge(sessions)
        .merge(login)
        // The ONVIF device authenticates its callers itself: WS-Security or
        // HTTP Digest, never the API's Bearer or Basic (D199). The cross-site
        // rule holds there too: a browser keeps a Basic credential and sends
        // it with another page's request.
        .merge(state.onvif.clone().map_or_else(Router::new, |device| {
            crate::onvif::routes(device, None)
                .layer(axum::middleware::from_fn_with_state(state.clone(), crate::cross_site::guard))
        }))
        // `/debug/pprof` has its own credential (F21D2, D152): outside the API's.
        .merge(if state.profiling.as_ref().is_some_and(|p| !p.dedicated) {
            crate::debug_routes::pprof(&state)
        } else {
            Router::new()
        })
        // `/metrics` has its own credential (F21O3, D166): outside the API's.
        .merge(crate::metrics_route::route(&state))
        // Outside authentication: a preflight carries no credential (D54).
        .layer(axum::middleware::from_fn_with_state(state.clone(), crate::cors::headers))
        // The first thing a request meets: counted under the client a trusted
        // proxy names, not the proxy (D62).
        .layer(axum::middleware::from_fn_with_state(state.clone(), crate::forwarded::count_client))
        // What the metrics page says of the API's own requests (F21O3).
        .layer(axum::middleware::from_fn_with_state(state.clone(), crate::metrics_api::request))
        // The outermost layer: its span covers everything a request does
        // while it is polled, named by the route's template (F21D1).
        .layer(axum::middleware::from_fn(crate::profiling::request));
    let base_path = state.base_path.clone();
    let routed = routed.with_state(state);
    if base_path.is_empty() { routed } else { crate::base_path::mount(routed, &base_path) }
}

async fn list_preloads(State(state): State<ApiState>) -> Response {
    json(&state.preloads.list())
}

async fn put_preload(State(state): State<ApiState>, uri: Uri) -> Reply {
    let query = Query::of(&uri)?;
    // go2rtc answers 500 `streams: stream not found: <name>` here, not 404:
    // openIVR reads a 404 from a preload as "this go2rtc has no preload"
    // (before 1.9.10) and gives up holding cameras until it restarts, so a
    // camera deleted while a hold is asked for must not look like that.
    let stream = query.stream_or(&state, |name| {
        let shown: String = name.chars().filter(|c| !c.is_control()).take(MAX_NAME_SHOWN).collect();
        text(StatusCode::INTERNAL_SERVER_ERROR, format!("streams: stream not found: {shown}"))
    })?;
    let media = query.media();
    let want = Want::from_query(&media).map_err(|e| text(StatusCode::BAD_REQUEST, e.to_string()))?;
    let name = stream.name().to_owned();
    match state.preloads.start(stream, want, media, state.preload_wait).await {
        Ok(medias) => {
            tracing::info!(stream = %name, medias = ?medias, "api: preload held");
            // go2rtc writes the hold into its file (`app.PatchConfig`), so that
            // the next start holds it again; only while the file may be written.
            crate::config_file::persist_preload(&state, &name, Some(&stored_query(&query))).await?;
            Ok(StatusCode::OK.into_response())
        }
        Err(error) => {
            let fail = text(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
            tracing::warn!(stream = %name, "api: preload failed: {}", fail.message);
            Err(fail)
        }
    }
}

/// The query go2rtc writes in its file for a preload: Go's `url.Values.Encode`
/// of the `video`, `audio` and `microphone` pairs, keys in order (`audio=opus&video=`).
fn stored_query(query: &Query) -> String {
    let mut pairs: Vec<&(String, String)> =
        query.0.iter().filter(|(k, _)| matches!(k.as_str(), "video" | "audio" | "microphone")).collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs.into_iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .finish()
}

async fn delete_preload(State(state): State<ApiState>, uri: Uri) -> Reply {
    let query = Query::of(&uri)?;
    let name = query.first("src").ok_or_else(|| text(StatusCode::BAD_REQUEST, "src is required"))?;
    if state.preloads.release(name) {
        tracing::info!(stream = name, "api: preload released");
    }
    crate::config_file::persist_preload(&state, name, None).await?;
    Ok(StatusCode::OK.into_response())
}

/// How an offer came, and so how its answer goes back (go2rtc's three
/// forms of `POST /api/webrtc?src=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OfferForm {
    /// `application/json`: `{"type": "offer", "sdp": ...}` in,
    /// `{"type": "answer", "sdp": ...}` out, `200` (Home Assistant's
    /// `go2rtc-client`, `forward_whep_sdp_offer`).
    Json,
    /// `application/x-www-form-urlencoded`: the offer base64 in `data`, the
    /// answer base64 out, `200`.
    Form,
    /// Anything else: the SDP itself, answered `201` with the session's
    /// resource (WHEP, RFC 9725).
    Sdp,
}

impl OfferForm {
    pub(crate) fn of(headers: &axum::http::HeaderMap) -> Self {
        let kind = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let kind = kind.split(';').next().unwrap_or_default().trim();
        if kind.eq_ignore_ascii_case("application/json") {
            Self::Json
        } else if kind.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
            Self::Form
        } else {
            Self::Sdp
        }
    }

    /// A publisher's offer is the SDP whatever its media type says (go2rtc
    /// reads the body raw), the JSON description aside.
    pub(crate) fn of_publisher(self) -> Self {
        if self == Self::Json { self } else { Self::Sdp }
    }

    /// The SDP of the body.
    pub(crate) fn offer(self, body: &[u8]) -> Result<String, Fail> {
        match self {
            Self::Json => {
                #[derive(serde::Deserialize)]
                struct Description {
                    sdp: String,
                }
                let described: Description = serde_json::from_slice(body)
                    .map_err(|_| text(StatusCode::BAD_REQUEST, "the offer is not {\"type\":\"offer\",\"sdp\":...}"))?;
                Ok(described.sdp)
            }
            Self::Form => {
                let data = form_urlencoded::parse(body).find(|(k, _)| k == "data").map(|(_, v)| v.into_owned());
                let data = data.ok_or_else(|| text(StatusCode::BAD_REQUEST, "the form has no data"))?;
                let decoded = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data.trim())
                    .map_err(|_| text(StatusCode::BAD_REQUEST, "data is not base64"))?;
                String::from_utf8(decoded).map_err(|_| text(StatusCode::BAD_REQUEST, "offer is not UTF-8"))
            }
            Self::Sdp => {
                String::from_utf8(body.to_vec()).map_err(|_| text(StatusCode::BAD_REQUEST, "offer is not UTF-8"))
            }
        }
    }

    /// The answer in the offer's form; the session's resource named in every
    /// form (oxrtc only: go2rtc names none).
    pub(crate) fn answer(self, answered: crate::backend::Answered, prefix: &str) -> Response {
        let (kind, body) = match self {
            Self::Sdp => return crate::resource::created(answered, prefix),
            Self::Json => ("application/json", serde_json::json!({"type": "answer", "sdp": answered.sdp}).to_string()),
            Self::Form => (
                "application/x-www-form-urlencoded",
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, answered.sdp.as_bytes()),
            ),
        };
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, kind)
            .header(header::LOCATION, crate::resource::location(prefix, &answered.resource))
            .header("Accept-Patch", crate::resource::TRICKLE_CONTENT_TYPE)
            .body(axum::body::Body::from(body))
            .unwrap_or_else(|_| text(StatusCode::INTERNAL_SERVER_ERROR, "response").into_response())
    }
}

/// The body of a request that carries an offer: at most [`MAX_BODY_BYTES`],
/// all of it within `api.request_timeout_seconds` (MediaMTX's `readTimeout`,
/// 10 s): the route's own deadline is the long one, for a source that has to
/// start, and a body sent a byte at a time must not have all of it.
pub(crate) async fn offer_body(
    state: &ApiState,
    request: Request,
) -> Result<axum::body::Bytes, (StatusCode, &'static str)> {
    let read = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES);
    match tokio::time::timeout(state.timeouts.request(), read).await {
        Ok(Ok(body)) => Ok(body),
        Ok(Err(_)) => Err((StatusCode::PAYLOAD_TOO_LARGE, "offer too large")),
        Err(_) => Err((StatusCode::REQUEST_TIMEOUT, "the offer took too long to arrive")),
    }
}

async fn webrtc(State(state): State<ApiState>, request: Request) -> Reply {
    let query = Query::of(request.uri())?;
    // go2rtc's `syncHandler`: `src` first, an empty one being none.
    if query.first("src").is_none_or(str::is_empty)
        && let Some(dst) = query.first("dst").filter(|dst| !dst.is_empty())
    {
        return crate::whip::offer(state, dst, request).await;
    }
    let stream = query.stream_read(&state, &request)?;
    let answerer = state.answerer.clone().ok_or_else(|| text(StatusCode::NOT_IMPLEMENTED, "webrtc is not enabled"))?;
    let remote = crate::mp4::remote(request.extensions());
    let grant = request.extensions().get::<oxrtc_core::auth::Grant>().cloned();
    // A header that is not text is left out, as one that is absent.
    let user_agent = request.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let form = OfferForm::of(request.headers());
    let prefix = crate::resource::public_prefix(&state, request.headers());
    let body = offer_body(&state, request).await.map_err(|(status, why)| text(status, why))?;
    let offer = form.offer(&body)?;
    let name = stream.name().to_owned();
    match answerer.answer(stream, offer, remote, user_agent, state.talk_off(grant.as_ref(), &name)).await {
        Ok(answer) => Ok(form.answer(answer, &prefix)),
        Err(error) => Err(refused_offer(&state, &name, &error)),
    }
}

/// An offer that got no answer, as `POST /api/webrtc` and `/api/ws` say it:
/// its status and redacted reason, logged (a refusal for want of a session
/// slot at most once per interval, a viewer retrying in a loop being one
/// warning).
pub(crate) fn refused_offer(state: &ApiState, name: &str, error: &AnswerError) -> Fail {
    let status = match error {
        AnswerError::BadOffer(_) | AnswerError::NoMatchingCodec(_) => StatusCode::BAD_REQUEST,
        AnswerError::Busy => StatusCode::SERVICE_UNAVAILABLE,
        AnswerError::Unavailable(_) | AnswerError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let message = match error {
        AnswerError::Unavailable(reason) => format!("streams: {reason}"),
        other => other.to_string(),
    };
    let fail = text(status, message);
    if *error != AnswerError::Busy {
        tracing::warn!(stream = %name, "api: webrtc failed: {}", fail.message);
    } else if let Some(refused) = state.busy.refused() {
        // A limit, like the listeners' own: one warning per interval.
        tracing::warn!(stream = %name, refused, "api: webrtc failed: {}", fail.message);
    }
    fail
}
