//! `GET`, `POST` and `PATCH /api/config`, as go2rtc names them (D48).
//!
//! The file the server was started with: read as written (credentials
//! included) only while `api.allow_config_read` or `allow_config_write`
//! holds; written only while `allow_config_write` holds, and then only a
//! text this server's own parser takes, that still authenticates the API and
//! that keeps the keys deciding what the API may do and what runs
//! (`api.allow_*`, `api.allow_unauthenticated`, `api.origin`,
//! `api.frame_ancestors`, `rtsp.local_auth`, the whole `ffmpeg:` section, the `file` and `image` paths of `always_available:`) as they are in the file. It is written to a
//! temporary file beside it, with its permissions, then renamed over it. The
//! running server does not change: `POST /api/restart` reads it again.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use bytes::Bytes;
use serde_norway::Value;

use crate::config::{self, Config, MAX_CONFIG_BYTES};
use crate::config_patch::Entry;
use crate::routes::{Fail, Reply, text};
use crate::streams::forbidden;
use crate::{ApiState, Auth};

/// What the API may not change: what decides what the API may do and what
/// runs.
fn protected(config: &Config) -> impl PartialEq + '_ {
    (
        config.api.permissions,
        config.api.allow_unauthenticated,
        &config.api.origin,
        &config.api.frame_ancestors,
        config.rtsp.local_auth,
        &config.ffmpeg,
        &config.hooks,
        config.always_available.read_paths(),
    )
}

fn path_of(state: &ApiState) -> Result<PathBuf, Fail> {
    // go2rtc's answer when it runs without a file.
    state.facts.config_path.clone().ok_or_else(|| text(StatusCode::GONE, "no configuration file"))
}

fn read(path: &Path) -> Result<String, Fail> {
    let missing = |_| text(StatusCode::NOT_FOUND, "configuration file not found");
    let file = std::fs::File::open(path).map_err(missing)?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_CONFIG_BYTES as u64 + 1), &mut bytes)
        .map_err(missing)?;
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(text(StatusCode::INTERNAL_SERVER_ERROR, "configuration file too large"));
    }
    String::from_utf8(bytes).map_err(|_| text(StatusCode::INTERNAL_SERVER_ERROR, "configuration file is not UTF-8"))
}

/// Runs `job` off the runtime's workers, under the file's lock.
async fn blocking<T: Send + 'static>(
    lock: Arc<Mutex<()>>,
    job: impl FnOnce() -> Result<T, Fail> + Send + 'static,
) -> Result<T, Fail> {
    tokio::task::spawn_blocking(move || {
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        job()
    })
    .await
    .map_err(|_| text(StatusCode::INTERNAL_SERVER_ERROR, "configuration task failed"))?
}

/// `GET /api/config`: the file as written, `application/yaml`. With
/// `effective` in the query (oxrtc only, F22LD3) the configuration that runs
/// instead: every source merged, the defaults filled in, a secret never shown
/// (`***`, even to a reader who may read the file), each value followed by
/// its source; `format=json` gives the tree with its provenance.
pub(crate) async fn get(State(state): State<ApiState>, uri: axum::http::Uri) -> Reply {
    if !state.settings().permissions.reads_config() {
        return Err(forbidden("allow_config_read"));
    }
    let query = crate::routes::Query::of(&uri)?;
    if query.has("effective") {
        let view =
            state.effective.as_ref().ok_or_else(|| text(StatusCode::NOT_IMPLEMENTED, "no effective configuration"))?;
        let effective = view.get();
        return match query.first("format") {
            None | Some("yaml") => {
                Ok(([(header::CONTENT_TYPE, "application/yaml")], effective.to_yaml()).into_response())
            }
            Some("json") => Ok(crate::routes::json(&effective.to_json())),
            Some(_) => Err(text(StatusCode::BAD_REQUEST, "format is yaml or json")),
        };
    }
    let path = path_of(&state)?;
    let body = blocking(state.config_lock.clone(), move || read(&path)).await?;
    Ok(([(header::CONTENT_TYPE, "application/yaml")], body).into_response())
}

/// `POST /api/config`: the body becomes the file (its comments with it).
/// With `check` in the query (oxrtc only, D50) the body is checked as a
/// write would check it and nothing is written: what the web interface's
/// editor asks before it saves.
pub(crate) async fn post(State(state): State<ApiState>, uri: axum::http::Uri, body: Bytes) -> Reply {
    if !state.settings().permissions.config_write {
        return Err(forbidden("allow_config_write"));
    }
    let path = path_of(&state)?;
    let new =
        String::from_utf8(body.to_vec()).map_err(|_| text(StatusCode::BAD_REQUEST, "configuration is not UTF-8"))?;
    let only_check = crate::routes::Query::of(&uri)?.has("check");
    blocking(state.config_lock.clone(), move || {
        let current = read(&path)?;
        if only_check { check(&current, &new) } else { checked_write(&path, &current, &new) }
    })
    .await?;
    if only_check {
        return Ok(([(header::CONTENT_TYPE, "text/plain")], "configuration is valid").into_response());
    }
    tracing::warn!("api: configuration file written (POST /api/config); it applies at the next restart");
    Ok(StatusCode::OK.into_response())
}

