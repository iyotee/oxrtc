//! Cross-origin reads for `api.origin: "*"` (D54), as go2rtc 1.9.15 gives
//! them: every answer carries `Access-Control-Allow-Origin: *`, its methods
//! and headers, so that a page of another origin can read the API. The
//! Advanced Camera Card's `go2rtc` live provider (v8.2.0) fetches
//! `/api/streams?src=&video=all&audio=all` from the browser, a dashboard on
//! another port of the host: without these headers the browser hid the answer
//! from it (`blocked by CORS policy`).
//!
//! The headers are set outside authentication, on a `401` too (go2rtc sets
//! them inside its, so a page cannot tell a refused credential from a network
//! failure), and a CORS preflight (`OPTIONS` with
//! `Access-Control-Request-Method`, which a browser sends without any
//! credential before a request that carries one) is answered `204` with them
//! alone, nothing behind it run (go2rtc runs the route behind its
//! authentication, so a preflight is a `401` wherever a credential is set,
//! and a page could never send one). `*` lets no page read with the browser's
//! own credentials (a browser sends neither cookies nor a kept Basic
//! credential to read an answer allowed to `*`): what guards the API is still
//! the credential the page itself must hold. Any other `api.origin` adds
//! nothing. A WHEP answer's own headers are exposed to the page (D55). The
//! configuration file is never shared with another origin (D56).

use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::ApiState;
use crate::ws::OriginPolicy;

/// go2rtc's three headers, and what a WHEP reader of another origin needs
/// besides, as MediaMTX 1.21.3 gives it (D55): `If-Match` allowed (its reader
/// sends it with a trickle `PATCH`) and the answer's `Location`,
/// `Accept-Patch` and `ETag` exposed (a page reads none of them otherwise,
/// so it could neither trickle nor end its session).
const HEADERS: [(header::HeaderName, &str); 4] = [
    (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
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

fn with_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in HEADERS {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

/// The layer: nothing unless `api.origin` is `*`.
pub(crate) async fn headers(State(state): State<ApiState>, request: Request, next: Next) -> Response {
    if state.ws_origin != OriginPolicy::Any || request.uri().path() == UNSHARED {
        return next.run(request).await;
    }
    let preflight = request.method() == Method::OPTIONS
        && request.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
        && request.headers().contains_key(header::ORIGIN);
    if preflight {
        let mut response = with_headers(StatusCode::NO_CONTENT.into_response());
        response.headers_mut().insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static(MAX_AGE));
        return response;
    }
    with_headers(next.run(request).await)
}
