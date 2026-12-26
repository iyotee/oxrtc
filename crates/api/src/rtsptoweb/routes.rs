//! The RTSPtoWeb routes: stream management and the WebRTC exchange, on this
//! server's own listener and under its authentication (RTSPtoWeb serves the
//! offer route to anyone; here every route needs the API's credential).

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use serde_json::{Map, Value};

use super::answers;
use super::forms::{self, Definition};
use super::registry::{Refusal, Shown};
use crate::ApiState;
use crate::routes::MAX_BODY_BYTES;

/// The routes that answer at once, `/stream/...` management included.
pub fn quick(state: &ApiState) -> Router<ApiState> {
    if !state.rtsp_to_web.settings.enabled {
        return Router::new();
    }
    Router::new()
        .route("/static", get(heartbeat))
        .route("/streams", get(list))
        .route("/stream/{id}/add", post(add))
        .route("/stream/{id}/edit", post(edit))
        .route("/stream/{id}/delete", get(delete))
        .route("/stream/{id}/reload", get(reload))
        .route("/stream/{id}/info", get(info))
        .route("/stream/{id}/channel/{channel}/add", post(channel_add))
        .route("/stream/{id}/channel/{channel}/edit", post(channel_edit))
        .route("/stream/{id}/channel/{channel}/delete", get(channel_delete))
        .route("/stream/{id}/channel/{channel}/reload", get(channel_reload))
        .route("/stream/{id}/channel/{channel}/info", get(channel_info))
        .route("/stream/{id}/channel/{channel}/codec", get(channel_codec))
}

/// The offer route, which waits for the source as `POST /api/webrtc` does.
pub fn slow(state: &ApiState) -> Router<ApiState> {
    if !state.rtsp_to_web.settings.enabled {
        return Router::new();
    }
    Router::new().route("/stream/{id}/channel/{channel}/webrtc", post(webrtc))
}

/// An early refusal: small to carry in a `Result`, written as RTSPtoWeb's answer.
struct Stop {
    status: StatusCode,
    reason: String,
}

impl Stop {
    fn new(status: StatusCode, reason: &str) -> Self {
        Self { status, reason: reason.to_owned() }
    }
}

impl From<Stop> for Response {
    fn from(stop: Stop) -> Self {
        answers::fail(stop.status, &stop.reason)
    }
}

fn refuse(refusal: &Refusal) -> Response {
    let (status, reason) = refusal.parts();
    answers::fail(status, reason)
}

/// Whether the route that changes the server may answer: `api.allow_stream_changes`.
fn may_change(state: &ApiState) -> Result<(), Stop> {
    if state.settings().permissions.stream_changes {
        Ok(())
    } else {
        Err(Stop::new(StatusCode::FORBIDDEN, crate::streams::forbidden("allow_stream_changes").message()))
    }
}

/// A `GET` that changes the server (`delete`, `reload`, RTSPtoWeb's own
/// spelling): refused when a page of another site sent it, as the cross-site
/// rule refuses a `POST` (an `<img>` of another site must not delete a stream).
fn may_change_by_get(state: &ApiState, headers: &HeaderMap) -> Result<(), Stop> {
    may_change(state)?;
    if crate::cross_site::sent_by_another_site(state, headers) {
        return Err(Stop::new(StatusCode::FORBIDDEN, "a page of another site may not change the server (api.origin)"));
    }
    Ok(())
}

fn checked_id(id: &str) -> Result<(), Stop> {
    if forms::valid_id(id) {
        Ok(())
    } else {
        Err(Stop::new(StatusCode::BAD_REQUEST, "a stream id is 1 to 64 characters of letters, digits, - _ . and :"))
    }
}

/// The channel of a route: `0` is the only one a stream has.
fn checked_channel(channel: &str) -> Result<(), Stop> {
    if !forms::valid_channel(channel) {
        return Err(Stop::new(StatusCode::BAD_REQUEST, "a channel is a number"));
    }
    if forms::is_first_channel(channel) {
        Ok(())
    } else {
        Err(Stop::new(StatusCode::NOT_FOUND, "channel not found: a stream has one channel, 0"))
    }
}

fn stream_json(shown: &Shown) -> Value {
    answers::stream(&shown.label, &shown.channel, &shown.url)
}

