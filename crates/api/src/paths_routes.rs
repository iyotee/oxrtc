//! `GET /api/paths`: the runtime paths, in MediaMTX's words (N-PATHS-REGEX
//! PA1). Without `name`, a page of every path; with `name=live/cam`, that one
//! (`404 {"status":"error","error":"path not found"}` for a name no stream has).
//!
//! The same answer as MediaMTX's `GET /v3/paths/list` and `/v3/paths/get/<name>`
//! ([`crate::paths_json`] says which keys), under the API's authentication, its
//! cross-site guard and its request deadline like every route. The listing is an
//! inventory - names, sources and counters, never a credential (a source's URL is
//! not in it at all) - and only the caller who is authenticated reads it. A
//! page is at most [`crate::paths_query::MAX_ITEMS_PER_PAGE`] paths, and only
//! the paths of the page are snapshotted.

use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use axum::routing::get;

use crate::ApiState;
use crate::control_v1::authz::{self, Action};
use crate::control_v1::{V1Error, fail, ok};
use crate::paths_build::item;
use crate::paths_json::{PathItem, PathList};
use crate::paths_query::PathsQuery;
use crate::routes::Query;

/// The route, merged into [`crate::routes::router`] behind its layers.
pub(crate) fn router() -> Router<ApiState> {
    Router::new().route("/api/paths", get(list))
}

async fn list(State(state): State<ApiState>, uri: Uri) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    let query = Query::of(&uri).map_err(|e| fail(StatusCode::BAD_REQUEST, e.message()))?;
    let asked = PathsQuery::read(&query).map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    match &asked.name {
        Some(name) => Ok(ok(&one(&state, name)?)),
        None => Ok(ok(&page(&state, &asked))),
    }
}

/// The path of one stream, `404 path not found` for a name no stream has:
/// the one implementation behind `GET /api/paths?name=` and MediaMTX's
/// `GET /v3/paths/get/<name>` ([`crate::v3`]).
pub(crate) fn one(state: &ApiState, name: &str) -> Result<PathItem, V1Error> {
    // `conf_name` is the name itself until the path table resolves
    // patterns (PC3): every stream of the hub is a plain entry.
    let stream = state.hub.get(name).ok_or_else(|| fail(StatusCode::NOT_FOUND, "path not found"))?;
    Ok(item(&stream.snapshot(), stream.name()))
}

/// A page of every path, by name: behind `GET /api/paths` and `GET
/// /v3/paths/list`. Only the paths of the page are snapshotted.
pub(crate) fn page(state: &ApiState, asked: &PathsQuery) -> PathList {
    let mut streams = state.hub.streams();
    streams.sort_by(|a, b| a.name().cmp(b.name()));
    let (window, page_count) = asked.window(streams.len());
    let items =
        streams.get(window).unwrap_or_default().iter().map(|stream| item(&stream.snapshot(), stream.name())).collect();
    PathList { item_count: streams.len(), page_count, items }
}
