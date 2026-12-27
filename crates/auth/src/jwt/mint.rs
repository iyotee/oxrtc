//! Tokens for tests and for the fuzz harness: written and signed here, so that
//! a test can say exactly which claims a token carries and a harness can mutate
//! a token that is valid to begin with. Not part of a server build.

use aws_lc_rs::hmac;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The base64url (no padding) text of `bytes`.
pub fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// `header.payload` from the JSON texts, without a signature.
pub fn signing_input(header: &str, payload: &str) -> String {
    format!("{}.{}", b64(header.as_bytes()), b64(payload.as_bytes()))
}

/// A token signed with HMAC-SHA-256 under `secret`.
pub fn hs256(secret: &[u8], header: &str, payload: &str) -> String {
    let input = signing_input(header, payload);
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret), input.as_bytes());
    format!("{input}.{}", b64(tag.as_ref()))
}

/// A fresh Ed25519 key pair: the public key's 32 bytes and a signer.
pub struct Ed25519 {
    pair: Ed25519KeyPair,
}

impl Ed25519 {
    /// A new random key pair.
    #[allow(clippy::expect_used)]
    pub fn generate() -> Self {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).expect("the system random source works");
        Self { pair: Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("a generated key parses") }
    }

    /// The public key's 32 bytes.
    pub fn public(&self) -> Vec<u8> {
        self.pair.public_key().as_ref().to_vec()
    }

    /// A token signed with this key (`EdDSA`).
    pub fn token(&self, header: &str, payload: &str) -> String {
        let input = signing_input(header, payload);
        format!("{input}.{}", b64(self.pair.sign(input.as_bytes()).as_ref()))
    }
}
