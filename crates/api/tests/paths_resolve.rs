//! The dry run of the path table (N-PATHS-REGEX PA3): `GET /api/paths/resolve`
//! says which entry a name selects and why a name is refused, and creates
//! nothing.

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_api::config::{PathPartial, PathValue, PathsSection};
use oxrtc_api::{MemoryPaths, PathsBackend};
use serde_json::Value;

fn text(s: &str) -> PathValue {
    PathValue::Text(s.to_owned())
}

fn entry(pairs: &[(&str, PathValue)]) -> PathPartial {
    let mut e = PathPartial::default();
    for (key, value) in pairs {
        e.set(key, value.clone());
    }
    e
}

fn cameras() -> PathsSection {
    let mut section = PathsSection::default();
    section.entries.push(("cam1".to_owned(), entry(&[("source", text("rtsp://admin:hunter2@127.0.0.1:9/one"))])));
    section.entries.push((
        "~^cam(\\d+)$".to_owned(),
        entry(&[
            ("source", text("rtsp://admin:hunter2@127.0.0.1:9/camera/$G1?$MTX_QUERY")),
            ("sourceOnDemand", PathValue::Bool(true)),
            ("maxReaders", PathValue::Int(3)),
            ("runOnReady", text("notify --token hunter2")),
        ]),
    ));
    section.entries.push((
        "~^bad(\\d+)$".to_owned(),
        entry(&[("source", text("nosuch://127.0.0.1:9/$G1")), ("sourceOnDemand", PathValue::Bool(true))]),
    ));
    section
}

fn api_with(section: PathsSection) -> Api {
    let table: Arc<dyn PathsBackend> = Arc::new(MemoryPaths::new(section));
    Api::build_accepting(&["rtsp"], move |s| s.with_paths(table))
}

async fn ask(api: &Api, name: &str, query: &str) -> (StatusCode, Value) {
    let uri = format!("/api/paths/resolve?name={name}&query={query}");
    let reply = api.send(Method::GET, &uri, Vec::new(), Some(&basic(USER, PASS))).await;
    let json = if reply.body.is_empty() { Value::Null } else { reply.json() };
    (reply.status, json)
}

#[tokio::test]
async fn a_name_is_matched_to_its_entry_with_captures_and_expanded_sources() {
    let api = api_with(cameras());
    let (status, answer) = ask(&api, "cam7", "a%3Db").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["kind"], "pattern");
    assert_eq!(answer["conf_name"], "~^cam(\\d+)$");
    assert_eq!(answer["captures"][0], "7");
    assert_eq!(answer["source"], "pull");
    assert_eq!(answer["accepted"], true, "{answer}");
    let source = answer["sources"][0].as_str().unwrap_or_default();
    assert!(source.contains("/camera/7?a=b"), "{source}");
    assert!(!answer.to_string().contains("hunter2"), "a credential is shown: {answer}");
    assert_eq!(answer["settings"]["max_readers"], 3);
    let keys: Vec<&str> = answer["unserved"].as_array().unwrap().iter().filter_map(|u| u["key"].as_str()).collect();
    assert!(keys.contains(&"maxReaders") && keys.contains(&"runOnReady"), "{keys:?}");
    assert_eq!(answer["live"], false);
    // An exact entry wins over the pattern.
    let (_, exact) = ask(&api, "cam1", "").await;
    assert_eq!((exact["kind"].as_str(), exact["conf_name"].as_str()), (Some("plain"), Some("cam1")));
}

#[tokio::test]
async fn a_refused_name_is_explained_and_nothing_is_created() {
    let api = api_with(cameras());
    let (_, none) = ask(&api, "unknown", "").await;
    assert_eq!(none["accepted"], false);
    assert_eq!(none["reason"]["code"], "no_entry", "{none}");
    let (_, bad) = ask(&api, "a%20b", "").await;
    assert_eq!(bad["reason"]["code"], "bad_name", "{bad}");
    let (_, source) = ask(&api, "bad4", "").await;
    assert_eq!(source["kind"], "pattern", "{source}");
    assert_eq!(source["reason"]["code"], "bad_source", "{source}");
    assert_eq!(api.hub.len(), 0, "the dry run created a stream");
}

#[tokio::test]
async fn the_route_wants_a_name_the_credential_and_a_bounded_question() {
    let api = api_with(cameras());
    let reply = api.send(Method::GET, "/api/paths/resolve", Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    let reply = api.send(Method::GET, "/api/paths/resolve?name=cam1", Vec::new(), None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    let long = "x".repeat(1025);
    let (status, _) = ask(&api, &long, "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = ask(&api, "cam1", &"q".repeat(1025)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let bare = Api::new();
    let reply = bare.send(Method::GET, "/api/paths/resolve?name=cam1", Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED, "a build with no path table says so");
}

#[tokio::test]
async fn an_address_may_ask_sixty_four_times_a_minute() {
    let api = api_with(cameras());
    let mut last = StatusCode::OK;
    for _ in 0..65 {
        last = ask(&api, "cam1", "").await.0;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_section_the_core_refuses_is_said_not_hidden() {
    let mut section = PathsSection::default();
    section.entries.push((
        "~^bad(\\d+)$".to_owned(),
        entry(&[("source", text("exec:ls $G1")), ("sourceOnDemand", PathValue::Bool(true))]),
    ));
    let api = api_with(section);
    let (status, answer) = ask(&api, "bad4", "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["reason"]["code"], "table_invalid", "{answer}");
}

#[tokio::test]
async fn the_table_is_listed_in_match_order_with_the_live_streams_placed_in_it() {
    let api = api_with(cameras());
    api.hub.upsert("cam7", &["rtsp://127.0.0.1:9/a"]).unwrap();
    api.hub.upsert("loose", &["rtsp://127.0.0.1:9/b"]).unwrap();
    let reply = api.send(Method::GET, "/api/paths/table", Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(reply.status, StatusCode::OK);
    let table = reply.json();
    let keys: Vec<&str> = table["entries"].as_array().unwrap().iter().filter_map(|e| e["conf_name"].as_str()).collect();
    assert_eq!(keys, ["cam1", "~^bad(\\d+)$", "~^cam(\\d+)$"], "exact names first, then the patterns in byte order");
    assert_eq!(table["entries"][2]["position"], 3);
    assert_eq!(table["entries"][2]["families"][0], "general");
    assert!(!table.to_string().contains("hunter2"));
    assert_eq!(table["live_count"], 2);
    let cam7 = &table["live"][0];
    assert_eq!((cam7["name"].as_str(), cam7["conf_name"].as_str()), (Some("cam7"), Some("~^cam(\\d+)$")));
    assert_eq!(cam7["captures"][0], "7");
    assert_eq!(table["live"][1]["conf_name"], Value::Null, "a stream no entry covers");
    let bare = Api::new();
    let reply = bare.send(Method::GET, "/api/paths/table", Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED);
}
