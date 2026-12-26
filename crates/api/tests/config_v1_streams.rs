//! `/api/v1/config/streams` (F21G3, D148): create, read, replace, merge-patch
//! and delete a stream's configuration object through the router, with the
//! ETag / If-Match concurrency, the history and the rollback.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::PathBuf;

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::config::Permissions;
use oxrtc_core::Codec;
use serde_json::{Value, json};

const BASE: &str = "/api/v1/config/streams";

fn api() -> Api {
    let api = Api::new();
    for key in ["cam1", "cam2", "cam3"] {
        api.factory.add(key, Script::video(Codec::H264, 0));
    }
    api
}

async fn send(api: &Api, method: Method, uri: &str, body: Value, headers: &[(header::HeaderName, &str)]) -> Reply {
    let headers: Vec<(header::HeaderName, &[u8])> = headers.iter().map(|(n, v)| (n.clone(), v.as_bytes())).collect();
    let mut all = vec![(header::CONTENT_TYPE, b"application/json".as_slice())];
    all.extend(headers);
    api.send_with(method, uri, serde_json::to_vec(&body).unwrap(), Some(&basic(USER, PASS)), &all).await
}

async fn put(api: &Api, name: &str, body: Value) -> Reply {
    send(api, Method::PUT, &format!("{BASE}/{name}"), body, &[]).await
}

