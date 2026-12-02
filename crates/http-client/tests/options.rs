//! A source's own options (D67): `#header=` sent to its origin, and
//! `#fingerprint=` pinning an `https` camera's certificate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Reply, Server, failure_of, hub_with, ok, picture, status, stream_of, watch};
use digest::sha256_hex;
use oxrtc_core::Codec;
use oxrtc_http_client::HttpClientConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::TlsAcceptor;

/// A SHA-256 of a certificate, by the one the client under test uses: written
/// here from the certificate's DER with the TLS provider's own hash, so the
/// test holds the client to the digest `openssl x509 -fingerprint -sha256`
/// writes, not to its own arithmetic.
mod digest {
    use rustls::crypto::hash::Hash;

    pub fn sha256_hex(der: &[u8]) -> String {
        let hash: &dyn Hash =
            rustls::crypto::aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256.tls13().unwrap().common.hash_provider;
        hash.hash(der).as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn identity(names: &[&str]) -> (CertificateDer<'static>, TlsAcceptor) {
    let key = rcgen::generate_simple_self_signed(names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>()).unwrap();
    let cert = key.cert.der().clone();
    let private = PrivateKeyDer::try_from(key.signing_key.serialize_der()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], private)
        .unwrap();
    (cert, TlsAcceptor::from(Arc::new(config)))
}

fn camera() -> impl Fn(&common::Req) -> Reply + Send + Sync + 'static {
    |_| stream_of("frame", "--frame", vec![picture(1, 500), picture(2, 800)], Duration::from_millis(20))
}

/// A camera that answers only a request that carries its header: what a
/// camera behind an API gateway, or a reverse proxy with a token, does.
fn behind_a_header(name: &'static str, value: &'static str) -> impl Fn(&common::Req) -> Reply + Send + Sync + 'static {
    move |req| {
        if req.header(name) == Some(value) {
            stream_of("frame", "--frame", vec![picture(1, 500), picture(2, 800)], Duration::from_millis(20))
        } else {
            Reply::Close(status(403, &["Content-Length: 0"]))
        }
    }
}

#[tokio::test]
async fn a_camera_behind_a_header_plays_with_it_and_is_refused_without() {
    let server = Server::start(behind_a_header("x-api-key", "k-1234")).await;
    let hub = hub_with(HttpClientConfig::default());
    let stream =
        hub.upsert("gated", &[format!("{}#header=X-Api-Key: k-1234#header=X-Other:1", server.url("/video"))]).unwrap();
    let (tracks, got) = watch(&stream, 3).await;
    assert_eq!((tracks[0].codec, got.len()), (Codec::Jpeg, 3));
    let seen = server.requests();
    assert_eq!(seen[0].header("x-api-key"), Some("k-1234"));
    assert_eq!(seen[0].header("x-other"), Some("1"));
    // The stream's listing never shows the value.
    let listed = format!("{:?}", stream.snapshot());
    assert!(!listed.contains("k-1234"), "{listed}");
    assert!(stream.snapshot().sources[0].url.contains("#header=X-Api-Key: ***"));

    let without = hub.upsert("bare", &[server.url("/video")]).unwrap();
    let error = failure_of(&without, Duration::from_secs(10)).await;
    assert!(error.contains("403"), "{error}");
    let wrong = hub.upsert("wrong", &[format!("{}#header=X-Api-Key: nope", server.url("/video"))]).unwrap();
    let error = failure_of(&wrong, Duration::from_secs(10)).await;
    assert!(error.contains("403") && !error.contains("nope"), "{error}");
}

#[tokio::test]
async fn a_header_of_the_source_replaces_the_user_agent_and_accept_and_adds_the_rest() {
    let server = Server::start(camera()).await;
    let hub = hub_with(HttpClientConfig::default());
    let url = format!(
        "{}#header=User-Agent: gateway/1#header=Accept: image/jpeg#header=X-A: 1#header=X-A: 2",
        server.url("/v")
    );
    let stream = hub.upsert("ua", &[url]).unwrap();
    watch(&stream, 2).await;
    let first = &server.requests()[0];
    let count = |name: &str| first.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case(name)).count();
    assert_eq!(first.header("user-agent"), Some("gateway/1"));
    assert_eq!(first.header("accept"), Some("image/jpeg"));
    assert_eq!((count("user-agent"), count("accept"), count("x-a")), (1, 1, 2), "{:?}", first.headers);
}

