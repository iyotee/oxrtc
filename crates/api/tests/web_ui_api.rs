//! What the web interface asks of the API (M5 F8, D50): `GET /api`'s
//! uptime and permissions, `POST /api/config?check`, and a `PUT` that keeps
//! the secrets of the sources it was shown redacted.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_api::LogRing;
use oxrtc_api::config::Permissions;
use oxrtc_core::{Codec, TrackInfo};

const FILE: &str = "# kept\napi:\n  username: admin\n  password: api-s3cret\n  allow_config_write: true\nstreams:\n  cam: rtsp://user:pw@192.168.1.10/x\n";

fn with_file(tag: &str, permissions: Permissions) -> (Api, PathBuf) {
    let dir = std::env::temp_dir().join(format!("oxrtc-api-web-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, FILE).unwrap();
    let file = path.clone();
    (Api::build(move |s| s.with_config_path(file).with_permissions(permissions)), path)
}

async fn post(api: &Api, uri: &str, body: &str) -> Reply {
    api.send(Method::POST, uri, body.as_bytes().to_vec(), Some(&basic(USER, PASS))).await
}

#[tokio::test]
async fn get_api_says_how_long_the_server_has_run_and_what_it_lets_a_client_change() {
    let api = Api::new();
    let shown = api.call(Method::GET, "/api").await.json();
    assert!(shown["uptime_seconds"].is_u64(), "{shown}");
    // The defaults (D48): stream changes on, the rest off; no log kept, no
    // command channel (restart and exit could not be done).
    assert_eq!(
        shown["allow"],
        serde_json::json!({"stream_changes": true, "config_read": false, "config_write": false, "restart": false, "exit": false, "reload": false, "hooks_test": false, "path_changes": false, "talk": true})
    );
    assert_eq!(shown["log"], false);

    let (commands, _receiver) = tokio::sync::mpsc::channel(1);
    let everything = Permissions {
        stream_changes: false,
        config_read: false,
        config_write: true,
        restart: true,
        exit: true,
        allow_kick: true,
        reload: false,
        hooks_test: false,
        path_changes: false,
        talk: false,
        ingest: false,
    };
    let api =
        Api::build(|s| s.with_permissions(everything).with_commands(commands).with_logs(Arc::new(LogRing::default())));
    let shown = api.call(Method::GET, "/api").await.json();
    assert_eq!(
        shown["allow"],
        serde_json::json!({"stream_changes": false, "config_read": true, "config_write": true, "restart": true, "exit": true, "reload": false, "hooks_test": false, "path_changes": false, "talk": false}),
        "config_write reads the file too"
    );
    assert_eq!(shown["log"], true);
}

#[tokio::test]
async fn uptime_counts_from_the_first_api_of_the_process() {
    let first = Api::new().call(Method::GET, "/api").await.json()["uptime_seconds"].as_u64().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    // A restart builds another API in the same process: the count goes on.
    let again = Api::new().call(Method::GET, "/api").await.json()["uptime_seconds"].as_u64().unwrap();
    assert!(again > first, "{first} then {again}");
}

#[tokio::test]
async fn a_check_says_whether_the_text_would_do_and_writes_nothing() {
    let (api, path) = with_file("check", Permissions { config_write: true, ..Permissions::default() });
    let good = FILE.replace("# kept", "# changed");
    let reply = post(&api, "/api/config?check", &good).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.text(), "configuration is valid");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE, "a check writes nothing");

    let broken = post(&api, "/api/config?check", "api:\n  username: [\n").await;
    assert_eq!(broken.status, StatusCode::BAD_REQUEST);
    assert!(broken.text().contains("line"), "the editor reads the place: {}", broken.text());
    let no_auth = post(&api, "/api/config?check", "streams: {}\n").await;
    assert_eq!(no_auth.status, StatusCode::BAD_REQUEST, "{}", no_auth.text());
    let escalates = post(
        &api,
        "/api/config?check",
        &FILE.replace("allow_config_write: true", "allow_config_write: true\n  allow_exit: true"),
    )
    .await;
    assert_eq!(escalates.status, StatusCode::FORBIDDEN, "{}", escalates.text());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);

    // Then saved, as before.
    assert_eq!(post(&api, "/api/config", &good).await.status, StatusCode::OK);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), good);

    // A check is a write's: refused where writing is.
    let (api, _) = with_file("check-off", Permissions { config_read: true, ..Permissions::default() });
    assert_eq!(post(&api, "/api/config?check", &good).await.status, StatusCode::FORBIDDEN);
}

