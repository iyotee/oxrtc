//! A JWKS document (RFC 7517) read into verification keys (F20X3).
//!
//! The document comes from a server that may be wrong, slow or hostile, so it
//! is read as data under bounds, and a key is taken only when it is exactly
//! what a verifier can use:
//!
//! - at most [`MAX_DOCUMENT_BYTES`] and [`MAX_KEYS`] keys, the JSON read with
//!   the duplicate-key rule of [`super::json`] (`{"keys": ..., "keys": ...}`
//!   is ambiguous, so it is refused);
//! - `kty` RSA, EC (P-256, P-384, P-521) and OKP (Ed25519); `oct` only when the
//!   source is trusted for a secret (a local file, or an `https` source with a
//!   pinned certificate: a secret must not come over a channel anyone can
//!   read);
//! - `use` other than `sig` and `key_ops` without `verify` mean the key is not
//!   for verifying: skipped, not an error; `x5c` and the other members are
//!   ignored; a JWK that carries a private member (`d`, `p`, `q`...) is
//!   skipped by name, as a private PEM is refused;
//! - an `alg` that names another family than the key's (an RSA key that says
//!   `HS256`) is skipped: the key fixes its family, the label cannot move it.
//!
//! A key that is skipped is counted with its reason (never its material), so
//! `GET /api/auth` can say why a key the operator expected is not in use. A
//! document with no usable key at all is refused as a whole, so that a refresh
//! that returns an empty set never replaces keys that work.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value};

use super::alg::{Algorithm, Curve};
use super::json::{self, JsonError};
use super::key::{Key, KeyError};

/// The largest document read, in bytes (MediaMTX's `maxInboundBodySize`).
pub const MAX_DOCUMENT_BYTES: usize = 128 * 1024;
/// The most keys a document may hold.
pub const MAX_KEYS: usize = super::MAX_KEYS;
/// The longest `kid` taken, in bytes: a token's header is bounded by 1 KiB and
/// a longer name could never be asked for sensibly.
pub const MAX_KID_BYTES: usize = 256;

/// Why a key of the document is not in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Skip {
    /// `use` is not `sig`.
    #[error("the key is for encryption (use is not sig)")]
    Encryption,
    /// `key_ops` does not hold `verify`.
    #[error("key_ops does not allow verify")]
    NotForVerify,
    /// A `kty` or `crv` this verifier does not read.
    #[error("a key type or curve that is not supported")]
    Unsupported,
    /// A member of the wrong type, undecodable or of the wrong length.
    #[error("the key is malformed")]
    Malformed,
    /// An RSA key outside 2048 to 8192 bits, or with a bad exponent.
    #[error("the RSA key's size or exponent is refused")]
    Rsa,
    /// A shared secret under 32 bytes.
    #[error("the shared secret is too short")]
    ShortSecret,
    /// A shared secret in a document that came over an unpinned channel.
    #[error("a shared secret from a source that is neither a file nor a pinned https server")]
    SecretFromOpenSource,
    /// The JWK holds private members.
    #[error("the key carries private material")]
    Private,
    /// `alg` names another kind of key, or an algorithm that is not a signature.
    #[error("alg does not match the key")]
    AlgorithmMismatch,
}

/// A key of the document that was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// Position in `keys`.
    pub index: usize,
    /// Its `kid`, when it has a short one.
    pub kid: Option<String>,
    /// Why.
    pub reason: Skip,
}

/// What a document yielded.
#[derive(Debug)]
pub struct Parsed {
    /// The keys taken, in document order.
    pub keys: Vec<Key>,
    /// The keys not taken.
    pub skipped: Vec<Skipped>,
}

/// Why a document is refused as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JwksError {
    /// More than [`MAX_DOCUMENT_BYTES`].
    #[error("the JWKS is longer than {MAX_DOCUMENT_BYTES} bytes")]
    TooLarge,
    /// Not JSON, or not an object.
    #[error("the JWKS is not a JSON object")]
    NotJson,
    /// An object repeats a key.
    #[error("the JWKS repeats a member")]
    DuplicateMember,
    /// No `keys` array.
    #[error("the JWKS has no keys array")]
    NoKeysMember,
    /// More than [`MAX_KEYS`] keys.
    #[error("the JWKS holds more than {MAX_KEYS} keys")]
    TooManyKeys,
    /// Every key was skipped (or there were none).
    #[error("the JWKS holds no key this verifier can use")]
    NoUsableKey,
}

