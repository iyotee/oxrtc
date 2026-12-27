//! How the client reaches a Home Assistant: TLS (verified by default, a private
//! authority, no check), the Supervisor's proxy path, a token read from its
//! file at each connection, the ban-safe policy for a refused token, and a Home
//! Assistant that is stopping. Against the stand-in, over real sockets.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::time::Duration;

use oxrtc_core::Secret;
use oxrtc_hass::HassError;
use oxrtc_hass::fake::{FakeConfig, FakeHa, self_signed};
use oxrtc_hass::pool::Pool;
use oxrtc_hass::settings::{DEFAULT_AUTH_ATTEMPTS, Settings};
use oxrtc_hass::token::TokenSource;

fn settings() -> Settings {
    Settings {
        connect_timeout: Duration::from_secs(5),
        command_timeout: Duration::from_secs(3),
        idle_close: Duration::from_millis(200),
        ..Settings::default()
    }
}

fn fixed(token: &str) -> TokenSource {
    TokenSource::from(Secret::new(token))
}

async fn tls_ha(names: &[&str]) -> (FakeHa, String) {
    let (tls, pem) = self_signed(names);
    (FakeHa::start(FakeConfig { tls: Some(tls), ..FakeConfig::default() }).await.unwrap(), pem)
}

fn roots(pem: &str) -> Vec<Vec<u8>> {
    oxrtc_net::pem_roots(pem.as_bytes()).unwrap()
}

#[tokio::test]
async fn a_certificate_nobody_vouches_for_is_refused_by_default_and_the_error_says_why() {
    let (ha, _pem) = tls_ha(&["127.0.0.1"]).await;
    let pool = Pool::new(settings());
    let e = pool.lease(&ha.ws_url(), &fixed(ha.token()), true).await.unwrap_err();
    let HassError::Certificate(text) = &e else { panic!("{e:?}") };
    assert!(text.contains("issuer is not trusted") && text.contains("hass.ca_file"), "{text}");
    assert!(!text.contains(ha.token()) && !e.to_string().contains("127.0.0.1"), "{e}");
    assert_eq!(ha.logins(), (0, 0), "no login was sent over a connection that was not trusted");
}

#[tokio::test]
async fn a_private_authority_is_trusted_through_its_file_and_the_login_works() {
    let (ha, pem) = tls_ha(&["127.0.0.1"]).await;
    let pool = Pool::new(Settings { extra_roots: roots(&pem), ..settings() });
    let lease = pool.lease(&ha.ws_url(), &fixed(ha.token()), true).await.unwrap();
    assert!(lease.api().capabilities("camera.front_door").await.unwrap().webrtc());
    assert_eq!(ha.logins(), (1, 0));
}

#[tokio::test]
async fn a_certificate_for_another_name_is_refused_even_with_the_right_authority() {
    let (ha, pem) = tls_ha(&["not-this-host.example"]).await;
    let pool = Pool::new(Settings { extra_roots: roots(&pem), ..settings() });
    let e = pool.lease(&ha.ws_url(), &fixed(ha.token()), true).await.unwrap_err();
    let HassError::Certificate(text) = &e else { panic!("{e:?}") };
    assert!(text.contains("not valid for the host name"), "{text}");
}

#[tokio::test]
async fn insecure_and_verify_false_accept_any_certificate() {
    let (ha, _pem) = tls_ha(&["somewhere-else.example"]).await;
    let pool = Pool::new(settings());
    // #insecure on a spec: the caller passes verify = false.
    assert!(pool.lease(&ha.ws_url(), &fixed(ha.token()), false).await.is_ok());
    // hass.verify: false in the file wins over a spec that asks for the check.
    let lax = Pool::new(Settings { verify: false, ..settings() });
    assert!(lax.lease(&ha.ws_url(), &fixed(ha.token()), true).await.is_ok());
}

#[tokio::test]
async fn a_plain_server_on_a_wss_address_is_unreachable_not_a_certificate_error() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let pool = Pool::new(settings());
    let url = ha.ws_url().replacen("ws://", "wss://", 1);
    let e = pool.lease(&url, &fixed(ha.token()), true).await.unwrap_err();
    assert!(matches!(e, HassError::Unreachable(_)), "{e:?}");
}

#[tokio::test]
async fn the_supervisors_proxy_path_and_token_are_used_as_given() {
    let ha = FakeHa::start(FakeConfig {
        token: "supervisor-token".to_owned(),
        ws_path: "/core/websocket".to_owned(),
        ..FakeConfig::default()
    })
    .await
    .unwrap();
    let pool = Pool::new(settings());
    assert_eq!(ha.ws_url(), format!("ws://{}/core/websocket", ha.addr()));
    let lease = pool.lease(&ha.ws_url(), &fixed("supervisor-token"), true).await.unwrap();
    assert!(lease.api().capabilities("camera.garage").await.is_ok());
    // The ordinary path is not the proxy's.
    let plain = format!("ws://{}/api/websocket", ha.addr());
    let e = pool.lease(&plain, &fixed("supervisor-token"), true).await.unwrap_err();
    assert!(matches!(e, HassError::NotFound(_)), "{e:?}");
}