async fn heartbeat() -> Response {
    // go2rtc's answer: a client that only asks whether anything is there.
    answers::ok(Value::Object(Map::new()))
}

async fn list(State(state): State<ApiState>) -> Response {
    let streams = state.rtsp_to_web.registry.list(&state.hub);
    let payload: Map<String, Value> = streams.iter().map(|shown| (shown.id.clone(), stream_json(shown))).collect();
    answers::ok(Value::Object(payload))
}

async fn info(State(state): State<ApiState>, Path(id): Path<String>) -> Response {
    if let Err(stop) = checked_id(&id) {
        return stop.into();
    }
    match state.rtsp_to_web.registry.show(&state.hub, &id) {
        Ok(shown) => answers::ok(stream_json(&shown)),
        Err(refusal) => refuse(&refusal),
    }
}

fn make(state: &ApiState, id: &str, body: &[u8], adding: bool, whole: bool) -> Response {
    if let Err(stop) = may_change(state).and_then(|()| checked_id(id)) {
        return stop.into();
    }
    let read = if whole { forms::definition(body) } else { forms::channel_definition(body) };
    let definition: Definition = match read {
        Ok(definition) => definition,
        Err(reason) => return answers::fail(StatusCode::BAD_REQUEST, &reason),
    };
    let shim = &state.rtsp_to_web;
    let done = if adding {
        shim.registry.add(&state.hub, shim.settings.max_streams, shim.settings.idle, id, &definition)
    } else {
        shim.registry.edit(&state.hub, id, &definition)
    };
    match done {
        Ok(()) => {
            tracing::info!(stream = id, "rtsptoweb: stream {}", if adding { "made" } else { "changed" });
            answers::success()
        }
        Err(refusal) => {
            // The id is not logged: it is unvalidated input until it passed.
            tracing::warn!("rtsptoweb: stream refused: {}", oxrtc_core::spec::redact(refusal.parts().1));
            refuse(&refusal)
        }
    }
}

async fn add(State(state): State<ApiState>, Path(id): Path<String>, body: Bytes) -> Response {
    make(&state, &id, &body, true, true)
}

async fn edit(State(state): State<ApiState>, Path(id): Path<String>, body: Bytes) -> Response {
    make(&state, &id, &body, false, true)
}

