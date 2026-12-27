//! `GET /api/paths` (N-PATHS-REGEX PA1): MediaMTX 1.21.3's runtime path, held to
//! the goldens recorded from the binary (`scripts/paths_golden_diff.py record`,
//! `tests/data/paths_api/`) and answered by the router.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::PathBuf;
use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::paths_json::{PathItem, PathList};
use oxrtc_core::{Codec, ConsumerTag, TrackInfo, Want};
use serde_json::{Value, json};

fn golden(name: &str) -> Value {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "tests", "data", "paths_api", name].iter().collect();
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap()
}

#[test]
fn the_list_mediamtx_wrote_reads_into_the_model_and_writes_back_the_same() {
    let recorded = golden("list.json");
    assert_eq!(recorded["server"], "v1.21.3");
    let list: PathList = serde_json::from_value(recorded["response"].clone()).unwrap();
    assert_eq!(serde_json::to_value(&list).unwrap(), recorded["response"], "a key, a type or a null differs");
    assert_eq!(list.items.len(), 8);
    assert_eq!((list.item_count, list.page_count), (8, 1));
}

#[test]
fn every_path_of_the_get_goldens_writes_back_as_mediamtx_wrote_it() {
    for name in ["h264_aac", "h264_alaw", "h264_mulaw", "h265_opus", "mjpeg_l16", "vp9", "av1", "idle"] {
        let recorded = golden(&format!("get_{name}.json"));
        assert_eq!(recorded["status"], 200, "{name}");
        let item: PathItem =
            serde_json::from_value(recorded["response"].clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(serde_json::to_value(&item).unwrap(), recorded["response"], "{name}");
    }
}

#[test]
fn the_recorded_errors_are_the_status_and_shape_the_router_answers() {
    let errors = golden("errors.json");
    for (query, recorded) in errors.as_object().unwrap() {
        assert!(recorded["response"].is_object(), "{query}");
        if recorded["status"] == 400 || recorded["status"] == 404 {
            assert_eq!(recorded["response"]["status"], "error", "{query}");
            assert!(recorded["response"]["error"].is_string(), "{query}");
        }
    }
}

async fn camera(api: &Api) {
    api.factory.add(
        "cam",
        Script::tracks(vec![TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Opus, 48_000, 2)], 100_000),
    );
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
}

#[tokio::test]
async fn a_list_has_mediamtxs_keys_and_an_idle_entry_is_online_not_available() {
    let api = Api::new();
    camera(&api).await;
    let reply = api.call(Method::GET, "/api/paths").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    let list = reply.json();
    assert_eq!((&list["itemCount"], &list["pageCount"]), (&json!(1), &json!(1)), "{list}");
    let parsed: PathList = serde_json::from_value(list.clone()).unwrap();
    let item = &parsed.items[0];
    assert_eq!((item.name.as_str(), item.conf_name.as_str()), ("cam", "cam"));
    assert!(item.online && !item.available && !item.ready, "{list}");
    assert_eq!(item.source.as_ref().map(|s| (s.kind.as_str(), s.id.as_str())), Some(("fakeSource", "")));
    assert!(item.tracks.is_empty() && item.tracks2.is_empty() && item.readers.is_empty());
    // Every key MediaMTX writes, null where there is nothing: Go's encoder has no omitempty here.
    let recorded = golden("get_idle.json");
    let keys = |value: &Value| value.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&list["items"][0]), keys(&recorded["response"]));
    assert_eq!(list["items"][0]["readyTime"], Value::Null);
}

#[tokio::test]
async fn a_path_that_is_read_is_available_with_its_tracks_and_its_reader() {
    let api = Api::new();
    camera(&api).await;
    let stream = api.hub.get("cam").unwrap();
    let _reader = stream.subscribe(&Want::all(), ConsumerTag::new("rtsp")).await.unwrap();
    assert!(
        eventually(Duration::from_secs(5), || {
            let snapshot = stream.snapshot();
            snapshot.sources.iter().any(|s| s.tracks.len() == 2 && s.state == oxrtc_core::info::SourceState::Running)
        })
        .await,
        "the source never delivered its tracks"
    );
    let item = api.call(Method::GET, "/api/paths?name=cam").await.json();
    assert_eq!(
        (&item["available"], &item["ready"], &item["online"]),
        (&json!(true), &json!(true), &json!(true)),
        "{item}"
    );
    assert_eq!(item["tracks"], json!(["H264", "Opus"]));
    assert_eq!(item["tracks2"][0]["codec"], "H264");
    assert_eq!(item["tracks2"][1], json!({"codec": "Opus", "codecProps": {"channelCount": 2}}));
    assert_eq!(item["readers"][0]["type"], "rtspSession");
    assert_eq!(item["readers"][0]["id"].as_str().unwrap().len(), 36);
    assert_eq!(item["source"], json!({"type": "fakeSource", "id": ""}));
}

