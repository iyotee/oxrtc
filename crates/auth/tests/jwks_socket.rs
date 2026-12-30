//! The key set over real sockets (F20X3): an identity-server stand-in on
//! 127.0.0.1 (port 0), a plain-HTTP transport written for the test, the real
//! clock. What the unit tests prove with a script (the schedule, the bounds)
//! is proven here with a server that counts what it is asked, an `ETag`, a
//! 500, a body past the bound and a stall.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, clippy::string_slice)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use futures_util::future::BoxFuture;
use oxrtc_auth::jwt::jwks::MAX_DOCUMENT_BYTES;
use oxrtc_auth::jwt::keyset::{KeySet, KeySetConfig, KeySetError, Source};
use oxrtc_auth::jwt::{Config, JwtError, Verifier};
use oxrtc_auth::transport::{HttpGet, HttpPost, HttpReply, HttpTransport, TransportError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

mod signer;

use signer::Signer;

/// What the stand-in serves and what it was asked.
#[derive(Default)]
struct Identity {
    keys: std::sync::Mutex<String>,
    hits: AtomicUsize,
    failing: AtomicBool,
    stalled: AtomicBool,
    oversized: AtomicBool,
    conditional_hits: AtomicUsize,
}

async fn stand_in(identity: Arc<Identity>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            let identity = Arc::clone(&identity);
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut chunk = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&chunk[..n]),
                    }
                }
                identity.hits.fetch_add(1, Ordering::SeqCst);
                let text = String::from_utf8_lossy(&head).to_lowercase();
                if identity.stalled.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    return;
                }
                let body = identity.keys.lock().expect("lock").clone();
                let etag = format!("\"{}\"", body.len());
                let reply = if identity.failing.load(Ordering::SeqCst) {
                    "HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_owned()
                } else if identity.oversized.load(Ordering::SeqCst) {
                    let big = "x".repeat(MAX_DOCUMENT_BYTES + 1024);
                    format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{big}", big.len())
                } else if text.contains(&format!("if-none-match: {}", etag.to_lowercase())) {
                    identity.conditional_hits.fetch_add(1, Ordering::SeqCst);
                    format!("HTTP/1.1 304 Not Modified\r\netag: {etag}\r\nconnection: close\r\n\r\n")
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\netag: {etag}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    port
}

/// HTTP/1.1 over a plain socket, one request per connection: the least a test
/// needs to stand where the binary's bounded client stands.
struct Plain;

impl HttpTransport for Plain {
    fn post_json<'a>(&'a self, _: &'a HttpPost) -> BoxFuture<'a, Result<HttpReply, TransportError>> {
        Box::pin(async { Err(TransportError::Protocol) })
    }

    fn get<'a>(&'a self, request: &'a HttpGet) -> BoxFuture<'a, Result<HttpReply, TransportError>> {
        Box::pin(async move {
            let rest = request.url.strip_prefix("http://").ok_or(TransportError::BadUrl)?;
            let (authority, path) = rest.split_once('/').ok_or(TransportError::BadUrl)?;
            let work = async {
                let mut stream = TcpStream::connect(authority).await.map_err(|_| TransportError::Connect)?;
                let conditional = request.if_none_match.as_ref().map(|tag| format!("If-None-Match: {tag}\r\n"));
                let wire = format!(
                    "GET /{path} HTTP/1.1\r\nHost: {authority}\r\n{}Connection: close\r\n\r\n",
                    conditional.unwrap_or_default()
                );
                stream.write_all(wire.as_bytes()).await.map_err(|_| TransportError::Protocol)?;
                let mut all = Vec::new();
                let limit = request.max_body + 64 * 1024;
                let mut chunk = [0u8; 8192];
                loop {
                    let n = stream.read(&mut chunk).await.map_err(|_| TransportError::Protocol)?;
                    if n == 0 {
                        break;
                    }
                    all.extend_from_slice(&chunk[..n]);
                    if all.len() > limit {
                        return Err(TransportError::TooLarge);
                    }
                }
                let split = all.windows(4).position(|w| w == b"\r\n\r\n").ok_or(TransportError::Protocol)?;
                let head = String::from_utf8_lossy(&all[..split]).into_owned();
                let status =
                    head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or(TransportError::Protocol)?;
                let etag = head
                    .lines()
                    .find_map(|line| line.to_lowercase().starts_with("etag:").then(|| line[5..].trim().to_owned()));
                let body = all[split + 4..].to_vec();
                if body.len() > request.max_body {
                    return Err(TransportError::TooLarge);
                }
                Ok(HttpReply { status, etag, body })
            };
            tokio::time::timeout(request.timeout, work).await.map_err(|_| TransportError::Timeout)?
        })
    }
}

