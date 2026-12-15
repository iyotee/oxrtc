//! When a `Probe` matches a device: WS-Discovery 1.1 section 5.1. The types
//! asked for must all be among the device's, and the scopes asked for must
//! all match one of the device's by the rule the `Probe` names (RFC 3986
//! segment prefix unless it says otherwise). An empty `Probe` matches every
//! device: that is what go2rtc's own client sends.

use crate::request::{MATCH_LDAP, MATCH_NONE, MATCH_RFC3986, MATCH_STRCMP0, MATCH_UUID, ProbeRequest, QName};

/// One type a device advertises: prefix and namespace of its `QName`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceType {
    /// The prefix the answers write it with (`dn`, `tds`).
    pub prefix: &'static str,
    /// The namespace the prefix names.
    pub namespace: &'static str,
    /// The local part, `NetworkVideoTransmitter` or `Device`.
    pub local: String,
}

impl DeviceType {
    /// `dn:<local>`, in ONVIF's network namespace (the type every ONVIF
    /// camera lists: `dn:NetworkVideoTransmitter`).
    pub fn network(local: &str) -> Self {
        Self { prefix: "dn", namespace: crate::message::NS_DEVICE, local: local.to_owned() }
    }

    /// `tds:<local>`, in ONVIF's device-service namespace (`tds:Device`).
    pub fn device(local: &str) -> Self {
        Self { prefix: "tds", namespace: crate::message::NS_DEVICE_SERVICE, local: local.to_owned() }
    }

    /// Reads `dn:Name` or `tds:Name`, the only prefixes the answers declare.
    pub fn parse(text: &str) -> Option<Self> {
        let (prefix, local) = text.split_once(':')?;
        let valid = !local.is_empty()
            && local.len() <= 64
            && local.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        match prefix {
            "dn" if valid => Some(Self::network(local)),
            "tds" if valid => Some(Self::device(local)),
            _ => None,
        }
    }

    /// `prefix:local`, as it is written in a `d:Types` list.
    pub fn text(&self) -> String {
        format!("{}:{}", self.prefix, self.local)
    }

    fn is(&self, asked: &QName) -> bool {
        asked.namespace.as_deref() == Some(self.namespace) && asked.local == self.local
    }
}

/// Whether every asked type is one of `device`'s.
pub fn types_match(asked: &[QName], device: &[DeviceType]) -> bool {
    asked.iter().all(|a| device.iter().any(|d| d.is(a)))
}

/// Whether every scope the `Probe` asks for matches one of `device`'s.
pub fn scopes_match(request: &ProbeRequest, device: &[String]) -> bool {
    request.scopes.iter().all(|asked| device.iter().any(|have| scope_matches(&request.match_by, asked, have)))
}

/// Whether the whole `Probe` matches the device's types and scopes.
pub fn probe_matches(request: &ProbeRequest, types: &[DeviceType], scopes: &[String]) -> bool {
    types_match(&request.types, types) && scopes_match(request, scopes)
}

fn scope_matches(rule: &str, asked: &str, have: &str) -> bool {
    match rule {
        MATCH_RFC3986 => rfc3986_prefix(asked, have),
        MATCH_STRCMP0 => asked == have,
        // ONVIF defines no LDAP scope; a case-insensitive whole comparison is
        // the strictest reading that never matches a scope it should not.
        MATCH_UUID | MATCH_LDAP => asked.eq_ignore_ascii_case(have),
        // `none` is decided out of band, and an unknown rule is one this
        // responder cannot apply: neither matches (the spec's own answer for
        // a rule the target does not support, sent as nothing over UDP).
        MATCH_NONE => false,
        _ => false,
    }
}

/// A URI split the way RFC 3986 section 3 does, without its query and
/// fragment (a scope is compared on scheme, authority and path only).
struct Uri<'a> {
    scheme: &'a str,
    authority: &'a str,
    path: &'a str,
}

fn split_uri(uri: &str) -> Option<Uri<'_>> {
    let (scheme, rest) = uri.split_once(':')?;
    if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    match rest.strip_prefix("//") {
        Some(after) => {
            let end = after.find('/').unwrap_or(after.len());
            Some(Uri { scheme, authority: after.get(..end)?, path: after.get(end..).unwrap_or_default() })
        }
        None => Some(Uri { scheme, authority: "", path: rest }),
    }
}

/// The path's segments, percent-escapes of unreserved characters decoded and
/// the others' hex digits uppercased (RFC 3986 section 6.2.2), dot segments
/// removed (6.2.2.3), empty segments dropped.
fn segments(path: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in path.split('/') {
        let segment = normalise_escapes(raw);
        match segment.as_str() {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            _ => out.push(segment),
        }
    }
    out
}

fn normalise_escapes(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while let Some(&b) = bytes.get(i) {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b, hex) {
            (b'%', Some(value)) => {
                if value.is_ascii_alphanumeric() || matches!(value, b'-' | b'.' | b'_' | b'~') {
                    out.push(value);
                } else {
                    out.extend_from_slice(format!("%{value:02X}").as_bytes());
                }
                i += 3;
            }
            _ => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// WS-Discovery's default rule: scheme and authority equal without regard to
/// case, and the asked path's segments a prefix of the device scope's.
fn rfc3986_prefix(asked: &str, have: &str) -> bool {
    let (Some(a), Some(h)) = (split_uri(asked), split_uri(have)) else { return false };
    if !a.scheme.eq_ignore_ascii_case(h.scheme) || !a.authority.eq_ignore_ascii_case(h.authority) {
        return false;
    }
    let (want, got) = (segments(a.path), segments(h.path));
    got.get(..want.len()).is_some_and(|prefix| prefix == want.as_slice())
}

#[cfg(test)]
#[path = "matching_tests.rs"]
mod tests;