#[tokio::test]
async fn an_authorization_header_of_the_source_is_not_overwritten_by_the_digest_answer() {
    let server = Server::start(|req: &common::Req| {
        if req.header("authorization") == Some("Bearer t0ken") {
            stream_of("frame", "--frame", vec![picture(1, 500)], Duration::from_millis(20))
        } else {
            Reply::Close(status(401, &["WWW-Authenticate: Basic realm=\"cam\"", "Content-Length: 0"]))
        }
    })
    .await;
    let hub = hub_with(HttpClientConfig::default());
    let stream = hub.upsert("bearer", &[format!("{}#header=Authorization: Bearer t0ken", server.url("/v"))]).unwrap();
    let (_, got) = watch(&stream, 2).await;
    assert_eq!(got.len(), 2);
    assert!(server.requests().iter().all(|r| r.header("authorization") == Some("Bearer t0ken")));
}

#[tokio::test]
async fn headers_go_to_the_source_s_origin_and_not_to_the_one_a_redirect_leads_to() {
    let target = Server::start(camera()).await;
    let target_url = target.url("/final");
    let origin = Server::start(move |req: &common::Req| {
        if req.path.starts_with("/start") {
            Reply::Close(status(302, &[&format!("Location: {target_url}"), "Content-Length: 0"]))
        } else {
            Reply::Close(ok("text/plain", b"x"))
        }
    })
    .await;
    let hub = hub_with(HttpClientConfig::default());
    let stream = hub.upsert("redir", &[format!("{}#header=X-Api-Key: secret-key", origin.url("/start"))]).unwrap();
    watch(&stream, 2).await;
    assert_eq!(origin.requests()[0].header("x-api-key"), Some("secret-key"));
    assert!(target.requests().iter().all(|r| r.header("x-api-key").is_none()), "{:?}", target.requests());
}

#[tokio::test]
async fn a_certificate_pinned_by_its_digest_plays_whoever_signed_it_and_whatever_it_names() {
    let (cert, acceptor) = identity(&["some-other-name.example"]);
    let server = Server::start_tls(acceptor, camera()).await;
    let hub = hub_with(HttpClientConfig::default());
    let digest = sha256_hex(cert.as_ref());
    let url = format!("https://127.0.0.1:{}/video", server.port);
    for (name, pin) in [
        ("prefixed", format!("sha256:{digest}")),
        ("bare", digest.clone()),
        ("upper", format!("SHA256:{}", digest.to_uppercase())),
    ] {
        let stream = hub.upsert(name, &[format!("{url}#fingerprint={pin}")]).unwrap();
        let (tracks, got) = watch(&stream, 3).await;
        assert_eq!((tracks[0].codec, got.len()), (Codec::Jpeg, 3), "{name}");
    }
}

#[tokio::test]
async fn another_certificate_is_refused_before_any_request_and_the_digest_it_sent_is_said() {
    let (cert, acceptor) = identity(&["127.0.0.1"]);
    let server = Server::start_tls(acceptor, camera()).await;
    let hub = hub_with(HttpClientConfig::default());
    let wrong = "00".repeat(32);
    let stream = hub
        .upsert("pinned", &[format!("https://user:hunter2@127.0.0.1:{}/video#fingerprint=sha256:{wrong}", server.port)])
        .unwrap();
    let error = failure_of(&stream, Duration::from_secs(10)).await;
    assert!(error.contains("fingerprint"), "{error}");
    assert!(
        error.contains(&format!("sha256:{}", sha256_hex(cert.as_ref()))),
        "the certificate's own digest is shown: {error}"
    );
    assert!(!error.contains("hunter2"), "{error}");
    assert!(server.requests().is_empty(), "a request went out over a connection that does not match the pin");
}