/// `PATCH /api/config`: the body's keys merged into the file's, go2rtc's
/// merge (maps merged key by key, anything else replaced); the file is
/// written again from the merged tree, so its comments are lost, as go2rtc
/// loses them.
pub(crate) async fn patch(State(state): State<ApiState>, body: Bytes) -> Reply {
    if !state.settings().permissions.config_write {
        return Err(forbidden("allow_config_write"));
    }
    let path = path_of(&state)?;
    let change = std::str::from_utf8(&body).map_err(|_| text(StatusCode::BAD_REQUEST, "configuration is not UTF-8"))?;
    let change: Value =
        serde_norway::from_str(change).map_err(|e| text(StatusCode::BAD_REQUEST, format!("invalid YAML: {e}")))?;
    if !matches!(change, Value::Mapping(_)) {
        return Err(text(StatusCode::BAD_REQUEST, "a configuration change is a map"));
    }
    blocking(state.config_lock.clone(), move || {
        let current = read(&path)?;
        let mut tree: Value = serde_norway::from_str(&current)
            .map_err(|_| text(StatusCode::CONFLICT, "the file on disk is not valid YAML: fix it by hand"))?;
        if tree.is_null() {
            tree = Value::Mapping(serde_norway::Mapping::new());
        }
        merge(&mut tree, change);
        let merged = serde_norway::to_string(&tree)
            .map_err(|_| text(StatusCode::INTERNAL_SERVER_ERROR, "configuration cannot be written"))?;
        checked_write(&path, &current, &merged)
    })
    .await?;
    tracing::warn!("api: configuration file written (PATCH /api/config); it applies at the next restart");
    Ok(StatusCode::OK.into_response())
}

/// Writes stream `name` (its `sources`, or its removal) into the file, as
/// go2rtc's `PUT` and `DELETE /api/streams` do - only while
/// `api.allow_config_write` holds and the server runs from a file. Every
/// other line is kept, comments included (`config_patch`); a `streams:`
/// that is not a block map is written from the parsed tree instead. The text
/// written is checked as any configuration write is.
pub(crate) async fn persist_stream(state: &ApiState, name: &str, sources: Option<Vec<String>>) -> Result<(), Fail> {
    persist_entry(state, "streams", name, sources.as_deref().map(Entry::Sources))
        .await
        .map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, format!("stream set, file not written: {}", e.message())))
}

/// Writes preload `name` (its `query`, or its removal) into the file, as
/// go2rtc's `PUT` and `DELETE /api/preload` do (`app.PatchConfig`), under the
/// same conditions as [`persist_stream`]: the next start holds it again.
pub(crate) async fn persist_preload(state: &ApiState, name: &str, query: Option<&str>) -> Result<(), Fail> {
    persist_entry(state, "preload", name, query.map(Entry::Text))
        .await
        .map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, format!("preload set, file not written: {}", e.message())))
}

/// `section`'s entry `name` set or removed in the file.
async fn persist_entry(
    state: &ApiState,
    section: &'static str,
    name: &str,
    value: Option<Entry<'_>>,
) -> Result<(), Fail> {
    let Some(path) = state.facts.config_path.clone().filter(|_| state.settings().permissions.config_write) else {
        return Ok(());
    };
    let name = name.to_owned();
    let owned: Option<Value> = value.map(|v| v.value());
    let sources: Option<Vec<String>> = match value {
        Some(Entry::Sources(sources)) => Some(sources.to_vec()),
        _ => None,
    };
    let query: Option<String> = match value {
        Some(Entry::Text(text)) => Some(text.to_owned()),
        _ => None,
    };
    blocking(state.config_lock.clone(), move || {
        let current = read(&path)?;
        let entry = match (&sources, &query) {
            (Some(sources), _) => Some(Entry::Sources(sources)),
            (_, Some(query)) => Some(Entry::Text(query)),
            _ => None,
        };
        let expected = tree_with(&current, section, &name, owned)?;
        let edited = crate::config_patch::patch_entry(&current, section, &name, entry)
            .filter(|edited| serde_norway::from_str::<Value>(edited).ok().as_ref() == Some(&expected));
        let next = match edited {
            Some(text) => text,
            None => serde_norway::to_string(&expected)
                .map_err(|_| text(StatusCode::INTERNAL_SERVER_ERROR, "configuration cannot be written"))?,
        };
        if next == current {
            return Ok(());
        }
        checked_write(&path, &current, &next)
    })
    .await
}

