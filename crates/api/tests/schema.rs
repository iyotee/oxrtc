//! `GET /schema.json` and `GET /api/schema.json`: the JSON Schema of the
//! configuration file (F22KY2), static text under the API's authentication.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_api::config::schema::{MAX_SCHEMA_BYTES, SCHEMA_ID, schema_text};

#[tokio::test]
async fn both_paths_answer_the_generated_schema_as_json() {
    let api = Api::new();
    for path in ["/api/schema.json", "/schema.json"] {
        let reply = api.call(Method::GET, path).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(reply.content_type(), "application/json", "{path}");
        assert_eq!(reply.text(), schema_text(), "{path}");
        assert!(reply.text().len() < MAX_SCHEMA_BYTES, "{path}");
        let schema = reply.json();
        assert_eq!(schema["$id"], SCHEMA_ID);
        assert_eq!(schema["properties"]["api"]["properties"]["listen"]["default"], "127.0.0.1:1984");
    }
}

#[tokio::test]
async fn the_answer_is_the_same_for_every_caller_and_every_time() {
    let api = Api::new();
    let first = api.call(Method::GET, "/schema.json").await.text();
    let other = Api::build(|s| s).call(Method::GET, "/api/schema.json").await.text();
    assert_eq!(first, other);
    assert_eq!(first, api.call(Method::GET, "/schema.json").await.text());
}

#[tokio::test]
async fn nothing_is_answered_without_the_credential() {
    let api = Api::new();
    for path in ["/api/schema.json", "/schema.json"] {
        let reply = api.send(Method::GET, path, Vec::new(), None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{path}");
        assert!(!reply.text().contains("oxrtc configuration"), "{path}");
    }
}
