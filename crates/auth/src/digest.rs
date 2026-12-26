//! Checking a Digest response (RFC 2617 for MD5, RFC 7616 for SHA-256).
//!
//! The listener issued the nonce and keeps count of `nc`: whether the nonce is
//! fresh is its business. What is checked here is the proof: that the client
//! knew the user's key. Only a plain password or a `ha1:` key can give it; a
//! hashed password cannot, and that user is simply not reachable by Digest
//! (MediaMTX refuses to start in that case; oxrtc does not offer Digest for
//! it).

use md5::Md5;
use oxrtc_core::auth::{DigestAlgorithm, DigestResponse};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::credential::Secret;
use crate::hashing::{Ha1Algorithm, REALM, hex_encode};

fn hash(algorithm: DigestAlgorithm, parts: &[&[u8]]) -> String {
    match algorithm {
        DigestAlgorithm::Md5 => {
            let mut state = Md5::new();
            parts.iter().for_each(|part| state.update(part));
            hex_encode(&state.finalize())
        }
        DigestAlgorithm::Sha256 => {
            let mut state = Sha256::new();
            parts.iter().for_each(|part| state.update(part));
            hex_encode(&state.finalize())
        }
    }
}

/// The `response` a client that knew `ha1` (hex) would send.
pub fn expected_response(ha1: &str, response: &DigestResponse) -> Option<String> {
    let algorithm = response.algorithm;
    let ha2 = hash(algorithm, &[response.method.as_bytes(), b":", response.uri.as_bytes()]);
    match response.qop.as_deref() {
        None => Some(hash(algorithm, &[ha1.as_bytes(), b":", response.nonce.as_bytes(), b":", ha2.as_bytes()])),
        Some("auth") => {
            let (nc, cnonce) = (response.nc.as_deref()?, response.cnonce.as_deref()?);
            Some(hash(
                algorithm,
                &[
                    ha1.as_bytes(),
                    b":",
                    response.nonce.as_bytes(),
                    b":",
                    nc.as_bytes(),
                    b":",
                    cnonce.as_bytes(),
                    b":auth:",
                    ha2.as_bytes(),
                ],
            ))
        }
        // `auth-int` hashes the body: oxrtc never offers it.
        Some(_) => None,
    }
}

/// Whether `response` proves knowledge of the key `secret` gives for its user.
/// Constant time in the response.
pub fn matches(secret: &Secret, response: &DigestResponse) -> bool {
    if response.realm != REALM {
        return false;
    }
    let algorithm = match response.algorithm {
        DigestAlgorithm::Md5 => Ha1Algorithm::Md5,
        DigestAlgorithm::Sha256 => Ha1Algorithm::Sha256,
    };
    let Some(key) = secret.digest_key(&response.username, algorithm) else { return false };
    let Some(expected) = expected_response(&hex_encode(&key), response) else { return false };
    let sent = response.response.to_ascii_lowercase();
    bool::from(expected.as_bytes().ct_eq(sent.as_bytes()))
}

/// Whether `secret` can answer a Digest challenge at all.
pub fn can_answer(secret: &Secret) -> bool {
    secret.digest_key("", Ha1Algorithm::Md5).is_some() || secret.digest_key("", Ha1Algorithm::Sha256).is_some()
}

#[cfg(test)]
#[path = "digest_tests.rs"]
mod tests;
