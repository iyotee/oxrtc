//! `preload:` (go2rtc 1.9.11's, P7): the streams it names are held from the
//! start with the query written for them, asked again while their camera or
//! stream is not there, and `PUT` and `DELETE /api/preload` write the file the
//! next start holds them from (go2rtc's `app.PatchConfig`) - only while
//! `api.allow_config_write` holds.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_api::ApiState;
use oxrtc_api::config::{self, Permissions};
use oxrtc_core::{CancellationToken, Codec, TrackInfo};

fn camera(factory: &FakeFactory) {
    let tracks = vec![TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Opus, 48_000, 2)];
    factory.add("rec", Script::tracks(tracks, 100_000));
}

/// The preloads holding `name`, counted.
fn held(api: &Api, name: &str) -> usize {
    api.hub.get(name).map_or(0, |s| s.snapshot().consumers.iter().filter(|c| c.kind == "preload").count())
}

/// The medias each preload of `name` holds, as the API lists them.
async fn medias(api: &Api, name: &str) -> Vec<Vec<String>> {
    let info = api.call(Method::GET, &format!("/api/streams?src={name}")).await.json();
    info["consumers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["format_name"] == "preload")
        .map(|c| c["medias"].as_array().unwrap().iter().map(|m| m.as_str().unwrap().to_owned()).collect())
        .collect()
}

/// A server whose state holds `items` from the start, over `mutate`.
fn api_with(items: &[(&str, &str)], stop: &CancellationToken, mutate: impl FnOnce(ApiState) -> ApiState) -> Api {
    let factory = Arc::new(FakeFactory::default());
    camera(&factory);
    let hub = hub(factory.clone());
    let state = mutate(ApiState::new(hub.clone(), "1.2.3-test", auth()));
    state.hold_preloads(items.iter().map(|(n, q)| ((*n).to_owned(), (*q).to_owned())).collect(), stop);
    Api { router: oxrtc_api::router(state), hub, factory }
}

#[tokio::test]
async fn a_configured_preload_is_held_at_the_start_with_its_query() {
    let stop = CancellationToken::new();
    let api = api_with(&[], &stop, |s| s);
    api.hub.upsert("cam", &["fake:rec"]).unwrap();
    api.hub.upsert("other", &["fake:rec"]).unwrap();
    let state = ApiState::new(api.hub.clone(), "t", auth());
    state.hold_preloads(vec![("cam".into(), "audio=opus".into()), ("other".into(), String::new())], &stop);
    assert!(eventually(Duration::from_secs(5), || held(&api, "cam") == 1 && held(&api, "other") == 1).await);
    assert_eq!(medias(&api, "cam").await, [["audio, sendonly, OPUS"]], "only what the query names");
    assert_eq!(medias(&api, "other").await[0].len(), 2, "no query: every track");
    stop.cancel();
}

#[tokio::test]
async fn a_stream_that_is_not_there_yet_is_asked_again_until_it_is() {
    let stop = CancellationToken::new();
    let api = api_with(&[("late", "video")], &stop, |s| s);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(held(&api, "late"), 0, "no stream, no hold");
    api.hub.upsert("late", &["fake:rec"]).unwrap();
    assert!(eventually(Duration::from_secs(8), || held(&api, "late") == 1).await, "held once it exists");
    stop.cancel();
}

#[tokio::test]
async fn a_release_ends_the_asking_and_so_does_the_stop() {
    let stop = CancellationToken::new();
    let api = api_with(&[("released", "video"), ("stopped", "video")], &stop, |s| s);
    assert_eq!(api.call(Method::DELETE, "/api/preload?src=released").await.status, StatusCode::OK);
    stop.cancel();
    tokio::time::sleep(Duration::from_millis(200)).await;
    api.hub.upsert("released", &["fake:rec"]).unwrap();
    api.hub.upsert("stopped", &["fake:rec"]).unwrap();
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(held(&api, "released"), 0, "released: not asked again");
    assert_eq!(held(&api, "stopped"), 0, "the server stopped: not asked again");
}

#[tokio::test]
async fn a_request_for_the_stream_takes_over_from_the_configuration() {
    let stop = CancellationToken::new();
    let api = api_with(&[("cam", "audio")], &stop, |s| s);
    tokio::time::sleep(Duration::from_millis(200)).await;
    api.hub.upsert("cam", &["fake:rec"]).unwrap();
    let reply = api.call(Method::PUT, "/api/preload?src=cam&video").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(
        medias(&api, "cam").await,
        [["video, sendonly, H264"]],
        "the request's query holds, the file's retry gave way"
    );
    stop.cancel();
}

const FILE: &str = "# the operator's comment\napi:\n  username: admin\n  password: api-s3cret\n  allow_config_write: true\nstreams:\n  cam: fake:rec\n\n# held from the start\npreload:\n  other: video\n";

fn scratch(tag: &str) -> PathBuf {
    static DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let draw = DRAWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("oxrtc-api-preload-{tag}-{}-{draw}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("oxrtc.yaml")
}

fn with_file(tag: &str, text: &str, write: bool) -> (Api, PathBuf) {
    let path = scratch(tag);
    std::fs::write(&path, text).unwrap();
    let (file, stop) = (path.clone(), CancellationToken::new());
    let permissions = Permissions { stream_changes: true, config_write: write, ..Permissions::default() };
    let api = api_with(&[], &stop, move |s| s.with_config_path(file).with_permissions(permissions));
    api.hub.upsert("cam", &["fake:rec"]).unwrap();
    (api, path)
}

#[tokio::test]
async fn a_put_and_a_delete_write_the_file_as_go2rtc_does_and_the_next_start_holds_it() {
    let (api, path) = with_file("write", FILE, true);
    let reply = api.call(Method::PUT, "/api/preload?src=cam&video&audio=opus").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let written = std::fs::read_to_string(&path).unwrap();
    // Go's url.Values.Encode: keys in order, a bare key as `video=`.
    assert!(written.contains("  cam: \"audio=opus&video=\"\n"), "{written}");
    assert!(
        written.contains("# the operator's comment\n")
            && written.contains("# held from the start\npreload:\n  other: video\n"),
        "every other line kept: {written}"
    );
    // The next start: what the file says is what is held.
    let (config, warnings) = config::parse(&written).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        config.preload,
        [("other".to_owned(), "video".to_owned()), ("cam".to_owned(), "audio=opus&video=".to_owned())]
    );
    let stop = CancellationToken::new();
    let restarted = api_with(&[], &stop, |s| s);
    restarted.hub.upsert("cam", &["fake:rec"]).unwrap();
    let state = ApiState::new(restarted.hub.clone(), "t", auth());
    state.hold_preloads(config.preload, &stop);
    assert!(eventually(Duration::from_secs(8), || held(&restarted, "cam") == 1).await);
    assert_eq!(medias(&restarted, "cam").await[0].len(), 2, "video and audio, as written");
    stop.cancel();

    let reply = api.call(Method::DELETE, "/api/preload?src=cam").await;
    assert_eq!(reply.status, StatusCode::OK);
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(!written.contains("audio=opus") && written.contains("  other: video\n"), "{written}");
    assert_eq!(config::parse(&written).unwrap().0.preload, [("other".to_owned(), "video".to_owned())]);
    // A delete of what the file does not have changes nothing.
    assert_eq!(api.call(Method::DELETE, "/api/preload?src=ghost").await.status, StatusCode::OK);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), written);
}

