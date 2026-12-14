//! Making the lines [`crate::credential::Secret::parse`] reads (what `oxrtc auth
//! hash` prints), and the Digest keys.
//!
//! Argon2id is made at the OWASP floor by default (19 MiB, two passes, one lane);
//! bcrypt at cost 12; salts come from the operating system's randomness.

use argon2::password_hash::{PasswordHasher, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine as _;
use md5::Md5;
use sha2::{Digest, Sha256};

use crate::credential::{Argon2Cost, MAX_SECRET_BYTES, Options, Secret};

/// The Digest realm: a `ha1:` key is the hash of `user:oxrtc:password`.
pub const REALM: &str = "oxrtc";

/// Argon2 memory of a new hash, KiB (OWASP's floor: 19 MiB).
pub const DEFAULT_ARGON2_MEMORY_KIB: u32 = 19 * 1024;
/// Argon2 passes of a new hash.
pub const DEFAULT_ARGON2_PASSES: u32 = 2;
/// Argon2 lanes of a new hash.
pub const DEFAULT_ARGON2_LANES: u32 = 1;
/// bcrypt cost of a new hash.
pub const DEFAULT_BCRYPT_COST: u32 = 12;

/// Which hash a Digest key is made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ha1Algorithm {
    /// MD5, RFC 2617's and every RTSP camera's.
    Md5,
    /// SHA-256, RFC 7616's.
    Sha256,
}

impl Ha1Algorithm {
    /// The key's length in bytes: 16 or 32.
    pub fn len(self) -> usize {
        match self {
            Self::Md5 => 16,
            Self::Sha256 => 32,
        }
    }

    /// Always false: a key has bytes (clippy asks for it beside `len`).
    pub fn is_empty(self) -> bool {
        false
    }

    /// `hash(user:realm:password)`, the Digest key of RFC 7616 3.4.2 without
    /// the session variant.
    pub fn key(self, user: &str, realm: &str, password: &[u8]) -> Vec<u8> {
        let head = [user.as_bytes(), b":", realm.as_bytes(), b":"];
        match self {
            Self::Md5 => {
                let mut hash = Md5::new();
                head.iter().for_each(|part| hash.update(part));
                hash.update(password);
                hash.finalize().to_vec()
            }
            Self::Sha256 => {
                let mut hash = Sha256::new();
                head.iter().for_each(|part| hash.update(part));
                hash.update(password);
                hash.finalize().to_vec()
            }
        }
    }
}

/// Why a line could not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HashError {
    /// The password is empty, longer than 1024 bytes or has a control character.
    #[error("the password is empty, longer than {MAX_SECRET_BYTES} bytes or has a control character")]
    BadPassword,
    /// A Digest key needs a user name: 1 to 256 bytes, no ':' and no control character.
    #[error("the user name is empty, longer than 256 bytes, or has a ':' or a control character")]
    BadUser,
    /// Argon2 parameters the algorithm or the limits refuse.
    #[error(
        "the Argon2 parameters are not accepted (memory at least 8 KiB a lane, passes and lanes at least 1, within the limits)"
    )]
    BadArgon2Params,
    /// bcrypt cost outside 4 to the limit.
    #[error("the bcrypt cost is not 4 to the limit")]
    BadBcryptCost,
    /// The operating system gave no randomness.
    #[error("no randomness from the operating system")]
    NoRandom,
}

/// Fills `N` bytes from the operating system.
fn random<const N: usize>() -> Result<[u8; N], HashError> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|_| HashError::NoRandom)?;
    Ok(bytes)
}

fn check_password(password: &str) -> Result<(), HashError> {
    if password.is_empty() || password.len() > MAX_SECRET_BYTES || password.chars().any(char::is_control) {
        return Err(HashError::BadPassword);
    }
    Ok(())
}

