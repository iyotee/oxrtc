//! X01: connections that say nothing. They are let go after their own short time, and a server that is full lets the
//! oldest of them go for a client that speaks, where a flood of them used to lock every other client out.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Client, Clip, Factory, config, hub, start};
use oxrtc_core::Hub;
use oxrtc_rtsp_server::RtspServerConfig;

fn synthetic_hub() -> (Arc<Factory>, Arc<Hub>) {
    let factory = Arc::new(Factory::default());
    factory.clip("cam", Clip::synthetic());
    let hub = hub(factory.clone());
    hub.upsert("cam", &["clip:cam"]).unwrap();
    (factory, hub)
}

#[tokio::test]
async fn a_connection_that_sends_nothing_is_let_go_after_the_first_byte_time_not_the_session_time() {
    let (_f, hub) = synthetic_hub();
    let config = RtspServerConfig { first_byte_timeout: Duration::from_millis(300), ..config() };
    assert_eq!(config.session_timeout, Duration::from_secs(60), "the session time is the default 60 s");
    let server = start(hub, config).await;
    let mut silent = Client::connect(server.addr).await;
    let began = std::time::Instant::now();
    assert!(silent.closed_within(Duration::from_secs(3)).await, "a silent connection outlived its first byte time");
    assert!(began.elapsed() >= Duration::from_millis(250), "closed at once: {:?}", began.elapsed());
}

#[tokio::test]
async fn a_connection_that_spoke_keeps_the_session_time() {
    let (_f, hub) = synthetic_hub();
    let config = RtspServerConfig { first_byte_timeout: Duration::from_millis(300), ..config() };
    let server = start(hub, config).await;
    let mut c = Client::connect(server.addr).await;
    assert_eq!(c.request("OPTIONS", "*", &[], "").await.unwrap().status, 200);
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(
        c.request("OPTIONS", "*", &[], "").await.unwrap().status,
        200,
        "cut by the first byte time after it spoke"
    );
}

fn full_config(max: usize) -> RtspServerConfig {
    RtspServerConfig {
        max_connections: max,
        max_connections_per_ip: 100,
        silent_min_age: Duration::from_millis(150),
        ..config()
    }
}

/// The measured case: 256 silent connections from sixteen addresses held every slot and the next client, a reader
/// that speaks at once, was closed on accept.
#[tokio::test]
async fn a_full_server_lets_the_oldest_silent_connection_go_for_a_client_that_speaks() {
    let (_f, hub) = synthetic_hub();
    let server = start(hub, full_config(3)).await;
    let mut silent = vec![
        Client::connect(server.addr).await,
        Client::connect(server.addr).await,
        Client::connect(server.addr).await,
    ];
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut reader = Client::connect(server.addr).await;
    let answer = reader.request("OPTIONS", "*", &[], "").await;
    assert_eq!(answer.map(|a| a.status), Some(200), "the client that speaks was not served");
    // exactly one silent connection went, the oldest
    assert!(silent[0].closed_within(Duration::from_secs(2)).await, "the oldest silent connection stayed");
    assert!(!silent[1].closed_within(Duration::from_millis(300)).await, "the second went too");
    assert!(!silent[2].closed_within(Duration::from_millis(300)).await, "the third went too");
    silent.clear();
}

#[tokio::test]
async fn a_full_server_never_lets_a_connection_that_spoke_go() {
    let (_f, hub) = synthetic_hub();
    let server = start(hub, full_config(2)).await;
    let mut a = Client::connect(server.addr).await;
    let mut b = Client::connect(server.addr).await;
    assert_eq!(a.request("OPTIONS", "*", &[], "").await.unwrap().status, 200);
    assert_eq!(b.request("OPTIONS", "*", &[], "").await.unwrap().status, 200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut c = Client::connect(server.addr).await;
    assert!(c.closed_within(Duration::from_secs(2)).await, "a third connection was served: someone was let go");
    assert_eq!(a.request("OPTIONS", "*", &[], "").await.unwrap().status, 200);
    assert_eq!(b.request("OPTIONS", "*", &[], "").await.unwrap().status, 200);
}

#[tokio::test]
async fn a_silent_connection_younger_than_the_minimum_age_is_kept_and_the_newcomer_refused() {
    let (_f, hub) = synthetic_hub();
    let config = RtspServerConfig { silent_min_age: Duration::from_secs(30), ..full_config(2) };
    let server = start(hub, config).await;
    let mut a = Client::connect(server.addr).await;
    let mut b = Client::connect(server.addr).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut c = Client::connect(server.addr).await;
    assert!(
        c.closed_within(Duration::from_secs(2)).await,
        "the newcomer was let in over a connection that is too young to go"
    );
    assert!(!a.closed_within(Duration::from_millis(300)).await && !b.closed_within(Duration::from_millis(300)).await);
}

/// X01: sixty-four RTSP readers that never read, from one address, held every consumer place of the stream: the
/// viewer and the reader that came next were refused 503. Loopback has one address here (127.0.0.2 may not be
/// bindable), so the stream's cap is met by readers of 127.0.0.1 and the newcomer, from 127.0.0.2, takes a place.
#[tokio::test]
async fn a_stream_full_of_readers_of_one_address_gives_a_place_to_a_client_of_another() {
    let (_f, hub) = synthetic_hub();
    let config = RtspServerConfig { max_connections_per_ip: 100, ..config() };
    let server = start(hub.clone(), config).await;
    let limit = hub.limits().max_consumers_per_stream;
    let mut held = Vec::new();
    for _ in 0..limit {
        let mut c = Client::connect(server.addr).await;
        let d = c.request("DESCRIBE", &server.url("cam?video"), &["Accept: application/sdp"], "").await.unwrap();
        assert_eq!(d.status, 200);
        held.push(c);
    }
    // the same address is refused: a 503
    let mut again = Client::connect(server.addr).await;
    let refused = again.request("DESCRIBE", &server.url("cam?video"), &["Accept: application/sdp"], "").await;
    assert_eq!(refused.map(|a| a.status), Some(503));
    match Client::connect_from([127, 0, 0, 2].into(), server.addr).await {
        Some(mut other) => {
            let d =
                other.request("DESCRIBE", &server.url("cam?video"), &["Accept: application/sdp"], "").await.unwrap();
            assert_eq!(d.status, 200, "a client of another address was refused while one address held every place");
            assert!(held[0].closed_within(Duration::from_secs(3)).await, "the reader let go kept its connection");
        }
        None => eprintln!("127.0.0.2 cannot be bound here: one address only"),
    }
}

#[tokio::test]
async fn a_flood_of_silent_connections_cannot_lock_out_the_ones_that_speak() {
    let (_f, hub) = synthetic_hub();
    let server = start(hub, full_config(8)).await;
    let mut flood = Vec::new();
    for _ in 0..8 {
        flood.push(Client::connect(server.addr).await);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    // ten clients one after the other each find a place: each lets one silent connection go
    for round in 0..10 {
        let mut reader = Client::connect(server.addr).await;
        let answer = reader.request("OPTIONS", "*", &[], "").await;
        assert_eq!(answer.map(|a| a.status), Some(200), "client {round} was refused");
        drop(reader);
        tokio::time::sleep(Duration::from_millis(250)).await;
        flood.push(Client::connect(server.addr).await);
    }
}
