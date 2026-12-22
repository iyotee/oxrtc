//! MediaMTX's control API, runtime side, under `/v3` (F21C3), through the
//! router: the routes bound today, MediaMTX's error words, the one
//! implementation behind `GET /api/paths`, authentication, `api.v3`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_core::Codec;
use serde_json::json;

fn cameras(api: &Api, names: &[&str]) {
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    for name in names {
        api.hub.upsert(name, &["fake:cam1"]).unwrap();
    }
}

#[tokio::test]
async fn info_is_version_and_started_as_mediamtx_has_it() {
    let reply = Api::new().call(Method::GET, "/v3/info").await;
    assert_eq!(reply.status, StatusCode::OK);
    let info = reply.json();
    assert_eq!(info["version"], "1.2.3-test");
    assert!(info["started"].as_str().unwrap().ends_with('Z'), "{info}");
    assert_eq!(info.as_object().unwrap().len(), 2, "no other key: {info}");
}

#[tokio::test]
async fn the_list_is_a_page_of_the_same_items_as_api_paths() {
    let api = Api::new();
    cameras(&api, &["delta", "alpha", "charlie", "bravo", "echo"]);
    let v3 = api.call(Method::GET, "/v3/paths/list?itemsPerPage=2&page=1").await;
    assert_eq!(v3.status, StatusCode::OK);
    assert_eq!(v3.content_type(), "application/json");
    let native = api.call(Method::GET, "/api/paths?itemsPerPage=2&page=1").await;
    assert_eq!(v3.json(), native.json(), "one implementation, two mounts");
    let body = v3.json();
    assert_eq!((body["itemCount"].as_u64(), body["pageCount"].as_u64()), (Some(5), Some(3)));
    let names: Vec<&str> = body["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["charlie", "delta"]);
    let past = api.call(Method::GET, "/v3/paths/list?page=9").await;
    assert_eq!(past.status, StatusCode::OK, "a page past the end is empty: {}", past.text());
    assert_eq!(past.json()["items"], json!([]));
}

#[tokio::test]
async fn the_list_name_query_is_ignored_as_mediamtx_ignores_it() {
    let api = Api::new();
    cameras(&api, &["alpha", "bravo"]);
    let body = api.call(Method::GET, "/v3/paths/list?name=alpha").await.json();
    assert_eq!(body["itemCount"], 2, "only /api/paths takes a name: {body}");
}

#[tokio::test]
async fn a_refused_page_is_mediamtx_words_with_its_error_shape() {
    let api = Api::new();
    for (query, words) in [
        ("itemsPerPage=abc", r#"strconv.ParseUint: parsing "abc": invalid syntax"#),
        ("page=-1", r#"strconv.ParseUint: parsing "-1": invalid syntax"#),
        ("page=2147483648", r#"strconv.ParseUint: parsing "2147483648": value out of range"#),
        ("itemsPerPage=0", "invalid items per page"),
    ] {
        let reply = api.call(Method::GET, &format!("/v3/paths/list?{query}")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(reply.json(), json!({"status": "error", "error": words}), "{query}");
    }
}

#[tokio::test]
async fn one_path_by_name_with_slashes_and_the_words_of_a_missing_one() {
    let api = Api::new();
    cameras(&api, &["live/cam", "cam"]);
    let item = api.call(Method::GET, "/v3/paths/get/live/cam").await;
    assert_eq!(item.status, StatusCode::OK, "{}", item.text());
    assert_eq!(item.json()["name"], "live/cam");
    let encoded = api.call(Method::GET, "/v3/paths/get/live%2Fcam").await;
    assert_eq!(encoded.json()["name"], "live/cam", "an encoded slash names the same path");
    assert_eq!(item.json(), api.call(Method::GET, "/api/paths?name=live/cam").await.json());

    let missing = api.call(Method::GET, "/v3/paths/get/nope").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json(), json!({"status": "error", "error": "path not found"}));
    let empty = api.call(Method::GET, "/v3/paths/get/").await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(empty.json(), json!({"status": "error", "error": "invalid name"}));
    let double = api.call(Method::GET, "/v3/paths/get//cam").await;
    assert_eq!(double.status, StatusCode::NOT_FOUND, "a leading slash is a name no stream has");
}

#[tokio::test]
async fn forward_destinations_are_empty_until_a_lane_registers_some() {
    let api = Api::new();
    cameras(&api, &["cam"]);
    let list = api.call(Method::GET, "/v3/paths/forward-dests/list?path=cam").await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(list.json(), json!({"itemCount": 0, "pageCount": 0, "items": []}));
    let deprecated = api.call(Method::GET, "/v3/paths/forward/list?path=cam").await;
    assert_eq!(deprecated.json(), list.json(), "the deprecated spelling is the same route");

    let no_path = api.call(Method::GET, "/v3/paths/forward-dests/list").await;
    assert_eq!(no_path.status, StatusCode::BAD_REQUEST);
    assert_eq!(no_path.json()["error"], "invalid path");
    let unknown = api.call(Method::GET, "/v3/paths/forward-dests/list?path=nope").await;
    assert_eq!((unknown.status, unknown.json()["error"].clone()), (StatusCode::NOT_FOUND, json!("path not found")));
    let bad_page = api.call(Method::GET, "/v3/paths/forward-dests/list?path=cam&page=x").await;
    assert_eq!(bad_page.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_forward_destination_get_checks_the_id_then_the_path_then_the_destination() {
    let api = Api::new();
    cameras(&api, &["cam"]);
    let id = "0b4a6c1e-9d3f-4a2b-8c5d-123456789abc";
    let bad = api.call(Method::GET, "/v3/paths/forward-dests/get?path=nope&id=abc").await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "the id is read first");
    assert_eq!(bad.json()["error"], "invalid UUID length: 3");
    let no_path = api.call(Method::GET, &format!("/v3/paths/forward-dests/get?id={id}")).await;
    assert_eq!(no_path.json()["error"], "invalid path");
    let unknown = api.call(Method::GET, &format!("/v3/paths/forward-dests/get?path=nope&id={id}")).await;
    assert_eq!((unknown.status, unknown.json()["error"].clone()), (StatusCode::NOT_FOUND, json!("path not found")));
    let none = api.call(Method::GET, &format!("/v3/paths/forward-dests/get?path=cam&id={id}")).await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);
    assert_eq!(none.json()["error"], "forward destination not found");
}

#[tokio::test]
async fn a_static_source_is_the_one_the_file_configures() {
    let api = Api::new();
    cameras(&api, &["cam"]);
    let reply = api.call(Method::GET, "/v3/paths/static-sources/get/cam").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let body = reply.json();
    assert_eq!(body["type"], "fakeSource");
    assert!(["idle", "running", "error"].contains(&body["state"].as_str().unwrap()), "{body}");
    assert_eq!(body["lastError"], "");
    assert!(body["created"].as_str().unwrap().ends_with('Z'), "{body}");
    assert!(body["typeSpecific"]["inboundBytes"].is_u64());

    let unknown = api.call(Method::GET, "/v3/paths/static-sources/get/nope").await;
    assert_eq!((unknown.status, unknown.json()["error"].clone()), (StatusCode::NOT_FOUND, json!("path not found")));
    let empty = api.call(Method::GET, "/v3/paths/static-sources/get/").await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn every_route_needs_the_credential_and_the_basic_challenge_is_sent() {
    let api = Api::new();
    cameras(&api, &["cam"]);
    for uri in ["/v3/info", "/v3/paths/list", "/v3/paths/get/cam", "/v3/paths/forward-dests/list?path=cam"] {
        let reply = api.send(Method::GET, uri, Vec::new(), None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{uri}");
        assert!(reply.headers.get(header::WWW_AUTHENTICATE).is_some(), "{uri}");
        let wrong = api.send(Method::GET, uri, Vec::new(), Some(&basic(USER, "wrong"))).await;
        assert_eq!(wrong.status, StatusCode::UNAUTHORIZED, "{uri}");
    }
}

#[tokio::test]
async fn a_path_is_never_carried_in_an_error_beyond_the_paths_own_words() {
    let api = Api::new();
    let reply = api.call(Method::GET, "/v3/paths/forward-dests/get?path=cam&id=user:pass@host").await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert!(!reply.text().contains("pass"), "{}", reply.text());
}

#[tokio::test]
async fn api_v3_false_leaves_every_route_out() {
    let api = Api::build(|s| s.with_v3(false));
    cameras(&api, &["cam"]);
    for uri in ["/v3/info", "/v3/paths/list", "/v3/paths/get/cam", "/v3/paths/static-sources/get/cam"] {
        let reply = api.call(Method::GET, uri).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{uri}");
    }
    assert_eq!(api.call(Method::GET, "/api/paths").await.status, StatusCode::OK, "/api/paths stays");
}

#[tokio::test]
async fn the_kinds_that_do_not_run_are_404_as_mediamtx_leaves_them_out() {
    let api = Api::new();
    for uri in [
        "/v3/rtsp/sessions/list",
        "/v3/rtmp/conns/list",
        "/v3/webrtc/sessions/list",
        "/v3/hls/muxers/list",
        "/v3/srt/conns/list",
    ] {
        assert_eq!(api.call(Method::GET, uri).await.status, StatusCode::NOT_FOUND, "{uri}");
    }
}

#[tokio::test]
async fn only_get_is_bound() {
    let api = Api::new();
    cameras(&api, &["cam"]);
    for uri in ["/v3/info", "/v3/paths/list", "/v3/paths/get/cam"] {
        let reply = api.call(Method::POST, uri).await;
        assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{uri}");
    }
}