/// `current`'s tree with `section`'s entry `name` set to `value` or removed
/// (what the file must parse to once written).
fn tree_with(current: &str, section: &str, name: &str, value: Option<Value>) -> Result<Value, Fail> {
    let mut tree: Value = serde_norway::from_str(current)
        .map_err(|_| text(StatusCode::CONFLICT, "the file on disk is not valid YAML: fix it by hand"))?;
    if tree.is_null() {
        tree = Value::Mapping(serde_norway::Mapping::new());
    }
    let Value::Mapping(root) = &mut tree else {
        return Err(text(StatusCode::CONFLICT, "the file on disk is not a map"));
    };
    let Some(value) = value else {
        // A removal leaves a section that is not a map as it is.
        if let Some(Value::Mapping(entries)) = root.get_mut(section) {
            entries.remove(name);
        }
        return Ok(tree);
    };
    let entries = root.entry(Value::from(section)).or_insert_with(|| Value::Mapping(serde_norway::Mapping::new()));
    if !matches!(entries, Value::Mapping(_)) {
        *entries = Value::Mapping(serde_norway::Mapping::new());
    }
    if let Value::Mapping(entries) = entries {
        entries.insert(Value::from(name), value);
    }
    Ok(tree)
}

/// Writes `<namespace>.<key>` of the configuration file at `path` (a vendor
/// cloud's rotated credential, `crate::token_store::FileTokenStore`, F28
/// cld1, D89): every other line kept, comments included
/// (`config_patch::patch_section_value`); a `<namespace>:` that is not a
/// block map, or that does not exist as a block map yet, is written from the
/// parsed tree instead, never destroying a file this cannot understand. No
/// permission check here: the caller only reaches this once
/// `api.allow_config_write` already held (unlike [`persist_stream`], this is
/// not called from the HTTP API, so it has no [`Fail`] to answer with).
pub(crate) fn write_token(path: &Path, namespace: &str, key: &str, value: &str) -> std::io::Result<()> {
    let current = std::fs::read_to_string(path)?;
    let next = crate::config_patch::patch_section_value(&current, namespace, key, value)
        .unwrap_or_else(|| tree_with_section_value(&current, namespace, key, value));
    replace(path, &next)
}

/// `current` written again from its tree with `namespace.key` set (its
/// comments lost): when the text itself could not be edited. Never changes
/// anything when `current` is not a map at all - a vendor's credential is
/// not worth risking the rest of the file over.
fn tree_with_section_value(current: &str, namespace: &str, key: &str, value: &str) -> String {
    let mut tree: Value = serde_norway::from_str(current).unwrap_or(Value::Null);
    if tree.is_null() {
        tree = Value::Mapping(serde_norway::Mapping::new());
    }
    let Value::Mapping(root) = &mut tree else { return current.to_owned() };
    let entry = root.entry(Value::from(namespace)).or_insert_with(|| Value::Mapping(serde_norway::Mapping::new()));
    if !matches!(entry, Value::Mapping(_)) {
        *entry = Value::Mapping(serde_norway::Mapping::new());
    }
    if let Value::Mapping(map) = entry {
        *map = crate::config_patch::with_value(std::mem::take(map), key, value);
    }
    serde_norway::to_string(&tree).unwrap_or_else(|_| current.to_owned())
}

/// go2rtc's merge: maps key by key, anything else (lists included) replaced.
pub(crate) fn merge(into: &mut Value, change: Value) {
    match (into, change) {
        (Value::Mapping(into), Value::Mapping(change)) => {
            for (key, value) in change {
                match into.get_mut(&key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        into.insert(key, value);
                    }
                }
            }
        }
        (into, change) => *into = change,
    }
}

