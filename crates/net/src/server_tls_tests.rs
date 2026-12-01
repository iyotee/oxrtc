// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::*;
use crate::testing::{client, client_alpn, identity, pem};

#[test]
fn a_certificate_and_its_key_are_taken_as_text_or_as_paths() {
    let id = identity(&["localhost"]);
    assert!(ServerTls::load(&id.cert_pem, &id.key_pem, &[]).is_ok());
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = (dir.path().join("c.pem"), dir.path().join("k.pem"));
    std::fs::write(&cert, &id.cert_pem).unwrap();
    std::fs::write(&key, &id.key_pem).unwrap();
    assert!(ServerTls::load(cert.to_str().unwrap(), key.to_str().unwrap(), &[]).is_ok());
    // One of each.
    assert!(ServerTls::load(cert.to_str().unwrap(), &id.key_pem, &[]).is_ok());
}

#[test]
fn a_key_of_another_certificate_is_refused_naming_neither() {
    let (a, b) = (identity(&["a.local"]), identity(&["b.local"]));
    let error = ServerTls::load(&a.cert_pem, &b.key_pem, &[]).unwrap_err();
    assert!(matches!(error, ServerTlsError::Mismatch(_)), "{error}");
    assert!(!error.to_string().contains("BEGIN"));
}

#[test]
fn what_is_not_a_certificate_or_a_key_is_refused_by_which_it_is() {
    let id = identity(&["localhost"]);
    let error = ServerTls::load(&id.key_pem, &id.key_pem, &[]).unwrap_err();
    assert!(matches!(error, ServerTlsError::NoCertificate(_)) && !error.is_key(), "{error:?}");
    let error = ServerTls::load(&id.cert_pem, &id.cert_pem, &[]).unwrap_err();
    assert!(matches!(error, ServerTlsError::NoKey(_)) && error.is_key(), "{error:?}");
    let error =
        ServerTls::load("-----BEGIN CERTIFICATE-----\nnot base64 !!\n-----END CERTIFICATE-----\n", &id.key_pem, &[])
            .unwrap_err();
    assert!(matches!(error, ServerTlsError::NoCertificate(_)), "{error:?}");
    let error = ServerTls::load(&id.cert_pem, "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n", &[])
        .unwrap_err();
    assert!(error.is_key() || matches!(error, ServerTlsError::Mismatch(_)), "{error:?}");
}

#[test]
fn a_file_that_is_missing_or_too_long_is_refused_without_quoting_its_path() {
    let id = identity(&["localhost"]);
    let error = ServerTls::load("/nonexistent/secret-dir/cert.pem", &id.key_pem, &[]).unwrap_err();
    assert!(matches!(error, ServerTlsError::CertUnreadable(_)) && !error.is_key());
    assert!(!error.to_string().contains("secret-dir"), "{error}");
    let error = ServerTls::load(&id.cert_pem, "/nonexistent/secret-dir/key.pem", &[]).unwrap_err();
    assert!(error.is_key() && !error.to_string().contains("secret-dir"), "{error}");
    let dir = tempfile::tempdir().unwrap();
    let long = dir.path().join("long.pem");
    std::fs::write(&long, vec![b'x'; MAX_PEM_BYTES + 1]).unwrap();
    let error = ServerTls::load(long.to_str().unwrap(), &id.key_pem, &[]).unwrap_err();
    assert!(matches!(error, ServerTlsError::CertUnreadable(_)), "{error:?}");
    let text = format!("-----BEGIN CERTIFICATE-----\n{}\n", "A".repeat(MAX_PEM_BYTES));
    assert!(ServerTls::load(&text, &id.key_pem, &[]).is_err());
}

#[test]
fn a_chain_is_bounded() {
    let id = identity(&["localhost"]);
    let one = id.cert_pem.clone();
    let chain = one.repeat(MAX_CHAIN + 1);
    let error = ServerTls::load(&chain, &id.key_pem, &[]).unwrap_err();
    assert!(matches!(error, ServerTlsError::NoCertificate(_)), "{error:?}");
    assert!(ServerTls::load(&one.repeat(MAX_CHAIN), &id.key_pem, &[]).is_ok());
}

#[test]
fn a_pkcs8_body_under_another_label_is_no_key() {
    let id = identity(&["localhost"]);
    // The key as rcgen writes it is PKCS#8: relabelled PKCS#1 it is no longer
    // one, which is refused.
    let der = {
        let body: String = id.key_pem.lines().filter(|l| !l.starts_with("-----")).collect();
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, body).unwrap()
    };
    let wrong = pem("RSA PRIVATE KEY", &der);
    let error = ServerTls::load(&id.cert_pem, &wrong, &[]);
    assert!(error.is_err(), "a PKCS#8 body under a PKCS#1 label is not a key");
}

#[tokio::test]
async fn a_client_that_trusts_the_certificate_gets_a_session_and_talks_through_it() {
    let id = identity(&["localhost"]);
    let server = ServerTls::load(&id.cert_pem, &id.key_pem, &["http/1.1"]).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let acceptor = server.acceptor();
    let task = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut tls = acceptor.accept(socket).await.unwrap();
        let mut got = [0u8; 5];
        tls.read_exact(&mut got).await.unwrap();
        tls.write_all(&got).await.unwrap();
        tls.shutdown().await.unwrap();
    });
    let socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let connector = client_alpn(&id.cert_der, &["h2", "http/1.1"]);
    let mut tls =
        connector.connect(rustls::pki_types::ServerName::try_from("localhost").unwrap(), socket).await.unwrap();
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]), "h2 is not offered back");
    tls.write_all(b"hello").await.unwrap();
    let mut back = [0u8; 5];
    tls.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"hello");
    task.await.unwrap();
}

#[tokio::test]
async fn a_client_that_does_not_trust_the_certificate_is_refused_by_the_client() {
    let (served, other) = (identity(&["localhost"]), identity(&["localhost"]));
    let server = ServerTls::load(&served.cert_pem, &served.key_pem, &[]).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let acceptor = server.acceptor();
    let task = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        acceptor.accept(socket).await.is_err()
    });
    let socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let outcome =
        client(&other.cert_der).connect(rustls::pki_types::ServerName::try_from("localhost").unwrap(), socket).await;
    assert!(outcome.is_err());
    assert!(task.await.unwrap(), "the server saw the handshake fail");
}
