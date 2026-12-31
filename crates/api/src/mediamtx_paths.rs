//! MediaMTX's URL layout for WebRTC (F11 WHIPR3, `api.mediamtx_routes`):
//! `/<name>/whip` and `/<name>/whep` take an offer, `/<name>/whip/<id>` and
//! `/<name>/whep/<id>` are the session's resource, `/<name>/publish`, `/<name>/`
//! and `/<name>` are pages ([`crate::mediamtx_pages`]).
//!
//! The routes are the API's own: the same credential, cross-site rule, body
//! and time limits, session limits and backends as `POST /api/webrtc` (a
//! `/whep` offer is answered by the same [`WebRtcAnswerer`], a `/whip` offer
//! by the [`PublisherAnswerer`] of `/api/ws?dst=`), and the same sessions: an
//! id made by `POST /api/webrtc` is reachable under `/<name>/whep/<id>` too.
//! What differs is the wording: MediaMTX 1.21.3 answers these routes in
//! `{"status":"error","error":"..."}` (measured), as its clients read it, and
//! `405` for a method no route takes. A credential in the query
//! (`?user=&pass=`) is not read: a URL is logged by proxies and browsers.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, patch};

use crate::ApiState;
use crate::backend::{AnswerError, Answered, PublishError, PublishVia, ResourceError};
use crate::mediamtx_pages::{player, publisher, redirect, usable};
use crate::resource::TRICKLE_CONTENT_TYPE;
use crate::routes::{MAX_BODY_BYTES, offer_body, text};

/// Which of the two endpoints of a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `/<name>/whip`: a publisher's offer.
    Whip,
    /// `/<name>/whep`: a viewer's offer.
    Whep,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Self::Whip => "whip",
            Self::Whep => "whep",
        }
    }
}

/// An error as MediaMTX words it on these routes.
fn error(status: StatusCode, message: impl AsRef<str>) -> Response {
    let body = serde_json::json!({"status": "error", "error": oxrtc_core::spec::redact(message.as_ref())});
    (status, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], body.to_string()).into_response()
}

/// The routes, unless `api.mediamtx_routes` is off.
pub(crate) fn router(state: &ApiState) -> Router<ApiState> {
    if !state.mediamtx_routes {
        return Router::new();
    }
    Router::new()
        .route("/{name}/whip", any(whip))
        .route("/{name}/whep", any(whep))
        .route("/{name}/whip/{id}", patch(patch_whip).delete(delete_whip).fallback(missing))
        .route("/{name}/whep/{id}", patch(patch_whep).delete(delete_whep).fallback(missing))
        .route("/{name}/index.m3u8", get(crate::mediamtx_deep::index).fallback(missing))
        .route("/{name}/publish", get(publisher).fallback(missing))
        .route("/{name}/", get(player).fallback(missing))
        .route("/{name}", get(redirect).fallback(missing))
}

/// A method these routes do not take, as a path that is no route answers
/// (MediaMTX's `404` for these; the wildcard must not turn another route's
/// `404` into a `405`).
async fn missing() -> Response {
    text(StatusCode::NOT_FOUND, "not found").into_response()
}

pub(crate) async fn whip(State(state): State<ApiState>, Path(name): Path<String>, request: Request) -> Response {
    endpoint(Kind::Whip, state, name, request).await
}

pub(crate) async fn whep(State(state): State<ApiState>, Path(name): Path<String>, request: Request) -> Response {
    endpoint(Kind::Whep, state, name, request).await
}

/// An offer's endpoint: `OPTIONS` says what it takes, `POST` takes the offer,
/// anything else is `405`.
async fn endpoint(kind: Kind, state: ApiState, name: String, request: Request) -> Response {
    if !usable(&name) && !crate::mediamtx_deep::deep_name(&name) {
        return text(StatusCode::NOT_FOUND, "not found").into_response();
    }
    match *request.method() {
        Method::OPTIONS | Method::POST => {}
        _ => {
            let mut refused = error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
            refused.headers_mut().insert(header::ALLOW, HeaderValue::from_static("OPTIONS, POST"));
            return refused;
        }
    }
    let Some(stream) = state.hub.get(&name) else { return error(StatusCode::NOT_FOUND, "stream not found") };
    if request.method() == Method::OPTIONS {
        return options();
    }
    offer(kind, state, stream, request).await
}

