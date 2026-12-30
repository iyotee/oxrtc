//! WS-Discovery matching (F18 OVA4): the `MatchBy` rules of a `Probe`'s
//! `Scopes` (WS-Discovery 1.0 section 5.1 and 1.1 section 5.1: `rfc3986`, the
//! default, `strcmp0`, `uuid`, `ldap`, `none`) and the `Types` match by
//! resolved qualified name. A responder (OVD2) answers a Probe only when
//! [`probe_matches`] holds for its own types and scopes; a client uses the
//! same functions to filter what a directory or a cache holds.
//!
//! The default rule is RFC 3986's, applied as the ONVIF discovery
//! specification asks: the scheme and host compare without regard to case,
//! the path segment by segment and case-sensitively (`/a/b` matches `/a/b/c`,
//! never `/a/bc`, never `/A/b`), after the syntax normalisation of RFC 3986
//! section 6.2.2 (percent-escapes of unreserved characters decoded, the
//! others' hex digits upper-cased, `.` and `..` segments removed). That is
//! what the `WSDiscovery` 2.1.2 library does for the path and what
//! `oxrtc-wsd` answered with before this module existed; `none` and a rule
//! this crate does not know match nothing, as in both.

use crate::scope::percent_decode;
use crate::wsd::Dialect;
use crate::xml::QName;

/// How a Probe's scopes are compared to a target's.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MatchRule {
    /// RFC 3986 prefix match, segment by segment: the default.
    #[default]
    Rfc3986,
    /// Exact string equality.
    Strcmp0,
    /// UUID equality, without regard to case or the `urn:uuid:` prefix.
    Uuid,
    /// LDAP: the probe's distinguished name is the target's or an ancestor's.
    Ldap,
    /// Matching is left to an out-of-band mechanism: no scope matches.
    None,
    /// A rule this crate does not know, as written: it matches nothing, and
    /// a responder answers it with the `wsd:MatchingRuleNotSupported` fault.
    Other(String),
}

impl MatchRule {
    /// The rule a `MatchBy` attribute names, in either WS-Discovery version;
    /// an empty or absent attribute is the default.
    pub fn from_uri(uri: &str) -> MatchRule {
        let uri = uri.trim();
        let tail = [Dialect::V10, Dialect::V11].iter().find_map(|d| uri.strip_prefix(d.match_base()));
        match tail {
            Some("rfc3986") => MatchRule::Rfc3986,
            Some("strcmp0") => MatchRule::Strcmp0,
            Some("uuid") => MatchRule::Uuid,
            Some("ldap") => MatchRule::Ldap,
            Some("none") => MatchRule::None,
            _ if uri.is_empty() => MatchRule::Rfc3986,
            _ => MatchRule::Other(uri.to_string()),
        }
    }

    /// The `MatchBy` attribute value in `dialect`; `None` for the default
    /// (never written: a probe that does not name a rule means it) and for a
    /// rule this crate does not know (written as it was read).
    pub fn uri(&self, dialect: Dialect) -> Option<String> {
        let name = match self {
            MatchRule::Rfc3986 => return None,
            MatchRule::Strcmp0 => "strcmp0",
            MatchRule::Uuid => "uuid",
            MatchRule::Ldap => "ldap",
            MatchRule::None => "none",
            MatchRule::Other(uri) => return Some(uri.clone()),
        };
        Some(format!("{}{name}", dialect.match_base()))
    }

    /// Whether this crate can apply the rule.
    pub fn is_supported(&self) -> bool {
        !matches!(self, MatchRule::Other(_))
    }
}

/// Whether the probe's `probe` scope matches the `target` scope under `rule`.
pub fn scope_matches(rule: &MatchRule, probe: &str, target: &str) -> bool {
    match rule {
        MatchRule::Rfc3986 => rfc3986(probe, target),
        MatchRule::Strcmp0 => probe == target,
        MatchRule::Uuid => uuid(probe, target),
        MatchRule::Ldap => ldap(probe, target),
        // Decided out of band, as the specification says: nothing here.
        MatchRule::None | MatchRule::Other(_) => false,
    }
}

/// Whether every one of the probe's scopes matches at least one of the
/// target's: a probe with no scope matches everything.
pub fn scopes_match<P: AsRef<str>, T: AsRef<str>>(rule: &MatchRule, probe: &[P], target: &[T]) -> bool {
    probe.iter().all(|p| target.iter().any(|t| scope_matches(rule, p.as_ref(), t.as_ref())))
}

/// Whether every one of the probe's types is among the target's, by
/// resolved name. A name with no namespace on either side (a camera that
/// writes `dn:NetworkVideoTransmitter` and never declares `dn`) is compared
/// by its local name alone.
pub fn types_match(probe: &[QName], target: &[QName]) -> bool {
    probe.iter().all(|p| target.iter().any(|t| type_eq(p, t)))
}

fn type_eq(a: &QName, b: &QName) -> bool {
    a.local == b.local && (a.ns.is_none() || b.ns.is_none() || a.ns == b.ns)
}

/// A whole Probe against a target's types and scopes.
pub fn probe_matches<S: AsRef<str>, T: AsRef<str>>(
    rule: &MatchRule,
    probe_types: &[QName],
    probe_scopes: &[S],
    target_types: &[QName],
    target_scopes: &[T],
) -> bool {
    types_match(probe_types, target_types) && scopes_match(rule, probe_scopes, target_scopes)
}

