//! A `src` that names no stream may name one a `paths:` pattern serves: a
//! media route asks the hub to make it (`oxrtc_core::Hub::resolve`), after
//! the router's authentication let the request through. The query is not
//! passed on as `$MTX_QUERY`: on these routes it is this server's own
//! (`src`, the media wanted, a credential), never a camera's.

use std::net::IpAddr;
use std::sync::Arc;

use axum::http::StatusCode;
use oxrtc_core::Stream;
use oxrtc_core::paths::{Action, Resolve, ResolveError};

use crate::ApiState;
use crate::routes::{Fail, text};

/// The stream `name` reads, made from its path when there is none: `None`
/// when the name gives no stream, `503` when the server has made all the
/// streams of `paths:` it may for now.
pub(crate) fn resolve(state: &ApiState, name: &str, peer: Option<IpAddr>) -> Result<Option<Arc<Stream>>, Fail> {
    match state.hub.resolve(name, &Resolve { action: Action::Read, peer, query: "" }) {
        Ok(stream) => Ok(Some(stream)),
        Err(error @ (ResolveError::TooManyDynamic | ResolveError::RateLimited)) => {
            Err(text(StatusCode::SERVICE_UNAVAILABLE, error.to_string()))
        }
        Err(error @ (ResolveError::Source(_) | ResolveError::Hub(_))) => {
            tracing::warn!(%error, "api: a path's stream could not be made");
            Ok(None)
        }
        Err(_) => Ok(None),
    }
}
