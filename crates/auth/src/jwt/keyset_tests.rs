use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use serde_json::json;

use super::super::mint::{self, Ed25519};
use super::super::{Algorithm, Config};
use super::*;
use crate::jwt::discovery::MAX_CONFIGURATION_BYTES;
use crate::jwt::jwks::MAX_DOCUMENT_BYTES;
use crate::jwt::{JwtError, Verifier};
use crate::transport::{HttpGet, HttpPost, HttpReply, HttpTransport, Pin, TransportError};

const URL: &str = "https://idp.example/jwks";
const PAYLOAD: &str = r#"{"sub":"alice","exp":4102444800,"oxrtc_permissions":[{"action":"read","path":""}]}"#;

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_797_292_800 + seconds)
}

/// A server that answers from a table and remembers what it was asked.
#[derive(Default)]
struct Fake {
    routes: Mutex<HashMap<String, Result<HttpReply, TransportError>>>,
    calls: Mutex<Vec<HttpGet>>,
    delay: Mutex<Duration>,
}

impl Fake {
    fn set(&self, url: &str, reply: Result<HttpReply, TransportError>) {
        self.routes.lock().expect("lock").insert(url.to_owned(), reply);
    }

    fn serve(&self, url: &str, body: &[u8]) {
        self.set(url, Ok(HttpReply { status: 200, etag: None, body: body.to_vec() }));
    }

    fn count(&self) -> usize {
        self.calls.lock().expect("lock").len()
    }
}

impl HttpTransport for Fake {
    fn post_json<'a>(&'a self, _: &'a HttpPost) -> BoxFuture<'a, Result<HttpReply, TransportError>> {
        Box::pin(async { Err(TransportError::Protocol) })
    }

    fn get<'a>(&'a self, request: &'a HttpGet) -> BoxFuture<'a, Result<HttpReply, TransportError>> {
        Box::pin(async move {
            self.calls.lock().expect("lock").push(request.clone());
            let delay = *self.delay.lock().expect("lock");
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let reply = self.routes.lock().expect("lock").get(&request.url).cloned();
            match reply {
                Some(Ok(reply)) if request.if_none_match.is_some() && request.if_none_match == reply.etag => {
                    Ok(HttpReply { status: 304, etag: reply.etag, body: Vec::new() })
                }
                Some(other) => other,
                None => Ok(HttpReply { status: 404, etag: None, body: Vec::new() }),
            }
        })
    }
}

fn jwks(keys: &[(&str, &Ed25519)]) -> Vec<u8> {
    let entries: Vec<_> = keys
        .iter()
        .map(|(kid, pair)| json!({"kty": "OKP", "crv": "Ed25519", "x": mint::b64(&pair.public()), "kid": kid, "use": "sig"}))
        .collect();
    json!({ "keys": entries }).to_string().into_bytes()
}

