//! A change of a stream's configuration, as one turn: the lock, the
//! preconditions, the validation of the whole, the application, the file,
//! the history (F21G3). Every writing route and the rollback go through
//! [`Turn`], so that none of them can skip a step.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::history::Record;
use super::model::StreamConfig;
use super::options::OPTIONS;
use super::{Answer, ConfigError, Meta, refuse};
use crate::ApiState;
use crate::control_v1::authz::{self, Action};
use crate::routes::Fail;

/// What every writing route checks before it reads a body: the permission,
/// the pace, and what `?persist=true` needs.
pub(crate) fn admit(state: &ApiState, meta: &Meta) -> Result<(), ConfigError> {
    authz::allow(state, Action::StreamChange)?;
    authz::pace(state, meta.peer)?;
    if meta.persist {
        authz::allow(state, Action::ConfigWrite)?;
        if state.facts.config_path.is_none() {
            return Err(refuse(
                StatusCode::CONFLICT,
                "the server runs without a configuration file: nothing to persist to",
            ));
        }
    }
    Ok(())
}

/// The lock held while one change is checked and applied, and the object as
/// it was when the lock was taken.
pub(crate) struct Turn<'a> {
    state: &'a ApiState,
    meta: &'a Meta,
    name: String,
    _held: tokio::sync::MutexGuard<'a, ()>,
    pub(crate) before: Option<StreamConfig>,
}

impl<'a> Turn<'a> {
    /// Takes the lock and checks `If-Match` and `If-None-Match` against the
    /// object `name` now.
    pub(crate) async fn begin(state: &'a ApiState, meta: &'a Meta, name: &str) -> Result<Turn<'a>, ConfigError> {
        let held = state.config_v1.turn.lock().await;
        let before = StreamConfig::of(state, name);
        let tag = before.as_ref().map(|config| state.config_v1.tagger.etag(name, config));
        if let Some(wanted) = &meta.if_match {
            let met = tag.as_ref().is_some_and(|tag| wanted.iter().any(|w| w == "*" || w == tag));
            if !met {
                return Err(ConfigError::Stale(tag));
            }
        }
        if let Some(refused) = &meta.if_none_match
            && tag.as_ref().is_some_and(|tag| refused.iter().any(|r| r == "*" || r == tag))
        {
            return Err(ConfigError::Stale(tag));
        }
        Ok(Self { state, meta, name: name.to_owned(), _held: held, before })
    }

    /// Makes `next` (`None`: no stream) the stream's configuration.
    pub(crate) async fn commit(self, action: &'static str, next: Option<StreamConfig>) -> Answer {
        let (state, name) = (self.state, self.name.as_str());
        if let Some(config) = &next {
            validate(state, name, config, self.before.is_none())?;
        }
        let unchanged = self.before == next;
        if self.meta.dry_run {
            return Ok(answer(state, StatusCode::OK, name, next.as_ref(), Outcome::dry(unchanged)));
        }
        if !unchanged {
            apply(state, name, next.as_ref())?;
        }
        if self.meta.persist
            && let Err(fail) = persist(state, name, next.as_ref()).await
        {
            if !unchanged && let Err(error) = apply(state, name, self.before.as_ref()) {
                tracing::error!("api: a change refused by the file could not be undone: {}", describe(&error));
            }
            return Err(refuse(fail.status(), fail.message()));
        }
        let change = (!unchanged).then(|| {
            let record = Record {
                who: self.meta.who.clone(),
                action,
                stream: name.to_owned(),
                before: self.before.clone(),
                after: next.clone(),
                persisted: self.meta.persist,
            };
            state.config_v1.history.lock().unwrap_or_else(std::sync::PoisonError::into_inner).record(record)
        });
        if let Some(n) = change {
            tracing::info!(stream = name, action, change = n, who = %self.meta.who, "api: configuration changed");
        }
        let created = self.before.is_none() && next.is_some();
        let status = if created { StatusCode::CREATED } else { StatusCode::OK };
        let outcome = Outcome { change, persisted: self.meta.persist, dry_run: false, unchanged };
        Ok(answer(state, status, name, next.as_ref(), outcome))
    }
}

