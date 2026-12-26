//! A signing secret: Standard Webhooks' `whsec_<base64>`, or a raw text.
//!
//! The value comes from the environment (`secret_env`), never from the file,
//! and is never printed: `Debug` says only that it is there.

use std::fmt;

use thiserror::Error;

/// Shortest key, in bytes (a raw secret or a decoded `whsec_` one).
pub const MIN_SECRET_BYTES: usize = 16;
/// Longest key, in bytes.
pub const MAX_SECRET_BYTES: usize = 256;

/// Why a secret was refused. The text never holds the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SecretError {
    /// `whsec_` followed by something that is not base64.
    #[error("not base64 after `whsec_`")]
    NotBase64,
    /// Fewer than [`MIN_SECRET_BYTES`] bytes.
    #[error("shorter than {MIN_SECRET_BYTES} bytes")]
    TooShort,
    /// More than [`MAX_SECRET_BYTES`] bytes.
    #[error("longer than {MAX_SECRET_BYTES} bytes")]
    TooLong,
}

/// The key of an HMAC.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret {
    key: Vec<u8>,
}

impl Secret {
    /// Reads `whsec_<base64>` (the key is the decoded bytes) or any other text
    /// (the key is its bytes). Surrounding whitespace, which an environment
    /// file easily adds, is not part of it.
    ///
    /// # Errors
    /// See [`SecretError`].
    pub fn parse(text: &str) -> Result<Self, SecretError> {
        let text = text.trim();
        let key = match text.strip_prefix("whsec_") {
            Some(encoded) => base64_decode(encoded).ok_or(SecretError::NotBase64)?,
            None => text.as_bytes().to_vec(),
        };
        if key.len() < MIN_SECRET_BYTES {
            return Err(SecretError::TooShort);
        }
        if key.len() > MAX_SECRET_BYTES {
            return Err(SecretError::TooLong);
        }
        Ok(Self { key })
    }

    /// The bytes the HMAC is keyed with.
    #[must_use]
    pub fn key(&self) -> &[u8] {
        &self.key
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Standard alphabet, padding optional, no whitespace.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut have) = (0u32, 0u32);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push(u8::try_from((bits >> have) & 0xff).ok()?);
        }
    }
    // A single leftover sextet carries no whole byte: not valid base64.
    (text.len() % 4 != 1).then_some(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_whsec_secret_is_its_decoded_bytes() {
        // base64 of "0123456789abcdef0123".
        let secret = Secret::parse("whsec_MDEyMzQ1Njc4OWFiY2RlZjAxMjM=").unwrap();
        assert_eq!(secret.key(), b"0123456789abcdef0123");
        let unpadded = Secret::parse("whsec_MDEyMzQ1Njc4OWFiY2RlZjAxMjM").unwrap();
        assert_eq!(unpadded, secret);
    }

    #[test]
    fn a_raw_secret_is_its_bytes_without_the_whitespace_around_it() {
        assert_eq!(Secret::parse("  a-raw-secret-of-16+\n").unwrap().key(), b"a-raw-secret-of-16+");
    }

    #[test]
    fn a_bad_secret_is_refused_without_quoting_it() {
        assert_eq!(Secret::parse("whsec_!!!!!!!!!!!!!!!!!!!!"), Err(SecretError::NotBase64));
        assert_eq!(Secret::parse("whsec_QUJD"), Err(SecretError::TooShort));
        assert_eq!(Secret::parse("short"), Err(SecretError::TooShort));
        assert_eq!(Secret::parse(&"x".repeat(MAX_SECRET_BYTES + 1)), Err(SecretError::TooLong));
        assert_eq!(Secret::parse("whsec_A"), Err(SecretError::NotBase64));
        assert!(!format!("{:?}", Secret::parse("a-raw-secret-of-16+").unwrap()).contains("raw"));
    }
}
