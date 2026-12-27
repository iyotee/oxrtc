//! What a Tapo or Vigi camera expects as the Digest `username`/`password`
//! and as the Key-Exchange `username`/`password` (two independent
//! derivations from the same URL credentials; go2rtc's `pkg/tapo/client.go`
//! runs them separately, once per request, and this crate matches it line
//! for line because interoperating with real firmware depends on it).
//!
//! The actual challenge-response arithmetic (HA1, HA2, the final hash) is
//! plain RFC 2617/7616 Digest and is left to `http_auth::PasswordClient`,
//! the crate `oxrtc-http-client` already uses for it; only the Tapo/Vigi
//! password this crate feeds that client is specific to this wire.

use md5::{Digest as _, Md5};
use sha2::Sha256;

use crate::config::Brand;

/// A camera never provisioned answers with `username="none"` in its
/// Key-Exchange header and accepts this fixed password instead of a real
/// one: <https://nvd.nist.gov/vuln/detail/CVE-2022-37255>. oxrtc follows it
/// only when the camera itself announces `username="none"` - never on its
/// own initiative - and a source that takes this path is worth a warning
/// (`session::open`), not a silent connection.
pub(crate) const UNPROVISIONED_USERNAME: &str = "none";
pub(crate) const UNPROVISIONED_PASSWORD: &str = "TPL075526460603";

/// The `admin` account's password for a Tapo camera whose URL carries the
/// cloud password alone: the UPPERCASE hex of the cloud password's MD5, or
/// its SHA-256 when the challenge's `encrypt_type="3"`.
pub(crate) fn tapo_cloud_password_hash(cloud_password: &str, sha256: bool) -> String {
    if sha256 {
        format!("{:X}", Sha256::digest(cloud_password.as_bytes()))
    } else {
        format!("{:X}", Md5::digest(cloud_password.as_bytes()))
    }
}

/// `username`/`password` to answer a Digest challenge with, derived once
/// per request from the URL's own `username`/`password`.
///
/// - Tapo, no password in the URL (the cloud-password form): `admin`, and
///   [`tapo_cloud_password_hash`] of the URL's username.
/// - Vigi, `admin` with a password: [`vigi_security_encode`] of it (the
///   Digest step only - the Key-Exchange step below does not encode it).
/// - Anything else (Tapo `admin:<HASH>`, a Vigi non-admin account the
///   camera will refuse): the URL's own `username`/`password`, unchanged.
pub(crate) fn auth_credentials(brand: Brand, username: &str, password: &str, sha256_hint: bool) -> (String, String) {
    match brand {
        Brand::Tapo if password.is_empty() => ("admin".to_owned(), tapo_cloud_password_hash(username, sha256_hint)),
        Brand::Vigi if username == "admin" => (username.to_owned(), vigi_security_encode(password)),
        _ => (username.to_owned(), password.to_owned()),
    }
}

/// `username`/`password` to derive the AES key and IV from, from the
/// Key-Exchange header of the camera's answer: independent of
/// [`auth_credentials`] (a Vigi session encrypts under the plain password,
/// never the encoded one - measured against go2rtc, not a specification
/// document, because TP-Link publishes none).
///
/// `key_exchange_username` is the Key-Exchange header's own `username=`
/// value, when it has one (`"none"` is the unprovisioned-camera case).
pub(crate) fn key_credentials(
    brand: Brand,
    username: &str,
    password: &str,
    sha256_hint: bool,
    key_exchange_username: Option<&str>,
) -> (String, String) {
    if key_exchange_username == Some(UNPROVISIONED_USERNAME) {
        return (UNPROVISIONED_USERNAME.to_owned(), UNPROVISIONED_PASSWORD.to_owned());
    }
    match brand {
        Brand::Tapo if password.is_empty() => ("admin".to_owned(), tapo_cloud_password_hash(username, sha256_hint)),
        _ => (username.to_owned(), password.to_owned()),
    }
}

/// TP-Link's own obfuscation of a Vigi admin password (every Vigi camera's
/// Digest challenge accepts only this encoded form, not the plain one): for
/// each position up to the longer of the password and a fixed short key,
/// XOR the short key's byte there (187 past its end) with the password's
/// byte there (187 past its end), and read a fixed long key at that value
/// modulo its own length. The two fixed keys are TP-Link's firmware
/// constants, not original code; a Rust port is still needed because a
/// Vigi camera checks the exact bytes this produces.
pub(crate) fn vigi_security_encode(password: &str) -> String {
    const KEY_SHORT: &[u8] = b"RDpbLfCPsJZ7fiv";
    const KEY_LONG: &[u8] = b"yLwVl0zKqws7LgKPRQ84Mdt708T1qQ3Ha7xv3H7NyU84p21BriUWBU43odz3iP4rBL3cD02KZciXTysVXiV8ngg6vL48rPJyAUw0HurW20xqxv9aYb4M9wK1Ae0wlro510qXeU07kV57fQMc8L6aLgMLwygtc0F10a0Dg70TOoouyFhdysuRMO51yY5ZlOZZLEal1h0t9YQW0Ko7oBwmCAHoic4HYbUyVeU3sfQ1xtXcPcf1aT303wAQhv66qzW";
    let password = password.as_bytes();
    let n = password.len().max(KEY_SHORT.len());
    let short_at = KEY_SHORT.iter().copied().map(Some).chain(std::iter::repeat(None));
    let password_at = password.iter().copied().map(Some).chain(std::iter::repeat(None));
    short_at
        .zip(password_at)
        .take(n)
        .map(|(short, pass)| {
            let c1 = u32::from(short.unwrap_or(187));
            let c2 = u32::from(pass.unwrap_or(187));
            let index = ((c1 ^ c2) as usize) % KEY_LONG.len();
            char::from(KEY_LONG.get(index).copied().unwrap_or(b'?'))
        })
        .collect()
}

#[cfg(test)]
#[path = "digest_tests.rs"]
mod tests;