#[tokio::test]
async fn a_file_with_no_preload_section_gets_one_and_a_flow_one_is_rewritten() {
    for (tag, text) in [
        (
            "none",
            "api:\n  username: admin\n  password: api-s3cret\n  allow_config_write: true\nstreams:\n  cam: fake:rec\n",
        ),
        (
            "flow",
            "api: {username: admin, password: api-s3cret, allow_config_write: true}\nstreams: {cam: \"fake:rec\"}\npreload: {other: video}\n",
        ),
    ] {
        let (api, path) = with_file(tag, text, true);
        assert_eq!(api.call(Method::PUT, "/api/preload?src=cam").await.status, StatusCode::OK, "{tag}");
        let (config, _) = config::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(config.preload.contains(&("cam".to_owned(), String::new())), "{tag}: {:?}", config.preload);
        assert_eq!(config.streams.len(), 1, "{tag}: the streams are as they were");
    }
}

#[tokio::test]
async fn nothing_is_written_unless_the_file_may_be_written() {
    let (api, path) = with_file("readonly", FILE, false);
    assert_eq!(api.call(Method::PUT, "/api/preload?src=cam&video").await.status, StatusCode::OK);
    assert_eq!(api.call(Method::DELETE, "/api/preload?src=cam").await.status, StatusCode::OK);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
    // And a server that runs with no file at all answers as before.
    let stop = CancellationToken::new();
    let nofile = api_with(&[], &stop, |s| s);
    nofile.hub.upsert("cam", &["fake:rec"]).unwrap();
    assert_eq!(nofile.call(Method::PUT, "/api/preload?src=cam").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_hold_that_fails_writes_nothing() {
    let (api, path) = with_file("fails", FILE, true);
    // The stream has no such codec: go2rtc's 500, and the file is not touched.
    let reply = api.call(Method::PUT, "/api/preload?src=cam&video=h265").await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
    let reply = api.call(Method::PUT, "/api/preload?src=ghost").await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
}
