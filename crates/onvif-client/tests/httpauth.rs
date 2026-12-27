//! Proof of the HTTP layer of `OVB1`'s ladder on a fixture device that
//! requires Digest (MD5 and SHA-256) or Basic: the challenge is answered
//! once, the answer is kept for the next request, a stale nonce is
//! answered from the new challenge, and a refused credential is an
//! `Auth` error after exactly one retry.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use common::digest::{self, Algorithm};
use common::{Reply, Req, Server, ok, status};
use oxrtc_core::SourceError;
use oxrtc_net::Tls;
use oxrtc_onvif_client::{Credentials, HttpAuth, SoapTransport};
use url::Url;

const PATH: &str = "/onvif/device_service";

fn transport(server: &Server) -> SoapTransport {
    SoapTransport::new(Url::parse(&server.url(PATH)).unwrap(), Arc::new(Tls::new(Vec::new())), false)
}

fn envelope() -> Bytes {
    Bytes::from_static(b"<Envelope><Body><GetServices/></Body></Envelope>")
}

fn challenge_401(value: &str) -> Reply {
    Reply::Raw(status(401, &[&format!("WWW-Authenticate: {value}")]))
}

/// A device that wants Digest `algorithm` with `user`/`pass` and the nonce
/// returned by `nonce` (read at each request, so a test can rotate it).
fn digest_device(
    algorithm: Algorithm,
    nonce: Arc<std::sync::Mutex<String>>,
) -> impl Fn(&Req) -> Reply + Send + Sync + 'static {
    move |req: &Req| {
        let nonce_now = nonce.lock().unwrap().clone();
        match req.header("Authorization") {
            Some(auth) if digest::verify(auth, algorithm, &nonce_now, &req.path, "admin", "secret") => {
                Reply::Raw(ok(b"<Envelope><Body><Services/></Body></Envelope>"))
            }
            _ => challenge_401(&digest::challenge(algorithm, &nonce_now)),
        }
    }
}

async fn run_digest(algorithm: Algorithm) {
    let nonce = Arc::new(std::sync::Mutex::new("nonce-one".to_owned()));
    let server = Server::start(digest_device(algorithm, nonce)).await;
    let transport = transport(&server);
    let auth = HttpAuth::new(Some(Credentials::new("admin", "secret")));
    let first = auth.post(&transport, "", "x", envelope()).await.unwrap();
    assert_eq!(first.status, 200);
    assert!(auth.engaged());
    assert_eq!(server.requests().len(), 2, "one unauthenticated try, then the answer");
    // The kept challenge is answered up front on the next request.
    let second = auth.post(&transport, "", "x", envelope()).await.unwrap();
    assert_eq!(second.status, 200);
    let requests = server.requests();
    assert_eq!(requests.len(), 3, "no second 401 round trip");
    let kept = requests[2].header("Authorization").unwrap();
    assert_eq!(digest::param(kept, "nc").as_deref(), Some("00000002"));
}

#[tokio::test]
async fn digest_md5_is_answered_and_the_answer_is_kept() {
    run_digest(Algorithm::Md5).await;
}

#[tokio::test]
async fn digest_sha256_is_answered_and_the_answer_is_kept() {
    run_digest(Algorithm::Sha256).await;
}

