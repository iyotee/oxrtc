//! `GET /v3/paths/list`, `/v3/paths/get/*name` and
//! `/v3/paths/static-sources/get/*name` (`internal/api/api_paths.go`,
//! `api_static_sources.go`). The path item and the page are those of
//! `GET /api/paths` ([`crate::paths_routes`]): one implementation, two mounts.

use axum::extract::{Path, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use oxrtc_core::info::SourceState;
use serde::Serialize;

use super::name_of;
use crate::ApiState;
use crate::control_v1::authz::{self, Action};
use crate::control_v1::{V1Error, fail, ok};
use crate::paths_query::PathsQuery;
use crate::routes::Query;

/// `GET /v3/paths/list?page=&itemsPerPage=`.
pub(crate) async fn list(State(state): State<ApiState>, uri: Uri) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    let query = Query::of(&uri).map_err(|e| fail(StatusCode::BAD_REQUEST, e.message()))?;
    let asked = PathsQuery::read(&query).map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    Ok(ok(&crate::paths_routes::page(&state, &asked)))
}

/// `GET /v3/paths/get/<name>`.
pub(crate) async fn get(State(state): State<ApiState>, name: Path<String>) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    let name = name_of(name)?;
    Ok(ok(&crate::paths_routes::one(&state, &name)?))
}

/// What a static source reports (`defs.APIStaticSource`). The hub does not
/// date a source's start (the same debt as a path's `readyTime`, which `GET
/// /v3/paths/get` answers `null`, where the schema allows it), so `created`
/// is when this server started - a string the schema requires, right to
/// the second for a source the file configures - and the type-specific block
/// carries only what the hub counts.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StaticSource {
    created: String,
    state: &'static str,
    last_error: String,
    #[serde(rename = "type")]
    kind: String,
    type_specific: TypeSpecific,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TypeSpecific {
    inbound_bytes: u64,
}

/// `GET /v3/paths/static-sources/get/<name>`: the source the file configures
/// for the path (not a publisher's session, which is no static source:
/// `404 path has no static source`).
pub(crate) async fn static_source(State(state): State<ApiState>, name: Path<String>) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    let name = name_of(name)?;
    let stream = state.hub.get(&name).ok_or_else(|| fail(StatusCode::NOT_FOUND, "path not found"))?;
    let snapshot = stream.snapshot();
    let source = snapshot
        .sources
        .iter()
        .find(|s| matches!(s.state, SourceState::Running | SourceState::Publishing))
        .or_else(|| snapshot.sources.first())
        .filter(|s| crate::paths_build::scheme(&s.url) != "publisher")
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "path has no static source"))?;
    let state_word = match source.state {
        SourceState::Running | SourceState::Publishing => "running",
        SourceState::Failed { .. } | SourceState::Retrying { .. } => "error",
        _ => "idle",
    };
    Ok(ok(&StaticSource {
        created: crate::control_v1::info::started_at(),
        state: state_word,
        last_error: source.last_error.clone().unwrap_or_default(),
        kind: crate::paths_build::source_type(&crate::paths_build::scheme(&source.url)),
        type_specific: TypeSpecific { inbound_bytes: source.bytes },
    }))
}