/// Reads `bytes` as a JWKS. `allow_secret` says whether an `oct` key may be
/// taken (see the module's rules).
pub fn parse(bytes: &[u8], allow_secret: bool) -> Result<Parsed, JwksError> {
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(JwksError::TooLarge);
    }
    let document = json::parse_object(bytes).map_err(|error| match error {
        JsonError::DuplicateKey => JwksError::DuplicateMember,
        JsonError::Invalid => JwksError::NotJson,
    })?;
    let Some(Value::Array(entries)) = document.get("keys") else {
        return Err(JwksError::NoKeysMember);
    };
    if entries.len() > MAX_KEYS {
        return Err(JwksError::TooManyKeys);
    }
    let mut parsed = Parsed { keys: Vec::new(), skipped: Vec::new() };
    for (index, entry) in entries.iter().enumerate() {
        let (kid, outcome) = match entry {
            Value::Object(object) => (short_kid(object), read_key(object, allow_secret)),
            _ => (None, Err(Skip::Malformed)),
        };
        match outcome {
            Ok(key) => parsed.keys.push(match kid {
                Some(kid) => key.with_kid(kid),
                None => key,
            }),
            Err(reason) => parsed.skipped.push(Skipped { index, kid, reason }),
        }
    }
    if parsed.keys.is_empty() {
        return Err(JwksError::NoUsableKey);
    }
    Ok(parsed)
}

fn short_kid(object: &Map<String, Value>) -> Option<String> {
    match object.get("kid") {
        Some(Value::String(kid)) if kid.len() <= MAX_KID_BYTES => Some(kid.clone()),
        _ => None,
    }
}

fn read_key(object: &Map<String, Value>, allow_secret: bool) -> Result<Key, Skip> {
    if object.get("kid").is_some_and(|kid| !matches!(kid, Value::String(text) if text.len() <= MAX_KID_BYTES)) {
        return Err(Skip::Malformed);
    }
    match object.get("use") {
        None => {}
        Some(Value::String(usage)) if usage == "sig" => {}
        Some(Value::String(_)) => return Err(Skip::Encryption),
        Some(_) => return Err(Skip::Malformed),
    }
    match object.get("key_ops") {
        None => {}
        Some(Value::Array(operations)) => {
            if !operations.iter().any(|operation| operation.as_str() == Some("verify")) {
                return Err(Skip::NotForVerify);
            }
        }
        Some(_) => return Err(Skip::Malformed),
    }
    let kty = member(object, "kty")?.ok_or(Skip::Malformed)?;
    let secret_kind = kty == "oct";
    // private members of the asymmetric kinds; `oct`'s `k` is its public form here
    if !secret_kind && ["d", "p", "q", "dp", "dq", "qi", "oth"].iter().any(|name| object.contains_key(*name)) {
        return Err(Skip::Private);
    }
    let key = match kty {
        "RSA" => {
            let modulus = binary(object, "n", 1100)?;
            let exponent = binary(object, "e", 16)?;
            Key::from_rsa(&modulus, &exponent).map_err(|error| match error {
                KeyError::RsaSize(_) | KeyError::RsaExponent => Skip::Rsa,
                _ => Skip::Malformed,
            })?
        }
        "EC" => {
            let curve = Curve::parse(member(object, "crv")?.ok_or(Skip::Malformed)?).ok_or(Skip::Unsupported)?;
            Key::from_ec(curve, &binary(object, "x", 100)?, &binary(object, "y", 100)?).map_err(|_| Skip::Malformed)?
        }
        "OKP" => {
            if member(object, "crv")? != Some("Ed25519") {
                return Err(Skip::Unsupported);
            }
            Key::from_ed25519(&binary(object, "x", 64)?).map_err(|_| Skip::Malformed)?
        }
        "oct" => {
            if !allow_secret {
                return Err(Skip::SecretFromOpenSource);
            }
            Key::from_secret(&binary(object, "k", 1400)?).map_err(|_| Skip::ShortSecret)?
        }
        _ => return Err(Skip::Unsupported),
    };
    if let Some(label) = member(object, "alg")? {
        match Algorithm::parse(label) {
            Some(algorithm) if algorithm.family() == key.family() => {}
            _ => return Err(Skip::AlgorithmMismatch),
        }
    }
    Ok(key)
}

/// A member that is a string, `None` when absent, malformed when anything else.
fn member<'a>(object: &'a Map<String, Value>, name: &str) -> Result<Option<&'a str>, Skip> {
    match object.get(name) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(Skip::Malformed),
    }
}

/// A member holding canonical unpadded base64url of at most `max_chars`.
fn binary(object: &Map<String, Value>, name: &str, max_chars: usize) -> Result<Vec<u8>, Skip> {
    let text = member(object, name)?.ok_or(Skip::Malformed)?;
    if text.is_empty() || text.len() > max_chars {
        return Err(Skip::Malformed);
    }
    URL_SAFE_NO_PAD.decode(text.as_bytes()).map_err(|_| Skip::Malformed)
}

#[cfg(test)]
#[path = "jwks_tests.rs"]
mod tests;