fn set_for(port: u16, timeout: Duration) -> KeySet {
    let mut config = KeySetConfig::new(Source::Url(format!("http://127.0.0.1:{port}/jwks")));
    config.timeout = timeout;
    let verifier = Verifier::new(Config::default(), Vec::new()).expect("verifier");
    KeySet::new(config, Arc::new(Plain), verifier).expect("key set")
}

fn publish(identity: &Identity, signers: &[&Signer]) {
    let keys: Vec<String> = signers.iter().map(|signer| signer.jwk()).collect();
    *identity.keys.lock().expect("lock") = format!("{{\"keys\":[{}]}}", keys.join(","));
}

#[tokio::test]
async fn a_rotation_is_followed_at_once_and_a_flood_of_invented_kids_is_not() {
    let identity = Arc::new(Identity::default());
    let (old, new, stranger) = (Signer::new("old"), Signer::new("new"), Signer::new("stranger"));
    publish(&identity, &[&old]);
    let port = stand_in(Arc::clone(&identity)).await;
    let set = set_for(port, Duration::from_secs(5));
    let now = SystemTime::now();
    set.verify(&old.token("old"), now).await.expect("old key");
    assert_eq!(identity.hits.load(Ordering::SeqCst), 1);

    // a rotation: the new key is published, a minute passes, its first token is accepted on the spot
    publish(&identity, &[&old, &new]);
    let later = now + Duration::from_secs(61);
    set.verify(&new.token("new"), later).await.expect("the rotated key");
    assert_eq!(identity.hits.load(Ordering::SeqCst), 2);

    // 300 tokens with invented kids in the next minute: not one more fetch
    for n in 0..300 {
        let tok = stranger.token(&format!("invented-{n}"));
        let error = set.verify(&tok, later + Duration::from_millis(n)).await.unwrap_err();
        assert_eq!(error, KeySetError::Token(JwtError::UnknownKey));
    }
    assert_eq!(identity.hits.load(Ordering::SeqCst), 2, "the stand-in saw two requests for 302 tokens");
}

#[tokio::test]
async fn the_etag_makes_a_renewal_a_304() {
    let identity = Arc::new(Identity::default());
    let pair = Signer::new("k1");
    publish(&identity, &[&pair]);
    let port = stand_in(Arc::clone(&identity)).await;
    let set = set_for(port, Duration::from_secs(5));
    let now = SystemTime::now();
    set.verify(&pair.token("k1"), now).await.expect("first");
    set.verify(&pair.token("k1"), now + Duration::from_secs(3601)).await.expect("renewed");
    assert_eq!(identity.hits.load(Ordering::SeqCst), 2);
    assert_eq!(identity.conditional_hits.load(Ordering::SeqCst), 1);
    assert_eq!(set.state(now).keys, 1);
}

#[tokio::test]
async fn an_identity_server_that_is_down_is_asked_with_a_growing_wait_not_on_every_request() {
    let identity = Arc::new(Identity::default());
    let pair = Signer::new("k1");
    publish(&identity, &[&pair]);
    identity.failing.store(true, Ordering::SeqCst);
    let port = stand_in(Arc::clone(&identity)).await;
    let set = set_for(port, Duration::from_secs(5));
    let now = SystemTime::now();
    let tok = pair.token("k1");
    // 20 requests in the same second: one fetch, twenty 503s
    for _ in 0..20 {
        let error = set.verify(&tok, now).await.unwrap_err();
        assert!(matches!(error, KeySetError::Unavailable { .. }), "{error:?}");
    }
    assert_eq!(identity.hits.load(Ordering::SeqCst), 1, "MediaMTX would have made twenty");
    identity.failing.store(false, Ordering::SeqCst);
    set.verify(&tok, now + Duration::from_secs(2)).await.expect("back");
    assert_eq!(identity.hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_body_past_the_bound_and_a_stalled_server_are_unavailable_and_say_why_without_quoting() {
    let identity = Arc::new(Identity::default());
    let pair = Signer::new("k1");
    publish(&identity, &[&pair]);
    identity.oversized.store(true, Ordering::SeqCst);
    let port = stand_in(Arc::clone(&identity)).await;
    let set = set_for(port, Duration::from_millis(400));
    let now = SystemTime::now();
    let error = set.verify(&pair.token("k1"), now).await.unwrap_err();
    assert!(matches!(&error, KeySetError::Unavailable { detail, .. } if detail.contains("longer")), "{error:?}");
    assert_eq!(set.state(now).keys, 0);

    identity.oversized.store(false, Ordering::SeqCst);
    identity.stalled.store(true, Ordering::SeqCst);
    let started = std::time::Instant::now();
    let error = set.verify(&pair.token("k1"), now + Duration::from_secs(2)).await.unwrap_err();
    assert!(matches!(&error, KeySetError::Unavailable { detail, .. } if detail.contains("in time")), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(!format!("{error:?}").contains(&port.to_string()));
}
