//! go2rtc's WHIP, `POST /api/webrtc?dst=<stream>` (F11), and the other two
//! methods its `syncHandler` takes there: `DELETE /api/webrtc?id=` and
//! `OPTIONS`. [`publish`] is the one call to the [`PublisherAnswerer`] over
//! HTTP, which MediaMTX's `/<name>/whip` (`mediamtx_paths.rs`) words its own
//! way.
//!
//! [`PublisherAnswerer`]: crate::backend::PublisherAnswerer

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use oxrtc_core::Stream;

use crate::ApiState;
use crate::backend::{Answered, PublishError, PublishVia};
use crate::routes::{Query, Reply, offer_body, text};

/// The publisher backend's answer to an offer for `stream`, or the status and
/// the words that say why not (logged, but not a refusal for want of a place).
pub(crate) async fn publish(
    state: &ApiState,
    stream: Arc<Stream>,
    sdp: String,
    remote: Option<SocketAddr>,
    user_agent: Option<String>,
) -> Result<Answered, (StatusCode, String)> {
    let Some(publisher) = state.publisher.clone() else {
        return Err((StatusCode::NOT_IMPLEMENTED, "publishing is not enabled".to_owned()));
    };
    let name = stream.name().to_owned();
    publisher.accept(stream, sdp, remote, user_agent, PublishVia::Http).await.map_err(|refused| {
        if refused != PublishError::Busy {
            tracing::warn!(stream = %name, "api: publisher refused over whip: {refused}");
        }
        let status = match &refused {
            PublishError::BadOffer(_) => StatusCode::BAD_REQUEST,
            PublishError::NoUsableTrack(_) => StatusCode::NOT_ACCEPTABLE,
            PublishError::AlreadyPublishing => StatusCode::CONFLICT,
            PublishError::Busy => StatusCode::SERVICE_UNAVAILABLE,
            PublishError::Unsupported(_) => StatusCode::NOT_IMPLEMENTED,
            PublishError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let message = match refused {
            PublishError::BadOffer(reason)
            | PublishError::NoUsableTrack(reason)
            | PublishError::Unsupported(reason) => reason,
            other => other.to_string(),
        };
        (status, message)
    })
}

/// `POST /api/webrtc?dst=<stream>`: the body is the publisher's offer, whatever
/// its `Content-Type` (go2rtc reads it raw; `application/json` is also taken as
/// `{"sdp": ...}` and answered in kind). `201` with the answer and the
/// session's resource.
pub(crate) async fn offer(state: ApiState, dst: &str, request: Request) -> Reply {
    let stream = state.hub.get(dst).ok_or_else(|| text(StatusCode::NOT_FOUND, "stream not found"))?;
    let remote = crate::mp4::remote(request.extensions());
    let user_agent = request.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let form = crate::routes::OfferForm::of(request.headers()).of_publisher();
    let prefix = crate::resource::public_prefix(&state, request.headers());
    let body = offer_body(&state, request).await.map_err(|(status, why)| text(status, why))?;
    let sdp = form.offer(&body)?;
    let answered = publish(&state, stream, sdp, remote, user_agent).await.map_err(|(status, why)| {
        let mut refused = text(status, why);
        refused.retry_after = (status == StatusCode::SERVICE_UNAVAILABLE).then_some(1);
        refused
    })?;
    Ok(form.answer(answered, &prefix))
}

/// `DELETE /api/webrtc?id=<id>`, go2rtc's: the session ends as with
/// `DELETE /api/webrtc/<id>`. `400` without an id.
pub(crate) async fn delete_by_query(State(state): State<ApiState>, uri: Uri) -> Reply {
    let query = Query::of(&uri)?;
    let id = query.first("id").filter(|id| !id.is_empty());
    let id = id.ok_or_else(|| text(StatusCode::BAD_REQUEST, "id is required"))?;
    crate::resource::delete(State(state), axum::extract::Path(id.to_owned())).await
}

/// `OPTIONS /api/webrtc` that is no preflight: `204`, as go2rtc.
pub(crate) async fn options() -> Response {
    let allow = axum::http::HeaderValue::from_static("POST, DELETE, OPTIONS");
    (StatusCode::NO_CONTENT, [(header::ALLOW, allow)]).into_response()
}
