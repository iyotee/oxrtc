//! Standard Webhooks signatures (<https://www.standardwebhooks.com>): the
//! receiver has a library in every language.
//!
//! `webhook-signature` is `v1,<base64 of HMAC-SHA256(key, "<id>.<timestamp>.<body>")>`,
//! one per secret, separated by spaces: two secrets during a rotation, the
//! current one first. The HMAC is aws-lc-rs's, already linked through rustls.

use aws_lc_rs::hmac;

use crate::secret::Secret;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
#[must_use]
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let word = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                let index = usize::try_from((word >> shift) & 63).unwrap_or(0);
                out.push(char::from(ALPHABET.get(index).copied().unwrap_or(b'A')));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `v1,<signature>` of one message under one secret.
#[must_use]
pub fn sign(secret: &Secret, id: &str, timestamp_secs: u64, body: &[u8]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.key());
    let mut context = hmac::Context::with_key(&key);
    context.update(id.as_bytes());
    context.update(b".");
    context.update(timestamp_secs.to_string().as_bytes());
    context.update(b".");
    context.update(body);
    format!("v1,{}", base64_encode(context.sign().as_ref()))
}

/// The value of `webhook-signature`: one signature per secret, the current
/// secret first. `None` with no secret: the request is then sent unsigned,
/// as MediaMTX's `curl` sends it.
#[must_use]
pub fn signature_header(secrets: &[Secret], id: &str, timestamp_secs: u64, body: &[u8]) -> Option<String> {
    if secrets.is_empty() {
        return None;
    }
    Some(secrets.iter().map(|s| sign(s, id, timestamp_secs, body)).collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
#[path = "sign_tests.rs"]
mod tests;
