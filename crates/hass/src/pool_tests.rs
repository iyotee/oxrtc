use std::time::Duration;

use oxrtc_core::Secret;

use super::*;
use crate::fake::{FakeConfig, FakeHa};

fn settings() -> Settings {
    Settings {
        connect_timeout: Duration::from_secs(3),
        command_timeout: Duration::from_secs(2),
        idle_close: Duration::from_millis(300),
        ..Settings::default()
    }
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..100 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{what}");
}

#[tokio::test]
async fn sources_of_one_instance_share_one_connection() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let pool = Pool::new(settings());
    let token = TokenSource::from(Secret::new(ha.token()));
    let a = pool.lease(&ha.ws_url(), &token, true).await.unwrap();
    let b = pool.lease(&ha.ws_url(), &token, true).await.unwrap();
    assert_eq!(ha.connections(), 1);
    assert_eq!(pool.held(), 1);
    assert!(a.api().capabilities("camera.garage").await.is_ok());
    assert!(b.api().capabilities("camera.garage").await.is_ok());
}

#[tokio::test]
async fn the_connection_closes_after_its_last_user_and_opens_again_for_the_next() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let pool = Pool::new(settings());
    let token = TokenSource::from(Secret::new(ha.token()));
    let a = pool.lease(&ha.ws_url(), &token, true).await.unwrap();
    let b = pool.lease(&ha.ws_url(), &token, true).await.unwrap();
    drop(a);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(ha.open(), 1, "one user is left: it stays open");
    drop(b);
    until("closed after the last user", || ha.open() == 0).await;
    assert_eq!(pool.held(), 0);
    let _c = pool.lease(&ha.ws_url(), &token, true).await.unwrap();
    assert_eq!(ha.connections(), 2);
}

#[tokio::test]
async fn a_lease_during_the_grace_keeps_the_connection() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let pool = Pool::new(settings());
    let token = TokenSource::from(Secret::new(ha.token()));
    drop(pool.lease(&ha.ws_url(), &token, true).await.unwrap());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let again = pool.lease(&ha.ws_url(), &token, true).await.unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!((ha.connections(), ha.open()), (1, 1));
    assert!(again.client().is_alive());
}

#[tokio::test]
async fn a_dead_connection_is_replaced_by_the_next_lease() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let pool = Pool::new(settings());
    let token = TokenSource::from(Secret::new(ha.token()));
    let first = pool.lease(&ha.ws_url(), &token, true).await.unwrap();
    ha.cut_connections();
    until("the cut is seen", || !first.client().is_alive()).await;
    let second = pool.lease(&ha.ws_url(), &token, true).await.unwrap();
    assert!(second.api().capabilities("camera.garage").await.is_ok());
    assert_eq!(ha.connections(), 2);
}

#[tokio::test]
async fn a_wrong_token_is_one_attempt_and_leaves_nothing_held() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let pool = Pool::new(settings());
    let e = pool.lease(&ha.ws_url(), &TokenSource::from(Secret::new("wrong")), true).await.unwrap_err();
    assert_eq!(e, HassError::AuthInvalid);
    assert_eq!((ha.connections(), ha.logins()), (1, (0, 1)));
    assert_eq!(pool.held(), 0);
}

#[tokio::test]
async fn instances_are_bounded_by_max_connections() {
    let (one, two) =
        (FakeHa::start(FakeConfig::default()).await.unwrap(), FakeHa::start(FakeConfig::default()).await.unwrap());
    let pool = Pool::new(Settings { max_connections: 1, ..settings() });
    let held = pool.lease(&one.ws_url(), &TokenSource::from(Secret::new(one.token())), true).await.unwrap();
    let e = pool.lease(&two.ws_url(), &TokenSource::from(Secret::new(two.token())), true).await.unwrap_err();
    assert!(matches!(e, HassError::Limit(_)), "{e:?}");
    assert_eq!(two.connections(), 0, "refused before any connection");
    drop(held);
    until("the first instance is released", || one.open() == 0).await;
    assert!(pool.lease(&two.ws_url(), &TokenSource::from(Secret::new(two.token())), true).await.is_ok());
}

#[tokio::test]
async fn a_second_token_for_the_same_address_is_its_own_connection() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let pool = Pool::new(settings());
    let _good = pool.lease(&ha.ws_url(), &TokenSource::from(Secret::new(ha.token())), true).await.unwrap();
    let e = pool.lease(&ha.ws_url(), &TokenSource::from(Secret::new("other")), true).await.unwrap_err();
    assert_eq!(e, HassError::AuthInvalid, "a wrong token is not served by the good one's connection");
}
