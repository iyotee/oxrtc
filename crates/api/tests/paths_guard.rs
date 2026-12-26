//! What a path change through the API may not do (N-PATHS-REGEX PA2): the keys
//! that run a command or write a file are the file's alone, and every source
//! passes the hub's own check.

mod common;

use std::sync::Arc;

use axum::http::{HeaderName, Method, StatusCode, header};
use common::*;
use oxrtc_api::config::{PathPartial, PathValue, PathsSection, Permissions};
use oxrtc_api::{MemoryPaths, PathsBackend};
use serde_json::{Value, json};

const JSON: (HeaderName, &[u8]) = (header::CONTENT_TYPE, b"application/json");

fn api_with(section: PathsSection) -> (Api, Arc<MemoryPaths>) {
    let table = Arc::new(MemoryPaths::new(section));
    let kept = table.clone();
    let api = Api::build_accepting(&["rtsp"], move |s| {
        s.with_permissions(Permissions { path_changes: true, ..Permissions::default() }).with_paths(table)
    });
    (api, kept)
}

async fn send(api: &Api, method: Method, uri: &str, body: &Value) -> (StatusCode, Value) {
    let reply = api.send_with(method, uri, body.to_string().into_bytes(), Some(&basic(USER, PASS)), &[JSON]).await;
    let json = if reply.body.is_empty() { Value::Null } else { reply.json() };
    (reply.status, json)
}

fn with_hook() -> PathsSection {
    let mut entry = PathPartial::default();
    entry.set("runOnInit", PathValue::Text("true".to_owned()));
    PathsSection { defaults: PathPartial::default(), entries: vec![("hooked".to_owned(), entry)] }
}

#[tokio::test]
async fn a_key_that_runs_a_command_or_writes_a_file_keeps_the_files_value() {
    let (api, table) = api_with(PathsSection::default());
    for (key, value) in [
        ("runOnInit", json!("touch /tmp/x")),
        ("runOnDemand", json!("x")),
        ("runOnRead", json!("x")),
        ("recordPath", json!("/etc/%path/%s")),
        ("alwaysAvailableFile", json!("/etc/passwd")),
        ("rpiCameraTuningFile", json!("/x")),
        ("forward", json!([{"dest": "rtsp://127.0.0.1:9/x"}])),
    ] {
        let body = json!({ key: value });
        let (status, answer) = send(&api, Method::POST, "/api/paths/config?name=cam", &body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{key}: {answer}");
        let message = answer["error"].as_str().unwrap_or_default();
        assert!(message.contains(key), "{key} is named: {message}");
        assert!(!message.contains("touch"), "the value is not echoed: {message}");
        let (status, _) = send(&api, Method::PATCH, "/api/paths/defaults", &body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "defaults {key}");
    }
    assert!(table.current() == PathsSection::default(), "no refused change reached the table");
}

#[tokio::test]
async fn an_entry_of_the_file_with_a_hook_can_be_changed_while_its_hook_stays() {
    let (api, table) = api_with(with_hook());
    let patch = send(&api, Method::PATCH, "/api/paths/config?name=hooked", &json!({"maxReaders": 3})).await;
    assert_eq!(patch.0, StatusCode::OK, "{}", patch.1);
    // A round trip: the whole entry as read, hook included, sent back.
    let got = api.call(Method::GET, "/api/paths/config?name=hooked").await.json();
    assert_eq!(got["runOnInit"], json!("true"));
    let put = send(&api, Method::PUT, "/api/paths/config?name=hooked", &got).await;
    assert_eq!(put.0, StatusCode::OK, "{}", put.1);
    let clear = send(&api, Method::PATCH, "/api/paths/config?name=hooked", &json!({"runOnInit": ""})).await;
    assert_eq!(clear.0, StatusCode::FORBIDDEN, "the hook is the file's: {}", clear.1);
    let replaced = send(&api, Method::PUT, "/api/paths/config?name=hooked", &json!({"maxReaders": 1})).await;
    assert_eq!(replaced.0, StatusCode::FORBIDDEN, "a replacement that drops the hook changes it");
    let current = table.current();
    let (_, entry) = current.entries.first().expect("the entry is still there");
    assert_eq!(entry.get("runOnInit"), Some(&PathValue::Text("true".to_owned())));
    // Deleting an entry only takes a command away.
    assert_eq!(send(&api, Method::DELETE, "/api/paths/config?name=hooked", &Value::Null).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_source_the_hub_would_refuse_is_refused_and_leaves_the_table_alone() {
    let (api, table) = api_with(PathsSection::default());
    for source in ["exec:touch /tmp/x", "file:///etc/passwd", "nosuch://host/x", "rtsp://[bad/x"] {
        let (status, answer) = send(&api, Method::POST, "/api/paths/config?name=cam", &json!({"source": source})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{source}: {answer}");
    }
    assert!(table.current() == PathsSection::default());
    // A pattern's source is checked with a sample, a good one is kept.
    let good = json!({"source": "rtsp://127.0.0.1:9/camera/$G1", "sourceOnDemand": true});
    let (status, answer) = send(&api, Method::POST, "/api/paths/config?name=~%5Ecam(%5Cd%2B)%24", &good).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, answer) = send(&api, Method::POST, "/api/paths/config?name=plain", &good).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "$G1 in a name with no group: {answer}");
}

#[tokio::test]
async fn a_source_with_a_password_is_not_echoed_in_the_refusal() {
    let (api, _) = api_with(PathsSection::default());
    let (status, answer) =
        send(&api, Method::POST, "/api/paths/config?name=cam", &json!({"source": "nosuch://admin:hunter2@host/x"}))
            .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!answer.to_string().contains("hunter2"), "{answer}");
}