/// The line for MediaMTX's unsalted SHA-256: `sha256:<base64>`.
pub fn sha256_line(password: &str) -> Result<String, HashError> {
    check_password(password)?;
    let digest = Sha256::digest(password.as_bytes());
    Ok(format!("sha256:{}", base64::engine::general_purpose::STANDARD.encode(digest)))
}

/// An Argon2id line, `argon2:$argon2id$v=19$m=..,t=..,p=..$salt$hash`, within `options`.
pub fn argon2id_line(password: &str, cost: Argon2Cost, options: &Options) -> Result<String, HashError> {
    check_password(password)?;
    if cost.memory_kib > options.argon2_max_memory_kib
        || cost.passes > options.argon2_max_passes
        || cost.lanes > options.argon2_max_lanes
    {
        return Err(HashError::BadArgon2Params);
    }
    let params =
        Params::new(cost.memory_kib, cost.passes, cost.lanes, Some(32)).map_err(|_| HashError::BadArgon2Params)?;
    let salt = SaltString::encode_b64(&random::<16>()?).map_err(|_| HashError::NoRandom)?;
    let hash = Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| HashError::BadArgon2Params)?;
    Ok(format!("argon2:{hash}"))
}

/// A bcrypt line, `bcrypt:$2y$NN$...`, of cost `cost` (4 to `options.bcrypt_max_cost`).
pub fn bcrypt_line(password: &str, cost: u32, options: &Options) -> Result<String, HashError> {
    check_password(password)?;
    if !(4..=options.bcrypt_max_cost.min(31)).contains(&cost) {
        return Err(HashError::BadBcryptCost);
    }
    let parts = bcrypt::hash_with_salt(password, cost, random::<16>()?).map_err(|_| HashError::BadBcryptCost)?;
    Ok(format!("bcrypt:{}", parts.format_for_version(bcrypt::Version::TwoY)))
}

/// A Digest key line, `ha1:<hex>` or `ha1-sha256:<hex>`, for `user` at [`REALM`].
pub fn ha1_line(user: &str, password: &str, algorithm: Ha1Algorithm) -> Result<String, HashError> {
    check_password(password)?;
    if user.is_empty() || user.len() > 256 || user.chars().any(|c| c == ':' || c.is_control()) {
        return Err(HashError::BadUser);
    }
    let prefix = match algorithm {
        Ha1Algorithm::Md5 => "ha1",
        Ha1Algorithm::Sha256 => "ha1-sha256",
    };
    Ok(format!("{prefix}:{}", hex_encode(&algorithm.key(user, REALM, password.as_bytes()))))
}

/// A secret of the same kind and work factor as `like`, for a password nobody
/// knows: what an unknown user is checked against so that it costs what a
/// known one does (3.6 rule 4). `None` for a secret with no work factor.
pub fn dummy_like(like: &Secret, options: &Options) -> Option<Secret> {
    let password = hex_encode(&random::<16>().ok()?);
    let line = match like {
        Secret::Argon2 { cost, .. } => argon2id_line(&password, *cost, options).ok()?,
        Secret::Bcrypt { cost, .. } => bcrypt_line(&password, *cost, options).ok()?,
        _ => return None,
    };
    Secret::parse_text(&line, options).ok()
}

/// Lower-case hex of `bytes`.
pub fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for &byte in bytes {
        out.push(char::from(DIGITS.get(usize::from(byte >> 4)).copied().unwrap_or(b'0')));
        out.push(char::from(DIGITS.get(usize::from(byte & 15)).copied().unwrap_or(b'0')));
    }
    out
}

/// The bytes of a hex text of either case; `None` for an odd length or a
/// character that is no hex digit.
pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let digit = |b: u8| char::from(b).to_digit(16).and_then(|d| u8::try_from(d).ok());
    text.as_bytes().chunks(2).map(|pair| Some(digit(*pair.first()?)? << 4 | digit(*pair.get(1)?)?)).collect()
}

#[cfg(test)]
#[path = "hashing_tests.rs"]
mod tests;
