//! The web-hook caller over `https`: the certificate is verified by default
//! (a self-signed sink is refused), accepted with its authority, with its
//! pinned digest, or with an explicit `insecure`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use oxrtc_http_client::{Call, CallError, CallTls, CallerConfig, HttpCaller};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

fn sha256(der: &[u8]) -> [u8; 32] {
    use rustls::crypto::hash::Hash;
    let hash: &dyn Hash =
        rustls::crypto::aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256.tls13().unwrap().common.hash_provider;
    let mut out = [0u8; 32];
    out.copy_from_slice(hash.hash(der).as_ref());
    out
}

async fn sink() -> (u16, CertificateDer<'static>) {
    let key = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let cert = key.cert.der().clone();
    let private = PrivateKeyDer::try_from(key.signing_key.serialize_der()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], private)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else { return };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(socket).await else { return };
                let mut buf = vec![0u8; 8192];
                while let Ok(n) = tls.read(&mut buf).await {
                    if n == 0 || tls.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, cert)
}

fn call(port: u16) -> Call {
    Call {
        method: "POST".into(),
        url: url::Url::parse(&format!("https://127.0.0.1:{port}/hook")).unwrap(),
        headers: Vec::new(),
        body: Bytes::from_static(b"{}"),
        deadline: Duration::from_secs(10),
    }
}

fn caller(tls: CallTls, roots: Vec<Vec<u8>>) -> HttpCaller {
    HttpCaller::new(CallerConfig { extra_roots: roots, tls, ..CallerConfig::default() })
}

#[tokio::test]
async fn a_self_signed_sink_is_refused_by_default() {
    let (port, _) = sink().await;
    let error = caller(CallTls::Verify, Vec::new()).call(&call(port)).await.unwrap_err();
    assert!(matches!(error, CallError::Tls(_)), "{error}");
    assert!(!error.to_string().contains("127.0.0.1"), "{error}");
}

#[tokio::test]
async fn a_private_authority_a_pin_and_insecure_each_accept_it() {
    let (port, cert) = sink().await;
    let der = cert.as_ref().to_vec();
    for (case, caller) in [
        ("authority", caller(CallTls::Verify, vec![der.clone()])),
        ("pin", caller(CallTls::Pinned(sha256(&der)), Vec::new())),
        ("insecure", caller(CallTls::Insecure, Vec::new())),
    ] {
        let reply = caller.call(&call(port)).await.unwrap_or_else(|e| panic!("{case}: {e}"));
        assert_eq!(reply.status, 204, "{case}");
    }
}

#[tokio::test]
async fn a_pin_of_another_certificate_is_refused() {
    let (port, _) = sink().await;
    let error = caller(CallTls::Pinned([7; 32]), Vec::new()).call(&call(port)).await.unwrap_err();
    assert!(matches!(&error, CallError::Tls(text) if text.contains("fingerprint") || text.contains("TLS")), "{error}");
}