/// `OPTIONS`: what the endpoint takes (the preflight of a page of another
/// origin is answered by the CORS layer before it gets here).
fn options() -> Response {
    let mut response = StatusCode::NO_CONTENT.into_response();
    let headers = response.headers_mut();
    headers.insert("accept-post", HeaderValue::from_static("application/sdp"));
    headers.insert(header::ALLOW, HeaderValue::from_static("OPTIONS, POST"));
    response
}

/// Whether the request's `Content-Type` is `application/sdp`, parameters and
/// case aside.
fn is_sdp(headers: &HeaderMap) -> bool {
    let kind = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    kind.split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case("application/sdp")
}

async fn offer(kind: Kind, state: ApiState, stream: std::sync::Arc<oxrtc_core::Stream>, request: Request) -> Response {
    // Refused on the head, the body unread (the listener closes in two
    // steps: the refusal is not lost to a reset).
    if !is_sdp(request.headers()) {
        return error(StatusCode::BAD_REQUEST, "invalid Content-Type");
    }
    let remote = crate::mp4::remote(request.extensions());
    let user_agent = request.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let prefix = crate::resource::public_prefix(&state, request.headers());
    let grant = request.extensions().get::<oxrtc_core::auth::Grant>().cloned();
    let body = match offer_body(&state, request).await {
        Ok(body) => body,
        Err((status, why)) => return error(status, why),
    };
    let Ok(sdp) = String::from_utf8(body.to_vec()) else { return error(StatusCode::BAD_REQUEST, "offer is not UTF-8") };
    let name = stream.name().to_owned();
    let answered = match kind {
        Kind::Whip => publish(&state, stream, sdp, remote, user_agent).await,
        Kind::Whep => {
            let talk_off = state.talk_off(grant.as_ref(), &name);
            view(&state, stream, sdp, remote, user_agent, talk_off).await
        }
    };
    match answered {
        Ok(answered) => created(kind, &prefix, &name, answered),
        Err(refused) => *refused,
    }
}

/// The publisher backend's answer, or the reply that says why not.
async fn publish(
    state: &ApiState,
    stream: std::sync::Arc<oxrtc_core::Stream>,
    sdp: String,
    remote: Option<std::net::SocketAddr>,
    user_agent: Option<String>,
) -> Result<Answered, Box<Response>> {
    let Some(publisher) = state.publisher.clone() else {
        return Err(Box::new(error(StatusCode::NOT_IMPLEMENTED, "publishing is not enabled")));
    };
    let name = stream.name().to_owned();
    publisher.accept(stream, sdp, remote, user_agent, PublishVia::Http).await.map_err(|refused| {
        let (status, message) = match &refused {
            PublishError::BadOffer(reason) => (StatusCode::BAD_REQUEST, reason.clone()),
            PublishError::NoUsableTrack(reason) => (StatusCode::NOT_ACCEPTABLE, reason.clone()),
            PublishError::AlreadyPublishing => (StatusCode::CONFLICT, refused.to_string()),
            PublishError::Busy => (StatusCode::SERVICE_UNAVAILABLE, refused.to_string()),
            PublishError::Unsupported(reason) => (StatusCode::NOT_IMPLEMENTED, reason.clone()),
            PublishError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, refused.to_string()),
        };
        if refused != PublishError::Busy {
            tracing::warn!(stream = %name, "api: publisher refused over whip: {refused}");
        }
        let mut reply = error(status, message);
        if status == StatusCode::SERVICE_UNAVAILABLE {
            reply.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(1));
        }
        Box::new(reply)
    })
}

/// The viewer backend's answer, or the reply that says why not.
async fn view(
    state: &ApiState,
    stream: std::sync::Arc<oxrtc_core::Stream>,
    sdp: String,
    remote: Option<std::net::SocketAddr>,
    user_agent: Option<String>,
    talk_off: Option<String>,
) -> Result<Answered, Box<Response>> {
    let Some(answerer) = state.answerer.clone() else {
        return Err(Box::new(error(StatusCode::NOT_IMPLEMENTED, "webrtc is not enabled")));
    };
    let name = stream.name().to_owned();
    answerer.answer(stream, sdp, remote, user_agent, talk_off).await.map_err(|refused| {
        let fail = crate::routes::refused_offer(state, &name, &refused);
        let mut reply = error(fail.status(), fail.message());
        if refused == AnswerError::Busy {
            reply.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(1));
        }
        Box::new(reply)
    })
}