fn describe(error: &ConfigError) -> &'static str {
    match error {
        ConfigError::Plain(_) => "refused",
        ConfigError::Stale(_) => "stale",
    }
}

/// What a write answers besides the object.
struct Outcome {
    change: Option<u64>,
    persisted: bool,
    dry_run: bool,
    unchanged: bool,
}

impl Outcome {
    fn dry(unchanged: bool) -> Self {
        Self { change: None, persisted: false, dry_run: true, unchanged }
    }
}

/// `{"status":"ok","change":n,"persisted":bool,"stream":{...}}` with the
/// object's `ETag`, and a `Location` for a creation.
fn answer(
    state: &ApiState,
    status: StatusCode,
    name: &str,
    config: Option<&StreamConfig>,
    outcome: Outcome,
) -> Response {
    let mut body = json!({
        "status": "ok",
        "change": outcome.change,
        "persisted": outcome.persisted,
        "unchanged": outcome.unchanged,
        "dry_run": outcome.dry_run,
    });
    if let (Some(config), Some(map)) = (config, body.as_object_mut()) {
        map.insert("stream".to_owned(), config.view(name));
    }
    let bytes = serde_json::to_vec(&body).unwrap_or_default();
    let mut response = crate::control_v1::written(status, bytes);
    if let Some(config) = config {
        let tag = state.config_v1.tagger.etag(name, config);
        if let Ok(value) = HeaderValue::from_str(&tag) {
            response.headers_mut().insert(header::ETAG, value);
        }
        if status == StatusCode::CREATED {
            let path = format!("{}/api/v1/config/streams/{}", state.base_path, super::encode_segment(name));
            if let Ok(value) = HeaderValue::from_str(&path) {
                response.headers_mut().insert(header::LOCATION, value);
            }
        }
    }
    response.into_response()
}

/// Whether `config` may be the configuration of stream `name`: everything
/// that can be known without touching the hub, so that a refusal changes
/// nothing. `new` is whether no stream has the name yet.
pub(crate) fn validate(state: &ApiState, name: &str, config: &StreamConfig, new: bool) -> Result<(), ConfigError> {
    let limits = state.hub.limits();
    state.hub.check(name, &config.sources).map_err(|error| refuse(StatusCode::BAD_REQUEST, error.to_string()))?;
    for (key, value) in &config.options {
        let option = super::options::find(key)
            .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "an option this server does not have"))?;
        option.validate(value).map_err(|message| refuse(StatusCode::BAD_REQUEST, message))?;
    }
    if new && state.hub.len() >= limits.max_streams {
        return Err(refuse(
            StatusCode::CONFLICT,
            format!("the server holds {} streams already (api.max_streams)", limits.max_streams),
        ));
    }
    Ok(())
}

/// Puts `next` in the hub and its options in place: the sources first, the
/// one step that can still be refused, then the options, which cannot.
fn apply(state: &ApiState, name: &str, next: Option<&StreamConfig>) -> Result<(), ConfigError> {
    match next {
        Some(config) => {
            state.hub.upsert(name, &config.sources).map_err(|error| {
                let status = if matches!(error, oxrtc_core::HubError::TooManyStreams) {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::BAD_REQUEST
                };
                refuse(status, error.to_string())
            })?;
            for option in OPTIONS {
                option.apply(state, name, config.options.get(option.name()));
            }
        }
        None => {
            for option in OPTIONS {
                option.apply(state, name, None);
            }
            state.hub.remove(name);
        }
    }
    Ok(())
}

/// Writes `next` into the file the way `PUT /api/streams` does.
async fn persist(state: &ApiState, name: &str, next: Option<&StreamConfig>) -> Result<(), Fail> {
    crate::config_file::persist_stream(state, name, next.map(|config| config.sources.clone())).await?;
    for option in OPTIONS {
        option.persist(state, name, next.and_then(|config| config.options.get(option.name()))).await?;
    }
    Ok(())
}