async fn channel_add(
    State(state): State<ApiState>,
    Path((id, channel)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    if let Err(stop) = checked_channel(&channel) {
        return stop.into();
    }
    // A stream has its channel from its creation: adding channel 0 to a stream
    // that exists is the stream's own add (the same source again is a no-op).
    make(&state, &id, &body, true, false)
}

async fn channel_edit(
    State(state): State<ApiState>,
    Path((id, channel)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    if let Err(stop) = checked_channel(&channel) {
        return stop.into();
    }
    make(&state, &id, &body, false, false)
}

fn remove(state: &ApiState, headers: &HeaderMap, id: &str) -> Response {
    if let Err(stop) = may_change_by_get(state, headers).and_then(|()| checked_id(id)) {
        return stop.into();
    }
    match state.rtsp_to_web.registry.remove(&state.hub, id) {
        Ok(()) => {
            state.preloads.release(&forms::stream_name(id));
            tracing::info!(stream = id, "rtsptoweb: stream removed");
            answers::success()
        }
        Err(refusal) => refuse(&refusal),
    }
}

async fn delete(State(state): State<ApiState>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    remove(&state, &headers, &id)
}

async fn channel_delete(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path((id, channel)): Path<(String, String)>,
) -> Response {
    if let Err(stop) = checked_channel(&channel) {
        return stop.into();
    }
    // RTSPtoWeb lets a stream live with no channel; here a stream is its one
    // source, and a stream without it is a stream deleted.
    if let Err(stop) = checked_id(&id) {
        return stop.into();
    }
    if let Err(stop) = may_change_by_get(&state, &headers) {
        return stop.into();
    }
    match state.rtsp_to_web.registry.show(&state.hub, &id) {
        Ok(_) => answers::fail(
            StatusCode::BAD_REQUEST,
            "a stream has one channel and no stream is without it: delete the stream (/stream/<id>/delete)",
        ),
        Err(refusal) => refuse(&refusal),
    }
}

fn restart(state: &ApiState, headers: &HeaderMap, id: &str) -> Response {
    if let Err(stop) = may_change_by_get(state, headers).and_then(|()| checked_id(id)) {
        return stop.into();
    }
    match state.rtsp_to_web.registry.reload(&state.hub, id) {
        Ok(()) => answers::success(),
        Err(refusal) => refuse(&refusal),
    }
}

async fn reload(State(state): State<ApiState>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    restart(&state, &headers, &id)
}

async fn channel_reload(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path((id, channel)): Path<(String, String)>,
) -> Response {
    if let Err(stop) = checked_channel(&channel) {
        return stop.into();
    }
    restart(&state, &headers, &id)
}

async fn channel_info(State(state): State<ApiState>, Path((id, channel)): Path<(String, String)>) -> Response {
    if let Err(stop) = checked_channel(&channel).and_then(|()| checked_id(&id)) {
        return stop.into();
    }
    match state.rtsp_to_web.registry.show(&state.hub, &id) {
        Ok(shown) => answers::ok(answers::channel(&shown.channel, &shown.url)),
        Err(refusal) => refuse(&refusal),
    }
}

/// The codecs the stream's tracks have at the moment: nothing is opened for
/// the question, a stream nobody reads answers an empty list.
async fn channel_codec(State(state): State<ApiState>, Path((id, channel)): Path<(String, String)>) -> Response {
    if let Err(stop) = checked_channel(&channel).and_then(|()| checked_id(&id)) {
        return stop.into();
    }
    let Some(stream) = state.hub.get(&forms::stream_name(&id)) else {
        return answers::fail(StatusCode::NOT_FOUND, "stream not found");
    };
    let mut codecs: Vec<Value> = Vec::new();
    for source in stream.snapshot().sources {
        for track in source.tracks {
            codecs.push(
                serde_json::json!({"Type": track.codec.as_str().to_ascii_uppercase(), "kind": track.kind.as_str()}),
            );
        }
        if !codecs.is_empty() {
            break;
        }
    }
    answers::ok(Value::Array(codecs))
}

/// `POST /stream/<id>/channel/<n>/webrtc`: the offer in the form field `data`
/// (base64), the answer as base64 text. Any stream of the hub may be watched
/// through it, as `POST /api/webrtc?src=` does for the same credential.
async fn webrtc(
    State(state): State<ApiState>,
    Path((id, channel)): Path<(String, String)>,
    request: Request,
) -> Response {
    if let Err(stop) = checked_id(&id).and_then(|()| checked_channel(&channel)) {
        return stop.into();
    }
    let Some(stream) = state.hub.get(&forms::stream_name(&id)) else {
        return answers::fail(StatusCode::NOT_FOUND, "stream not found");
    };
    let Some(answerer) = state.answerer.clone() else {
        return answers::fail(StatusCode::NOT_IMPLEMENTED, "webrtc is not enabled");
    };
    let remote = crate::mp4::remote(request.extensions());
    let user_agent = request.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let prefix = crate::resource::public_prefix(&state, request.headers());
    let Ok(body) = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await else {
        return answers::fail(StatusCode::PAYLOAD_TOO_LARGE, "offer too large");
    };
    let offer = match forms::offer(&body) {
        Ok(offer) => offer,
        Err(reason) => return answers::fail(StatusCode::BAD_REQUEST, &reason),
    };
    state.rtsp_to_web.registry.touch(&id);
    let name = stream.name().to_owned();
    match answerer.answer(stream, offer, remote, user_agent).await {
        Ok(answered) => {
            let text = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, answered.sdp.as_bytes());
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .header(header::LOCATION, crate::resource::location(&prefix, &answered.resource))
                .header("Accept-Patch", crate::resource::TRICKLE_CONTENT_TYPE)
                .body(axum::body::Body::from(text))
                .unwrap_or_else(|_| answers::fail(StatusCode::INTERNAL_SERVER_ERROR, "response"))
        }
        Err(error) => {
            let fail = crate::routes::refused_offer(&state, &name, &error);
            answers::fail(fail.status(), fail.message())
        }
    }
}
