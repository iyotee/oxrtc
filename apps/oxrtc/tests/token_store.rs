//! A vendor cloud's rotated credential kept in the configuration file (F28
//! cld1, D89): `FileTokenStore` writes under the vendor's own top-level
//! section of the file of a RUNNING built binary, and the binary neither
//! reports that section as an unknown key, nor loses it when it writes the
//! same file itself (a stream added through the API), nor refuses to start
//! on it again after a restart. Needs no camera, FFmpeg or go2rtc.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::time::Duration;

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;
use oxrtc_api::FileTokenStore;
use oxrtc_core::TokenStore;

fn config(ports: &Ports, allow_write: bool) -> String {
    format!(
        "# the operator's own comment\n\
         api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n  \
         allow_config_write: {allow_write}\n  allow_restart: true\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         streams:\n  first: rtsp://127.0.0.1:9/x\n",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
    )
}

#[tokio::test]
async fn a_token_written_into_a_running_servers_file_survives_its_own_writes_and_a_restart() {
    let dir = temp_dir("token-store");
    let ports = Ports::free();
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, config(&ports, true)).unwrap();

    // The first login of a vendor: its token goes to the file before the start.
    let store = FileTokenStore::new(Some(path.clone()), true);
    store.put("ring", "refresh_token", "rt-1".into()).await.unwrap();
    store.put("xiaomi", "1234567", "V1:abc".into()).await.unwrap();

    let oxrtc = Oxrtc::start(&path);
    let api = ports.api();
    wait_healthy(api).await;
    let log = Request::new("GET", "/api/log").auth(API_USER, API_PASS).send(api).await.text();
    assert!(!log.contains("unknown key"), "a vendor's section is not an unknown key: {log}");

    // The server writes the same file itself: the token must not be lost.
    let added = Request::new("PUT", "/api/streams?name=extra&src=rtsp://127.0.0.1:9/z")
        .auth(API_USER, API_PASS)
        .send(api)
        .await;
    assert_eq!(added.status, 200, "{}", added.text());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("refresh_token: \"rt-1\"") && text.contains("extra:"), "{text}");
    assert!(text.starts_with("# the operator's own comment\n"), "{text}");

    // A rotation while it runs, then a restart that reads the file again.
    store.put("ring", "refresh_token", "rt-2".into()).await.unwrap();
    let reply = Request::new("POST", "/api/restart").auth(API_USER, API_PASS).send(api).await;
    assert_eq!(reply.status, 200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    wait_healthy(api).await;
    let streams = Request::new("GET", "/api/streams").auth(API_USER, API_PASS).send(api).await.json();
    assert!(streams.get("first").is_some() && streams.get("extra").is_some(), "{streams}");

    // What a fresh process asks for next: the rotated value, from the file.
    let restarted = FileTokenStore::new(Some(path.clone()), true);
    assert_eq!(restarted.get("ring", "refresh_token").await.as_deref(), Some("rt-2"));
    assert_eq!(restarted.get("xiaomi", "1234567").await.as_deref(), Some("V1:abc"));
    drop(oxrtc);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_server_that_may_not_write_its_file_keeps_the_token_in_memory_only() {
    let dir = temp_dir("token-store-readonly");
    let ports = Ports::free();
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, config(&ports, false)).unwrap();
    let before = std::fs::read(&path).unwrap();
    let oxrtc = Oxrtc::start(&path);
    wait_healthy(ports.api()).await;

    let store = FileTokenStore::new(Some(path.clone()), false);
    assert_eq!(store.put("ring", "refresh_token", "rt-1".into()).await, Err(oxrtc_core::TokenStoreError::NotPersisted));
    assert_eq!(store.get("ring", "refresh_token").await.as_deref(), Some("rt-1"), "kept for the process");
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file is untouched");
    drop(oxrtc);
    let _ = std::fs::remove_dir_all(&dir);
}
