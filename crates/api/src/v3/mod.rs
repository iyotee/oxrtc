//! MediaMTX's control API, runtime side, under `/v3` (F21C3): a script, an
//! exporter, a dashboard or a Home Assistant add-on written for MediaMTX's
//! `apiAddress` reaches oxrtc by changing a port. Served on the API's listener
//! behind the same authentication, cross-site guard and request deadline as
//! every route; `api.v3: false` leaves every route out (`404`).
//!
//! What is bound today, with MediaMTX's names, camelCase JSON and error words
//! (`internal/api/api.go`, 1.21.3): `GET /v3/info`, `/v3/paths/list`,
//! `/v3/paths/get/*name`, `/v3/paths/forward-dests/list|get` (and the
//! deprecated `/v3/paths/forward/...`), `/v3/paths/static-sources/get/*name`.
//! The path item is [`crate::paths_build::item`] - the one implementation,
//! two mounts, with `GET /api/paths` - and a list is read by
//! [`crate::paths_query::PathsQuery`], which carries MediaMTX's own refusals
//! (`strconv.ParseUint: parsing "abc": invalid syntax`) and, unlike MediaMTX,
//! a bound of 1,000 items a page.
//!
//! The session and connection kinds (`/v3/rtsp/sessions`, `/v3/rtmp/conns`,
//! `/v3/webrtc/sessions`, `/v3/hls/muxers` ...) are each registered when a
//! source of the kind exists, as MediaMTX registers a kind only when its
//! server runs: a kind that does not run is `404`. They wait for the
//! observatory contract (F21O1), which gives every kind one record to map.
//!
//! Permissions: a read of the control API is [`Action::Read`] of the seam
//! the native API v1 uses, so `/v3` adds no permission to anything `/api/v1`
//! does not already have (a row of `docs/THREAT_MODEL.md`).

pub(crate) mod forward;
pub(crate) mod paths;
pub(crate) mod uuid;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use serde::Serialize;

use crate::ApiState;
use crate::control_v1::authz::{self, Action};
use crate::control_v1::{V1Error, fail, ok};

/// Every `/v3` route, merged into [`crate::routes::router`] by one line when
/// `api.v3` is on.
pub(crate) fn router() -> Router<ApiState> {
    Router::new()
        .route("/v3/info", get(info))
        .route("/v3/paths/list", get(paths::list))
        .route("/v3/paths/get/{*name}", get(paths::get))
        // MediaMTX answers `400 invalid name` for an empty name (its wildcard
        // includes the slash, and a name shorter than two bytes is refused).
        .route("/v3/paths/get/", get(invalid_name))
        .route("/v3/paths/forward-dests/list", get(forward::list))
        .route("/v3/paths/forward-dests/get", get(forward::get))
        .route("/v3/paths/forward/list", get(forward::list))
        .route("/v3/paths/forward/get", get(forward::get))
        .route("/v3/paths/static-sources/get/{*name}", get(paths::static_source))
        .route("/v3/paths/static-sources/get/", get(invalid_name))
}

async fn invalid_name(State(state): State<ApiState>) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    Err(fail(StatusCode::BAD_REQUEST, "invalid name"))
}

/// `GET /v3/info`: `{version, started}` (`defs.APIInfo`).
async fn info(State(state): State<ApiState>) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    #[derive(Serialize)]
    struct Info {
        version: String,
        started: String,
    }
    Ok(ok(&Info { version: state.version.to_string(), started: crate::control_v1::info::started_at() }))
}

/// The name a wildcard route carries. MediaMTX reads it with a leading slash
/// and refuses a name shorter than two bytes (`/` alone); here the extractor
/// has dropped the slash, so an empty name is the refusal.
pub(crate) fn name_of(Path(name): Path<String>) -> Result<String, V1Error> {
    if name.is_empty() { Err(fail(StatusCode::BAD_REQUEST, "invalid name")) } else { Ok(name) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_name_is_invalid_and_any_other_is_kept() {
        assert_eq!(name_of(Path(String::new())).unwrap_err().status(), StatusCode::BAD_REQUEST);
        assert_eq!(name_of(Path("live/cam".into())).unwrap(), "live/cam");
    }
}