#[tokio::test]
async fn a_name_no_stream_has_is_a_404_with_mediamtxs_words() {
    let api = Api::new();
    let reply = api.call(Method::GET, "/api/paths?name=nope").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(reply.json(), json!({"status": "error", "error": "path not found"}));
}

#[tokio::test]
async fn pages_are_cut_as_mediamtx_cuts_them() {
    let api = Api::new();
    api.factory.add("src", Script::video(Codec::H264, 0));
    for name in ["delta", "alpha", "charlie", "bravo", "echo"] {
        api.hub.upsert(name, &["fake:src"]).unwrap();
    }
    let names = |value: &Value| -> Vec<String> {
        value["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap().to_owned()).collect()
    };
    let first = api.call(Method::GET, "/api/paths?itemsPerPage=2&page=0").await.json();
    assert_eq!((&first["itemCount"], &first["pageCount"]), (&json!(5), &json!(3)));
    assert_eq!(names(&first), ["alpha", "bravo"]);
    assert_eq!(names(&api.call(Method::GET, "/api/paths?itemsPerPage=2&page=2").await.json()), ["echo"]);
    let past = api.call(Method::GET, "/api/paths?itemsPerPage=2&page=99").await.json();
    assert_eq!((&past["itemCount"], &past["pageCount"], &past["items"]), (&json!(5), &json!(3), &json!([])));
    let empty = Api::new().call(Method::GET, "/api/paths").await.json();
    assert_eq!(empty, json!({"itemCount": 0, "pageCount": 0, "items": []}));
}

#[tokio::test]
async fn a_bad_query_is_a_400_in_the_words_the_go_binary_used() {
    let api = Api::new();
    for (query, words) in [
        ("itemsPerPage=abc", r#"strconv.ParseUint: parsing "abc": invalid syntax"#),
        ("itemsPerPage=0", "invalid items per page"),
        ("page=-1", r#"strconv.ParseUint: parsing "-1": invalid syntax"#),
        ("page=2147483648", r#"strconv.ParseUint: parsing "2147483648": value out of range"#),
    ] {
        let reply = api.call(Method::GET, &format!("/api/paths?{query}")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(reply.json(), json!({"status": "error", "error": words}), "{query}");
    }
    let wide = api.call(Method::GET, "/api/paths?itemsPerPage=1001").await;
    assert_eq!(wide.status, StatusCode::BAD_REQUEST, "a page over 1000 is refused, not cut");
}

#[tokio::test]
async fn the_listing_needs_the_credential_and_is_never_cached() {
    let api = Api::new();
    assert_eq!(api.send(Method::GET, "/api/paths", Vec::new(), None).await.status, StatusCode::UNAUTHORIZED);
    let wrong = api.send(Method::GET, "/api/paths", Vec::new(), Some(&basic(USER, "wrong"))).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    let reply = api.call(Method::GET, "/api/paths").await;
    assert_eq!(reply.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    assert_eq!(api.call(Method::POST, "/api/paths").await.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn a_credential_in_a_source_is_in_no_part_of_the_answer() {
    let api = Api::new();
    api.factory.add("cam", Script::video(Codec::H264, 0));
    api.hub.upsert("secretcam", &["fake://camuser:hunter2@cam"]).unwrap();
    let text = api.call(Method::GET, "/api/paths").await.text();
    assert!(!text.contains("hunter2") && !text.contains("camuser"), "{text}");
    assert!(text.contains("fakeSource"), "{text}");
    let one = api.call(Method::GET, "/api/paths?name=secretcam").await.text();
    assert!(!one.contains("hunter2") && !one.contains("camuser"), "{one}");
}
