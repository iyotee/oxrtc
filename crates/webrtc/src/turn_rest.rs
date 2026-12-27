//! TURN REST credentials: `username: AUTH_SECRET` in `webrtc.ice_servers`
//! (D162).
//!
//! A TURN server run with a shared secret (coturn's `use-auth-secret`, the
//! scheme of draft-uberti-behave-turn-rest) accepts a user name that is a
//! Unix expiry time, then `:`, then anything, with the password the base64
//! of the HMAC-SHA1 of that user name under the secret. The secret never
//! travels and a credential that leaks stops working at its expiry.
//!
//! MediaMTX 1.21.3 builds the pair the same way for each session
//! (`generateICEServers`): the expiry is 24 hours ahead and the rest of the
//! user name is 20 random characters of `a-z0-9`. oxrtc's TURN allocations
//! outlive a session (they are shared, and a viewer keeps the address it was
//! offered), so the pair is made for an allocation and replaced half-way:
//! see `servers.rs` (`IceServers::rotate`).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::stun::Hmac;
use crate::turn::Credentials;

/// The user name that asks for a generated pair; the entry's `credential`
/// is the shared secret.
pub(crate) const AUTH_SECRET: &str = "AUTH_SECRET";
/// How long a generated pair is good for (MediaMTX's `turnSecretExpiration`).
pub(crate) const LIFETIME: Duration = Duration::from_secs(24 * 3600);
/// A pair with less than this left is replaced by a new one.
pub(crate) const RENEW_WITHIN: Duration = Duration::from_secs(12 * 3600);
/// Random characters after the expiry (MediaMTX's `randomTurnUser`).
const RANDOM_LEN: usize = 20;
const CHARSET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz1234567890";

/// The HMAC-SHA1 of the TLS-free crypto provider the sessions use.
fn hmac() -> Hmac {
    str0m::crypto::from_feature_flags().sha1_hmac_provider
}

/// Seconds since the Unix epoch.
pub(crate) fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Twenty characters of `a-z0-9`, each drawn without bias (a byte at or
/// past 252, the last multiple of 36, is thrown away). `None` when the
/// system's random source fails.
pub(crate) fn random_chars(fill: &mut dyn FnMut(&mut [u8]) -> bool) -> Option<String> {
    let mut out = String::with_capacity(RANDOM_LEN);
    let mut bytes = [0u8; 2 * RANDOM_LEN];
    while out.len() < RANDOM_LEN {
        if !fill(&mut bytes) {
            return None;
        }
        for &byte in &bytes {
            if byte < 252 && out.len() < RANDOM_LEN {
                out.push(char::from(CHARSET.get(usize::from(byte) % CHARSET.len()).copied().unwrap_or(b'a')));
            }
        }
    }
    Some(out)
}

/// A new pair under `secret`, valid until `expires`.
pub(crate) fn mint(secret: &str, expires: u64, random: &str) -> Credentials {
    let username = format!("{expires}:{random}");
    let password = password_for(secret, &username);
    Credentials { username, password }
}

/// A new pair valid for [`LIFETIME`] from `now`, with random characters of
/// the system's source.
pub(crate) fn mint_now(secret: &str, now: u64) -> Option<Credentials> {
    let random = random_chars(&mut |buffer| getrandom::fill(buffer).is_ok())?;
    Some(mint(secret, now.saturating_add(LIFETIME.as_secs()), &random))
}

/// The base64 of the HMAC-SHA1 of `username` under `secret`.
fn password_for(secret: &str, username: &str) -> String {
    base64(&hmac().sha1_hmac(secret.as_bytes(), &[username.as_bytes()]))
}

/// The expiry a generated user name carries: the digits before the first `:`.
pub(crate) fn expiry_of(username: &str) -> Option<u64> {
    let (digits, _) = username.split_once(':')?;
    if digits.is_empty() || digits.len() > 20 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Whether `credentials` were generated under `secret`, and when they
/// expire.
pub(crate) fn expiry_under(secret: &str, credentials: &Credentials) -> Option<u64> {
    let expires = expiry_of(&credentials.username)?;
    (password_for(secret, &credentials.username) == credentials.password).then_some(expires)
}

/// When a pair that expires at `expires` is due to be replaced.
pub(crate) fn renew_at(expires: u64) -> u64 {
    expires.saturating_sub(RENEW_WITHIN.as_secs())
}

/// Standard base64 with padding (RFC 4648 section 4), for the 20 bytes of an
/// HMAC-SHA1; a crate of its own for that would be the only user in this one.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let (a, b, c) = (chunk.first().copied(), chunk.get(1).copied(), chunk.get(2).copied());
        let n = (u32::from(a.unwrap_or(0)) << 16) | (u32::from(b.unwrap_or(0)) << 8) | u32::from(c.unwrap_or(0));
        let sextet = |shift: u32| char::from(ALPHABET.get(((n >> shift) & 63) as usize).copied().unwrap_or(b'A'));
        out.push(sextet(18));
        out.push(sextet(12));
        out.push(if b.is_some() { sextet(6) } else { '=' });
        out.push(if c.is_some() { sextet(0) } else { '=' });
    }
    out
}

#[cfg(test)]
#[path = "turn_rest_tests.rs"]
mod tests;
