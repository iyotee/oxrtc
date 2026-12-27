//! `username: AUTH_SECRET` (D162) against a TURN server that checks the
//! credentials the way coturn's `use-auth-secret` does (written from
//! draft-uberti-behave-turn-rest, apart from the crate): a pair is only
//! good when its expiry is ahead and its password is the base64 of the HMAC
//! of its user name under the secret.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use common::paths::connect_relay_only;
use common::turn_server::{TurnServer, rest_password};
use common::*;
use oxrtc_core::Codec;
use oxrtc_webrtc::IceServer;

const SECRET: &str = "a-shared-secret-for-turn";

fn entry(server: &TurnServer, username: &str, credential: &str) -> IceServer {
    IceServer {
        urls: vec![format!("turn:{}?transport=udp", server.addr)],
        username: Some(username.into()),
        credential: Some(credential.into()),
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_checks_what_coturn_checks() {
    // A static pair: the verifier takes it while its expiry is ahead...
    let live = format!("{}:site", now() + 3600);
    let turn_server = TurnServer::start_rest(SECRET).await;
    let (params, video) = synthetic_h264();
    let hub = hub(FakeFactory::default().with("cam", av_script(Codec::H264, params, video, false)));
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let server = server_with(vec![entry(&turn_server, &live, &rest_password(SECRET, &live))], false).await;
    let (mut client, _) = connect_relay_only(&server, stream.clone(), browser(false)).await.unwrap();
    assert_video(&mut client, 5).await;
    assert_eq!(turn_server.stats.allocations.load(Ordering::Relaxed), 1);
    drop(client);
    drop(server);

    // ...and refuses it once it is not, or when the password is another's.
    let expired = format!("{}:site", now() - 60);
    let turn_server = TurnServer::start_rest(SECRET).await;
    let server = server_with(
        vec![
            entry(&turn_server, &expired, &rest_password(SECRET, &expired)),
            entry(&turn_server, &live, &rest_password("another secret", &live)),
        ],
        false,
    )
    .await;
    let mut client = connect(&server, stream, browser(false)).await.unwrap();
    assert_video(&mut client, 5).await;
    assert_eq!(turn_server.stats.allocations.load(Ordering::Relaxed), 0, "neither pair is good");
    assert!(turn_server.stats.refused.load(Ordering::Relaxed) >= 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_auth_secret_entry_plays_through_a_relay_that_checks_the_secret() {
    let turn_server = TurnServer::start_rest(SECRET).await;
    let (params, video) = synthetic_h264();
    let hub = hub(FakeFactory::default().with("cam", av_script(Codec::H264, params, video, false)));
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let server = server_with(vec![entry(&turn_server, "AUTH_SECRET", SECRET)], false).await;

    let (mut client, relayed) = connect_relay_only(&server, stream, browser(false)).await.unwrap();
    assert_ne!(relayed.port(), server.local_addr().port(), "the relayed address is the TURN server's");
    assert_video(&mut client, 10).await;

    let stats = &turn_server.stats;
    assert_eq!(stats.allocations.load(Ordering::Relaxed), 1);
    assert_eq!(stats.refused.load(Ordering::Relaxed), 0);
    let made = stats.allocated_as.lock().unwrap().clone();
    let (expiry, random) = made[0].split_once(':').expect("expiry:random");
    let left = expiry.parse::<u64>().unwrap().saturating_sub(now());
    assert!((24 * 3600 - 10..=24 * 3600).contains(&left), "24 hours ahead: {left} s");
    assert_eq!(random.len(), 20);
    assert!(random.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()), "{random}");
    assert!(!made[0].contains("AUTH_SECRET"), "the literal name never goes on the wire");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_secret_gets_no_allocation_and_no_offer_waits_for_it() {
    let turn_server = TurnServer::start_rest(SECRET).await;
    let (params, video) = synthetic_h264();
    let hub = hub(FakeFactory::default().with("cam", av_script(Codec::H264, params, video, false)));
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let server = server_with(vec![entry(&turn_server, "AUTH_SECRET", "not the secret")], false).await;
    let started = std::time::Instant::now();
    let mut client = connect(&server, stream, browser(false)).await.unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(3), "the answer does not wait on a refused relay");
    assert_video(&mut client, 5).await;
    assert_eq!(turn_server.stats.allocations.load(Ordering::Relaxed), 0);
    assert!(turn_server.stats.refused.load(Ordering::Relaxed) >= 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_entry_again_keeps_the_allocation_and_its_user_name() {
    let turn_server = TurnServer::start_rest(SECRET).await;
    let server = server_with(vec![entry(&turn_server, "AUTH_SECRET", SECRET)], false).await;
    assert!(eventually(WAIT, || turn_server.stats.allocations.load(Ordering::Relaxed) == 1).await);
    for _ in 0..3 {
        server.set_ice_servers(&[entry(&turn_server, "AUTH_SECRET", SECRET)]);
    }
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(turn_server.stats.allocations.load(Ordering::Relaxed), 1, "no new random user, no new allocation");
}