fn token(pair: &Ed25519, kid: &str) -> String {
    pair.token(&format!(r#"{{"alg":"EdDSA","kid":"{kid}"}}"#), PAYLOAD)
}

fn config(source: Source) -> KeySetConfig {
    KeySetConfig::new(source)
}

fn set_with(fake: &Arc<Fake>, config: KeySetConfig) -> KeySet {
    let mut algorithms = Config::default();
    algorithms.algorithms.extend([Algorithm::Hs256]);
    let verifier = Verifier::new(algorithms, Vec::new()).expect("a verifier");
    KeySet::new(config, Arc::clone(fake) as Arc<dyn HttpTransport>, verifier).expect("a key set")
}

fn url_set(fake: &Arc<Fake>) -> KeySet {
    set_with(fake, config(Source::Url(URL.to_owned())))
}

fn refused(error: KeySetError) -> JwtError {
    match error {
        KeySetError::Token(error) => error,
        KeySetError::Unavailable { detail, .. } => panic!("unavailable: {detail}"),
    }
}

#[tokio::test]
async fn the_first_token_fetches_once_and_the_next_ones_do_not() {
    let fake = Arc::new(Fake::default());
    let pair = Ed25519::generate();
    fake.serve(URL, &jwks(&[("k1", &pair)]));
    let set = url_set(&fake);
    assert_eq!(fake.count(), 0, "nothing is fetched at start");
    let identity = set.verify(&token(&pair, "k1"), at(0)).await.expect("verified");
    assert_eq!(identity.user, "alice");
    set.verify(&token(&pair, "k1"), at(30)).await.expect("verified again");
    assert_eq!(fake.count(), 1);
    let state = set.state(at(30));
    assert_eq!((state.keys, state.kids.clone(), state.attempts), (1, vec!["k1".to_owned()], 1));
    assert_eq!(state.fetched_at, Some(at(0)));
    assert_eq!(state.next_refresh, Some(at(3600)));
    assert_eq!(state.source, URL);
}

#[tokio::test]
async fn a_first_fetch_that_fails_is_unavailable_and_is_retried_with_a_growing_wait() {
    let fake = Arc::new(Fake::default());
    let pair = Ed25519::generate();
    fake.set(URL, Ok(HttpReply { status: 500, etag: None, body: b"internal secret detail".to_vec() }));
    let set = url_set(&fake);
    let wait = |error: KeySetError| match error {
        KeySetError::Unavailable { retry_after, detail } => {
            assert!(!detail.contains("internal secret detail"), "the peer's text is not quoted");
            retry_after
        }
        other => panic!("{other:?}"),
    };
    let tok = token(&pair, "k1");
    // failure 1 at t=0: wait 1 s; a request half a second later does not ask again
    assert_eq!(wait(set.verify(&tok, at(0)).await.unwrap_err()), Duration::from_secs(1));
    assert_eq!(fake.count(), 1);
    let again = wait(set.verify(&tok, at(0) + Duration::from_millis(500)).await.unwrap_err());
    assert_eq!(again, Duration::from_millis(500));
    assert_eq!(fake.count(), 1);
    // failures 2, 3, 4...: 2 s, 4 s, 8 s ... capped at 60 s
    let mut now = 1;
    let mut waits = Vec::new();
    for _ in 0..8 {
        waits.push(wait(set.verify(&tok, at(now)).await.unwrap_err()).as_secs());
        now += waits.last().copied().unwrap_or(1);
    }
    assert_eq!(waits, [2, 4, 8, 16, 32, 60, 60, 60]);
    assert_eq!(fake.count(), 9);
    // the server comes back: the next attempt after the wait succeeds
    fake.serve(URL, &jwks(&[("k1", &pair)]));
    set.verify(&tok, at(now)).await.expect("verified");
    assert_eq!(set.state(at(now)).failures, 0);
}

#[tokio::test]
async fn an_unknown_kid_fetches_at_once_but_at_most_every_refresh_min() {
    let fake = Arc::new(Fake::default());
    let (old, new) = (Ed25519::generate(), Ed25519::generate());
    fake.serve(URL, &jwks(&[("old", &old)]));
    let set = url_set(&fake);
    set.verify(&token(&old, "old"), at(0)).await.expect("old key");
    // the identity server rotates: both keys are published
    fake.serve(URL, &jwks(&[("old", &old), ("new", &new)]));
    // ten seconds after the last fetch: too soon to ask again
    assert_eq!(refused(set.verify(&token(&new, "new"), at(10)).await.unwrap_err()), JwtError::UnknownKey);
    assert_eq!(fake.count(), 1);
    // a minute after it: fetched at once, and the token is accepted on that very request
    set.verify(&token(&new, "new"), at(60)).await.expect("the rotated key");
    assert_eq!(fake.count(), 2);
    assert_eq!(set.state(at(60)).kids, ["old", "new"]);
}

#[tokio::test]
async fn a_flood_of_invented_kids_costs_one_fetch_a_minute() {
    let fake = Arc::new(Fake::default());
    let (real, other) = (Ed25519::generate(), Ed25519::generate());
    fake.serve(URL, &jwks(&[("real", &real)]));
    let set = url_set(&fake);
    set.verify(&token(&real, "real"), at(0)).await.expect("real key");
    for second in 1..60 {
        for n in 0..20 {
            let tok = token(&other, &format!("invented-{second}-{n}"));
            assert_eq!(refused(set.verify(&tok, at(second)).await.unwrap_err()), JwtError::UnknownKey);
        }
    }
    assert_eq!(fake.count(), 1, "59 s and 1180 tokens: not one more fetch");
    for n in 0..20 {
        let tok = token(&other, &format!("late-{n}"));
        let _ = set.verify(&tok, at(60)).await;
    }
    assert_eq!(fake.count(), 2, "the first of the next minute fetches, the other 19 do not");
    // a forged signature under a real kid is the same cost
    for n in 0..20 {
        let tok = token(&other, "real");
        let _ = set.verify(&tok, at(61 + n)).await;
    }
    assert_eq!(fake.count(), 2);
    let _ = set.verify(&token(&other, "real"), at(121)).await;
    assert_eq!(fake.count(), 3);
}

#[tokio::test]
async fn the_set_is_renewed_when_due_by_one_request_and_the_others_do_not_wait() {
    let fake = Arc::new(Fake::default());
    let pair = Ed25519::generate();
    fake.serve(URL, &jwks(&[("k1", &pair)]));
    let set = url_set(&fake);
    set.verify(&token(&pair, "k1"), at(0)).await.expect("first");
    *fake.delay.lock().expect("lock") = Duration::from_millis(150);
    let tok = token(&pair, "k1");
    let started = std::time::Instant::now();
    let (a, b, c) = tokio::join!(set.verify(&tok, at(3601)), set.verify(&tok, at(3601)), set.verify(&tok, at(3601)),);
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    assert_eq!(fake.count(), 2, "one renewal for three requests");
    assert!(started.elapsed() < Duration::from_millis(400));
    assert_eq!(set.state(at(3601)).next_refresh, Some(at(3601 + 3600)));
}

#[tokio::test]
async fn keys_that_cannot_be_renewed_are_kept_until_max_stale_then_dropped() {
    let fake = Arc::new(Fake::default());
    let pair = Ed25519::generate();
    fake.serve(URL, &jwks(&[("k1", &pair)]));
    let set = url_set(&fake);
    let tok = token(&pair, "k1");
    set.verify(&tok, at(0)).await.expect("first");
    fake.set(URL, Err(TransportError::Timeout));
    // the hour is up and the server is down: the keys still work
    set.verify(&tok, at(3601)).await.expect("stale keys serve");
    let state = set.state(at(3602));
    assert!(state.stale);
    assert!(state.last_error.as_deref().is_some_and(|text| text.contains("in time")), "{state:?}");
    assert_eq!(state.keys, 1);
    // still down a day after the last good fetch: the set is dropped, and the answer is 503, not 401
    let mut now = 3601;
    while now + 60 <= 86_400 {
        now += 60;
        set.verify(&tok, at(now)).await.expect("stale keys serve for a day");
    }
    let error = set.verify(&tok, at(86_461)).await.unwrap_err();
    assert!(matches!(error, KeySetError::Unavailable { .. }), "{error:?}");
    assert_eq!(set.state(at(86_461)).keys, 0);
    // the server is back
    fake.serve(URL, &jwks(&[("k1", &pair)]));
    set.verify(&tok, at(86_461 + 60)).await.expect("recovered");
}

#[tokio::test]
async fn a_refresh_that_returns_no_usable_key_keeps_the_keys_that_work() {
    let fake = Arc::new(Fake::default());
    let pair = Ed25519::generate();
    fake.serve(URL, &jwks(&[("k1", &pair)]));
    let set = url_set(&fake);
    let tok = token(&pair, "k1");
    set.verify(&tok, at(0)).await.expect("first");
    fake.serve(URL, br#"{"keys": []}"#);
    set.verify(&tok, at(3601)).await.expect("kept");
    assert!(set.state(at(3602)).last_error.is_some_and(|text| text.contains("no key")));
    fake.serve(URL, b"<html>maintenance</html>");
    set.verify(&tok, at(3700)).await.expect("kept");
    assert_eq!(set.state(at(3700)).keys, 1);
}

#[tokio::test]
async fn an_unchanged_document_keeps_the_memory_of_verified_tokens_and_a_changed_one_forgets_it() {
    let fake = Arc::new(Fake::default());
    let (a, b) = (Ed25519::generate(), Ed25519::generate());
    fake.serve(URL, &jwks(&[("a", &a)]));
    let set = url_set(&fake);
    let tok = token(&a, "a");
    set.verify(&tok, at(0)).await.expect("first");
    set.verify(&tok, at(1)).await.expect("cached");
    assert_eq!(set.verifier().stats().signatures_checked, 1);
    set.refresh_now(at(10)).await.expect("same document");
    set.verify(&tok, at(11)).await.expect("still cached");
    assert_eq!(set.verifier().stats().signatures_checked, 1);
    // `a` is revoked at the identity server
    fake.serve(URL, &jwks(&[("b", &b)]));
    set.refresh_now(at(20)).await.expect("changed document");
    assert_eq!(refused(set.verify(&tok, at(21)).await.unwrap_err()), JwtError::UnknownKey);
}

#[tokio::test]
async fn the_etag_is_sent_back_and_a_304_changes_nothing() {
    let fake = Arc::new(Fake::default());
    let pair = Ed25519::generate();
    fake.set(URL, Ok(HttpReply { status: 200, etag: Some("\"v1\"".into()), body: jwks(&[("k1", &pair)]) }));
    let set = url_set(&fake);
    let tok = token(&pair, "k1");
    set.verify(&tok, at(0)).await.expect("first");
    set.verify(&tok, at(3601)).await.expect("renewed");
    let calls = fake.calls.lock().expect("lock").clone();
    assert_eq!(calls[0].if_none_match, None);
    assert_eq!(calls[1].if_none_match.as_deref(), Some("\"v1\""));
    let state = set.state(at(3601));
    assert_eq!((state.keys, state.failures, state.fetched_at), (1, 0, Some(at(3601))));
}

#[tokio::test]
async fn a_forced_refresh_ignores_the_schedule_and_is_limited_to_once_a_second() {
    let fake = Arc::new(Fake::default());
    let (a, b) = (Ed25519::generate(), Ed25519::generate());
    fake.serve(URL, &jwks(&[("a", &a)]));
    let set = url_set(&fake);
    assert_eq!(set.refresh_now(at(0)).await.expect("forced"), 1);
    fake.serve(URL, &jwks(&[("a", &a), ("b", &b)]));
    assert_eq!(set.refresh_now(at(0) + Duration::from_millis(300)).await.expect("too soon"), 1);
    assert_eq!(fake.count(), 1);
    assert_eq!(set.refresh_now(at(2)).await.expect("forced"), 2);
    fake.set(URL, Ok(HttpReply { status: 503, etag: None, body: Vec::new() }));
    assert!(matches!(set.refresh_now(at(5)).await, Err(KeySetError::Unavailable { .. })));
}

#[tokio::test]
async fn the_pin_goes_to_the_transport_and_is_refused_without_https() {
    let fake = Arc::new(Fake::default());
    let pair = Ed25519::generate();
    let pin = Pin::parse(&"ab".repeat(32)).expect("pin");
    fake.serve(URL, &jwks(&[("k1", &pair)]));
    let mut pinned = config(Source::Url(URL.to_owned()));
    pinned.pin = Some(pin);
    let set = set_with(&fake, pinned);
    set.verify(&token(&pair, "k1"), at(0)).await.expect("verified");
    let calls = fake.calls.lock().expect("lock").clone();
    assert_eq!(calls[0].pin, Some(pin));
    assert_eq!(calls[0].max_body, MAX_DOCUMENT_BYTES);
    let mut plain = config(Source::Url("http://idp.example/jwks".to_owned()));
    plain.pin = Some(pin);
    let verifier = Verifier::new(Config::default(), Vec::new()).expect("verifier");
    let refused = KeySet::new(plain, Arc::clone(&fake) as Arc<dyn HttpTransport>, verifier);
    assert!(matches!(refused, Err(KeySetConfigError::PinWithoutTls)));
}

#[tokio::test]
async fn a_shared_secret_in_a_document_needs_a_pinned_https_source() {
    let fake = Arc::new(Fake::default());
    let secret = [9u8; 32];
    let doc = json!({"keys": [{"kty": "oct", "kid": "hs", "k": mint::b64(&secret)}]}).to_string();
    fake.serve(URL, doc.as_bytes());
    let tok = mint::hs256(&secret, r#"{"alg":"HS256","kid":"hs"}"#, PAYLOAD);
    let open = url_set(&fake);
    let error = open.verify(&tok, at(0)).await.unwrap_err();
    assert!(matches!(error, KeySetError::Unavailable { .. }), "{error:?}");
    let mut pinned = config(Source::Url(URL.to_owned()));
    pinned.pin = Some(Pin::parse(&"cd".repeat(32)).expect("pin"));
    let set = set_with(&fake, pinned);
    set.verify(&tok, at(0)).await.expect("a secret over a pinned channel");
}

#[tokio::test]
async fn discovery_asks_the_issuer_once_and_takes_the_jwks_from_its_own_origin() {
    let fake = Arc::new(Fake::default());
    let pair = Ed25519::generate();
    let issuer = "https://idp.example/realms/main";
    fake.serve(
        "https://idp.example/realms/main/.well-known/openid-configuration",
        json!({"issuer": issuer, "jwks_uri": "https://idp.example/realms/main/certs"}).to_string().as_bytes(),
    );
    fake.serve("https://idp.example/realms/main/certs", &jwks(&[("k1", &pair)]));
    let set = set_with(&fake, config(Source::Discovery(issuer.to_owned())));
    let tok = token(&pair, "k1");
    set.verify(&tok, at(0)).await.expect("verified");
    set.verify(&tok, at(3601)).await.expect("renewed");
    let urls: Vec<String> = fake.calls.lock().expect("lock").iter().map(|call| call.url.clone()).collect();
    assert_eq!(
        urls,
        [
            "https://idp.example/realms/main/.well-known/openid-configuration",
            "https://idp.example/realms/main/certs",
            "https://idp.example/realms/main/certs"
        ]
    );
    assert_eq!(fake.calls.lock().expect("lock")[0].max_body, MAX_CONFIGURATION_BYTES);
}

#[tokio::test]
async fn discovery_that_points_elsewhere_is_refused_and_asked_again_later() {
    let fake = Arc::new(Fake::default());
    let pair = Ed25519::generate();
    let issuer = "https://idp.example";
    let well_known = "https://idp.example/.well-known/openid-configuration";
    fake.serve(well_known, json!({"issuer": issuer, "jwks_uri": "https://evil.example/keys"}).to_string().as_bytes());
    fake.serve("https://evil.example/keys", &jwks(&[("k1", &pair)]));
    let set = set_with(&fake, config(Source::Discovery(issuer.to_owned())));
    let tok = token(&pair, "k1");
    let error = set.verify(&tok, at(0)).await.unwrap_err();
    assert!(matches!(&error, KeySetError::Unavailable { detail, .. } if detail.contains("origin")), "{error:?}");
    assert!(fake.calls.lock().expect("lock").iter().all(|call| call.url == well_known), "evil.example is never asked");
    // the issuer fixes its document
    fake.serve(well_known, json!({"issuer": issuer, "jwks_uri": "https://idp.example/keys"}).to_string().as_bytes());
    fake.serve("https://idp.example/keys", &jwks(&[("k1", &pair)]));
    set.verify(&tok, at(2)).await.expect("verified");
}

#[tokio::test]
async fn a_jwks_file_is_read_again_when_it_changes_and_not_otherwise() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("jwks.json");
    let (a, b) = (Ed25519::generate(), Ed25519::generate());
    std::fs::write(&path, jwks(&[("a", &a)])).expect("write");
    let fake = Arc::new(Fake::default());
    let set = set_with(&fake, config(Source::File(path.clone())));
    set.verify(&token(&a, "a"), at(0)).await.expect("from the file");
    assert_eq!(set.state(at(0)).next_refresh, Some(at(5)));
    // the file gets a second key (a different length: no timestamp resolution to hope for)
    std::fs::write(&path, jwks(&[("a", &a), ("b", &b)])).expect("write");
    // an unknown kid looks again one second after the last look, not a minute
    assert_eq!(refused(set.verify(&token(&b, "b"), at(0)).await.unwrap_err()), JwtError::UnknownKey);
    set.verify(&token(&b, "b"), at(1)).await.expect("the new key");
    assert_eq!(set.state(at(1)).kids, ["a", "b"]);
    // nothing changed: looked at every 5 s, parsed never
    let before = set.state(at(1)).attempts;
    set.verify(&token(&a, "a"), at(7)).await.expect("still fine");
    assert_eq!(set.state(at(7)).attempts, before + 1);
    assert_eq!(set.state(at(7)).kids, ["a", "b"]);
    assert_eq!(fake.count(), 0, "a file source never touches the network");
    // the file disappears: the keys in use stay, the error is shown
    std::fs::remove_file(&path).expect("remove");
    set.verify(&token(&a, "a"), at(13)).await.expect("kept");
    assert!(set.state(at(13)).last_error.is_some_and(|text| text.contains("file")));
}

#[tokio::test]
async fn a_rewrite_of_the_same_length_and_time_is_found_when_a_token_asks_for_it() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("jwks.json");
    let (a, b) = (Ed25519::generate(), Ed25519::generate());
    std::fs::write(&path, jwks(&[("a", &a)])).expect("write");
    let stamp = std::fs::metadata(&path).and_then(|meta| meta.modified()).expect("mtime");
    let set = set_with(&Arc::new(Fake::default()), config(Source::File(path.clone())));
    set.verify(&token(&a, "a"), at(0)).await.expect("from the file");
    // the key is replaced by one of the same kid length: same length, and the
    // modification time put back (a file system with a coarse clock)
    std::fs::write(&path, jwks(&[("b", &b)])).expect("write");
    std::fs::File::options().write(true).open(&path).and_then(|file| file.set_modified(stamp)).expect("mtime");
    set.verify(&token(&b, "b"), at(2)).await.expect("the replaced key is read on a miss");
    assert_eq!(set.state(at(2)).kids, ["b"]);
}

#[tokio::test]
async fn a_jwks_file_may_hold_a_shared_secret() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("jwks.json");
    let secret = [3u8; 40];
    std::fs::write(&path, json!({"keys": [{"kty": "oct", "kid": "hs", "k": mint::b64(&secret)}]}).to_string())
        .expect("write");
    let set = set_with(&Arc::new(Fake::default()), config(Source::File(path)));
    let tok = mint::hs256(&secret, r#"{"alg":"HS256","kid":"hs"}"#, PAYLOAD);
    set.verify(&tok, at(0)).await.expect("verified");
}

#[tokio::test]
async fn what_the_state_shows_and_what_an_error_says_never_holds_a_key_or_a_query() {
    let fake = Arc::new(Fake::default());
    let pair = Ed25519::generate();
    let url = "https://idp.example/jwks?api_key=SECRETQUERY";
    fake.serve(url, &jwks(&[("k1", &pair)]));
    let set = set_with(&fake, config(Source::Url(url.to_owned())));
    set.verify(&token(&pair, "k1"), at(0)).await.expect("verified");
    let shown = format!("{:?}", set.state(at(1)));
    assert!(!shown.contains("SECRETQUERY"));
    assert!(!shown.contains(&mint::b64(&pair.public())));
    fake.set(url, Err(TransportError::Connect));
    set.refresh_now(at(10)).await.expect_err("down");
    let error = format!("{:?}", set.refresh_now(at(20)).await.unwrap_err());
    assert!(!error.contains("SECRETQUERY") && !error.contains("idp.example"), "{error}");
}

#[tokio::test]
async fn a_configuration_the_key_set_cannot_honour_is_refused_at_start() {
    let fake = Arc::new(Fake::default()) as Arc<dyn HttpTransport>;
    let make = |config: KeySetConfig| {
        let verifier = Verifier::new(Config::default(), Vec::new()).expect("verifier");
        KeySet::new(config, Arc::clone(&fake), verifier).err()
    };
    assert_eq!(make(config(Source::Url("https://user:pw@idp.example/jwks".into()))), Some(KeySetConfigError::BadUrl));
    assert_eq!(make(config(Source::Url("ftp://idp.example/jwks".into()))), Some(KeySetConfigError::BadUrl));
    assert_eq!(make(config(Source::Discovery("idp.example".into()))), Some(KeySetConfigError::BadUrl));
    let mut zero = config(Source::Url(URL.into()));
    zero.refresh_min = Duration::ZERO;
    assert_eq!(make(zero), Some(KeySetConfigError::Periods));
    let mut inverted = config(Source::Url(URL.into()));
    inverted.refresh_min = Duration::from_secs(7200);
    assert_eq!(make(inverted), Some(KeySetConfigError::Periods));
    let mut short_stale = config(Source::Url(URL.into()));
    short_stale.max_stale = Duration::from_secs(60);
    assert_eq!(make(short_stale), Some(KeySetConfigError::Periods));
    assert_eq!(make(config(Source::Url(URL.into()))), None);
    // a pin beside a file means nothing: said at start, as for a plain http source
    let mut pinned_file = config(Source::File("jwks.json".into()));
    pinned_file.pin = Some(Pin([7; 32]));
    assert_eq!(make(pinned_file), Some(KeySetConfigError::PinWithoutTls));
}
