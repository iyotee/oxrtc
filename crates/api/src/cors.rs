//! Cross-origin reads for `api.origin: "*"` (D54), as go2rtc 1.9.15 gives
//! them, and for the origins `api.origin` lists (D59), as MediaMTX 1.21.3's
//! `apiAllowOrigins` gives them: under `*` every answer carries
//! `Access-Control-Allow-Origin: *`, its methods and headers, so that a page
//! of another origin can read the API; under a list, an answer to a page of a
//! listed origin carries the same headers with that origin echoed, and every
//! answer `Vary: Origin` (a cache must not hand one page's answer to
//! another). The Advanced Camera Card's `go2rtc` live provider (v8.2.0)
//! fetches `/api/streams?src=&video=all&audio=all` from the browser, a
//! dashboard on another port of the host: without these headers the browser
//! hid the answer from it (`blocked by CORS policy`).
//!
//! The headers are set outside authentication, on a `401` too (go2rtc sets
//! them inside its, so a page cannot tell a refused credential from a network
//! failure), and a CORS preflight (`OPTIONS` with
//! `Access-Control-Request-Method`, which a browser sends without any
//! credential before a request that carries one) of a page let in is answered
//! `204` with them alone, nothing behind it run (go2rtc runs the route behind
//! its authentication, so a preflight is a `401` wherever a credential is
//! set, and a page could never send one). Neither `*` nor a listed origin
//! lets a page read with the browser's own credentials (no
//! `Access-Control-Allow-Credentials`: a browser sends neither cookies nor a
//! kept Basic credential to read such an answer): what guards the API is
//! still the credential the page itself must hold. A page of an origin not
//! listed, and every page under the other values of `api.origin`, gets
//! nothing. A WHEP answer's own headers are exposed to the page (D55). The
//! configuration file is never shared with another origin (D56), whatever
//! the list.

use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::ApiState;
use crate::ws::OriginPolicy;

/// go2rtc's methods and headers, and what a WHEP reader of another origin
/// needs besides, as MediaMTX 1.21.3 gives it (D55): `If-Match` allowed (its
/// reader sends it with a trickle `PATCH`) and the answer's `Location`,
/// `Accept-Patch` and `ETag` exposed (a page reads none of them otherwise,
/// so it could neither trickle nor end its session).
const HEADERS: [(header::HeaderName, &str); 3] = [
    (header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, PUT, PATCH, DELETE, OPTIONS"),
    (header::ACCESS_CONTROL_ALLOW_HEADERS, "Authorization, Content-Type, If-Match"),
    (header::ACCESS_CONTROL_EXPOSE_HEADERS, "Location, Accept-Patch, ETag"),
];

/// The configuration file, credentials included: never shared with a page
/// of another origin, its preflight left to the route (D56). go2rtc 1.9.15
/// under `api.origin: "*"` hands it to any page; no client of another
/// origin reads it (the Advanced Camera Card reads `/api/streams` and
/// `/api/ws`), while an API without credentials let any site the operator
/// visits read a camera's password from it.
const UNSHARED: &str = "/api/config";

/// How long a browser may keep a preflight's answer, in seconds.
const MAX_AGE: &str = "600";

fn with_headers(mut response: Response, allowed: HeaderValue, vary: bool) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, allowed);
    for (name, value) in HEADERS {
        headers.insert(name, HeaderValue::from_static(value));
    }
    if vary {
        varies(&mut response);
    }
    response
}

/// `Vary: Origin`, beside what the route said varies.
fn varies(response: &mut Response) {
    response.headers_mut().append(header::VARY, HeaderValue::from_static("Origin"));
}

/// The layer: nothing unless `api.origin` is `*` or a list. The metrics
/// page, when it is on this listener, has its own list (`metrics.origin`,
/// F21O3), and the API's does not apply to it.
pub(crate) async fn headers(State(state): State<ApiState>, request: Request, next: Next) -> Response {
    if request.uri().path() == UNSHARED {
        return next.run(request).await;
    }
    let settings = state.settings();
    let own = state.metrics.as_ref().filter(|m| !m.dedicated && m.path() == request.uri().path());
    let policy = own.map_or(&settings.ws_origin, |m| &m.origin);
    apply(policy, request, next).await
}

/// The layer of a listener that serves one thing with its own list of
/// origins (the metrics listener).
pub(crate) async fn layer(State(policy): State<OriginPolicy>, request: Request, next: Next) -> Response {
    apply(&policy, request, next).await
}

async fn apply(policy: &OriginPolicy, request: Request, next: Next) -> Response {
    let (allowed, vary) = match policy {
        OriginPolicy::Any => (Some(HeaderValue::from_static("*")), false),
        listing @ OriginPolicy::Listed(_) => (listing.listed(request.headers()).cloned(), true),
        OriginPolicy::SameHost | OriginPolicy::SameHostAndPort => return next.run(request).await,
    };
    let Some(allowed) = allowed else {
        // An origin not listed: no header but `Vary`, a preflight left to
        // the authentication as under the default.
        let mut response = next.run(request).await;
        varies(&mut response);
        return response;
    };
    let preflight = request.method() == Method::OPTIONS
        && request.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
        && request.headers().contains_key(header::ORIGIN);
    if preflight {
        let mut response = with_headers(StatusCode::NO_CONTENT.into_response(), allowed, vary);
        response.headers_mut().insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static(MAX_AGE));
        return response;
    }
    with_headers(next.run(request).await, allowed, vary)
}
