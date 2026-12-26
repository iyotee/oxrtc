//! `api.unix_listen` (D62): the API on a Unix socket, behind the same
//! credential and bounds.
#![cfg(unix)]
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use oxrtc_api::{Binding, Edge, ServeLimits, bind_unix, serve_on};
use oxrtc_core::{CancellationToken, Codec};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

fn state() -> oxrtc_api::ApiState {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam1", Script::video(Codec::H264, 0));
    let hub = hub(factory);
    hub.upsert("cam", &["fake:cam1"]).unwrap();
    oxrtc_api::ApiState::new(hub, "1.2.3-test", auth())
}

async fn ask(path: &std::path::Path, request: &str) -> String {
    let mut socket = UnixStream::connect(path).await.unwrap();
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut answer)).await;
    String::from_utf8_lossy(&answer).into_owned()
}

#[tokio::test]
async fn the_api_answers_on_a_unix_socket_behind_its_credential() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("oxrtc.sock");
    let (listener, guard) = bind_unix(&path).unwrap();
    let cancel = CancellationToken::new();
    let task = tokio::spawn(serve_on(
        Binding::Unix(listener),
        oxrtc_api::router(state()),
        cancel.clone(),
        ServeLimits::default(),
        Edge::default(),
    ));
    let bearer = format!("Bearer {TOKEN}");
    let ok = ask(
        &path,
        &format!("GET /api/streams HTTP/1.1\r\nHost: x\r\nAuthorization: {bearer}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(ok.starts_with("HTTP/1.1 200") && ok.contains("\"cam\""), "{ok}");
    // A socket is no reason to skip the credential (go2rtc does).
    let refused = ask(&path, "GET /api/streams HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").await;
    assert!(refused.starts_with("HTTP/1.1 401"), "{refused}");
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap().unwrap();
    drop(guard);
    assert!(!path.exists(), "the socket's file is removed when the server stops");
}

#[tokio::test]
async fn a_socket_left_behind_is_replaced_and_anything_else_is_never_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("oxrtc.sock");
    // A server that was killed leaves its socket file.
    let stale = std::os::unix::net::UnixListener::bind(&path).unwrap();
    drop(stale);
    assert!(path.exists());
    let (listener, guard) = bind_unix(&path).unwrap();
    drop((listener, guard));
    // A file that is not a socket is somebody's.
    let file = dir.path().join("precious");
    std::fs::write(&file, "data").unwrap();
    let error = bind_unix(&file).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "data");
    // Nor a directory.
    assert!(bind_unix(dir.path()).is_err());
}

#[tokio::test]
async fn connections_on_a_unix_socket_are_bounded_in_all() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("oxrtc.sock");
    let (listener, _guard) = bind_unix(&path).unwrap();
    let cancel = CancellationToken::new();
    let limits = ServeLimits { max_connections: 2, ..ServeLimits::default() };
    tokio::spawn(serve_on(
        Binding::Unix(listener),
        oxrtc_api::router(state()),
        cancel.clone(),
        limits,
        Edge::default(),
    ));
    let bearer = format!("Bearer {TOKEN}");
    // Two idle connections hold both slots; a third waits in the accept queue.
    let held: Vec<UnixStream> =
        futures_util::future::join_all((0..2).map(|_| async { UnixStream::connect(&path).await.unwrap() })).await;
    let mut third = UnixStream::connect(&path).await.unwrap();
    third
        .write_all(
            format!("GET /api HTTP/1.1\r\nHost: x\r\nAuthorization: {bearer}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await
        .unwrap();
    let mut buf = [0u8; 16];
    let waiting = tokio::time::timeout(Duration::from_millis(500), third.read(&mut buf)).await;
    assert!(waiting.is_err(), "the third was served while two held every slot");
    drop(held);
    let read = tokio::time::timeout(Duration::from_secs(5), third.read(&mut buf)).await.unwrap().unwrap();
    assert!(read > 0);
    cancel.cancel();
}
