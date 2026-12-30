//! The harness of the WS-Discovery fuzz target (F18 OVA4): any bytes as a
//! datagram through [`Datagram::parse`]; what parses stays inside the
//! documented bounds, is written back as text that parses again, and the
//! writing settles (writing what was read back gives the same text); the
//! matching rules and the scope readers never panic on it, and the two rules
//! that must be reflexive are.

use crate::match_rules::{MatchRule, probe_matches, scope_matches, scopes_match};
use crate::scope::{OnvifScopes, percent_decode, percent_encode};
use crate::wsd::{Datagram, MAX_ITEM, MAX_MATCHES, MAX_SCOPES, MAX_TYPES, MAX_XADDRS, Message, Probe, Target};
use crate::wsd_device::DiscoveredDevice;

/// The fuzz target's entry point. Returns `Err` with the reason when an
/// invariant breaks (the target panics with it); `Ok` for everything else,
/// refusals included.
pub fn wsd_message(data: &[u8]) -> Result<(), String> {
    exercise_text(&String::from_utf8_lossy(data))?;
    let Ok(first) = Datagram::parse(data) else { return Ok(()) };
    check_bounds(&first)?;
    let text = first.build();
    let second = Datagram::parse(text.as_bytes()).map_err(|e| format!("built text does not read: {e}: {text}"))?;
    let again = second.build();
    if again != text {
        return Err(format!("writing does not settle:\n{text}\n{again}"));
    }
    match &first.message {
        Message::Probe(probe) => exercise_probe(probe, &[]),
        Message::ProbeMatches(all) => all.iter().try_for_each(exercise_target),
        Message::Hello(t) | Message::Bye(t) => exercise_target(t),
        Message::ResolveMatches(found) => found.iter().try_for_each(exercise_target),
        Message::Resolve(_) => Ok(()),
    }
}

fn check_bounds(d: &Datagram) -> Result<(), String> {
    let targets: Vec<&Target> = match &d.message {
        Message::Hello(t) | Message::Bye(t) => vec![t],
        Message::ProbeMatches(all) => {
            if all.len() > MAX_MATCHES {
                return Err(format!("{} matches kept", all.len()));
            }
            all.iter().collect()
        }
        Message::ResolveMatches(found) => found.iter().collect(),
        Message::Probe(p) => {
            check_list("scopes", &p.scopes, MAX_SCOPES)?;
            if p.types.len() > MAX_TYPES {
                return Err(format!("{} types kept", p.types.len()));
            }
            return Ok(());
        }
        Message::Resolve(_) => return Ok(()),
    };
    for t in targets {
        check_list("xaddrs", &t.xaddrs, MAX_XADDRS)?;
        check_list("scopes", &t.scopes, MAX_SCOPES)?;
        if t.types.len() > MAX_TYPES {
            return Err(format!("{} types kept", t.types.len()));
        }
    }
    Ok(())
}

fn check_list(what: &str, list: &[String], max: usize) -> Result<(), String> {
    if list.len() > max {
        return Err(format!("{} {what} kept, over {max}", list.len()));
    }
    match list.iter().find(|s| s.len() > MAX_ITEM) {
        Some(long) => Err(format!("a {what} item of {} bytes kept", long.len())),
        None => Ok(()),
    }
}

fn exercise_target(t: &Target) -> Result<(), String> {
    let device = DiscoveredDevice::from_target(t);
    let _ = device.is_onvif();
    let _ = device.xaddrs_from(None);
    let _ = device.xaddrs_from(Some(std::net::IpAddr::from([192, 168, 1, 7])));
    let _ = device.xaddrs_from(Some(std::net::IpAddr::from([0x2001, 0xdb8, 0, 0, 0, 0, 0, 7])));
    let probe = Probe {
        types: t.types.clone(),
        scopes: t.scopes.iter().take(8).cloned().collect(),
        match_by: MatchRule::Rfc3986,
    };
    exercise_probe(&probe, &[t])
}

/// A probe against itself and against `targets`.
fn exercise_probe(probe: &Probe, targets: &[&Target]) -> Result<(), String> {
    for rule in [
        MatchRule::Rfc3986,
        MatchRule::Strcmp0,
        MatchRule::Uuid,
        MatchRule::Ldap,
        MatchRule::None,
        probe.match_by.clone(),
    ] {
        let _ = scopes_match(&rule, &probe.scopes, &probe.scopes);
        for t in targets {
            let _ = probe_matches(&rule, &probe.types, &probe.scopes, &t.types, &t.scopes);
        }
    }
    // A whole target answers its own probe.
    for t in targets {
        if !probe_matches(&MatchRule::Rfc3986, &t.types, &t.scopes, &t.types, &t.scopes) {
            return Err(format!("a target does not match itself: {t:?}"));
        }
    }
    Ok(())
}

/// Text read as scopes and as two scopes to compare: no panic, and the rules
/// that must be reflexive are.
fn exercise_text(text: &str) -> Result<(), String> {
    let words: Vec<&str> = text.split_whitespace().take(16).collect();
    let _ = OnvifScopes::parse(&words);
    for a in &words {
        for rule in [MatchRule::Rfc3986, MatchRule::Strcmp0] {
            if !scope_matches(&rule, a, a) {
                return Err(format!("{a:?} does not match itself under {rule:?}"));
            }
        }
        for b in words.iter().take(4) {
            for rule in [MatchRule::Uuid, MatchRule::Ldap, MatchRule::None] {
                let _ = scope_matches(&rule, a, b);
            }
            let _ = scope_matches(&MatchRule::Rfc3986, a, b);
        }
        if percent_decode(&percent_encode(a)) != *a {
            return Err(format!("{a:?} does not survive encode then decode"));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_wsd_tests.rs"]
mod tests;
