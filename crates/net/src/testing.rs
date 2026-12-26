//! A certificate and a client for the tests of the servers that serve TLS
//! (the API's HTTPS, RTSPS): a self-signed certificate for chosen names as
//! PEM, the way the configuration holds it, and a connector that trusts it.
//! Behind the `testing` feature; no server build enables it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing, missing_docs)]

use std::sync::Arc;

use base64::Engine;
use rustls::pki_types::CertificateDer;
use tokio_rustls::TlsConnector;

/// A self-signed certificate and its key.
#[derive(Debug, Clone)]
pub struct Identity {
    pub cert_pem: String,
    pub key_pem: String,
    pub cert_der: Vec<u8>,
}

/// PEM text of `der` under `label` (`CERTIFICATE`, `PRIVATE KEY`).
pub fn pem(label: &str, der: &[u8]) -> String {
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    let lines: Vec<&str> = body.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap()).collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
}

/// A self-signed certificate valid for `names` (host names or addresses).
pub fn identity(names: &[&str]) -> Identity {
    let key = rcgen::generate_simple_self_signed(names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>()).unwrap();
    let cert_der = key.cert.der().to_vec();
    Identity {
        cert_pem: pem("CERTIFICATE", &cert_der),
        key_pem: pem("PRIVATE KEY", &key.signing_key.serialize_der()),
        cert_der,
    }
}

/// A client that trusts `cert_der` alone.
pub fn client(cert_der: &[u8]) -> TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(cert_der.to_vec())).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
}

/// A client that trusts `cert_der` alone and offers `alpn`.
pub fn client_alpn(cert_der: &[u8], alpn: &[&str]) -> TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(cert_der.to_vec())).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|p| p.as_bytes().to_vec()).collect();
    TlsConnector::from(Arc::new(config))
}

/// A TLS connection to `addr` that trusts `cert_der` alone, for the server
/// name `host`.
pub async fn connect(
    addr: std::net::SocketAddr,
    cert_der: &[u8],
    host: &str,
) -> tokio_rustls::client::TlsStream<tokio::net::TcpStream> {
    let socket = tokio::net::TcpStream::connect(addr).await.unwrap();
    client(cert_der).connect(rustls::pki_types::ServerName::try_from(host.to_owned()).unwrap(), socket).await.unwrap()
}
