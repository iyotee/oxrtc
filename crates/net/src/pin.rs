//! A pinned certificate (`#fingerprint=sha256:...` on an `rtsps` or `https`
//! source; MediaMTX's `sourceFingerprint`): the connection goes through when
//! the SHA-256 digest of the server's own certificate is the one the source
//! names, whoever signed it and whatever name it holds - a camera's
//! self-signed certificate is the case it is for.
//!
//! The digest is of the certificate the server sends, which anyone can read:
//! so the handshake's signatures are checked here as well (they prove the peer
//! holds the key of that certificate), where `#insecure` takes them on faith.
//! A camera whose key rustls refuses to verify a signature of (a 1024-bit RSA
//! key) cannot be pinned; it is still read with `#insecure`.

use std::sync::{Arc, Mutex, PoisonError};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::hash::Hash;
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};

/// The SHA-256 digest of `certificate` (its DER), by the TLS provider's own
/// hash (that of TLS 1.3's AES-128-GCM suite). `None` only if the provider has
/// no such suite, in which case nothing matches a pin.
pub(crate) fn digest(certificate: &[u8]) -> Option<[u8; 32]> {
    let suite = rustls::crypto::aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256.tls13()?;
    let hash: &dyn Hash = suite.common.hash_provider;
    let mut out = [0u8; 32];
    let digest = hash.hash(certificate);
    if digest.as_ref().len() != out.len() {
        return None;
    }
    out.copy_from_slice(digest.as_ref());
    Some(out)
}

/// What `digest` is written as: `sha256:` and 64 lower-case hexadecimal digits.
pub(crate) fn written(digest: &[u8; 32]) -> String {
    let mut out = String::with_capacity(71);
    out.push_str("sha256:");
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
#[path = "pin_tests.rs"]
mod tests;

/// Takes the one certificate whose digest is `pin`.
#[derive(Debug)]
pub(crate) struct Pinned {
    pin: [u8; 32],
    provider: Arc<CryptoProvider>,
    /// The digest of the certificate the server last sent, for the operator.
    seen: Mutex<Option<[u8; 32]>>,
}

impl Pinned {
    pub(crate) fn new(pin: [u8; 32], provider: Arc<CryptoProvider>) -> Self {
        Self { pin, provider, seen: Mutex::new(None) }
    }

    /// The digest of the certificate the server sent, once it has sent one.
    pub(crate) fn seen(&self) -> Option<[u8; 32]> {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn pin(&self) -> &[u8; 32] {
        &self.pin
    }
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let seen = digest(end_entity);
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = seen;
        if seen == Some(self.pin) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}
