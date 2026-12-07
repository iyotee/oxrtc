//! X01: connections that say nothing. They are let go after their own short time, and a listener that is full lets the
//! oldest of them go for a client that speaks: 256 silent connections from sixteen addresses used to hold every slot
//! of the API for 75 s while the clients that followed waited in the accept queue.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use oxrtc_api::{ApiState, ServeLimits};
use oxrtc_core::CancellationToken;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct Server {
    addr: SocketAddr,
    cancel: CancellationToken,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn start(limits: ServeLimits) -> Server {
    let state = ApiState::new(hub(Arc::new(FakeFactory::default())), "v", auth());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    tokio::spawn(oxrtc_api::serve_with_limits(listener, oxrtc_api::router(state), cancel.clone(), limits));
    Server { addr, cancel }
}

async fn get(stream: &mut TcpStream) -> u16 {
    let request = format!("GET /api HTTP/1.1\r\nHost: x\r\nAuthorization: {}\r\n\r\n", basic(USER, PASS));
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buf = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await.unwrap().unwrap();
    String::from_utf8_lossy(&buf[..n])[9..12].parse().unwrap()
}

async fn closed_within(stream: &mut TcpStream, wait: Duration) -> bool {
    let mut buf = [0u8; 256];
    matches!(tokio::time::timeout(wait, stream.read(&mut buf)).await, Ok(Ok(0) | Err(_)))
}

#[tokio::test]
async fn a_connection_that_sends_nothing_is_closed_after_the_first_byte_time_not_the_idle_time() {
    let limits = ServeLimits { first_byte_timeout: Duration::from_millis(300), ..ServeLimits::default() };
    assert_eq!(limits.idle_timeout, Duration::from_secs(75));
    let server = start(limits).await;
    let mut silent = TcpStream::connect(server.addr).await.unwrap();
    let began = Instant::now();
    assert!(
        closed_within(&mut silent, Duration::from_secs(3)).await,
        "a silent connection outlived its first byte time"
    );
    assert!(began.elapsed() >= Duration::from_millis(250), "closed at once: {:?}", began.elapsed());
}

#[tokio::test]
async fn the_default_first_byte_time_is_five_seconds_and_the_idle_time_stays_75() {
    let limits = ServeLimits::default();
    assert_eq!(limits.first_byte_timeout, Duration::from_secs(5));
    assert_eq!(limits.idle_timeout, Duration::from_secs(75));
}

#[tokio::test]
async fn a_connection_that_spoke_keeps_the_idle_time() {
    let limits = ServeLimits { first_byte_timeout: Duration::from_millis(300), ..ServeLimits::default() };
    let server = start(limits).await;
    let mut c = TcpStream::connect(server.addr).await.unwrap();
    assert_eq!(get(&mut c).await, 200);
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(get(&mut c).await, 200, "a keep-alive connection was cut by the first byte time");
}

#[tokio::test]
async fn a_full_listener_lets_the_oldest_silent_connection_go_for_a_client_that_speaks() {
    let limits = ServeLimits {
        max_connections: 2,
        max_connections_per_ip: 8,
        silent_min_age: Duration::from_millis(100),
        ..ServeLimits::default()
    };
    let server = start(limits).await;
    let mut first = TcpStream::connect(server.addr).await.unwrap();
    let mut second = TcpStream::connect(server.addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut client = TcpStream::connect(server.addr).await.unwrap();
    let began = Instant::now();
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), get(&mut client)).await.expect("the client waited"), 200);
    assert!(began.elapsed() < Duration::from_secs(3), "{:?}", began.elapsed());
    assert!(closed_within(&mut first, Duration::from_secs(2)).await, "the oldest silent connection stayed");
    assert!(
        !closed_within(&mut second, Duration::from_millis(300)).await,
        "two silent connections went for one client"
    );
}

#[tokio::test]
async fn a_full_listener_never_lets_a_connection_that_spoke_go() {
    let limits = ServeLimits {
        max_connections: 2,
        max_connections_per_ip: 8,
        silent_min_age: Duration::from_millis(50),
        ..ServeLimits::default()
    };
    let server = start(limits).await;
    let mut a = TcpStream::connect(server.addr).await.unwrap();
    let mut b = TcpStream::connect(server.addr).await.unwrap();
    assert_eq!(get(&mut a).await, 200);
    assert_eq!(get(&mut b).await, 200);
    let mut third = TcpStream::connect(server.addr).await.unwrap();
    let waiting = tokio::time::timeout(Duration::from_millis(1200), get(&mut third));
    assert!(waiting.await.is_err(), "a third connection was served while two that spoke are open");
    assert_eq!(get(&mut a).await, 200);
    assert_eq!(get(&mut b).await, 200);
}

#[tokio::test]
async fn a_silent_connection_younger_than_the_minimum_age_is_kept() {
    let limits = ServeLimits { max_connections: 1, silent_min_age: Duration::from_secs(60), ..ServeLimits::default() };
    let server = start(limits).await;
    let mut silent = TcpStream::connect(server.addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut client = TcpStream::connect(server.addr).await.unwrap();
    let waiting = tokio::time::timeout(Duration::from_millis(1200), get(&mut client));
    assert!(waiting.await.is_err(), "a connection too young to go was let go");
    assert!(!closed_within(&mut silent, Duration::from_millis(200)).await);
}
