//! `POST /api/v1/config/validate` (F21G3): checks a configuration or a stream
//! object and applies nothing.
//!
//! The body is `{"stream": {"name": ..., "sources": [...], ...}}` (the object
//! `PUT /api/v1/config/streams/{name}` takes, plus its name), or
//! `{"config": "<the file's text>"}`, or the file's text itself as
//! `application/yaml` / `text/yaml` / `text/plain`. A well-formed request is
//! answered `200` with `valid` and the `errors` found (a message names a key,
//! never a value): a form can show them without reading a status. `config` is
//! held to what `POST /api/config` would accept now, protected keys
//! included. go2rtc's editor checks the YAML in the page; MediaMTX has no
//! check at all.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use serde::Serialize;
use serde_json::Value;

use super::model::StreamConfig;
use super::{Answer, Meta, body_of, json_of, refuse};
use crate::ApiState;
use crate::config::MAX_CONFIG_BYTES;
use crate::control_v1::authz::{self, Action};

#[derive(Serialize)]
struct Verdict {
    status: &'static str,
    valid: bool,
    errors: Vec<Problem>,
}

#[derive(Serialize)]
struct Problem {
    message: String,
}

fn verdict(errors: Vec<String>) -> axum::response::Response {
    let valid = errors.is_empty();
    crate::control_v1::ok(&Verdict {
        status: "ok",
        valid,
        errors: errors.into_iter().map(|message| Problem { message }).collect(),
    })
}

fn is_text(headers: &HeaderMap) -> bool {
    let kind = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    matches!(kind.as_str(), "application/yaml" | "application/x-yaml" | "text/yaml" | "text/plain")
}

/// `POST /api/v1/config/validate`.
pub(crate) async fn validate(State(state): State<ApiState>, request: Request) -> Answer {
    let meta = Meta::of(&request)?;
    authz::pace(&state, meta.peer)?;
    let headers = request.headers().clone();
    let body = body_of(request, MAX_CONFIG_BYTES).await?;
    if is_text(&headers) {
        authz::allow(&state, Action::ConfigRead)?;
        return Ok(check_config(&state, &body).await);
    }
    let json = json_of(&headers, &body, false)?;
    let Value::Object(map) = &json else {
        return Err(refuse(StatusCode::BAD_REQUEST, "the body must be a JSON object"));
    };
    match (map.get("stream"), map.get("config"), map.len()) {
        (Some(Value::Object(stream)), None, 1) => {
            authz::allow(&state, Action::StreamChange)?;
            Ok(check_stream(&state, stream))
        }
        (None, Some(Value::String(text)), 1) => {
            authz::allow(&state, Action::ConfigRead)?;
            Ok(check_config(&state, text.as_bytes()).await)
        }
        _ => Err(refuse(
            StatusCode::BAD_REQUEST,
            "the body must be {\"stream\": {...}} or {\"config\": \"<the file's text>\"}",
        )),
    }
}

fn check_stream(state: &ApiState, stream: &serde_json::Map<String, Value>) -> axum::response::Response {
    let Some(name) = stream.get("name").and_then(Value::as_str) else {
        return verdict(vec!["stream.name is required".to_owned()]);
    };
    let config = match StreamConfig::from_json(name, &Value::Object(stream.clone())) {
        Ok(config) => config,
        Err(invalid) => return verdict(vec![invalid.to_string()]),
    };
    let new = state.hub.get(name).is_none();
    match super::write::validate(state, name, &config, new) {
        Ok(()) => verdict(Vec::new()),
        Err(error) => verdict(vec![describe(error)]),
    }
}

async fn check_config(state: &ApiState, text: &[u8]) -> axum::response::Response {
    let Ok(text) = std::str::from_utf8(text) else {
        return verdict(vec!["the configuration is not UTF-8".to_owned()]);
    };
    match crate::config_file::would_accept(state, text.to_owned()).await {
        Ok(()) => verdict(Vec::new()),
        Err(fail) => verdict(vec![fail.message().to_owned()]),
    }
}

/// The message a refusal carried: the validation's errors are plain `400`s.
fn describe(error: super::ConfigError) -> String {
    match error {
        super::ConfigError::Plain(plain) => plain.message().to_owned(),
        super::ConfigError::Stale(_) => "the object changed".to_owned(),
    }
}
