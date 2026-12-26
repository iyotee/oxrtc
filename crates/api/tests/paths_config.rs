//! `/api/paths/config` and `/api/paths/defaults` (N-PATHS-REGEX PA2): MediaMTX's
//! sequence of calls (`scripts/paths_api_replay.py` runs the same one against both
//! servers), the switch, the Content-Type, the bounds, the pace, and the secrets
//! that never leave.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;

use axum::http::{HeaderName, Method, StatusCode, header};
use common::*;
use oxrtc_api::config::{PathsSection, Permissions};
use oxrtc_api::{MemoryPaths, PathsBackend};
use serde_json::{Value, json};

const JSON: (HeaderName, &[u8]) = (header::CONTENT_TYPE, b"application/json");

fn api_with(allowed: bool, section: PathsSection) -> (Api, Arc<MemoryPaths>) {
    let table = Arc::new(MemoryPaths::new(section));
    let kept = table.clone();
    let api = Api::build_accepting(&["rtsp"], move |s| {
        s.with_permissions(Permissions { path_changes: allowed, ..Permissions::default() }).with_paths(table)
    });
    (api, kept)
}

fn api() -> Api {
    api_with(true, PathsSection::default()).0
}

async fn send(api: &Api, method: Method, uri: &str, body: &Value) -> (StatusCode, Value) {
    let reply = api.send_with(method, uri, body.to_string().into_bytes(), Some(&basic(USER, PASS)), &[JSON]).await;
    let json = if reply.body.is_empty() { Value::Null } else { reply.json() };
    (reply.status, json)
}

fn ok() -> Value {
    json!({"status": "ok"})
}

fn error(words: &str) -> Value {
    json!({"status": "error", "error": words})
}

#[tokio::test]
async fn add_get_replace_delete_and_a_second_delete_are_mediamtxs_sequence() {
    let api = api();
    let add = send(
        &api,
        Method::POST,
        "/api/paths/config?name=new1",
        &json!({"source": "rtsp://127.0.0.1:9/x", "sourceOnDemand": true}),
    )
    .await;
    assert_eq!(add, (StatusCode::OK, ok()));
    let got = api.call(Method::GET, "/api/paths/config?name=new1").await.json();
    assert_eq!(
        (&got["name"], &got["source"], &got["sourceOnDemand"], &got["maxReaders"]),
        (&json!("new1"), &json!("rtsp://127.0.0.1:9/x"), &json!(true), &json!(0)),
    );
    let replaced = send(&api, Method::PUT, "/api/paths/config?name=new1", &json!({"maxReaders": 2})).await;
    assert_eq!(replaced, (StatusCode::OK, ok()));
    let got = api.call(Method::GET, "/api/paths/config?name=new1").await.json();
    assert_eq!(
        (&got["source"], &got["sourceOnDemand"], &got["maxReaders"]),
        (&json!("publisher"), &json!(false), &json!(2))
    );
    let deleted = send(&api, Method::DELETE, "/api/paths/config?name=new1", &Value::Null).await;
    assert_eq!(deleted, (StatusCode::OK, ok()));
    let twice = send(&api, Method::DELETE, "/api/paths/config?name=new1", &Value::Null).await;
    assert_eq!(twice, (StatusCode::NOT_FOUND, error("path not found")));
}