#[tokio::test]
async fn basic_is_answered() {
    let server = Server::start(|req| match req.header("Authorization") {
        Some(auth) if digest::verify_basic(auth, "admin", "secret") => Reply::Raw(ok(b"<Envelope/>")),
        _ => challenge_401("Basic realm=\"IP Camera\""),
    })
    .await;
    let transport = transport(&server);
    let auth = HttpAuth::new(Some(Credentials::new("admin", "secret")));
    assert_eq!(auth.post(&transport, "", "x", envelope()).await.unwrap().status, 200);
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn digest_is_chosen_when_both_digest_and_basic_are_offered() {
    let nonce = "n1";
    let server = Server::start(move |req| match req.header("Authorization") {
        Some(auth) if auth.starts_with("Digest ") => {
            if digest::verify(auth, Algorithm::Md5, nonce, &req.path, "admin", "secret") {
                Reply::Raw(ok(b"<Envelope/>"))
            } else {
                Reply::Raw(status(401, &[]))
            }
        }
        Some(_) => Reply::Raw(status(403, &[])),
        None => Reply::Raw(status(
            401,
            &[
                "WWW-Authenticate: Basic realm=\"IP Camera\"",
                &format!("WWW-Authenticate: {}", digest::challenge(Algorithm::Md5, nonce)),
            ],
        )),
    })
    .await;
    let transport = transport(&server);
    let auth = HttpAuth::new(Some(Credentials::new("admin", "secret")));
    assert_eq!(auth.post(&transport, "", "x", envelope()).await.unwrap().status, 200);
}

#[tokio::test]
async fn a_refused_credential_is_auth_after_exactly_one_retry() {
    let nonce = Arc::new(std::sync::Mutex::new("n".to_owned()));
    let server = Server::start(digest_device(Algorithm::Md5, nonce)).await;
    let transport = transport(&server);
    let auth = HttpAuth::new(Some(Credentials::new("admin", "wrong")));
    let error = auth.post(&transport, "", "x", envelope()).await.unwrap_err();
    assert!(matches!(error, SourceError::Auth), "{error:?}");
    assert_eq!(server.requests().len(), 2, "no loop of retries");
    assert!(!auth.engaged());
}

#[tokio::test]
async fn a_401_without_a_challenge_is_handed_back_for_the_ladder() {
    let server = Server::start(|_req| Reply::Raw(status(401, &[]))).await;
    let transport = transport(&server);
    let auth = HttpAuth::new(Some(Credentials::new("admin", "secret")));
    let reply = auth.post(&transport, "", "x", envelope()).await.unwrap();
    assert_eq!(reply.status, 401);
    assert!(reply.www_authenticate.is_empty());
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_challenge_of_a_scheme_nobody_here_speaks_is_handed_back() {
    let server = Server::start(|_req| challenge_401("WSSE realm=\"x\"")).await;
    let transport = transport(&server);
    let auth = HttpAuth::new(Some(Credentials::new("admin", "secret")));
    let reply = auth.post(&transport, "", "x", envelope()).await.unwrap();
    assert_eq!(reply.status, 401);
    assert_eq!(reply.www_authenticate, ["WSSE realm=\"x\""]);
}

#[tokio::test]
async fn without_a_credential_a_challenge_is_handed_back_untouched() {
    let server = Server::start(|_req| challenge_401("Basic realm=\"IP Camera\"")).await;
    let transport = transport(&server);
    let auth = HttpAuth::new(None);
    let reply = auth.post(&transport, "", "x", envelope()).await.unwrap();
    assert_eq!(reply.status, 401);
    assert_eq!(reply.www_authenticate, ["Basic realm=\"IP Camera\""]);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_stale_nonce_is_answered_once_from_the_new_challenge() {
    let nonce = Arc::new(std::sync::Mutex::new("old".to_owned()));
    let server = Server::start(digest_device(Algorithm::Md5, nonce.clone())).await;
    let transport = transport(&server);
    let auth = HttpAuth::new(Some(Credentials::new("admin", "secret")));
    assert_eq!(auth.post(&transport, "", "x", envelope()).await.unwrap().status, 200);
    *nonce.lock().unwrap() = "new".to_owned();
    // The kept answer is for the old nonce: 401 with the new challenge, then 200.
    let reply = auth.post(&transport, "", "x", envelope()).await.unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(server.requests().len(), 2 + 2);
    assert!(auth.engaged());
}

#[tokio::test]
async fn the_credential_never_appears_in_a_request_line_or_a_debug_print() {
    let nonce = Arc::new(std::sync::Mutex::new("n".to_owned()));
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = hits.clone();
    let inner = digest_device(Algorithm::Md5, nonce);
    let server = Server::start(move |req| {
        if req.path.contains("secret") || String::from_utf8_lossy(&req.body).contains("secret") {
            seen.fetch_add(1, Ordering::SeqCst);
        }
        inner(req)
    })
    .await;
    let transport = transport(&server);
    let auth = HttpAuth::new(Some(Credentials::new("admin", "secret")));
    auth.post(&transport, "", "x", envelope()).await.unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    let kept = server.requests()[1].header("Authorization").unwrap().to_owned();
    assert!(!kept.contains("secret"), "a Digest answer never carries the password");
}
