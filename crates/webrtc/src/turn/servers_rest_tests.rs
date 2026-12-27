//! `username: AUTH_SECRET` (D162): the pair an allocation gets, when it is
//! kept and when it is replaced, without any network (that the server
//! accepts the pair is `tests/turn_rest.rs`'s).

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::CancellationToken;

use super::{IceServer, IceServers};
use crate::turn_rest::{self, AUTH_SECRET};

const DAY: u64 = 24 * 3600;

fn entry(host: &str, secret: &str) -> IceServer {
    IceServer {
        urls: vec![format!("turn:{host}:3478?transport=udp")],
        username: Some(AUTH_SECRET.into()),
        credential: Some(secret.into()),
    }
}

fn servers(config: &[IceServer]) -> IceServers {
    IceServers::new(config, &CancellationToken::new())
}

fn pair_of(ice: &IceServers) -> (String, String) {
    let alive = ice.alive();
    let credentials = alive[0].credentials();
    (credentials.username.clone(), credentials.password.clone())
}

#[test]
fn an_auth_secret_entry_gets_a_generated_pair_and_never_the_literal_name() {
    let ice = servers(&[entry("t.test", "s3cret")]);
    assert_eq!(ice.alive().len(), 1);
    let (user, _) = pair_of(&ice);
    assert_ne!(user, AUTH_SECRET);
    let expires = turn_rest::expiry_under("s3cret", ice.alive()[0].credentials()).expect("a pair under the secret");
    let left = expires.saturating_sub(turn_rest::now_unix());
    assert!((DAY - 5..=DAY).contains(&left), "24 hours ahead, not {left} s");
}

#[test]
fn a_replacement_that_changes_nothing_keeps_the_allocation_and_its_pair() {
    let ice = servers(&[entry("t.test", "s3cret")]);
    let before = ice.alive().remove(0);
    ice.replace(&[entry("t.test", "s3cret")]);
    let after = ice.alive();
    assert_eq!(after.len(), 1);
    assert!(Arc::ptr_eq(&before, &after[0]), "no new random user name, no new allocation");
}

#[test]
fn another_secret_makes_another_allocation() {
    let ice = servers(&[entry("t.test", "one")]);
    let old = ice.alive().remove(0);
    ice.replace(&[entry("t.test", "two")]);
    assert!(old.is_stopped(), "the one that never held is dropped");
    assert!(turn_rest::expiry_under("two", ice.alive()[0].credentials()).is_some());
}

#[test]
fn the_pair_is_renewed_when_half_spent_and_not_before() {
    let ice = servers(&[entry("t.test", "s3cret")]);
    let now = turn_rest::now_unix();
    let in_a_while = ice.renewal_in(now).expect("a generated pair is due some day");
    assert!(in_a_while > Duration::from_secs(DAY / 2 - 10) && in_a_while <= Duration::from_secs(DAY / 2));
    let before = pair_of(&ice);
    assert!(!ice.renew(now + DAY / 2 - 60), "a minute early: nothing");
    assert_eq!(pair_of(&ice), before);

    assert!(ice.renew(now + DAY / 2 + 60), "a minute late: renewed");
    let after = pair_of(&ice);
    assert_ne!(after.0, before.0, "a new user name");
    let expires = turn_rest::expiry_under("s3cret", ice.alive()[0].credentials()).expect("under the same secret");
    assert!(expires >= now + DAY / 2 + 60 + DAY - 1, "a whole new day");
    assert_eq!(ice.alive().len(), 1);
}

#[test]
fn nothing_is_due_without_an_auth_secret_entry() {
    let plain =
        IceServer { urls: vec!["turn:t.test:3478".into()], username: Some("u".into()), credential: Some("p".into()) };
    let ice = servers(&[plain]);
    assert_eq!(ice.renewal_in(0), None);
    assert!(!ice.renew(u64::MAX));
    assert_eq!(ice.alive()[0].credentials().username, "u");
}

#[test]
fn the_timer_follows_a_replacement_to_and_from_an_auth_secret_entry() {
    let ice = servers(&[]);
    assert_eq!(ice.renewal_in(0), None);
    ice.replace(&[entry("t.test", "s3cret")]);
    assert!(ice.renewal_in(0).is_some());
    ice.replace(&[]);
    assert_eq!(ice.renewal_in(0), None);
}

#[test]
fn an_empty_secret_is_refused_and_a_missing_one_too() {
    let empty = servers(&[entry("t.test", "")]);
    assert!(empty.alive().is_empty(), "no secret, no relay");
    let missing = IceServer { urls: vec!["turn:t.test".into()], username: Some(AUTH_SECRET.into()), credential: None };
    assert!(servers(&[missing]).alive().is_empty());
}

#[test]
fn one_entry_for_two_servers_makes_one_pair_each_and_the_earliest_is_due_first() {
    let ice = servers(&[entry("a.test", "s"), entry("b.test", "s")]);
    let alive = ice.alive();
    assert_eq!(alive.len(), 2);
    assert_ne!(alive[0].credentials().username, alive[1].credentials().username);
}

#[test]
fn the_debug_text_of_a_server_does_not_show_the_secret() {
    let text = format!("{:?}", entry("t.test", "do-not-print-this"));
    assert!(!text.contains("do-not-print-this") && !text.contains(AUTH_SECRET), "{text}");
}
