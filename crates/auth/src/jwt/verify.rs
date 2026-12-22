//! The signature check, by aws-lc-rs.
//!
//! The pairing of algorithm and key is decided before any primitive runs:
//! [`check`] returns `false` when the key's family is not the algorithm's, so
//! no input reaches a verifier with a key of the wrong kind.

use aws_lc_rs::{hmac, signature};

use super::alg::{Algorithm, Curve};
use super::key::{Key, Material};

/// Whether `signature` is `algorithm`'s signature of `message` under `key`.
/// A key of another family, a signature of the wrong length (an ECDSA
/// signature in DER is 70 to 72 bytes, never the 64 of `r || s`) and a bad
/// signature all answer `false`; none of them is told apart from the others.
pub fn check(algorithm: Algorithm, key: &Key, message: &[u8], signature_bytes: &[u8]) -> bool {
    if key.family() != algorithm.family() {
        return false;
    }
    if algorithm.signature_len().is_some_and(|len| len != signature_bytes.len()) {
        return false;
    }
    match key.material() {
        Material::Rsa(pkcs1) => {
            let scheme: &'static signature::RsaParameters = match algorithm {
                Algorithm::Rs256 => &signature::RSA_PKCS1_2048_8192_SHA256,
                Algorithm::Rs384 => &signature::RSA_PKCS1_2048_8192_SHA384,
                Algorithm::Rs512 => &signature::RSA_PKCS1_2048_8192_SHA512,
                Algorithm::Ps256 => &signature::RSA_PSS_2048_8192_SHA256,
                Algorithm::Ps384 => &signature::RSA_PSS_2048_8192_SHA384,
                Algorithm::Ps512 => &signature::RSA_PSS_2048_8192_SHA512,
                _ => return false,
            };
            signature::UnparsedPublicKey::new(scheme, pkcs1).verify(message, signature_bytes).is_ok()
        }
        Material::Ec { curve, point } => {
            let scheme: &'static dyn signature::VerificationAlgorithm = match (algorithm, curve) {
                (Algorithm::Es256, Curve::P256) => &signature::ECDSA_P256_SHA256_FIXED,
                (Algorithm::Es384, Curve::P384) => &signature::ECDSA_P384_SHA384_FIXED,
                (Algorithm::Es512, Curve::P521) => &signature::ECDSA_P521_SHA512_FIXED,
                _ => return false,
            };
            signature::UnparsedPublicKey::new(scheme, point).verify(message, signature_bytes).is_ok()
        }
        Material::Ed25519(raw) => {
            algorithm == Algorithm::EdDsa
                && signature::UnparsedPublicKey::new(&signature::ED25519, raw).verify(message, signature_bytes).is_ok()
        }
        Material::Hmac(secret) => {
            let digest = match algorithm {
                Algorithm::Hs256 => hmac::HMAC_SHA256,
                Algorithm::Hs384 => hmac::HMAC_SHA384,
                Algorithm::Hs512 => hmac::HMAC_SHA512,
                _ => return false,
            };
            // constant time inside
            hmac::verify(&hmac::Key::new(digest, secret), message, signature_bytes).is_ok()
        }
    }
}
