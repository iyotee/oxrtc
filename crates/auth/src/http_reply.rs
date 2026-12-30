//! What the backend's answer means (F20X4): the status and the body to allow,
//! deny or unavailable. Pure, so every rule is tested without a server and
//! fuzzed (`auth_backend_reply`).
//!
//! MediaMTX 1.21.3 reads a 2xx body for `expireAt` and ignores one it cannot
//! parse, although its documentation says it denies (measured,
//! `scripts/auth_backend_mtx.py`). oxrtc follows the documentation: a body that
//! is not empty, `null` or a JSON object with a readable, future `expireAt`
//! refuses the request.

use std::time::SystemTime;

use serde_json::Value;

use crate::jwt::json;

/// The most body bytes read from the backend (MediaMTX's 128 KiB).
pub const MAX_REPLY_BYTES: usize = 128 * 1024;
/// The longest `user` taken from an answer.
pub const MAX_REPLY_USER: usize = 128;
/// The most of a refusal's body quoted in the log.
const EXCERPT_BYTES: usize = 200;

/// The verdict of one answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Let through.
    Allow {
        /// The session ends then (`expireAt`).
        expires_at: Option<SystemTime>,
        /// The name the backend gave the client (oxrtc's `user`): it shows in
        /// logs and consumer lists.
        user: Option<String>,
    },
    /// Refused, and why, in words safe to log.
    Deny(&'static str),
    /// Refused because `expireAt` is not in the future.
    Expired,
    /// The backend could not decide (5xx).
    Unavailable,
}

/// Reads an answer of `status` with `body`, at the time `now`.
pub fn read(status: u16, body: &[u8], now: SystemTime) -> Verdict {
    match status {
        200..=299 => read_allowed(body, now),
        500..=599 => Verdict::Unavailable,
        _ => Verdict::Deny("status"),
    }
}

fn read_allowed(body: &[u8], now: SystemTime) -> Verdict {
    if body.len() > MAX_REPLY_BYTES {
        return Verdict::Deny("the body is longer than 128 KiB");
    }
    let body = body.trim_ascii();
    if body.is_empty() {
        return Verdict::Allow { expires_at: None, user: None };
    }
    let map = match json::parse(body) {
        Ok(Value::Object(map)) => map,
        Ok(Value::Null) => return Verdict::Allow { expires_at: None, user: None },
        Ok(_) => return Verdict::Deny("the body is not a JSON object"),
        Err(_) => return Verdict::Deny("the body is not JSON"),
    };
    let mut expires_at = None;
    // Go matches a JSON key to a field whatever its case, so a MediaMTX backend
    // may send `expireat`: it has to end the session here too. With two
    // spellings the earlier end wins.
    for (_, value) in map.iter().filter(|(key, _)| key.eq_ignore_ascii_case("expireAt")) {
        let at = match value {
            Value::Null => continue,
            Value::String(text) => match text.parse::<jiff::Timestamp>() {
                Ok(at) => SystemTime::from(at),
                Err(_) => return Verdict::Deny("expireAt is not an RFC 3339 time"),
            },
            _ => return Verdict::Deny("expireAt is not text"),
        };
        if at <= now {
            return Verdict::Expired;
        }
        expires_at = Some(expires_at.map_or(at, |held: SystemTime| held.min(at)));
    }
    let user = map.get("user").and_then(Value::as_str).map(printable).filter(|user| !user.is_empty());
    Verdict::Allow { expires_at, user }
}

/// A name fit for a log line and a list: no control character, bounded.
fn printable(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(MAX_REPLY_USER).collect()
}

/// The start of a refusal's `body` for the log, or nothing at all when the body
/// repeats one of `secrets` (a backend that echoes the question would put the
/// client's password in the log). The secrets are looked for as they are and as
/// JSON writes them, in the whole body, before it is cut.
pub fn excerpt<'a>(body: &[u8], secrets: impl Iterator<Item = &'a str>) -> String {
    let text = String::from_utf8_lossy(body);
    let mut out = String::new();
    for c in text.trim().chars() {
        if out.len() + c.len_utf8() > EXCERPT_BYTES {
            break;
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    for secret in secrets.filter(|secret| !secret.is_empty()) {
        let escaped = serde_json::to_string(secret).unwrap_or_default();
        let escaped = escaped.get(1..escaped.len().saturating_sub(1)).unwrap_or_default();
        // the line as it would be written too: a control character becomes a space there
        if text.contains(secret) || out.contains(secret) || (!escaped.is_empty() && text.contains(escaped)) {
            return "(the body repeats a credential and is not quoted)".to_owned();
        }
    }
    out
}

#[cfg(test)]
#[path = "http_reply_tests.rs"]
mod tests;