/// A URI cut for comparison: lower-cased scheme and host, normalised
/// segments, the fragment dropped.
struct Cut {
    scheme: String,
    authority: String,
    segments: Vec<String>,
    query: Option<String>,
}

fn cut(uri: &str) -> Option<Cut> {
    let uri = uri.split('#').next().unwrap_or("");
    let (scheme, rest) = uri.split_once(':')?;
    let valid = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !valid {
        return None;
    }
    let (rest, query) = match rest.split_once('?') {
        Some((r, q)) => (r, Some(q.to_string())),
        None => (rest, None),
    };
    let (authority, path) = match rest.strip_prefix("//") {
        Some(after) => match after.find('/') {
            Some(i) => (after.get(..i).unwrap_or(""), after.get(i..).unwrap_or("")),
            None => (after, ""),
        },
        None => ("", rest),
    };
    let mut segments: Vec<String> = Vec::new();
    for raw in path.split('/') {
        match raw {
            "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(normalise(other)),
        }
    }
    // A leading empty segment is the root's slash, a trailing one a final
    // slash: neither is a segment of the path.
    while segments.first().is_some_and(String::is_empty) {
        segments.remove(0);
    }
    while segments.last().is_some_and(String::is_empty) {
        segments.pop();
    }
    Some(Cut { scheme: scheme.to_ascii_lowercase(), authority: authority.to_ascii_lowercase(), segments, query })
}

/// RFC 3986 6.2.2: the escapes of unreserved characters decoded, the hex
/// digits of the others upper-cased. The case of the text itself is kept.
fn normalise(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let hex = |k: usize| bytes.get(k).and_then(|b| char::from(*b).to_digit(16));
        let decoded =
            if b == b'%' { hex(i + 1).zip(hex(i + 2)).and_then(|(h, l)| u8::try_from(h * 16 + l).ok()) } else { None };
        match decoded {
            Some(byte) if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') => {
                out.push(char::from(byte));
                i += 3;
            }
            Some(byte) => {
                out.push_str(&format!("%{byte:02X}"));
                i += 3;
            }
            None => {
                // Whole characters, so a multi-byte one is never cut.
                let c = segment.get(i..).and_then(|rest| rest.chars().next()).unwrap_or('\u{fffd}');
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

fn rfc3986(probe: &str, target: &str) -> bool {
    let (Some(p), Some(t)) = (cut(probe), cut(target)) else { return probe == target };
    if p.scheme != t.scheme || p.authority != t.authority || !t.segments.starts_with(&p.segments) {
        return false;
    }
    match &p.query {
        None => true,
        Some(q) => p.segments == t.segments && t.query.as_deref() == Some(q.as_str()),
    }
}

fn uuid_of(scope: &str) -> Option<String> {
    let lower = scope.trim().to_ascii_lowercase();
    let bare = lower.strip_prefix("urn:uuid:").unwrap_or(&lower);
    let parts: Vec<&str> = bare.split('-').collect();
    let sizes = [8usize, 4, 4, 4, 12];
    let ok = parts.len() == sizes.len()
        && parts.iter().zip(sizes).all(|(p, n)| p.len() == n && p.chars().all(|c| c.is_ascii_hexdigit()));
    ok.then(|| bare.to_string())
}

fn uuid(probe: &str, target: &str) -> bool {
    match (uuid_of(probe), uuid_of(target)) {
        (Some(a), Some(b)) => a == b,
        // Not UUIDs: the whole comparison without regard to case, which is
        // what `oxrtc-wsd` has always done for this rule.
        _ => probe.eq_ignore_ascii_case(target),
    }
}

/// An `ldap://host/dn` scope as its lower-cased host and its distinguished
/// name's relative parts, in written order.
fn ldap_cut(uri: &str) -> Option<(String, Vec<String>)> {
    let head = uri.get(..7)?;
    if !head.eq_ignore_ascii_case("ldap://") {
        return None;
    }
    let after = uri.get(7..)?;
    let (host, rest) = after.split_once('/').unwrap_or((after, ""));
    let dn = rest.split('?').next().unwrap_or("");
    let dn = percent_decode(dn);
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for c in dn.chars() {
        match c {
            _ if escaped => {
                current.push(c);
                escaped = false;
            }
            '\\' => {
                current.push(c);
                escaped = true;
            }
            ',' | ';' => parts.push(std::mem::take(&mut current)),
            other => current.push(other),
        }
    }
    parts.push(current);
    let parts: Vec<String> = parts
        .into_iter()
        .map(|rdn| {
            let (attr, value) = rdn.split_once('=').unwrap_or((&rdn, ""));
            format!("{}={}", attr.trim().to_lowercase(), value.trim().to_lowercase())
        })
        .filter(|rdn| rdn != "=")
        .collect();
    Some((host.to_ascii_lowercase(), parts))
}

fn ldap(probe: &str, target: &str) -> bool {
    let (Some((ph, p)), Some((th, t))) = (ldap_cut(probe), ldap_cut(target)) else {
        return probe.eq_ignore_ascii_case(target);
    };
    ph == th && t.ends_with(&p)
}

#[cfg(test)]
#[path = "match_rules_tests.rs"]
mod tests;
