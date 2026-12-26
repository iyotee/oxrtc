//! The harnesses of the `auth_cidr` and `auth_pattern` fuzz targets (F20A1,
//! F20A3) and their proptest twins: what names a user's address list and a
//! permission's paths.

use oxrtc_core::auth::{IpNet, IpNets};

use crate::assemble::{self, Environment};
use crate::pattern::{Pattern, RegexBudget};

/// Reads `data` as a list of networks, one entry a line (at most 70 lines,
/// so the 64 bound is reached), and checks what every accepted entry must be:
/// written back it reads as itself, it contains its own address, and a refusal
/// never quotes the entry. Returns what broke.
pub fn cidr(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let entries: Vec<&str> = text.lines().take(70).collect();
    match IpNets::parse(entries.iter().copied()) {
        Ok(list) => {
            for net in list.as_slice() {
                let printed = net.to_string();
                if printed.parse::<IpNet>() != Ok(*net) {
                    return Err(format!("{printed} does not read back as itself"));
                }
                if !net.contains(net.addr()) {
                    return Err(format!("{printed} does not contain its own address"));
                }
            }
            if list.as_slice().len() > 64 {
                return Err("a list of more than 64 networks was accepted".into());
            }
        }
        Err(error) => {
            let message = error.to_string();
            if entries.iter().any(|entry| entry.len() > 8 && message.contains(entry)) {
                return Err(format!("a refusal quotes an entry: {message}"));
            }
        }
    }
    Ok(())
}

/// Reads `data` as `pattern NUL name`, parses the pattern and matches the
/// name. A name pattern matches itself, a refusal never quotes the pattern, a
/// match never panics (the engine is linear: the time is bounded by the 256
/// bytes of the pattern and the name the fuzzer gives).
pub fn pattern(data: &[u8]) -> Result<(), String> {
    let (text, name) = match data.iter().position(|&b| b == 0) {
        Some(at) => (data.get(..at).unwrap_or_default(), data.get(at + 1..).unwrap_or_default()),
        None => (data, &[][..]),
    };
    let (Ok(text), Ok(name)) = (std::str::from_utf8(text), std::str::from_utf8(name)) else { return Ok(()) };
    let name = name.get(..name.len().min(512)).unwrap_or_default();
    let mut budget = RegexBudget::new();
    match Pattern::parse(text, &mut budget) {
        Ok(parsed) => {
            let _ = parsed.matches(name);
            if matches!(&parsed, Pattern::Exact(exact) if !parsed.matches(exact)) {
                return Err("a name does not match itself".into());
            }
            if matches!(parsed, Pattern::Any) && !parsed.matches(name) {
                return Err("any does not match".into());
            }
        }
        Err(error) => {
            let message = error.to_string();
            let body = text.strip_prefix('~').unwrap_or(text);
            if body.len() > 6 && message.contains(body) {
                return Err(format!("a refusal quotes the pattern: {message}"));
            }
        }
    }
    Ok(())
}

/// Reads `data` as the text of a configuration file (at most 64 KiB) and
/// builds the users it describes. Never opens a file (`file:` secrets and
/// `users_file` are skipped), never panics, never quotes a password in a
/// refusal or in the `Debug` of what it built.
pub fn config(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data.get(..data.len().min(65536)).unwrap_or_default()) else { return Ok(()) };
    if text.contains("file:") || text.contains("file\"") {
        return Ok(());
    }
    let Ok(root) = serde_norway::from_str::<serde_norway::Value>(text) else { return Ok(()) };
    let passwords: Vec<String> = text
        .lines()
        .filter_map(|line| {
            line.split_once("pass:").map(|(_, rest)| rest.trim().trim_matches(['"', '\'', '}', ',', ' ']).to_owned())
        })
        .filter(|pass| pass.len() > 8)
        .collect();
    let shown = match assemble::from_root(&root, &Environment::default()) {
        Ok(built) => {
            if built.users.len() > crate::user::MAX_USERS + 4 {
                return Err("more users than the bound".into());
            }
            format!("{built:?}")
        }
        Err(error) => error.to_string(),
    };
    if let Some(leak) = passwords.iter().find(|pass| shown.contains(pass.as_str())) {
        return Err(format!("a password of {} bytes is in {shown}", leak.len()));
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_names_tests.rs"]
mod tests;
