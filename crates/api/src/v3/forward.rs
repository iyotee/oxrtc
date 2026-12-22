//! `GET /v3/paths/forward-dests/list?path=` and `/get?path=&id=` (and the
//! deprecated `/v3/paths/forward/...`), `internal/api/api_forward_dests.go`.
//!
//! The forwarding lane (F25) owns the destinations; until it registers its
//! record the answers are the true ones for a server with none: a path with
//! no destination lists an empty page, and any id is `404 forward
//! destination not found`. The order of the checks is MediaMTX's (the id is
//! read first on `get`, then the path, then the destination), so a client
//! that probes with a bad id gets the bad-id answer whether or not the path
//! exists.

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde::Serialize;

use crate::ApiState;
use crate::control_v1::authz::{self, Action};
use crate::control_v1::{V1Error, fail, ok};
use crate::paths_query::PathsQuery;
use crate::routes::Query;

/// `GET /v3/paths/forward-dests/list?path=<name>`.
pub(crate) async fn list(State(state): State<ApiState>, uri: Uri) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    let query = Query::of(&uri).map_err(|e| fail(StatusCode::BAD_REQUEST, e.message()))?;
    path_of(&state, &query)?;
    // Read for its refusals: MediaMTX paginates after the path check.
    PathsQuery::read(&query).map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Listed {
        item_count: usize,
        page_count: usize,
        items: [(); 0],
    }
    Ok(ok(&Listed { item_count: 0, page_count: 0, items: [] }))
}

/// `GET /v3/paths/forward-dests/get?path=<name>&id=<uuid>`.
pub(crate) async fn get(State(state): State<ApiState>, uri: Uri) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    let query = Query::of(&uri).map_err(|e| fail(StatusCode::BAD_REQUEST, e.message()))?;
    super::uuid::parse(query.first("id").unwrap_or_default()).map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    path_of(&state, &query)?;
    Err(fail(StatusCode::NOT_FOUND, "forward destination not found"))
}

/// The `path` of the query, which must be a stream: `400 invalid path` when
/// empty, `404 path not found` when no stream has the name.
fn path_of(state: &ApiState, query: &Query) -> Result<String, V1Error> {
    let name = query.first("path").unwrap_or_default();
    if name.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "invalid path"));
    }
    state
        .hub
        .get(name)
        .map(|stream| stream.name().to_owned())
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "path not found"))
}