#[tokio::test]
async fn the_refusals_come_in_mediamtxs_words_and_status() {
    let api = api();
    send(&api, Method::POST, "/api/paths/config?name=cam1", &json!({})).await;
    let cases: [(Method, &str, Value, StatusCode, &str); 7] = [
        (Method::POST, "/api/paths/config?name=cam1", json!({}), StatusCode::BAD_REQUEST, "path already exists"),
        (
            Method::PATCH,
            "/api/paths/config?name=zzz",
            json!({"maxReaders": 1}),
            StatusCode::NOT_FOUND,
            "path not found",
        ),
        (
            Method::PATCH,
            "/api/paths/config?name=cam1",
            json!({"maxReader": 1}),
            StatusCode::BAD_REQUEST,
            "json: unknown field \"maxReader\"",
        ),
        (
            Method::POST,
            "/api/paths/config?name=n2",
            json!({"bogus": 1}),
            StatusCode::BAD_REQUEST,
            "json: unknown field \"bogus\"",
        ),
        (
            Method::POST,
            "/api/paths/config?name=n2",
            json!({"maxReaders": "x"}),
            StatusCode::BAD_REQUEST,
            "json: cannot unmarshal string into Go value of type int",
        ),
        (
            Method::POST,
            "/api/paths/config?name=a%20b",
            json!({}),
            StatusCode::BAD_REQUEST,
            "invalid path name 'a b': can contain only alphanumeric characters, underscore, dot, minus, slash",
        ),
        (
            Method::PATCH,
            "/api/paths/defaults",
            json!({"nosuch": 1}),
            StatusCode::BAD_REQUEST,
            "json: unknown field \"nosuch\"",
        ),
    ];
    for (method, uri, body, status, words) in cases {
        assert_eq!(send(&api, method.clone(), uri, &body).await, (status, error(words)), "{method} {uri}");
    }
    // The load-time rule of M2 holds for an entry added through the API.
    let (status, body) = send(
        &api,
        Method::POST,
        "/api/paths/config?name=~%5Ecam(%5Cd%2B)%24",
        &json!({"source": "rtsp://127.0.0.1:9/x"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("sourceOnDemand"), "{body}");
    // A configured regular expression is read by its literal name.
    let (status, _) = send(
        &api,
        Method::POST,
        "/api/paths/config?name=~%5Ecam(%5Cd%2B)%24",
        &json!({"source": "rtsp://127.0.0.1:9/$G1", "sourceOnDemand": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let got = api.call(Method::GET, "/api/paths/config?name=~%5Ecam(%5Cd%2B)%24").await.json();
    assert_eq!(got["name"], "~^cam(\\d+)$");
    let unknown = api.call(Method::GET, "/api/paths/config?name=live/x").await;
    assert_eq!((unknown.status, unknown.json()), (StatusCode::NOT_FOUND, error("path configuration not found")));
}

#[tokio::test]
async fn a_defaults_change_is_read_back_and_applies_to_the_next_entry() {
    let api = api();
    assert_eq!(
        send(&api, Method::PATCH, "/api/paths/defaults", &json!({"maxReaders": 7})).await,
        (StatusCode::OK, ok())
    );
    assert_eq!(api.call(Method::GET, "/api/paths/defaults").await.json()["maxReaders"], 7);
    send(&api, Method::POST, "/api/paths/config?name=n3", &json!({})).await;
    let got = api.call(Method::GET, "/api/paths/config?name=n3").await.json();
    assert_eq!((&got["name"], &got["maxReaders"]), (&json!("n3"), &json!(7)));
}

#[tokio::test]
async fn the_list_is_a_page_in_name_order() {
    let api = api();
    for name in ["delta", "alpha", "charlie", "bravo", "echo"] {
        send(&api, Method::POST, &format!("/api/paths/config?name={name}"), &json!({})).await;
    }
    let names = |v: &Value| -> Vec<String> {
        v["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap().to_owned()).collect()
    };
    let first = api.call(Method::GET, "/api/paths/config?itemsPerPage=2&page=0").await.json();
    assert_eq!((&first["itemCount"], &first["pageCount"]), (&json!(5), &json!(3)));
    assert_eq!(names(&first), ["alpha", "bravo"]);
    let last = api.call(Method::GET, "/api/paths/config?itemsPerPage=2&page=2").await.json();
    assert_eq!(names(&last), ["echo"]);
    let past = api.call(Method::GET, "/api/paths/config?itemsPerPage=2&page=9").await.json();
    assert_eq!(past["items"], json!([]));
    let refused = api.call(Method::GET, "/api/paths/config?itemsPerPage=0").await;
    assert_eq!((refused.status, refused.json()), (StatusCode::BAD_REQUEST, error("invalid items per page")));
}

#[tokio::test]
async fn nothing_changes_unless_the_file_allows_it_and_a_read_never_needs_it() {
    let (api, table) = api_with(false, PathsSection::default());
    let refused = send(&api, Method::POST, "/api/paths/config?name=cam1", &json!({})).await;
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert!(refused.1["error"].as_str().unwrap().contains("api.allow_path_changes"), "{}", refused.1);
    assert_eq!(
        send(&api, Method::PATCH, "/api/paths/defaults", &json!({"maxReaders": 1})).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(send(&api, Method::DELETE, "/api/paths/config?name=x", &Value::Null).await.0, StatusCode::FORBIDDEN);
    assert!(table.current().entries.is_empty() && table.current().defaults.is_empty());
    assert_eq!(api.call(Method::GET, "/api/paths/config").await.status, StatusCode::OK);
    assert_eq!(api.call(Method::GET, "/api/paths/defaults").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_body_needs_json_and_is_bounded_and_counted() {
    let api = api();
    for kind in [None, Some("text/plain"), Some("application/x-www-form-urlencoded")] {
        let headers: Vec<(HeaderName, &[u8])> = kind.iter().map(|k| (header::CONTENT_TYPE, k.as_bytes())).collect();
        let reply = api
            .send_with(Method::POST, "/api/paths/config?name=cam1", b"{}".to_vec(), Some(&basic(USER, PASS)), &headers)
            .await;
        assert_eq!(reply.status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{kind:?}");
    }
    let big = format!(r#"{{"source":"{}"}}"#, "a".repeat(70_000));
    let reply = api
        .send_with(Method::POST, "/api/paths/config?name=big", big.into_bytes(), Some(&basic(USER, PASS)), &[JSON])
        .await;
    assert!(matches!(reply.status, StatusCode::BAD_REQUEST | StatusCode::PAYLOAD_TOO_LARGE), "{}", reply.text());
    let missing = send(&api, Method::POST, "/api/paths/config", &json!({})).await;
    assert_eq!(missing.0, StatusCode::BAD_REQUEST);
    // Twenty changes a minute from one address: the twenty-first is 429.
    let api = api_with(true, PathsSection::default()).0;
    let mut last = StatusCode::OK;
    for i in 0..21 {
        last = send(&api, Method::PATCH, "/api/paths/defaults", &json!({"maxReaders": i})).await.0;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_secret_is_never_shown_and_a_patch_that_sends_it_back_keeps_it() {
    let (api, table) = api_with(true, PathsSection::default());
    let body = json!({
        "source": "rtsp://admin:hunter2@127.0.0.1:9/x", "sourceOnDemand": true,
        "srtReadPassphrase": "0123456789abcdef", "whepBearerToken": "tok-secret",
    });
    assert_eq!(send(&api, Method::POST, "/api/paths/config?name=cam", &body).await.0, StatusCode::OK);
    let text = api.call(Method::GET, "/api/paths/config").await.text();
    for secret in ["hunter2", "0123456789abcdef", "tok-secret"] {
        assert!(!text.contains(secret), "{secret} is shown");
    }
    let shown = api.call(Method::GET, "/api/paths/config?name=cam").await.json();
    assert_eq!(shown["srtReadPassphrase"], "<redacted>");
    // The object as shown, sent back with one value changed: the secrets stay.
    let mut echo = shown.clone();
    echo["maxReaders"] = json!(4);
    assert_eq!(send(&api, Method::PATCH, "/api/paths/config?name=cam", &echo).await, (StatusCode::OK, ok()));
    let after = table.current();
    let entry = &after.entries[0].1;
    assert_eq!(entry.get("source").and_then(|v| v.as_text()), Some("rtsp://admin:hunter2@127.0.0.1:9/x"));
    assert_eq!(entry.get("srtReadPassphrase").and_then(|v| v.as_text()), Some("0123456789abcdef"));
    // The word, with no secret behind it, is refused.
    let (status, _) =
        send(&api, Method::POST, "/api/paths/config?name=other", &json!({"srtReadPassphrase": "<redacted>"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_failed_change_leaves_the_table_as_it_was() {
    let (api, table) = api_with(true, PathsSection::default());
    send(&api, Method::POST, "/api/paths/config?name=cam1", &json!({"maxReaders": 1})).await;
    let before = table.current();
    for body in [
        json!({"maxReaders": "x"}),
        json!({"nosuch": 1}),
        json!({"source": "rtsp://127.0.0.1:9/x", "sourceOnDemand": true, "alwaysAvailable": true}),
    ] {
        let (status, _) = send(&api, Method::PATCH, "/api/paths/config?name=cam1", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(table.current() == before, "{body} changed the table");
    }
    // Where MediaMTX 1.21.3 keeps the failed patch and refuses every later change, this answers the next one.
    assert_eq!(
        send(&api, Method::PATCH, "/api/paths/config?name=cam1", &json!({"maxReaders": 2})).await,
        (StatusCode::OK, ok())
    );
}

#[tokio::test]
async fn without_a_table_the_routes_say_so() {
    let api = Api::build(|s| s.with_permissions(Permissions { path_changes: true, ..Permissions::default() }));
    let get = api.call(Method::GET, "/api/paths/config").await;
    assert_eq!(get.status, StatusCode::NOT_IMPLEMENTED);
    let post = send(&api, Method::POST, "/api/paths/config?name=x", &json!({})).await;
    assert_eq!(post.0, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn a_caller_without_the_credential_reads_nothing() {
    let api = api();
    let reply = api.send(Method::GET, "/api/paths/config", Vec::new(), None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    let reply = api.send_with(Method::POST, "/api/paths/config?name=x", b"{}".to_vec(), None, &[JSON]).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
}