async fn put(api: &Api, uri: &str) -> Reply {
    api.call(Method::PUT, uri).await
}

fn camera(api: &Api, key: &str) {
    api.factory.add(key, Script::tracks(vec![TrackInfo::video(Codec::H264)], 0));
}

fn sources(api: &Api, name: &str) -> Vec<String> {
    api.hub.get(name).unwrap().specs().map(|s| s.expose().to_owned()).collect()
}

#[tokio::test]
async fn a_source_sent_back_as_it_was_shown_keeps_its_secret() {
    let api = Api::new();
    camera(&api, "cam");
    camera(&api, "other");
    assert_eq!(put(&api, "/api/streams?name=cam&src=fake://user:pw@cam&src=fake:other").await.status, StatusCode::OK);
    let shown = api.call(Method::GET, "/api/streams?src=cam").await.json();
    let first = shown["sources"][0]["url"].as_str().unwrap().to_owned();
    assert_eq!(first, "fake://***@cam", "the API never shows the secret");

    // The editor sends back what it was shown, the second source changed:
    // the first keeps its password.
    let uri = format!(
        "/api/streams?name=cam&src={}&src=fake:cam",
        form_urlencoded::byte_serialize(first.as_bytes()).collect::<String>()
    );
    assert_eq!(put(&api, &uri).await.status, StatusCode::OK);
    assert_eq!(sources(&api, "cam"), ["fake://user:pw@cam", "fake:cam"]);

    // Renamed: `from` names the stream whose sources it was shown.
    let uri = format!(
        "/api/streams?name=cam2&from=cam&src={}",
        form_urlencoded::byte_serialize(first.as_bytes()).collect::<String>()
    );
    assert_eq!(put(&api, &uri).await.status, StatusCode::OK);
    assert_eq!(sources(&api, "cam2"), ["fake://user:pw@cam"]);

    // Without it, or for a source no stream holds, the text is taken as
    // written (and a new secret always is).
    let uri =
        format!("/api/streams?name=cam3&src={}", form_urlencoded::byte_serialize(first.as_bytes()).collect::<String>());
    assert_eq!(put(&api, &uri).await.status, StatusCode::OK);
    assert_eq!(sources(&api, "cam3"), ["fake://***@cam"]);
    assert_eq!(put(&api, "/api/streams?name=cam&src=fake://user:new@cam").await.status, StatusCode::OK);
    assert_eq!(sources(&api, "cam"), ["fake://user:new@cam"]);
}

#[tokio::test]
async fn each_source_stands_for_one_sent_back_only() {
    let api = Api::new();
    camera(&api, "cam");
    let both = "/api/streams?name=two&src=fake://a:1@cam&src=fake://b:2@cam";
    assert_eq!(api.call(Method::PUT, both).await.status, StatusCode::OK);
    let redacted = form_urlencoded::byte_serialize(b"fake://***@cam").collect::<String>();
    let uri = format!("/api/streams?name=two&src={redacted}&src={redacted}&src={redacted}");
    assert_eq!(api.call(Method::PUT, &uri).await.status, StatusCode::OK);
    assert_eq!(sources(&api, "two"), ["fake://a:1@cam", "fake://b:2@cam", "fake://***@cam"], "in order, once each");
}