#[tokio::test]
async fn a_token_file_is_read_at_each_connection_and_a_rotation_is_followed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("token");
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    std::fs::write(&path, "stale-token\n").unwrap();
    let pool = Pool::new(settings());
    let source = TokenSource::file(&path);
    let e = pool.lease(&ha.ws_url(), &source, true).await.unwrap_err();
    assert_eq!(e, HassError::AuthInvalid);
    // The secret is replaced; the same source, the same pool, the next connection reads it.
    std::fs::write(&path, format!("{}\n", ha.token())).unwrap();
    assert!(pool.lease(&ha.ws_url(), &source, true).await.is_ok());
    assert_eq!(ha.logins(), (1, 1));
    // A file that disappears is a token error naming the key, not a login.
    std::fs::remove_file(&path).unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let e = pool.lease(&ha.ws_url(), &source, true).await.unwrap_err();
    assert!(matches!(&e, HassError::Token(t) if t.contains("hass.token_file")), "{e:?}");
    assert_eq!(ha.logins(), (1, 1), "nothing was sent without a token");
}

#[tokio::test]
async fn a_refused_token_is_sent_three_times_and_never_again_so_the_address_is_not_banned() {
    // Home Assistant's own default: five wrong logins and the address is banned.
    let ha = FakeHa::start(FakeConfig { ban_after: Some(5), ..FakeConfig::default() }).await.unwrap();
    let pool = Pool::new(settings());
    let wrong = fixed("a-wrong-token");
    for _ in 0..20 {
        assert_eq!(pool.lease(&ha.ws_url(), &wrong, true).await.unwrap_err(), HassError::AuthInvalid);
    }
    assert_eq!(ha.logins(), (0, DEFAULT_AUTH_ATTEMPTS as usize), "three wrong logins, then none");
    assert_eq!(ha.connections(), DEFAULT_AUTH_ATTEMPTS as usize, "and no connection at all");
    assert_eq!(ha.refused_banned(), 0);
    // The address is not banned: the right token still gets in (a browser on this address would too).
    assert!(pool.lease(&ha.ws_url(), &fixed(ha.token()), true).await.is_ok());
}

#[tokio::test]
async fn a_changed_token_is_tried_again_and_the_refused_one_stays_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("token");
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let pool = Pool::new(settings());
    std::fs::write(&path, "wrong-1").unwrap();
    let source = TokenSource::file(&path);
    for _ in 0..5 {
        let _ = pool.lease(&ha.ws_url(), &source, true).await;
    }
    assert_eq!(ha.logins().1, DEFAULT_AUTH_ATTEMPTS as usize);
    // The operator fixes the file: the very next attempt goes out and works.
    std::fs::write(&path, ha.token()).unwrap();
    assert!(pool.lease(&ha.ws_url(), &source, true).await.is_ok());
    // The old wrong value, put back through another file, is still the one that was refused three times.
    let other = TokenSource::file(dir.path().join("second"));
    std::fs::write(dir.path().join("second"), "wrong-1").unwrap();
    for _ in 0..5 {
        assert_eq!(pool.lease(&ha.ws_url(), &other, true).await.unwrap_err(), HassError::AuthInvalid);
    }
    assert_eq!(ha.logins().1, DEFAULT_AUTH_ATTEMPTS as usize, "not sent again");
    // A different wrong value is a new token, and has its own three attempts.
    std::fs::write(dir.path().join("second"), "wrong-2").unwrap();
    for _ in 0..5 {
        let _ = pool.lease(&ha.ws_url(), &other, true).await;
    }
    assert_eq!(ha.logins().1, 2 * DEFAULT_AUTH_ATTEMPTS as usize);
}

#[tokio::test]
async fn a_banned_address_is_an_auth_refusal_and_counts_as_one() {
    let ha = FakeHa::start(FakeConfig { ban_after: Some(1), ..FakeConfig::default() }).await.unwrap();
    let pool = Pool::new(settings());
    assert_eq!(pool.lease(&ha.ws_url(), &fixed("wrong"), true).await.unwrap_err(), HassError::AuthInvalid);
    assert_eq!(pool.lease(&ha.ws_url(), &fixed(ha.token()), true).await.unwrap_err(), HassError::AuthInvalid);
    assert_eq!(ha.refused_banned(), 1, "the 403 of the ban middleware");
}

#[tokio::test]
async fn a_home_assistant_that_is_stopping_is_busy_not_down() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    ha.set_going_away(true);
    let pool = Pool::new(settings());
    // The login works, then the close frame (1001) ends the connection: what the next command meets.
    let lease = pool.lease(&ha.ws_url(), &fixed(ha.token()), true).await.unwrap();
    let e = lease.api().capabilities("camera.front_door").await.unwrap_err();
    assert!(matches!(e, HassError::Busy(_)), "{e:?}");
    // A server that is starting answers 503 to the upgrade: busy as well.
    ha.set_going_away(false);
    ha.set_starting(true);
    drop(lease);
    let e = pool.lease(&ha.ws_url(), &fixed(ha.token()), true).await.unwrap_err();
    assert!(matches!(e, HassError::Busy(_)), "{e:?}");
}

#[tokio::test]
async fn one_attempt_is_enough_for_an_installation_that_bans_at_the_first_wrong_login() {
    let ha = FakeHa::start(FakeConfig { ban_after: Some(1), ..FakeConfig::default() }).await.unwrap();
    let pool = Pool::new(Settings { auth_attempts: 1, ..settings() });
    for _ in 0..4 {
        assert_eq!(pool.lease(&ha.ws_url(), &fixed("wrong"), true).await.unwrap_err(), HassError::AuthInvalid);
    }
    assert_eq!(ha.logins(), (0, 1));
    assert_eq!(ha.refused_banned(), 0, "the one wrong login banned nothing yet: the address has not been refused");
}
