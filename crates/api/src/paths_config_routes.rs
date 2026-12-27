//! The path configuration over HTTP (N-PATHS-REGEX PA2): `GET`, `POST`, `PATCH`,
//! `PUT` and `DELETE /api/paths/config[?name=N]`, and `GET` and `PATCH
//! /api/paths/defaults`, with MediaMTX's semantics and words
//! (`/v3/config/paths/*` and `/v3/config/pathdefaults/*` on 1.21.3, measured:
//! [`crate::paths_store`] says what each change does).
//!
//! Reads answer the authenticated caller; every change answers `403` unless
//! `api.allow_path_changes` holds, wants `Content-Type: application/json`,
//! is a body of at most [`MAX_BODY_BYTES`], and is counted per address (at most
//! [`CHANGES_PER_MINUTE`] a minute: a loop gone wrong must not rewrite the table a
//! thousand times a second). The cross-site guard and the authentication of the
//! router run first, as for every route. MediaMTX's `/v3` spells the same
//! handlers its own way ([`crate::v3`]).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use serde_json::json;

use crate::ApiState;
use crate::config::PathsSection;
use crate::control_v1::authz::{self, Action};
use crate::control_v1::{V1Error, fail, ok, ok_status};
use crate::paths_conf_json::{MAX_BODY_BYTES, conf_json};
use crate::paths_guard::guard;
use crate::paths_query::PathsQuery;
use crate::paths_store::{Change, PathsBackend, PathsFailure, apply, canonical};
use crate::routes::Query;

/// Changes one address may make in a minute.
pub(crate) const CHANGES_PER_MINUTE: u32 = 20;
const WINDOW: Duration = Duration::from_secs(60);
/// Addresses counted at once (the others are refused while the table is full).
const MAX_ADDRESSES: usize = 4096;

/// The router of the native routes, merged into [`crate::routes::router`].
pub(crate) fn router() -> Router<ApiState> {
    Router::new()
        .route("/api/paths/config", get(list).post(add).patch(patch).put(replace).delete(remove))
        .route("/api/paths/defaults", get(defaults).patch(patch_defaults))
}

async fn add(state: State<ApiState>, request: Request) -> Result<Response, V1Error> {
    change(state, request, Verb::Add).await
}

async fn patch(state: State<ApiState>, request: Request) -> Result<Response, V1Error> {
    change(state, request, Verb::Patch).await
}

async fn replace(state: State<ApiState>, request: Request) -> Result<Response, V1Error> {
    change(state, request, Verb::Replace).await
}

async fn remove(state: State<ApiState>, request: Request) -> Result<Response, V1Error> {
    change(state, request, Verb::Remove).await
}

async fn patch_defaults(state: State<ApiState>, request: Request) -> Result<Response, V1Error> {
    change(state, request, Verb::Defaults).await
}

/// A fixed window of a minute per address.
#[derive(Debug)]
pub(crate) struct Changes {
    limit: u32,
    window: Mutex<(Instant, HashMap<IpAddr, u32>)>,
}

impl Changes {
    pub(crate) fn new() -> Self {
        Self::with_limit(CHANGES_PER_MINUTE)
    }

    /// A window that lets one address through `limit` times a minute (the
    /// dry run of PA3 counts its questions the same way).
    pub(crate) fn with_limit(limit: u32) -> Self {
        Self { limit, window: Mutex::new((Instant::now(), HashMap::new())) }
    }

