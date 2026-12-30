//! The harness of the `auth_credential` fuzz target and its proptest twins.
//!
//! The input is a secret line, then a NUL, then the password to check it with.
//! The bounds are small (64 KiB of Argon2 memory, two passes and lanes, bcrypt
//! cost 5) so that a line the fuzzer builds can be verified in milliseconds,
//! and no file is ever opened: `file:` is refused by [`Secret::parse_text`].

use crate::credential::{Options, Secret, SecretKind};

pub use crate::fuzzing_names::{cidr, config, pattern};
pub use crate::http_fuzzing::backend_reply;
pub use crate::jwt::fuzzing::jwks_doc;
pub use crate::jwt::fuzzing::token as jwt_token;

/// The bounds of the harness.
fn options() -> Options {
    Options { argon2_max_memory_kib: 64, argon2_max_passes: 2, argon2_max_lanes: 2, bcrypt_max_cost: 5, base_dir: None }
}

/// Reads `data` as `line NUL password`, parses the line and, when it is a
/// secret, checks the password against it. Returns what broke an invariant:
/// a refusal that quotes the line, a secret whose `Debug` shows it, a work
/// factor above the harness's bounds, a plain secret that does not accept its
/// own text.
pub fn credential(data: &[u8]) -> Result<(), String> {
    let (line, password) = match data.iter().position(|&b| b == 0) {
        Some(at) => (data.get(..at).unwrap_or_default(), data.get(at + 1..).unwrap_or_default()),
        None => (data, &[][..]),
    };
    let Ok(line) = std::str::from_utf8(line) else { return Ok(()) };
    let password = password.get(..password.len().min(40)).unwrap_or_default();
    let options = options();
    match Secret::parse_text(line, &options) {
        Err(error) => {
            // what follows the form's own word (`ha1-sha256:`, which a refusal names) is the secret
            let tail = line.split_once(':').map_or(line, |(_, rest)| rest);
            if tail.len() > 8 && error.to_string().contains(tail) {
                return Err(format!("a refusal quotes its input: {error}"));
            }
        }
        Ok(secret) => {
            let shown = format!("{secret:?}");
            let tail = line.split_once(':').map_or(line, |(_, rest)| rest);
            if tail.len() > 12 && shown.contains(tail) {
                return Err("Debug shows the secret".into());
            }
            match &secret {
                Secret::Argon2 { cost, .. } if cost.memory_kib > 64 || cost.passes > 2 || cost.lanes > 2 => {
                    return Err(format!("an Argon2 line above the bounds was accepted: {cost:?}"));
                }
                Secret::Bcrypt { cost, .. } if *cost > 5 => {
                    return Err(format!("a bcrypt line above the bounds was accepted: cost {cost}"));
                }
                _ => {}
            }
            let own = line.strip_prefix("plain:").unwrap_or(line);
            if secret.kind() == SecretKind::Plain && !secret.matches("u", own.as_bytes()) {
                return Err("a plain secret refuses its own text".into());
            }
            let _ = secret.matches("u", password);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
