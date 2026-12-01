//! TLS for the servers: a certificate chain and its private key, as go2rtc's
//! `api.tls_cert` and `api.tls_key` and MediaMTX's `*ServerCert` and
//! `*ServerKey` give them, served with rustls.
//!
//! The chain and the key are PEM, written in the configuration itself or
//! named by a path (go2rtc's two ways). An error says which of the two is at
//! fault and never quotes either: a private key must not reach a log.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

pub use tokio_rustls::server::TlsStream as ServerStream;
pub use tokio_rustls::{Accept, TlsAcceptor};

/// Most bytes of a certificate chain or a key file: a chain of a few
/// certificates is a few KiB.
pub const MAX_PEM_BYTES: usize = 256 * 1024;

/// Most certificates of a chain.
pub const MAX_CHAIN: usize = 16;

/// Why a certificate and key were not taken. `cert` and `key` say which key
/// of the configuration is at fault; no variant carries a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerTlsError {
    /// The certificate could not be read (a path that does not open, a file
    /// over [`MAX_PEM_BYTES`]).
    CertUnreadable(String),
    /// The key could not be read.
    KeyUnreadable(String),
    /// No certificate in the PEM, or one that is not PEM (or more than
    /// [`MAX_CHAIN`]).
    NoCertificate(String),
    /// No private key in the PEM (PKCS#8, PKCS#1 and SEC1 are read; an
    /// encrypted key is not).
    NoKey(String),
    /// A key that does not belong to the first certificate, or that rustls
    /// does not take.
    Mismatch(String),
}

impl ServerTlsError {
    /// Whether the fault is the key's (`tls_key`), not the certificate's.
    pub fn is_key(&self) -> bool {
        matches!(self, Self::KeyUnreadable(_) | Self::NoKey(_))
    }
}

impl std::fmt::Display for ServerTlsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CertUnreadable(why) | Self::KeyUnreadable(why) | Self::NoCertificate(why) | Self::NoKey(why) => {
                f.write_str(why)
            }
            Self::Mismatch(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ServerTlsError {}

/// The text of a certificate or a key setting: the PEM itself when it holds a
/// `-----BEGIN` line, else the path of a file holding it (go2rtc's two forms).
pub fn pem_text(value: &str) -> std::io::Result<Vec<u8>> {
    if value.contains("-----BEGIN") {
        return if value.len() <= MAX_PEM_BYTES {
            Ok(value.as_bytes().to_vec())
        } else {
            Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "longer than the limit"))
        };
    }
    let mut file = std::fs::File::open(Path::new(value.trim()))?;
    let mut bytes = Vec::new();
    // One byte over the limit tells a file that is too long from one that is not.
    (&mut file).take(MAX_PEM_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PEM_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "longer than the limit"));
    }
    Ok(bytes)
}

/// A certificate chain and its key, ready to accept connections.
#[derive(Clone)]
pub struct ServerTls {
    config: Arc<ServerConfig>,
}

impl std::fmt::Debug for ServerTls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerTls").finish_non_exhaustive()
    }
}

impl ServerTls {
    /// From the settings as the configuration holds them: each PEM text or a
    /// path ([`pem_text`]). `alpn` are the protocols offered (`http/1.1` for
    /// the API).
    pub fn load(cert: &str, key: &str, alpn: &[&str]) -> Result<Self, ServerTlsError> {
        let cert =
            pem_text(cert).map_err(|e| ServerTlsError::CertUnreadable(format!("cannot be read: {}", kind(&e))))?;
        let key = pem_text(key).map_err(|e| ServerTlsError::KeyUnreadable(format!("cannot be read: {}", kind(&e))))?;
        Self::from_pem(&cert, &key, alpn)
    }

    /// From PEM bytes.
    pub fn from_pem(cert_pem: &[u8], key_pem: &[u8], alpn: &[&str]) -> Result<Self, ServerTlsError> {
        let mut chain = Vec::new();
        for item in CertificateDer::pem_slice_iter(cert_pem) {
            let der = item.map_err(|_| ServerTlsError::NoCertificate("is not a PEM certificate".into()))?;
            chain.push(der);
            if chain.len() > MAX_CHAIN {
                return Err(ServerTlsError::NoCertificate(format!("holds more than {MAX_CHAIN} certificates")));
            }
        }
        if chain.is_empty() {
            return Err(ServerTlsError::NoCertificate("holds no PEM certificate".into()));
        }
        let key = PrivateKeyDer::from_pem_slice(key_pem).map_err(|_| {
            ServerTlsError::NoKey("holds no PEM private key (PKCS#8, PKCS#1 or SEC1, not encrypted)".into())
        })?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| ServerTlsError::Mismatch(format!("TLS protocol versions: {e}")))?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .map_err(|e| ServerTlsError::Mismatch(format!("certificate and key do not go together: {e}")))?;
        config.alpn_protocols = alpn.iter().map(|p| p.as_bytes().to_vec()).collect();
        Ok(Self { config: Arc::new(config) })
    }

    /// The acceptor of a listener.
    pub fn acceptor(&self) -> TlsAcceptor {
        TlsAcceptor::from(self.config.clone())
    }
}

/// An I/O error as a sentence that quotes no path: the settings may be a path
/// with a user's name in it, and the file's content is never in the error.
fn kind(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "no such file".to_owned(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_owned(),
        std::io::ErrorKind::InvalidData => format!("the file is longer than {} KiB", MAX_PEM_BYTES / 1024),
        other => other.to_string(),
    }
}

#[cfg(test)]
#[path = "server_tls_tests.rs"]
mod tests;