/// `201`: the answer, and the session's resource under this layout's names.
fn created(kind: Kind, prefix: &str, name: &str, answered: Answered) -> Response {
    let location = format!("{prefix}/{name}/{}/{}", kind.word(), answered.resource);
    let built = Response::builder()
        .status(StatusCode::CREATED)
        .header(header::CONTENT_TYPE, "application/sdp")
        .header(header::ETAG, "*")
        .header(header::LOCATION, location)
        .header("Accept-Patch", TRICKLE_CONTENT_TYPE)
        .body(axum::body::Body::from(answered.sdp));
    built.unwrap_or_else(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "response"))
}

/// A session id as this server makes it: 128 bits in hex. Anything else is
/// MediaMTX's `invalid secret` (its own are UUIDs: a client that holds the
/// `Location` it was given never meets the difference).
fn well_formed(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) async fn patch_whip(
    State(state): State<ApiState>,
    Path((name, id)): Path<(String, String)>,
    request: Request,
) -> Response {
    trickle(Kind::Whip, state, name, id, request).await
}

pub(crate) async fn patch_whep(
    State(state): State<ApiState>,
    Path((name, id)): Path<(String, String)>,
    request: Request,
) -> Response {
    trickle(Kind::Whep, state, name, id, request).await
}

pub(crate) async fn delete_whip(State(state): State<ApiState>, Path((name, id)): Path<(String, String)>) -> Response {
    close(Kind::Whip, state, name, id).await
}

pub(crate) async fn delete_whep(State(state): State<ApiState>, Path((name, id)): Path<(String, String)>) -> Response {
    close(Kind::Whep, state, name, id).await
}

/// The refusal of a request on a resource whose name or id cannot be one.
fn unfit(name: &str, id: &str) -> Option<Response> {
    if !usable(name) && !crate::mediamtx_deep::deep_name(name) {
        return Some(text(StatusCode::NOT_FOUND, "not found").into_response());
    }
    (!well_formed(id)).then(|| error(StatusCode::BAD_REQUEST, "invalid secret"))
}

fn refused(error_of: ResourceError) -> Response {
    match error_of {
        ResourceError::NotFound => error(StatusCode::NOT_FOUND, "session not found"),
        ResourceError::Bad(reason) => error(StatusCode::BAD_REQUEST, reason),
        ResourceError::Unsupported(reason) => error(StatusCode::NOT_IMPLEMENTED, reason),
    }
}

/// `PATCH <resource>`: remote candidates (`204`), or an ICE restart (`200`).
async fn trickle(kind: Kind, state: ApiState, name: String, id: String, request: Request) -> Response {
    if let Some(refusal) = unfit(&name, &id) {
        return refusal;
    }
    let sent = request.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|kind| {
        kind.split(';').next().is_some_and(|k| k.trim().eq_ignore_ascii_case(TRICKLE_CONTENT_TYPE))
    });
    if !sent {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, format!("the body is {TRICKLE_CONTENT_TYPE}"));
    }
    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => return error(StatusCode::PAYLOAD_TOO_LARGE, "fragment too large"),
    };
    let Ok(fragment) = String::from_utf8(body.to_vec()) else { return error(StatusCode::BAD_REQUEST, "not UTF-8") };
    let done = match kind {
        Kind::Whip => state.publisher.clone().map(|backend| backend.trickle(id, fragment)),
        Kind::Whep => state.answerer.clone().map(|backend| backend.trickle(id, fragment)),
    };
    match done {
        Some(done) => done.await.map_or_else(refused, crate::resource::patched),
        None => error(StatusCode::NOT_IMPLEMENTED, "webrtc is not enabled"),
    }
}

/// `DELETE <resource>`: the session ends. `200`.
async fn close(kind: Kind, state: ApiState, name: String, id: String) -> Response {
    if let Some(refusal) = unfit(&name, &id) {
        return refusal;
    }
    let done = match kind {
        Kind::Whip => state.publisher.clone().map(|backend| backend.close(id)),
        Kind::Whep => state.answerer.clone().map(|backend| backend.close(id)),
    };
    match done {
        Some(done) => done.await.map_or_else(refused, |()| StatusCode::OK.into_response()),
        None => error(StatusCode::NOT_IMPLEMENTED, "webrtc is not enabled"),
    }
}
