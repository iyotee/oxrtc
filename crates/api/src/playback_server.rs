//! The listener of `playback.listen`: MediaMTX 1.21.3's playback server,
//! `/list` and `/get` on their own port, so that its clients work unchanged.
//!
//! Served as the API is ([`crate::serve_on`]: the same bounds of connections,
//! per address too, and the same clocks on a request's head), with the API's
//! credential on every request, loopback included, and never open
//! (`playback:` refuses a listener without one). MediaMTX's preflight is
//! answered `204` without a credential; the pages let read are those of
//! `playback.origin` only (MediaMTX: every page, by default).

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use oxrtc_net::TrustedProxies;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::timeout::TimeoutLayer;

use crate::auth::{BASIC_CHALLENGE, BEARER_CHALLENGE};
use crate::{ApiState, Auth, MAX_BODY_BYTES, OriginPolicy, SLOW_TIMEOUT, recordings};

/// What MediaMTX answers a path it does not serve.
const NOT_FOUND: &str = "404 page not found";

/// The router of the playback listener: the recordings of `state`, the pages
/// `origin` lets read, behind the proxies `trusted_proxies`.
pub fn playback_router(state: ApiState, origin: OriginPolicy, trusted_proxies: TrustedProxies) -> Router {
    let state = state.with_trusted_proxies(trusted_proxies);
    Router::new()
        .route("/list", get(list))
        .route("/get", get(media))
        .fallback(unserved)
        .method_not_allowed_fallback(unserved)
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, SLOW_TIMEOUT))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .layer(from_fn_with_state(state.clone(), require))
        // Outside authentication: a preflight carries no credential.
        .layer(from_fn_with_state(origin, cors))
        .layer(from_fn_with_state(state.clone(), crate::forwarded::count_client))
        .with_state(state)
}

async fn unserved() -> Response {
    (StatusCode::NOT_FOUND, NOT_FOUND).into_response()
}

async fn list(State(state): State<ApiState>, request: Request) -> Response {
    let origin = recordings::came_in(&state, request.extensions(), request.headers(), String::new());
    recordings::write(&state, request.uri().query(), &origin).await
}

async fn media(State(state): State<ApiState>, request: Request) -> Response {
    recordings::get(State(state), request).await
}

/// The API's credential, in the request's `Authorization`; the refusal is
/// MediaMTX's body with this server's challenge.
async fn require(State(state): State<ApiState>, request: Request, next: Next) -> Response {
    let settings = state.settings();
    if *settings.auth != Auth::Unauthenticated && settings.auth.allows(request.headers()) {
        return next.run(request).await;
    }
    let challenge = if settings.auth.has_basic() { BASIC_CHALLENGE } else { BEARER_CHALLENGE };
    let mut response = recordings::refused(StatusCode::UNAUTHORIZED, "authentication error");
    response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(challenge));
    response
}

/// MediaMTX's cross-origin headers for the pages `playback.origin` lets read:
/// their own origin echoed, never the browser's credentials.
async fn cors(State(origin): State<OriginPolicy>, request: Request, next: Next) -> Response {
    let page = match &origin {
        OriginPolicy::Any => request.headers().get(header::ORIGIN).cloned(),
        listing @ OriginPolicy::Listed(_) => listing.listed(request.headers()).cloned(),
        OriginPolicy::SameHost | OriginPolicy::SameHostAndPort => None,
    };
    let preflight =
        request.method() == Method::OPTIONS && request.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let mut response = if preflight {
        let mut response = StatusCode::NO_CONTENT.into_response();
        let headers = response.headers_mut();
        headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("OPTIONS, GET"));
        headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("Authorization"));
        response
    } else {
        next.run(request).await
    };
    // A cache must not hand one page's answer to another.
    if matches!(origin, OriginPolicy::Any | OriginPolicy::Listed(_)) {
        response.headers_mut().append(header::VARY, HeaderValue::from_static("Origin"));
    }
    if let Some(page) = page {
        response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, page);
    }
    response
}
