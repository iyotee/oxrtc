//! The metrics page's listener of its own over real TCP (F21O3, D166): it is
//! served by the same loop as the API's, so one address cannot hold every
//! connection of it, and a connection that sends nothing is let go.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use oxrtc_api::config::MetricsSection;
use oxrtc_api::{ApiState, Auth, ServeLimits};
use oxrtc_core::CancellationToken;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// One request on `stream`, the status line's code.
async fn scrape(stream: &mut TcpStream, token: &str) -> u16 {
    let request = format!("GET /metrics HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buf = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await.unwrap().unwrap();
    let head = String::from_utf8_lossy(&buf[..n]).into_owned();
    head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

/// Whether the peer closes `stream` within `within`.
async fn closed_within(stream: &mut TcpStream, within: Duration) -> bool {
    let mut byte = [0u8; 1];
    matches!(tokio::time::timeout(within, stream.read(&mut byte)).await, Ok(Ok(0) | Err(_)))
}

#[tokio::test]
async fn one_address_cannot_hold_every_connection_of_the_metrics_listener() {
    let hub = common::hub(Arc::new(FakeFactory::default()));
    let section = MetricsSection { enabled: true, listen: "127.0.0.1:0".into(), cache_ms: 0, ..Default::default() };
    let state = ApiState::new(hub, "t", auth()).with_metrics(
        &section,
        Auth::Credentials { basic: None, bearer: Some(METRICS_TOKEN.into()) },
        true,
        Arc::new(NoSource),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let limits = ServeLimits { max_connections: 8, max_connections_per_ip: 2, ..ServeLimits::default() };
    let task =
        tokio::spawn(oxrtc_api::serve_with_limits(listener, oxrtc_api::metrics_router(state), cancel.clone(), limits));

    let mut first = TcpStream::connect(addr).await.unwrap();
    let mut second = TcpStream::connect(addr).await.unwrap();
    assert_eq!(scrape(&mut first, METRICS_TOKEN).await, 200);
    assert_eq!(scrape(&mut second, METRICS_TOKEN).await, 200);

    let mut third = TcpStream::connect(addr).await.unwrap();
    assert!(closed_within(&mut third, Duration::from_secs(3)).await, "a third connection from one address stayed open");

    // A released slot is reusable, and the page still answers the others.
    drop(first);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut again = TcpStream::connect(addr).await.unwrap();
    assert_eq!(scrape(&mut again, METRICS_TOKEN).await, 200);
    assert_eq!(scrape(&mut second, METRICS_TOKEN).await, 200);
    // A request for the API's route on this listener is not the API's.
    let mut other = second;
    other.write_all(b"GET /api HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
    let mut buf = vec![0u8; 512];
    let n = tokio::time::timeout(Duration::from_secs(5), other.read(&mut buf)).await.unwrap().unwrap();
    assert!(!String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"), "the API is not on the metrics listener");
    cancel.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
}
