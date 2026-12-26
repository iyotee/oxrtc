//! `/api/v1/config/streams`: a stream's configuration object, read and
//! written (F21G3). The writes are [`super::write::Turn`]'s.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde::Serialize;
use serde_json::Value;

use super::model::{MAX_BODY, StreamConfig};
use super::write::{Turn, admit};
use super::{Answer, Meta, body_of, json_of, merge, refuse};
use crate::ApiState;
use crate::control_v1::authz::{self, Action};
use crate::control_v1::page::Page;
use crate::routes::Query;

/// `GET /api/v1/config/streams?page=&per_page=`: every stream's object by
/// name, each with its `etag`, as MediaMTX lists its paths' configurations.
pub(crate) async fn list(State(state): State<ApiState>, uri: axum::http::Uri) -> Answer {
    authz::allow(&state, Action::Read)?;
    let query = Query::of(&uri).map_err(|e| refuse(StatusCode::BAD_REQUEST, e.message()))?;
    let page = Page::of(&query)?;
    let mut names: Vec<String> = state.hub.streams().iter().map(|s| s.name().to_owned()).collect();
    names.sort_unstable();
    let (slice, listing) = page.slice(&names);
    let items: Vec<Value> = slice
        .iter()
        .filter_map(|name| {
            let config = StreamConfig::of(&state, name)?;
            let mut shown = config.view(name);
            if let Some(map) = shown.as_object_mut() {
                map.insert("etag".to_owned(), Value::String(state.config_v1.tagger.etag(name, &config)));
            }
            Some(shown)
        })
        .collect();
    #[derive(Serialize)]
    struct Listed {
        page_count: usize,
        item_count: usize,
        /// The options an object may carry besides `sources`, each with its meaning.
        options: std::collections::BTreeMap<&'static str, &'static str>,
        items: Vec<Value>,
    }
    let options = super::options::OPTIONS.iter().map(|o| (o.name(), o.describes())).collect();
    Ok(crate::control_v1::ok(&Listed {
        page_count: listing.page_count,
        item_count: listing.item_count,
        options,
        items,
    }))
}

/// `GET /api/v1/config/streams/{name}`: the object, with its `ETag`; a
/// matching `If-None-Match` answers `304`.
pub(crate) async fn get(State(state): State<ApiState>, Path(name): Path<String>, request: Request) -> Answer {
    authz::allow(&state, Action::Read)?;
    let Some(config) = StreamConfig::of(&state, &name) else {
        return Err(refuse(StatusCode::NOT_FOUND, "stream not found"));
    };
    let tag = state.config_v1.tagger.etag(&name, &config);
    let wanted = request.headers().get_all(header::IF_NONE_MATCH).iter().filter_map(|v| v.to_str().ok());
    let current = wanted.flat_map(|v| v.split(',')).any(|t| t.trim() == tag || t.trim() == "*");
    let mut response: Response = if current {
        let mut empty = crate::control_v1::written(StatusCode::NOT_MODIFIED, Vec::new());
        empty.headers_mut().remove(header::CONTENT_TYPE);
        empty
    } else {
        crate::control_v1::ok(&config.view(&name))
    };
    if let Ok(value) = HeaderValue::from_str(&tag) {
        response.headers_mut().insert(header::ETAG, value);
    }
    Ok(response)
}

/// `PUT /api/v1/config/streams/{name}`: the object becomes exactly the body
/// (a key left out is removed, as a `PUT` means): `201` when the stream is
/// new, else `200`.
pub(crate) async fn put(State(state): State<ApiState>, Path(name): Path<String>, request: Request) -> Answer {
    let meta = Meta::of(&request)?;
    admit(&state, &meta)?;
    let headers = request.headers().clone();
    let body = body_of(request, MAX_BODY).await?;
    let json = json_of(&headers, &body, false)?;
    let mut next = StreamConfig::from_json(&name, &json).map_err(|e| refuse(StatusCode::BAD_REQUEST, e.to_string()))?;
    let turn = Turn::begin(&state, &meta, &name).await?;
    next.sources = given_back(turn.before.as_ref(), next.sources);
    turn.commit("put", Some(next)).await
}

/// `PATCH /api/v1/config/streams/{name}`: an RFC 7386 merge patch of the
/// object (`null` removes a key; `sources`, an array, is replaced whole).
pub(crate) async fn patch(State(state): State<ApiState>, Path(name): Path<String>, request: Request) -> Answer {
    let meta = Meta::of(&request)?;
    admit(&state, &meta)?;
    let headers = request.headers().clone();
    let body = body_of(request, MAX_BODY).await?;
    let patch = json_of(&headers, &body, true)?;
    merge::measure(&patch).map_err(|e| refuse(StatusCode::BAD_REQUEST, e.to_string()))?;
    let turn = Turn::begin(&state, &meta, &name).await?;
    let Some(current) = turn.before.as_ref() else {
        return Err(refuse(StatusCode::NOT_FOUND, "stream not found"));
    };
    let mut merged = current.secret_json(&name);
    merge::apply(&mut merged, &patch);
    let mut next =
        StreamConfig::from_json(&name, &merged).map_err(|e| refuse(StatusCode::BAD_REQUEST, e.to_string()))?;
    next.sources = given_back(Some(current), next.sources);
    turn.commit("patch", Some(next)).await
}

/// `DELETE /api/v1/config/streams/{name}`: the stream ends with its
/// consumers; `404` when there is none.
pub(crate) async fn delete(State(state): State<ApiState>, Path(name): Path<String>, request: Request) -> Answer {
    let meta = Meta::of(&request)?;
    admit(&state, &meta)?;
    let turn = Turn::begin(&state, &meta, &name).await?;
    if turn.before.is_none() {
        return Err(refuse(StatusCode::NOT_FOUND, "stream not found"));
    }
    turn.commit("delete", None).await
}

/// `sources` with each one that is the redacted form of a source the stream
/// has now given that source back: a client that sends what it read keeps
/// the passwords it never saw.
fn given_back(current: Option<&StreamConfig>, sources: Vec<String>) -> Vec<String> {
    let existing = current
        .map(|config| config.sources.iter().filter_map(|s| oxrtc_core::SourceSpec::parse(s).ok()).collect())
        .unwrap_or_default();
    crate::streams::restore_redacted(existing, sources)
}