    /// Whether `address` may change the table at `now`; counts the call when it may.
    pub(crate) fn allow(&self, address: IpAddr, now: Instant) -> bool {
        let mut held = self.window.lock().unwrap_or_else(PoisonError::into_inner);
        if now.saturating_duration_since(held.0) >= WINDOW {
            *held = (now, HashMap::new());
        }
        if !held.1.contains_key(&address) && held.1.len() >= MAX_ADDRESSES {
            return false;
        }
        let count = held.1.entry(address).or_insert(0);
        if *count >= self.limit {
            return false;
        }
        *count += 1;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verb {
    Add,
    Patch,
    Replace,
    Remove,
    Defaults,
}

/// The backend, or `501` when the binary gave none.
pub(crate) fn backend(state: &ApiState) -> Result<Arc<dyn PathsBackend>, V1Error> {
    state
        .paths
        .clone()
        .ok_or_else(|| fail(StatusCode::NOT_IMPLEMENTED, "the path configuration is not available in this build"))
}

pub(crate) fn failure(failure: PathsFailure) -> V1Error {
    fail(StatusCode::from_u16(failure.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), failure.message)
}

/// The entries of a section as a page: every key with the value in force.
fn page(section: &PathsSection, asked: &PathsQuery) -> serde_json::Value {
    let mut names: Vec<&str> = section.entries.iter().map(|(name, _)| name.as_str()).collect();
    names.sort_unstable();
    let (window, page_count) = asked.window(names.len());
    let items: Vec<serde_json::Value> = names
        .get(window)
        .unwrap_or_default()
        .iter()
        .filter_map(|name| {
            let (_, entry) = section.entries.iter().find(|(n, _)| n == name)?;
            Some(conf_json(&shown_name(name), &section.defaults, entry))
        })
        .collect();
    json!({"itemCount": names.len(), "pageCount": page_count, "items": items})
}

/// An entry's name as MediaMTX lists it: `all` is `all_others`.
fn shown_name(name: &str) -> String {
    canonical(name).unwrap_or_else(|_| name.to_owned())
}

/// One entry by its literal name: `404 path configuration not found`.
pub(crate) fn one(section: &PathsSection, name: &str) -> Result<serde_json::Value, V1Error> {
    let wanted = canonical(name).map_err(|_| not_found())?;
    let (found, entry) = section.entries.iter().find(|(n, _)| shown_name(n) == wanted).ok_or_else(not_found)?;
    Ok(conf_json(&shown_name(found), &section.defaults, entry))
}

fn not_found() -> V1Error {
    fail(StatusCode::NOT_FOUND, "path configuration not found")
}

/// `GET /api/paths/config`: a page of every entry, or the one `name=` names.
async fn list(State(state): State<ApiState>, uri: axum::http::Uri) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    let query = Query::of(&uri).map_err(|e| fail(StatusCode::BAD_REQUEST, e.message()))?;
    let asked = PathsQuery::read(&query).map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    let section = backend(&state)?.current();
    match &asked.name {
        Some(name) => Ok(ok(&one(&section, name)?)),
        None => Ok(ok(&page(&section, &asked))),
    }
}

/// `GET /api/paths/defaults`: `pathDefaults:` with MediaMTX's own for what it leaves out.
async fn defaults(State(state): State<ApiState>) -> Result<Response, V1Error> {
    authz::allow(&state, Action::Read)?;
    let section = backend(&state)?.current();
    Ok(ok(&defaults_json(&section)))
}

pub(crate) fn defaults_json(section: &PathsSection) -> serde_json::Value {
    conf_json("", &crate::config::PathPartial::default(), &section.defaults)
}

/// Whether a change may start: the switch, the address's turn, a JSON body.
fn admit(state: &ApiState, request: &Request, verb: Verb) -> Result<(), V1Error> {
    if !state.settings().permissions.path_changes {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "disabled by configuration: set api.allow_path_changes: true in the file to allow it",
        ));
    }
    let peer = crate::mp4::remote(request.extensions()).map(|a| a.ip());
    if !state.path_changes.allow(crate::session::address_group(peer), Instant::now()) {
        return Err(fail(
            StatusCode::TOO_MANY_REQUESTS,
            format!("too many changes: at most {CHANGES_PER_MINUTE} a minute from one address"),
        ));
    }
    if verb != Verb::Remove && !is_json(request.headers()) {
        return Err(fail(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "the body must be sent with Content-Type: application/json",
        ));
    }
    Ok(())
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json")))
}

/// `POST`, `PATCH`, `PUT` and `DELETE /api/paths/config?name=N`, and `PATCH /api/paths/defaults`.
async fn change(State(state): State<ApiState>, request: Request, verb: Verb) -> Result<Response, V1Error> {
    admit(&state, &request, verb)?;
    let name = if verb == Verb::Defaults {
        String::new()
    } else {
        let query = Query::of(request.uri()).map_err(|e| fail(StatusCode::BAD_REQUEST, e.message()))?;
        query
            .first("name")
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "the query parameter name is required"))?
    };
    let body = to_bytes(request.into_body(), MAX_BODY_BYTES + 1)
        .await
        .map_err(|_| fail(StatusCode::PAYLOAD_TOO_LARGE, format!("the body is larger than {MAX_BODY_BYTES} bytes")))?;
    submit(&state, verb, &name, &body)?;
    Ok(ok_status())
}

/// One change through the backend: the one implementation behind this route
/// and MediaMTX's `/v3/config/...` ones.
pub(crate) fn submit(state: &ApiState, verb: Verb, name: &str, body: &[u8]) -> Result<(), V1Error> {
    let table = backend(state)?;
    let which = |section: &PathsSection| {
        let next = apply(
            section,
            match verb {
                Verb::Add => Change::Add(name, body),
                Verb::Patch => Change::Patch(name, body),
                Verb::Replace => Change::Replace(name, body),
                Verb::Remove => Change::Remove(name),
                Verb::Defaults => Change::PatchDefaults(body),
            },
        )?;
        guard(state, section, &next)?;
        Ok(next)
    };
    table.update(&mut |section| which(section)).map_err(failure)?;
    tracing::warn!(change = ?verb, "api: the path configuration was changed through the API");
    Ok(())
}

#[cfg(test)]
#[path = "paths_config_routes_tests.rs"]
mod tests;
