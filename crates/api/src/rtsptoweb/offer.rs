//! The routes that take a WebRTC offer: RTSPtoWeb's own
//! (`/stream/<id>/channel/<n>/webrtc`, HASSHM1) and the older RTSPtoWebRTC
//! server's (HASSHM2): `POST /stream` makes a stream from the address in the
//! form and answers JSON, `POST /stream/receiver/<id>` answers a stream that
//! exists as text, `GET /stream/codec/<id>` lists its codecs. All of them go
//! through the answerer of `POST /api/webrtc`, under the API's authentication,
//! cross-site rule, limits and timeouts.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use oxrtc_core::{SourceSpec, Stream};
use serde_json::{Value, json};

use super::answers;
use super::forms::{self, Definition};
use super::registry::Refusal;
use crate::ApiState;
use crate::backend::Answered;
use crate::routes::MAX_BODY_BYTES;

/// The older server's routes that answer at once.
pub fn quick() -> Router<ApiState> {
    Router::new().route("/stream/codec/{id}", get(codec))
}

/// The older server's routes that wait for the source as an answer does.
pub fn slow() -> Router<ApiState> {
    Router::new().route("/stream", post(stream_form)).route("/stream/receiver/{id}", post(receiver))
}

/// What an offer request carries besides its form.
struct Exchange {
    remote: Option<std::net::SocketAddr>,
    user_agent: Option<String>,
    prefix: String,
    body: Bytes,
    grant: Option<oxrtc_core::auth::Grant>,
}

async fn read(state: &ApiState, request: Request) -> Result<Exchange, Box<Response>> {
    let remote = crate::mp4::remote(request.extensions());
    let user_agent = request.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let prefix = crate::resource::public_prefix(state, request.headers());
    let grant = request.extensions().get::<oxrtc_core::auth::Grant>().cloned();
    match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => Ok(Exchange { remote, user_agent, prefix, body, grant }),
        Err(_) => Err(Box::new(answers::fail(StatusCode::PAYLOAD_TOO_LARGE, "offer too large"))),
    }
}

/// An offer answered by the answerer of the WebRTC route, or why not.
async fn negotiate(
    state: &ApiState,
    stream: Arc<Stream>,
    offer: String,
    exchange: &Exchange,
) -> Result<Answered, (StatusCode, String)> {
    let Some(answerer) = state.answerer.clone() else {
        return Err((StatusCode::NOT_IMPLEMENTED, "webrtc is not enabled".to_owned()));
    };
    let name = stream.name().to_owned();
    let talk_off = state.talk_off(exchange.grant.as_ref(), &name);
    match answerer.answer(stream, offer, exchange.remote, exchange.user_agent.clone(), talk_off).await {
        Ok(answered) => Ok(answered),
        Err(error) => {
            let fail = crate::routes::refused_offer(state, &name, &error);
            Err((fail.status(), fail.message().to_owned()))
        }
    }
}

fn base64_of(sdp: &str) -> String {
    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, sdp.as_bytes())
}

/// The answer's `Location` and `Accept-Patch`, as the WHEP route's: the
/// session can be ended or trickled to like any other.
fn with_session(
    builder: axum::http::response::Builder,
    exchange: &Exchange,
    answered: &Answered,
) -> axum::http::response::Builder {
    builder
        .header(header::LOCATION, crate::resource::location(&exchange.prefix, &answered.resource))
        .header("Accept-Patch", crate::resource::TRICKLE_CONTENT_TYPE)
}

fn finish(builder: axum::http::response::Builder, body: String) -> Response {
    builder
        .body(axum::body::Body::from(body))
        .unwrap_or_else(|_| answers::fail(StatusCode::INTERNAL_SERVER_ERROR, "response"))
}

/// `POST /stream/<id>/channel/<n>/webrtc`: the offer in the form field `data`
/// (base64), the answer as base64 text. Any stream of the hub may be watched
/// through it, as `POST /api/webrtc?src=` does for the same credential.
pub async fn webrtc(
    State(state): State<ApiState>,
    Path((id, channel)): Path<(String, String)>,
    request: Request,
) -> Response {
    if let Err(stop) = super::routes::checked_id(&id).and_then(|()| super::routes::checked_channel(&channel)) {
        return stop.into();
    }
    let Some(stream) = state.hub.get(&forms::stream_name(&id)) else {
        return answers::fail(StatusCode::NOT_FOUND, "stream not found");
    };
    let exchange = match read(&state, request).await {
        Ok(exchange) => exchange,
        Err(response) => return *response,
    };
    let offer = match forms::offer(&exchange.body) {
        Ok(offer) => offer,
        Err(reason) => return answers::fail(StatusCode::BAD_REQUEST, &reason),
    };
    state.rtsp_to_web.registry.touch(&id);
    match negotiate(&state, stream, offer, &exchange).await {
        Ok(answered) => {
            let builder =
                Response::builder().status(StatusCode::OK).header(header::CONTENT_TYPE, "text/plain; charset=utf-8");
            finish(with_session(builder, &exchange, &answered), base64_of(&answered.sdp))
        }
        Err((status, reason)) => answers::fail(status, &reason),
    }
}

