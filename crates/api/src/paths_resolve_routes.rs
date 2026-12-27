//! `GET /api/paths/resolve?name=live/abc[&query=...]`: the dry run of the path
//! table (N-PATHS-REGEX PA3), oxrtc's own (MediaMTX answers the question only
//! in its log).
//!
//! It reads the table of the file, creates nothing and connects to nothing
//! ([`crate::paths_resolve`] says what it returns). Only the authenticated
//! caller reads it (it shows which names and sources the file holds), at most
//! [`QUESTIONS_PER_MINUTE`] times a minute from one address, and a name is at
//! most [`crate::paths_resolve::MAX_ASKED_NAME`] bytes.

use std::time::Instant;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use oxrtc_core::paths::MAX_QUERY_LEN;

use crate::ApiState;
use crate::control_v1::authz::{self, Action};
use crate::control_v1::{V1Error, fail, ok};
use crate::paths_config_routes::backend;
use crate::paths_resolve::{MAX_ASKED_NAME, listing, resolve};
use crate::routes::Query;

/// Questions one address may ask in a minute.
pub(crate) const QUESTIONS_PER_MINUTE: u32 = 64;

/// The route, merged into [`crate::routes::router`] behind its layers.
pub(crate) fn router() -> Router<ApiState> {
    Router::new().route("/api/paths/resolve", get(ask)).route("/api/paths/table", get(table))
}

/// `GET /api/paths/table`: the table in the order a lookup tries it, with
/// the hub's streams placed in it; what the web interface's page shows.
async fn table(State(state): State<ApiState>) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    let section = backend(&state)?.current();
    let built = state.path_table.table(&section).map_err(|why| {
        fail(StatusCode::UNPROCESSABLE_ENTITY, format!("the paths: section cannot be turned into a table: {why}"))
    })?;
    Ok(ok(&listing(&built, &state.hub)))
}

async fn ask(State(state): State<ApiState>, request: Request) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    let peer = crate::mp4::remote(request.extensions()).map(|a| a.ip());
    if !state.path_resolves.allow(crate::session::address_group(peer), Instant::now()) {
        return Err(fail(
            StatusCode::TOO_MANY_REQUESTS,
            format!("too many questions: at most {QUESTIONS_PER_MINUTE} a minute from one address"),
        ));
    }
    let query = Query::of(request.uri()).map_err(|e| fail(StatusCode::BAD_REQUEST, e.message()))?;
    let name = query
        .first("name")
        .filter(|n| !n.is_empty())
        .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "the query parameter name is required"))?;
    if name.len() > MAX_ASKED_NAME {
        return Err(fail(StatusCode::BAD_REQUEST, format!("name is at most {MAX_ASKED_NAME} bytes")));
    }
    let sent = query.first("query").unwrap_or("");
    if sent.len() > MAX_QUERY_LEN {
        return Err(fail(StatusCode::BAD_REQUEST, format!("query is at most {MAX_QUERY_LEN} bytes")));
    }
    let section = backend(&state)?.current();
    let table = state.path_table.table(&section);
    Ok(ok(&resolve(&table, &state.hub, name, sent)))
}
