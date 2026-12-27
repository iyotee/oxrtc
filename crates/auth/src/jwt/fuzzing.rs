//! The harness of the `jwt_token` fuzz target and its proptest twins.
//!
//! Two shapes of input against one fixed key set (an RSA key, a P-256 key, an
//! Ed25519 key and a shared secret, all four allowed):
//!
//! - bytes read as a token: any refusal is fine, an acceptance is a break (no
//!   input of this kind has a signature it could have made), and the work is
//!   bounded by the 16 KiB cap;
//! - a valid HS256 token with one byte changed (the input says which byte and
//!   how): the mutated token must be refused.

use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::alg::Algorithm;
use super::mint;
use super::{Config, Key, Verifier};

const SECRET: &[u8] = b"a shared secret of at least 32 bytes, for the fuzz harness";
const HEADER: &str = r#"{"alg":"HS256","typ":"JWT"}"#;
const PAYLOAD: &str = r#"{"sub":"fuzz","exp":4102444800,"oxrtc_permissions":[{"action":"read","path":""}]}"#;

fn keys() -> &'static [Key] {
    static KEYS: OnceLock<Vec<Key>> = OnceLock::new();
    KEYS.get_or_init(|| {
        // keys whose private halves nobody holds (the corpus's keys sign the seeds, which must not verify)
        let mut keys = Key::from_pem(include_str!("../../tests/fixtures/jwt/fuzz_rsa2048.pem")).unwrap_or_default();
        keys.extend(Key::from_pem(include_str!("../../tests/fixtures/jwt/fuzz_p256.pem")).unwrap_or_default());
        keys.extend(Key::from_ed25519(&[7; 32]));
        keys.extend(Key::from_secret(SECRET));
        keys
    })
}

fn verifier() -> Verifier {
    let mut config = Config::default();
    config.algorithms.extend([
        Algorithm::Hs256,
        Algorithm::Hs384,
        Algorithm::Hs512,
        Algorithm::Es384,
        Algorithm::Rs512,
    ]);
    // `Verifier::new` fails only on a key no algorithm uses, which `keys()` cannot hold
    Verifier::new(config, keys().to_vec()).unwrap_or_else(|_| unreachable!("the harness's keys all have an algorithm"))
}

fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// Runs `data` as bytes read as a token, then as a mutation of a valid one.
/// Returns what broke an invariant.
pub fn token(data: &[u8]) -> Result<(), String> {
    let verifier = verifier();
    let as_text = String::from_utf8_lossy(data);
    if verifier.verify(&as_text, now()).is_ok() {
        return Err("a token made of arbitrary bytes was accepted".into());
    }

    let original = mint::hs256(SECRET, HEADER, PAYLOAD);
    if verifier.verify(&original, now()).is_err() {
        return Err("the harness's own valid token was refused".into());
    }
    let (position, change) = match data {
        [high, low, change, ..] => (usize::from(*high) << 8 | usize::from(*low), *change),
        _ => return Ok(()),
    };
    if change == 0 {
        return Ok(());
    }
    let mut bytes = original.clone().into_bytes();
    let at = position % bytes.len();
    if let Some(byte) = bytes.get_mut(at) {
        *byte ^= change;
    }
    let mutated = String::from_utf8_lossy(&bytes).into_owned();
    if mutated != original && verifier.verify(&mutated, now()).is_ok() {
        return Err(format!("a token with byte {at} changed was accepted"));
    }
    Ok(())
}

/// Runs `data` as a JWKS document (read from an open source, then from a
/// trusted one) and as a discovery document. Returns what broke an invariant:
/// a shared secret taken from an open source, more keys than the bound, a
/// `kid` longer than the bound, a `jwks_uri` that is not on the issuer's
/// origin.
pub fn jwks_doc(data: &[u8]) -> Result<(), String> {
    use super::discovery::{Origin, jwks_uri};
    use super::jwks::{MAX_KEYS, MAX_KID_BYTES, parse};

    if let Ok(parsed) = parse(data, false)
        && parsed.keys.iter().any(|key| key.family() == super::Family::Hmac)
    {
        return Err("a shared secret was taken from an open source".into());
    }
    if let Ok(parsed) = parse(data, true) {
        if parsed.keys.is_empty() || parsed.keys.len() + parsed.skipped.len() > MAX_KEYS {
            return Err("a document gave no key or more than the bound".into());
        }
        if parsed.keys.iter().any(|key| key.kid().is_some_and(|kid| kid.len() > MAX_KID_BYTES)) {
            return Err("a kid longer than the bound was taken".into());
        }
    }
    let issuer = "https://idp.example/realms/main";
    if let Ok(uri) = jwks_uri(data, issuer)
        && Origin::of(&uri).ok() != Origin::of(issuer).ok()
    {
        return Err("a jwks_uri on another origin was taken".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
