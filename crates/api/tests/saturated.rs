//! An API at its total connection bound (M3). Its own test binary: the log
//! line under test is also written by `serve.rs`'s limit tests, and a log
//! capture shares tracing's per-callsite interest with every thread of its
//! process.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use oxrtc_api::{ApiState, ServeLimits};
use oxrtc_core::CancellationToken;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The total does not refuse: a connection over it waits in the accept
/// queue. It used to wait in silence, so a saturated API showed nothing in
/// the log; a client that has to wait for the bound is reported like the
/// per-address refusals, at most once per interval with a count.
#[tokio::test]
async fn reaching_the_total_is_reported_once_per_interval() {
    let (logs, _guard) = Logs::capture();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let router = oxrtc_api::router(ApiState::new(hub(Arc::new(FakeFactory::default())), "v", auth()));
    let limits = ServeLimits { max_connections: 1, ..ServeLimits::default() };
    tokio::spawn(oxrtc_api::serve_with_limits(listener, router, cancel.clone(), limits));
    let request =
        format!("GET /api HTTP/1.1\r\nHost: x\r\nAuthorization: {}\r\nConnection: close\r\n\r\n", basic(USER, PASS));
    let keep_alive = format!("GET /api HTTP/1.1\r\nHost: x\r\nAuthorization: {}\r\n\r\n", basic(USER, PASS));
    let lines = || -> Vec<String> {
        logs.text().lines().filter(|l| l.contains("api: connection limit reached")).map(str::to_owned).collect()
    };
    // The only place, taken by a connection that has spoken (a keep-alive
    // one, never let go): the client after it has to wait.
    let hold = async || {
        let mut holder = TcpStream::connect(addr).await.unwrap();
        holder.write_all(keep_alive.as_bytes()).await.unwrap();
        let mut first = [0u8; 12];
        tokio::time::timeout(Duration::from_secs(8), holder.read_exact(&mut first)).await.unwrap().unwrap();
        assert!(first.starts_with(b"HTTP/1.1 200"));
        holder
    };
    let wait = async || {
        let mut waiter = TcpStream::connect(addr).await.unwrap();
        waiter.write_all(request.as_bytes()).await.unwrap();
        // Long enough for the listener to have accepted it and found no place.
        tokio::time::sleep(Duration::from_millis(100)).await;
        waiter
    };
    let answered = async |mut waiter: TcpStream| {
        let mut answer = Vec::new();
        tokio::time::timeout(Duration::from_secs(8), waiter.read_to_end(&mut answer)).await.unwrap().unwrap();
        assert!(answer.starts_with(b"HTTP/1.1 200"), "{}", String::from_utf8_lossy(&answer));
    };
    // Five clients one after the other, each waiting for the only place.
    for _ in 0..5 {
        let holder = hold().await;
        let waiter = wait().await;
        assert!(eventually(Duration::from_secs(3), || !lines().is_empty()).await, "a client waits, no line");
        drop(holder);
        answered(waiter).await;
    }
    let reported = lines();
    assert!(reported.len() <= 2, "{} warnings within one interval: {reported:#?}", reported.len());
    assert!(reported[0].contains("limit=1") && reported[0].contains("reached=1"), "{}", reported[0]);
    // One interval later, the next client that has to wait reports the ones
    // held back.
    tokio::time::sleep(oxrtc_core::refusals::REPORT_EVERY + Duration::from_millis(100)).await;
    let holder = hold().await;
    let last = wait().await;
    assert!(eventually(Duration::from_secs(3), || lines().len() > reported.len()).await, "{:#?}", lines());
    drop(holder);
    answered(last).await;
    cancel.cancel();
}
