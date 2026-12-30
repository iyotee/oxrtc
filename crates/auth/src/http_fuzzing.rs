//! The harness of the `auth_backend_reply` fuzz target (F20X4) and its proptest
//! twins: what a backend may answer, and a client's query string.
//!
//! The input is two bytes of status, then a credential of the request, a NUL,
//! and the answer's body.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::http_payload::query_pairs;
use crate::http_reply::{MAX_REPLY_USER, Verdict, excerpt, read};

/// 2026-01-01T00:00:00Z: the harness reads no clock.
fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_767_225_600)
}

/// Returns what broke an invariant: an allow without a 2xx, a session that ends
/// in the past, a name unfit for a log, a log excerpt that is unbounded or
/// repeats the credential.
pub fn backend_reply(data: &[u8]) -> Result<(), String> {
    let (status, rest) = match data {
        [high, low, rest @ ..] => (u16::from_be_bytes([*high, *low]) % 700, rest),
        _ => return Ok(()),
    };
    let at = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    let secret = String::from_utf8_lossy(rest.get(..at).unwrap_or_default()).into_owned();
    let body = rest.get(at + 1..).unwrap_or_default();
    let _ = query_pairs(&secret);
    match read(status, body, now()) {
        Verdict::Allow { expires_at, user } => {
            if !(200..300).contains(&status) {
                return Err(format!("status {status} allows"));
            }
            if expires_at.is_some_and(|end| end <= now()) {
                return Err("a session that has ended is allowed".into());
            }
            if user.is_some_and(|u| u.chars().count() > MAX_REPLY_USER || u.chars().any(char::is_control)) {
                return Err("a user name unfit for a log".into());
            }
        }
        Verdict::Unavailable if !(500..600).contains(&status) => return Err(format!("status {status} is an outage")),
        Verdict::Expired if !(200..300).contains(&status) => return Err(format!("status {status} expires")),
        _ => {}
    }
    let quoted = excerpt(body, [secret.as_str()].into_iter());
    if quoted.len() > 200 || quoted.chars().any(char::is_control) {
        return Err("an excerpt unfit for a log".into());
    }
    let withheld = quoted.starts_with("(the body repeats");
    if !secret.is_empty() && !withheld && quoted.contains(&secret) {
        return Err("an excerpt repeats the credential".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use proptest::prelude::*;

    use super::*;

    fn cases() -> u32 {
        std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn any_answer_keeps_the_invariants(data in prop::collection::vec(any::<u8>(), 0..400)) {
            prop_assert_eq!(backend_reply(&data), Ok(()));
        }

        #[test]
        fn answers_near_the_real_ones_keep_them(
            status in prop::sample::select(vec![200u16, 204, 302, 401, 500]),
            secret in "[a-z \"\\\\]{0,8}",
            key in prop::sample::select(vec!["expireAt", "expireat", "user", "x"]),
            value in "[0-9TZ:+a-z\\-\\n ]{0,30}",
        ) {
            let mut data = status.to_be_bytes().to_vec();
            data.extend_from_slice(secret.as_bytes());
            data.push(0);
            data.extend_from_slice(format!("{{\"{key}\":\"{value}\"}} {secret}").as_bytes());
            prop_assert_eq!(backend_reply(&data), Ok(()));
        }
    }

    #[test]
    fn the_committed_seeds_pass() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/auth_backend_reply");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            assert_eq!(backend_reply(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
            replayed += 1;
        }
        assert!(replayed >= 6, "only {replayed} seeds under {}", dir.display());
    }
}