/// `POST /stream/receiver/<id>`: the older server's offer route for a stream
/// that exists (any stream of the hub): the offer in `data`, the answer as
/// base64 text. A failure is `{"error": ...}`.
async fn receiver(State(state): State<ApiState>, Path(id): Path<String>, request: Request) -> Response {
    if !forms::valid_id(&id) {
        return answers::error(StatusCode::BAD_REQUEST, forms::ID_RULE);
    }
    let Some(stream) = state.hub.get(&forms::stream_name(&id)) else {
        return answers::error(StatusCode::NOT_FOUND, "stream not found");
    };
    let exchange = match read(&state, request).await {
        Ok(exchange) => exchange,
        Err(_) => return answers::error(StatusCode::PAYLOAD_TOO_LARGE, "offer too large"),
    };
    let offer = match forms::offer(&exchange.body) {
        Ok(offer) => offer,
        Err(reason) => return answers::error(StatusCode::BAD_REQUEST, &reason),
    };
    state.rtsp_to_web.registry.touch(&id);
    match negotiate(&state, stream, offer, &exchange).await {
        Ok(answered) => {
            let builder =
                Response::builder().status(StatusCode::OK).header(header::CONTENT_TYPE, "text/plain; charset=utf-8");
            finish(with_session(builder, &exchange, &answered), base64_of(&answered.sdp))
        }
        Err((status, reason)) => answers::error(status, &reason),
    }
}

/// The stream a `POST /stream` reads: one that already reads exactly this
/// source (the operator's, or an earlier request's), else a stream made for it,
/// named from the address and removed once nobody has watched it for
/// `api.rtsp_to_web_idle_s`. Making one needs `api.allow_stream_changes` and
/// room in the shim's registry.
fn stream_of(state: &ApiState, url: &str) -> Result<Arc<Stream>, (StatusCode, String)> {
    let spec = SourceSpec::parse(url).map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let reading = state.hub.streams().into_iter().find(|stream| {
        let mut specs = stream.specs();
        specs.next().is_some_and(|only| only == spec) && specs.next().is_none()
    });
    let stream = match reading {
        Some(stream) => stream,
        None => {
            if !state.settings().permissions.stream_changes {
                return Err((
                    StatusCode::FORBIDDEN,
                    crate::streams::forbidden("allow_stream_changes").message().to_owned(),
                ));
            }
            let name = forms::ephemeral_name(url);
            let shim = &state.rtsp_to_web;
            let definition = Definition { name: None, channel_name: None, url: url.to_owned() };
            shim.registry.add(&state.hub, shim.settings.max_streams, shim.settings.idle, &name, &definition).map_err(
                |refusal| match refusal {
                    Refusal::Full(_) => {
                        (StatusCode::SERVICE_UNAVAILABLE, "too many shim streams (api.rtsp_to_web_max)".to_owned())
                    }
                    other => {
                        let (status, reason) = other.parts();
                        (status, reason.to_owned())
                    }
                },
            )?;
            tracing::info!("rtsptoweb: a stream made from a request's address");
            state.hub.get(&name).ok_or((StatusCode::INTERNAL_SERVER_ERROR, "stream not found".to_owned()))?
        }
    };
    state.rtsp_to_web.registry.touch(stream.name());
    Ok(stream)
}

/// `POST /stream`: the older RTSPtoWebRTC server's route, which Home Assistant's
/// client library speaks (`WebRTCClient.offer_stream_id`): the form fields
/// `url` (the camera's address) and `sdp64` (the offer, base64), answered
/// `{"sdp64": <base64 answer>}`, or `{"error": <reason>}` with a status.
async fn stream_form(State(state): State<ApiState>, request: Request) -> Response {
    let exchange = match read(&state, request).await {
        Ok(exchange) => exchange,
        Err(_) => return answers::error(StatusCode::PAYLOAD_TOO_LARGE, "offer too large"),
    };
    let (url, offer) = match forms::stream_form(&exchange.body) {
        Ok(read) => read,
        Err(reason) => return answers::error(StatusCode::BAD_REQUEST, &reason),
    };
    let stream = match stream_of(&state, &url) {
        Ok(stream) => stream,
        Err((status, reason)) => return answers::error(status, &reason),
    };
    match negotiate(&state, stream, offer, &exchange).await {
        Ok(answered) => {
            let body = serde_json::to_string(&json!({"sdp64": base64_of(&answered.sdp)})).unwrap_or_default();
            let builder = Response::builder().status(StatusCode::OK).header(header::CONTENT_TYPE, "application/json");
            finish(with_session(builder, &exchange, &answered), body)
        }
        Err((status, reason)) => answers::error(status, &reason),
    }
}

/// `GET /stream/codec/<id>`: the older server's list of a stream's codecs, a
/// bare JSON array.
async fn codec(State(state): State<ApiState>, Path(id): Path<String>) -> Response {
    if !forms::valid_id(&id) {
        return answers::error(StatusCode::BAD_REQUEST, forms::ID_RULE);
    }
    let Some(stream) = state.hub.get(&forms::stream_name(&id)) else {
        return answers::error(StatusCode::NOT_FOUND, "stream not found");
    };
    answers::json(StatusCode::OK, &Value::Array(super::routes::codec_list(&stream)))
}
