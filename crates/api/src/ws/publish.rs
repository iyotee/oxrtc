//! A socket opened with `?dst=<stream>` is a publisher's (WHIPR2): go2rtc's
//! `asyncHandler` takes the role from the query alone - `src` a viewer, `dst` a
//! publisher, whatever directions the offer's lines have - and `src` wins when
//! both are given. `dst` must name an existing stream (go2rtc's
//! `streams.Get`; `src` is `GetOrPatch`). The offer is handed to the
//! publisher backend ([`crate::PublisherAnswerer`]) and answered without
//! waiting for candidates, as a viewer's; the session outlives the socket, as
//! go2rtc's producer does (its peer connection's state ends it, not the
//! socket's close), except one whose answer was never sent.
//!
//! A `dst` socket never subscribes (`mse`, `mjpeg`, `hls` and `mp4` look for a
//! `src` and find none) and a `src` socket never publishes: its offer goes to
//! the viewer backend, which refuses one that only sends.

use std::sync::Arc;

use oxrtc_core::{BoxFuture, Stream};

use super::conn::Context;
use crate::ApiState;
use crate::backend::IceRestart;
use crate::backend::{AnswerError, Answered, PublishError, PublishVia, ResourceError};

/// What a socket's offers are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// `?src=`: the offer asks to receive the stream.
    Viewer,
    /// `?dst=`: the offer sends to the stream.
    Publisher,
}

/// Why an offer got no answer, from the backend of its role.
pub(crate) enum Refused {
    Viewer(AnswerError),
    Publisher(PublishError),
}

/// An offer being answered.
pub(crate) type Answering = BoxFuture<'static, Result<Answered, Refused>>;

/// The stream a socket works on and its role: `src` is a viewer's
/// (`GetOrPatch`, so a source may be set under `name`), else `dst` a
/// publisher's, an existing stream only. `None`: go2rtc's `stream not found`.
pub(crate) fn target(context: &Context) -> Option<(Role, Arc<Stream>)> {
    if context.src.as_deref().is_some_and(|src| !src.is_empty()) {
        return context.stream().map(|stream| (Role::Viewer, stream));
    }
    let dst = context.dst.as_deref().filter(|dst| !dst.is_empty())?;
    context.state.hub.get(dst).map(|stream| (Role::Publisher, stream))
}

/// Hands the offer to the backend of `role`; `Err` says why there is none.
pub(crate) fn begin(
    context: &Context,
    role: Role,
    stream: Arc<Stream>,
    sdp: String,
    ice_servers: bool,
) -> Result<Answering, &'static str> {
    match role {
        Role::Viewer => {
            let answerer = context.state.answerer.clone().ok_or("webrtc is not enabled")?;
            let talk_off = context.state.talk_off(context.grant.as_ref(), stream.name());
            let answer = answerer.answer(stream, sdp, context.remote, context.user_agent.clone(), talk_off);
            Ok(Box::pin(async move { answer.await.map_err(Refused::Viewer) }))
        }
        Role::Publisher => {
            let publisher = context.state.publisher.clone().ok_or("publishing is not enabled")?;
            if ice_servers {
                // go2rtc builds the peer connection with the caller's ICE
                // servers; a server that did would open a TURN or STUN
                // relay to any address its caller names (D39, THREAT_MODEL).
                tracing::debug!(stream = %stream.name(), "api: a publisher's own ice_servers are ignored");
            }
            let answer =
                publisher.accept(stream, sdp, context.remote, context.user_agent.clone(), PublishVia::WebSocket);
            Ok(Box::pin(async move { answer.await.map_err(Refused::Publisher) }))
        }
    }
}

/// The words a refused offer is answered with.
pub(crate) fn refusal(state: &ApiState, stream: &str, refused: &Refused) -> String {
    match refused {
        Refused::Viewer(error) => crate::routes::refused_offer(state, stream, error).message().to_owned(),
        Refused::Publisher(error) => {
            if *error != PublishError::Busy {
                tracing::warn!(stream = %stream, "api: publisher refused over websocket: {error}");
            }
            error.to_string()
        }
    }
}

/// Adds a candidate to the session of `resource`, of the backend of `role`.
pub(crate) fn trickle(
    state: &ApiState,
    role: Role,
    resource: String,
    fragment: String,
) -> Option<BoxFuture<'static, Result<Option<IceRestart>, ResourceError>>> {
    match role {
        Role::Viewer => state.answerer.clone().map(|answerer| answerer.trickle(resource, fragment)),
        Role::Publisher => state.publisher.clone().map(|publisher| publisher.trickle(resource, fragment)),
    }
}

/// Ends the session of `resource`, of the backend of `role`.
pub(crate) fn close(
    state: &ApiState,
    role: Role,
    resource: String,
) -> Option<BoxFuture<'static, Result<(), ResourceError>>> {
    match role {
        Role::Viewer => state.answerer.clone().map(|answerer| answerer.close(resource)),
        Role::Publisher => state.publisher.clone().map(|publisher| publisher.close(resource)),
    }
}