fn etag(reply: &Reply) -> String {
    reply.headers.get(header::ETAG).expect("an ETag").to_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_stream_is_created_read_listed_and_removed() {
    let api = api();
    let created = put(&api, "front", json!({"sources": ["fake://admin:hunter2@cam1"]})).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    assert_eq!(created.headers.get(header::LOCATION).unwrap(), "/api/v1/config/streams/front");
    assert!(!created.text().contains("hunter2"), "a password is never shown: {}", created.text());
    assert_eq!(created.json()["stream"]["name"], "front");
    assert!(api.hub.get("front").is_some(), "the stream runs");

    let read = api.call(Method::GET, &format!("{BASE}/front")).await;
    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(etag(&read), etag(&created), "the tag of the read is the one the write answered");
    assert_eq!(read.json()["sources"], json!(["fake://***@cam1"]));
    assert_eq!(read.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");

    let listed = api.call(Method::GET, BASE).await.json();
    assert_eq!(listed["item_count"], 1);
    assert_eq!(listed["items"][0]["name"], "front");
    assert_eq!(listed["items"][0]["etag"], etag(&read));
    assert!(listed["options"]["preload"].is_string(), "the options an object may carry are listed");

    let removed = api.call(Method::DELETE, &format!("{BASE}/front")).await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.text());
    assert!(api.hub.get("front").is_none());
    assert_eq!(api.call(Method::GET, &format!("{BASE}/front")).await.status, StatusCode::NOT_FOUND);
    assert_eq!(api.call(Method::DELETE, &format!("{BASE}/front")).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_second_put_replaces_and_the_same_one_changes_nothing() {
    let api = api();
    let first = put(&api, "front", json!({"sources": ["fake:cam1"]})).await;
    let again = put(&api, "front", json!({"sources": ["fake:cam1"]})).await;
    assert_eq!(again.status, StatusCode::OK, "an existing stream is 200, not 201");
    assert_eq!(again.json()["unchanged"], true);
    assert!(again.json()["change"].is_null(), "no history entry for no change");
    assert_eq!(etag(&again), etag(&first));
    let replaced = put(&api, "front", json!({"sources": ["fake:cam2"]})).await;
    assert_eq!(replaced.status, StatusCode::OK);
    assert_ne!(etag(&replaced), etag(&first));
    let specs: Vec<String> = api.hub.get("front").unwrap().specs().map(|s| s.expose().to_owned()).collect();
    assert_eq!(specs, ["fake:cam2"]);
}

#[tokio::test]
async fn a_write_with_a_stale_tag_is_refused_and_names_the_current_one() {
    let api = api();
    let first = put(&api, "front", json!({"sources": ["fake:cam1"]})).await;
    let tag = etag(&first);
    let won = send(
        &api,
        Method::PUT,
        &format!("{BASE}/front"),
        json!({"sources": ["fake:cam2"]}),
        &[(header::IF_MATCH, &tag)],
    )
    .await;
    assert_eq!(won.status, StatusCode::OK, "{}", won.text());
    let lost = send(
        &api,
        Method::PUT,
        &format!("{BASE}/front"),
        json!({"sources": ["fake:cam3"]}),
        &[(header::IF_MATCH, &tag)],
    )
    .await;
    assert_eq!(lost.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(etag(&lost), etag(&won), "the refusal carries the tag to read again with");
    let specs: Vec<String> = api.hub.get("front").unwrap().specs().map(|s| s.expose().to_owned()).collect();
    assert_eq!(specs, ["fake:cam2"], "the stale write changed nothing");
    let patched =
        send(&api, Method::PATCH, &format!("{BASE}/front"), json!({"preload": "video"}), &[(header::IF_MATCH, &tag)])
            .await;
    assert_eq!(patched.status, StatusCode::PRECONDITION_FAILED, "PATCH takes the precondition too");
    let deleted = send(&api, Method::DELETE, &format!("{BASE}/front"), json!(null), &[(header::IF_MATCH, &tag)]).await;
    assert_eq!(deleted.status, StatusCode::PRECONDITION_FAILED, "and DELETE");
    assert!(api.hub.get("front").is_some());
}

#[tokio::test]
async fn two_writers_with_the_same_tag_one_wins_one_gets_412() {
    let api = api();
    let first = put(&api, "front", json!({"sources": ["fake:cam1"]})).await;
    let tag = etag(&first);
    let uri = format!("{BASE}/front");
    let headers = [(header::IF_MATCH, tag.as_str())];
    let (a, b) = tokio::join!(
        send(&api, Method::PUT, &uri, json!({"sources": ["fake:cam2"]}), &headers),
        send(&api, Method::PUT, &uri, json!({"sources": ["fake:cam3"]}), &headers),
    );
    let mut statuses = [a.status, b.status];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::PRECONDITION_FAILED]);
}

#[tokio::test]
async fn create_only_and_existing_only_preconditions() {
    let api = api();
    let star = "*";
    let missing = send(
        &api,
        Method::PUT,
        &format!("{BASE}/front"),
        json!({"sources": ["fake:cam1"]}),
        &[(header::IF_MATCH, star)],
    )
    .await;
    assert_eq!(missing.status, StatusCode::PRECONDITION_FAILED, "If-Match: * needs an existing stream");
    assert!(api.hub.get("front").is_none());
    let made = send(
        &api,
        Method::PUT,
        &format!("{BASE}/front"),
        json!({"sources": ["fake:cam1"]}),
        &[(header::IF_NONE_MATCH, star)],
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED);
    let twice = send(
        &api,
        Method::PUT,
        &format!("{BASE}/front"),
        json!({"sources": ["fake:cam2"]}),
        &[(header::IF_NONE_MATCH, star)],
    )
    .await;
    assert_eq!(twice.status, StatusCode::PRECONDITION_FAILED, "If-None-Match: * creates only");
    let any = send(
        &api,
        Method::PUT,
        &format!("{BASE}/front"),
        json!({"sources": ["fake:cam2"]}),
        &[(header::IF_MATCH, star)],
    )
    .await;
    assert_eq!(any.status, StatusCode::OK);
}

#[tokio::test]
async fn a_read_with_the_current_tag_is_not_modified() {
    let api = api();
    let made = put(&api, "front", json!({"sources": ["fake:cam1"]})).await;
    let tag = etag(&made);
    let same = send(&api, Method::GET, &format!("{BASE}/front"), json!(null), &[(header::IF_NONE_MATCH, &tag)]).await;
    assert_eq!(same.status, StatusCode::NOT_MODIFIED);
    assert!(same.body.is_empty());
    let other = send(
        &api,
        Method::GET,
        &format!("{BASE}/front"),
        json!(null),
        &[(header::IF_NONE_MATCH, "\"0000000000000000\"")],
    )
    .await;
    assert_eq!(other.status, StatusCode::OK);
}

#[tokio::test]
async fn a_merge_patch_changes_the_keys_it_names() {
    let api = api();
    put(&api, "front", json!({"sources": ["fake://u:pw@cam1"], "preload": "video"})).await;
    let read = api.call(Method::GET, &format!("{BASE}/front")).await.json();
    assert_eq!(read["preload"], "video");
    // null removes a key; sources, an array, is replaced whole.
    let patched = send(&api, Method::PATCH, &format!("{BASE}/front"), json!({"preload": null}), &[]).await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.text());
    let after = api.call(Method::GET, &format!("{BASE}/front")).await.json();
    assert!(after.get("preload").is_none(), "{after}");
    assert_eq!(after["sources"], json!(["fake://***@cam1"]), "the other keys stand");
    let specs: Vec<String> = api.hub.get("front").unwrap().specs().map(|s| s.expose().to_owned()).collect();
    assert_eq!(specs, ["fake://u:pw@cam1"], "the password is still there");
    let merge_type = api
        .send_with(
            Method::PATCH,
            &format!("{BASE}/front"),
            br#"{"sources":["fake:cam2"]}"#.to_vec(),
            Some(&basic(USER, PASS)),
            &[(header::CONTENT_TYPE, b"application/merge-patch+json")],
        )
        .await;
    assert_eq!(merge_type.status, StatusCode::OK, "{}", merge_type.text());
    let nothing = send(&api, Method::PATCH, &format!("{BASE}/front"), json!({"sources": null}), &[]).await;
    assert_eq!(nothing.status, StatusCode::BAD_REQUEST, "a stream without a source is refused");
    assert_eq!(
        send(&api, Method::PATCH, &format!("{BASE}/ghost"), json!({"preload": "x"}), &[]).await.status,
        StatusCode::NOT_FOUND
    );
    let wrong_type = api
        .send_with(
            Method::PATCH,
            &format!("{BASE}/front"),
            b"{}".to_vec(),
            Some(&basic(USER, PASS)),
            &[(header::CONTENT_TYPE, b"text/plain")],
        )
        .await;
    assert_eq!(wrong_type.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn a_body_that_is_hostile_is_refused_without_echoing_it() {
    let api = api();
    let mut deep = json!(1);
    for _ in 0..40 {
        deep = json!({ "preload": deep });
    }
    put(&api, "front", json!({"sources": ["fake:cam1"]})).await;
    let too_deep = send(&api, Method::PATCH, &format!("{BASE}/front"), deep, &[]).await;
    assert_eq!(too_deep.status, StatusCode::BAD_REQUEST);
    let planted = "planted-password-77";
    for body in [
        json!({"sources": ["fake:cam1"], "k": planted}),
        json!({"sources": [format!("fake://u:{planted}@nowhere")]}),
        json!({"sources": ["fake:cam1"], "preload": {"x": planted}}),
        json!({"name": planted, "sources": ["fake:cam1"]}),
    ] {
        let refused = put(&api, "other", body.clone()).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{body}: {}", refused.text());
        assert!(!refused.text().contains(planted), "{}", refused.text());
    }
    assert!(api.hub.get("other").is_none(), "nothing was half made");
    let huge = vec![b' '; 300 * 1024];
    let big = api.send_with(Method::PUT, &format!("{BASE}/front"), huge, Some(&basic(USER, PASS)), &[]).await;
    assert_eq!(big.status, StatusCode::PAYLOAD_TOO_LARGE);
    let broken = api.send(Method::PUT, &format!("{BASE}/front"), b"{not json".to_vec(), Some(&basic(USER, PASS))).await;
    assert_eq!(broken.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn what_a_client_read_can_be_sent_back_without_losing_the_password() {
    let api = api();
    put(&api, "front", json!({"sources": ["fake://admin:hunter2@cam1", "fake:cam2"]})).await;
    let mut read = api.call(Method::GET, &format!("{BASE}/front")).await.json();
    read["sources"][1] = json!("fake:cam3");
    let back = put(&api, "front", read).await;
    assert_eq!(back.status, StatusCode::OK, "{}", back.text());
    let specs: Vec<String> = api.hub.get("front").unwrap().specs().map(|s| s.expose().to_owned()).collect();
    assert_eq!(specs, ["fake://admin:hunter2@cam1", "fake:cam3"]);
}

#[tokio::test]
async fn a_dry_run_validates_and_changes_nothing() {
    let api = api();
    let dry =
        send(&api, Method::PUT, &format!("{BASE}/front?dry_run=true"), json!({"sources": ["fake:cam1"]}), &[]).await;
    assert_eq!(dry.status, StatusCode::OK);
    assert_eq!(dry.json()["dry_run"], true);
    assert!(api.hub.get("front").is_none());
    let bad = send(&api, Method::PUT, &format!("{BASE}/front?dry_run=true"), json!({"sources": []}), &[]).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let history = api.call(Method::GET, "/api/v1/config/history").await.json();
    assert_eq!(history["item_count"], 0);
}

#[tokio::test]
async fn the_history_lists_the_changes_and_a_rollback_undoes_one() {
    let api = api();
    put(&api, "front", json!({"sources": ["fake://admin:hunter2@cam1"]})).await; // 1: creation
    put(&api, "front", json!({"sources": ["fake:cam2"]})).await; // 2: bad change
    let history = api.call(Method::GET, "/api/v1/config/history").await;
    let history = history.json();
    assert_eq!(history["item_count"], 2);
    assert_eq!(history["items"][0]["n"], 2, "newest first");
    assert_eq!(history["items"][0]["keys"], json!(["sources"]));
    assert!(history["items"][0]["who"].as_str().unwrap().contains("(basic)"));
    assert!(!history.to_string().contains("hunter2"), "the history never shows a password");

    let rolled = api.send(Method::POST, "/api/v1/config/rollback?to=2", Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(rolled.status, StatusCode::OK, "{}", rolled.text());
    let specs: Vec<String> = api.hub.get("front").unwrap().specs().map(|s| s.expose().to_owned()).collect();
    assert_eq!(specs, ["fake://admin:hunter2@cam1"], "the source and its password are back");
    let history = api.call(Method::GET, "/api/v1/config/history").await.json();
    assert_eq!(history["items"][0]["action"], "rollback", "a rollback is a change of its own");
    assert_eq!(history["item_count"], 3);

    // Undoing the creation removes the stream; undoing the rollback restores.
    let gone = api.send(Method::POST, "/api/v1/config/rollback?to=1", Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(gone.status, StatusCode::OK, "{}", gone.text());
    assert!(api.hub.get("front").is_none());
    let back = api.send(Method::POST, "/api/v1/config/rollback?to=4", Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(back.status, StatusCode::CREATED, "{}", back.text());
    assert!(api.hub.get("front").is_some());
}

#[tokio::test]
async fn a_rollback_names_what_is_wrong() {
    let api = api();
    for uri in ["/api/v1/config/rollback", "/api/v1/config/rollback?to=abc", "/api/v1/config/rollback?to=-1"] {
        let reply = api.send(Method::POST, uri, Vec::new(), Some(&basic(USER, PASS))).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{uri}");
    }
    let unknown = api.send(Method::POST, "/api/v1/config/rollback?to=9", Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert!(unknown.text().contains("32"), "it says how many it keeps: {}", unknown.text());
}

#[tokio::test]
async fn only_the_last_32_changes_can_be_rolled_back() {
    let api = api();
    for i in 0..40 {
        // The writes of one address are paced (30 a second): wait it out.
        if i % 20 == 19 {
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        }
        let reply = put(&api, "front", json!({"sources": [format!("fake:cam{}", 1 + i % 3)], "preload": if i % 2 == 0 { "video" } else { "audio" }})).await;
        assert!(reply.status.is_success(), "{i}: {}", reply.text());
    }
    let history = api.call(Method::GET, "/api/v1/config/history").await.json();
    assert_eq!(history["item_count"], 32);
    assert_eq!(history["items"][31]["n"], 9);
    let forgotten = api.send(Method::POST, "/api/v1/config/rollback?to=8", Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(forgotten.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn validate_checks_a_stream_and_a_configuration_and_applies_nothing() {
    let api = Api::build(|s| s.with_permissions(Permissions { config_read: true, ..Permissions::default() }));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    let call = |body: Value| send(&api, Method::POST, "/api/v1/config/validate", body, &[]);
    let ok = call(json!({"stream": {"name": "front", "sources": ["fake:cam1"], "preload": "video"}})).await;
    assert_eq!((ok.status, ok.json()["valid"].clone()), (StatusCode::OK, json!(true)), "{}", ok.text());
    let bad = call(json!({"stream": {"name": "front", "sources": ["fake:ghost"]}})).await;
    assert_eq!(bad.status, StatusCode::OK);
    assert_eq!(bad.json()["valid"], false);
    assert!(bad.json()["errors"][0]["message"].as_str().unwrap().contains("source 0"), "{}", bad.text());
    let planted = "validate-secret-55";
    let leak = call(json!({"stream": {"name": "front", "sources": [format!("fake://u:{planted}@ghost")]}})).await;
    assert!(!leak.text().contains(planted), "{}", leak.text());
    let yaml = call(json!({"config": "api:\n  listen: 127.0.0.1:0\n  username: a\n  password: b\n"})).await;
    assert_eq!(yaml.json()["valid"], true, "{}", yaml.text());
    let broken =
        call(json!({"config": format!("api:\n  username: a\n  password: b\n  max_streams: {planted}\n")})).await;
    assert_eq!(broken.json()["valid"], false);
    assert!(!broken.text().contains(planted), "{}", broken.text());
    let text = api
        .send_with(
            Method::POST,
            "/api/v1/config/validate",
            b"streams:\n  a: [unclosed\n".to_vec(),
            Some(&basic(USER, PASS)),
            &[(header::CONTENT_TYPE, b"application/yaml")],
        )
        .await;
    assert_eq!(text.json()["valid"], false);
    let shape = call(json!({"stream": {}, "config": ""})).await;
    assert_eq!(shape.status, StatusCode::BAD_REQUEST);
    assert!(api.hub.get("front").is_none(), "validation made no stream");
}

#[tokio::test]
async fn the_routes_answer_to_their_permission_and_need_authentication() {
    let off = Api::build(|s| s.with_permissions(Permissions { stream_changes: false, ..Permissions::default() }));
    off.factory.add("cam1", Script::video(Codec::H264, 0));
    let refused = send(&off, Method::PUT, &format!("{BASE}/front"), json!({"sources": ["fake:cam1"]}), &[]).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(refused.text().contains("allow_stream_changes"), "{}", refused.text());
    assert_eq!(off.call(Method::GET, BASE).await.status, StatusCode::OK, "reading stays open");
    let api = api();
    for (method, uri) in [
        (Method::GET, BASE.to_owned()),
        (Method::PUT, format!("{BASE}/x")),
        (Method::GET, "/api/v1/config/history".to_owned()),
        (Method::POST, "/api/v1/config/rollback?to=1".to_owned()),
        (Method::POST, "/api/v1/config/validate".to_owned()),
    ] {
        let anonymous = api.send(method.clone(), &uri, Vec::new(), None).await;
        assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
    let no_persist =
        send(&api, Method::PUT, &format!("{BASE}/front?persist=true"), json!({"sources": ["fake:cam1"]}), &[]).await;
    assert_eq!(no_persist.status, StatusCode::FORBIDDEN, "persisting needs api.allow_config_write");
    assert!(api.hub.get("front").is_none());
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxrtc-api-cfgv1-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn a_persisted_change_is_in_the_file_and_an_unpersisted_one_is_not() {
    let dir = scratch("persist");
    let path = dir.join("oxrtc.yaml");
    std::fs::write(
        &path,
        "api:\n  username: admin\n  password: api-s3cret\n  allow_config_write: true\nstreams:\n  old: fake:cam1\n",
    )
    .unwrap();
    let file = path.clone();
    let permissions = Permissions { stream_changes: true, config_write: true, ..Permissions::default() };
    let api = Api::build(move |s| s.with_config_path(file).with_permissions(permissions));
    for key in ["cam1", "cam2"] {
        api.factory.add(key, Script::video(Codec::H264, 0));
    }
    let memory = send(&api, Method::PUT, &format!("{BASE}/mem"), json!({"sources": ["fake:cam1"]}), &[]).await;
    assert_eq!((memory.status, memory.json()["persisted"].clone()), (StatusCode::CREATED, json!(false)));
    let kept = send(
        &api,
        Method::PUT,
        &format!("{BASE}/kept?persist=true"),
        json!({"sources": ["fake://u:pw@cam2"], "preload": "video"}),
        &[],
    )
    .await;
    assert_eq!(kept.status, StatusCode::CREATED, "{}", kept.text());
    assert_eq!(kept.json()["persisted"], true);
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("kept:") && written.contains("fake://u:pw@cam2"), "{written}");
    assert!(written.contains("preload:"), "{written}");
    assert!(!written.contains("mem:"), "a change without ?persist stays in memory: {written}");
    let removed =
        api.send(Method::DELETE, &format!("{BASE}/kept?persist=true"), Vec::new(), Some(&basic(USER, PASS))).await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.text());
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(!written.contains("kept"), "{written}");
    assert!(written.contains("old:"), "the other entries stand: {written}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_history_and_the_checks_ask_for_the_permission_of_what_they_show() {
    let none = Permissions { stream_changes: false, config_read: false, ..Permissions::default() };
    let api = Api::build(move |s| s.with_permissions(none));
    assert_eq!(api.call(Method::GET, "/api/v1/config/history").await.status, StatusCode::FORBIDDEN);
    let stream =
        send(&api, Method::POST, "/api/v1/config/validate", json!({"stream": {"name": "a", "sources": ["x"]}}), &[])
            .await;
    assert_eq!(stream.status, StatusCode::FORBIDDEN, "checking a stream is for who may change one");
    let config = send(&api, Method::POST, "/api/v1/config/validate", json!({"config": "api: {}"}), &[]).await;
    assert_eq!(config.status, StatusCode::FORBIDDEN, "checking a file is for who may read it");
    assert!(config.text().contains("allow_config_read"), "{}", config.text());
}

#[tokio::test]
async fn a_loop_of_aliases_and_a_source_nothing_can_read_are_refused_before_anything_changes() {
    let api = api();
    put(&api, "a", json!({"sources": ["stream:b"]})).await;
    put(&api, "b", json!({"sources": ["fake:cam1"]})).await;
    let looped = put(&api, "b", json!({"sources": ["stream:a"]})).await;
    assert_eq!(looped.status, StatusCode::BAD_REQUEST, "{}", looped.text());
    let dry = send(&api, Method::PUT, &format!("{BASE}/b?dry_run=true"), json!({"sources": ["stream:a"]}), &[]).await;
    assert_eq!(dry.status, StatusCode::BAD_REQUEST, "a dry run sees the loop too: {}", dry.text());
    let specs: Vec<String> = api.hub.get("b").unwrap().specs().map(|s| s.expose().to_owned()).collect();
    assert_eq!(specs, ["fake:cam1"], "the refused change left the stream as it was");
    let unreadable = put(&api, "c", json!({"sources": ["fake:ghost"]})).await;
    assert_eq!(unreadable.status, StatusCode::BAD_REQUEST);
    assert!(api.hub.get("c").is_none());
    let history = api.call(Method::GET, "/api/v1/config/history").await.json();
    assert_eq!(history["item_count"], 2, "only the two that were applied");
}