/// Checks `new` against the file's `current` text, then writes it.
pub(crate) fn checked_write(path: &Path, current: &str, new: &str) -> Result<(), Fail> {
    check(current, new)?;
    replace(path, new)
        .map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, format!("cannot write the configuration: {e}")))
}
/// What a file's text must be whatever file it replaces: small enough, a
/// configuration the parser accepts, and one that still authenticates the API.
fn check_text(new: &str) -> Result<Config, Fail> {
    if new.len() > MAX_CONFIG_BYTES {
        return Err(text(StatusCode::PAYLOAD_TOO_LARGE, "configuration too large"));
    }
    // An error names a key, never a value (config::yaml); YAML's own may
    // quote a line, which `text` redacts.
    let (config, _) = config::parse_file_text(new).map_err(|e| text(StatusCode::BAD_REQUEST, e.to_string()))?;
    Auth::from_config(&config.api).map_err(|e| text(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(config)
}

/// Whether `POST /api/config` would take `new` as the file now (F21G3's
/// `POST /api/v1/config/validate`): [`check`] against the file on disk, or
/// [`check_text`] alone when the server runs without one. Writes nothing.
pub(crate) async fn would_accept(state: &ApiState, new: String) -> Result<(), Fail> {
    let path = state.facts.config_path.clone();
    blocking(state.config_lock.clone(), move || match path {
        Some(path) => check(&read(&path)?, &new),
        None => check_text(&new).map(|_| ()),
    })
    .await
}

/// Whether `new` may replace the file's `current` text: it parses, it still
/// authenticates the API and it keeps what the API may not change.
fn check(current: &str, new: &str) -> Result<(), Fail> {
    let config = check_text(new)?;
    let (before, _) = config::parse_file_text(current)
        .map_err(|_| text(StatusCode::CONFLICT, "the file on disk does not parse: fix it by hand"))?;
    if protected(&before) != protected(&config) {
        return Err(text(
            StatusCode::FORBIDDEN,
            "the API cannot change api.allow_*, api.allow_unauthenticated, api.origin, api.frame_ancestors, \
             rtsp.local_auth, the ffmpeg section or the file and image of always_available: edit the file by hand",
        ));
    }
    Ok(())
}

/// Writes `text` beside `path`, with its permissions, then renames it over
/// `path`: a reader sees the old file or the new one, never half of one.
fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "config".to_owned());
    let temporary = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let written = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        if let Ok(metadata) = std::fs::metadata(path) {
            file.set_permissions(metadata.permissions())?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F24P1: the paths `always_available` reads at load are for the operator, never for the API.
    #[test]
    fn a_write_cannot_move_the_file_or_image_a_slate_reads() {
        let with = |slate: &str| format!("api:\n  token: t\nalways_available:\n{slate}");
        let before = with("  streams:\n    g:\n      image: /a/still.png\n");
        let refused = |new: &str| check(&before, new).err().map(|e| (e.status(), e.message().to_owned()));
        assert!(refused(&with("  streams:\n    g:\n      image: /b/other.png\n")).is_some(), "image moved");
        assert!(refused(&with("  streams:\n    g:\n      file: /a/still.mp4\n")).is_some(), "file added");
        assert!(refused(&with("  streams:\n    g:\n")).is_some(), "image removed");
        assert!(refused(&with("  image: /b/still.png\n  streams:\n    g:\n      image: /a/still.png\n")).is_some());
        let (status, message) = refused(&with("  streams:\n    g:\n      image: /b/x.png\n")).unwrap_or_default();
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(message.contains("always_available"), "{message}");
        // What does not read a file stays writable.
        assert!(check(&before, &with("  hold: true\n  streams:\n    g:\n      image: /a/still.png\n    h:\n")).is_ok());
        assert!(check(&before, &with("  text: BACK SOON\n  streams:\n    g:\n      image: /a/still.png\n")).is_ok());
        let none = with("  streams: g\n");
        assert!(check(&none, &with("  streams: [g, h]\n  after_ms: 100\n")).is_ok());
    }

    #[test]
    fn go2rtcs_merge() {
        let mut tree: Value = serde_norway::from_str("a: {b: 1, c: [1, 2]}\nd: x\n").unwrap_or(Value::Null);
        let change: Value = serde_norway::from_str("a: {c: [3], e: 2}\nd: {f: 1}\n").unwrap_or(Value::Null);
        merge(&mut tree, change);
        let expected: Value = serde_norway::from_str("a: {b: 1, c: [3], e: 2}\nd: {f: 1}\n").unwrap_or(Value::Null);
        assert_eq!(tree, expected);
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn write_token_edits_the_file_in_place_and_adds_the_section_once() {
        let dir = std::env::temp_dir().join(format!("oxrtc-write-token-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        std::fs::write(&path, "api:\n  token: t\n").unwrap();
        write_token(&path, "wyze", "api_key", "k-1").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "api:\n  token: t\nwyze:\n  api_key: \"k-1\"\n");
        write_token(&path, "wyze", "refresh_token", "r-1").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("  api_key: \"k-1\"\n  refresh_token: \"r-1\"\n"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(clippy::unwrap_used, clippy::indexing_slicing)]
    fn write_token_falls_back_to_the_tree_when_the_section_is_not_a_block_map() {
        let dir = std::env::temp_dir().join(format!("oxrtc-write-token-tree-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        std::fs::write(&path, "wyze: {api_key: k}\n").unwrap();
        write_token(&path, "wyze", "refresh_token", "r-1").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let tree: Value = serde_norway::from_str(&text).unwrap();
        assert_eq!(tree["wyze"]["api_key"].as_str(), Some("k"));
        assert_eq!(tree["wyze"]["refresh_token"].as_str(), Some("r-1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
