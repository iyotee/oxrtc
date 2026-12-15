//! Reads what a prober sends the responder: a `Probe` or a `Resolve`
//! (WS-Discovery 1.1 sections 5.1 and 6.1). Same stopgap reader as
//! [`crate::message`] (no XML parser in the graph: that module's top
//! comment), bounded the same way and built to never panic on any byte
//! string: a hostile LAN peer writes this input, it is the `wsd_responder`
//! fuzz target's front door.

use crate::message::{MAX_FIELD, MAX_TOKENS, find_close_tag, find_open_tag, tag_content, tokens, unescape};

/// The longest request read. A real `Probe` is about 400 bytes (Home
/// Assistant's is 720 with every namespace declared); anything past this is
/// not one, and is dropped before it is scanned.
pub const MAX_REQUEST: usize = 16 * 1024;

/// The `MatchBy` a `Probe`'s scopes use when it names none (WS-Discovery
/// 1.1 section 5.1: RFC 3986 path-segment prefix).
pub const MATCH_RFC3986: &str = "http://schemas.xmlsoap.org/ws/2005/04/discovery/rfc3986";
/// `MatchBy` of an exact, case-insensitive UUID comparison.
pub const MATCH_UUID: &str = "http://schemas.xmlsoap.org/ws/2005/04/discovery/uuid";
/// `MatchBy` of an LDAP-style comparison.
pub const MATCH_LDAP: &str = "http://schemas.xmlsoap.org/ws/2005/04/discovery/ldap";
/// `MatchBy` of an exact, case-sensitive comparison.
pub const MATCH_STRCMP0: &str = "http://schemas.xmlsoap.org/ws/2005/04/discovery/strcmp0";
/// `MatchBy` of an out-of-band rule: a responder that does not know the rule
/// matches nothing.
pub const MATCH_NONE: &str = "http://schemas.xmlsoap.org/ws/2005/04/discovery/none";

/// A type a `Probe` asks for, its prefix already resolved against the
/// `xmlns` declarations in scope where it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QName {
    /// The namespace the prefix names, `None` when the prefix was never
    /// declared (such a type matches nothing: a prefix is only a spelling).
    pub namespace: Option<String>,
    /// The local part.
    pub local: String,
}

/// A `Probe`: what the prober wants to find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRequest {
    /// The prober's `MessageID`, which the answer's `RelatesTo` repeats.
    pub message_id: Option<String>,
    /// The types asked for (all of them must match); empty matches every
    /// device, as go2rtc's client sends.
    pub types: Vec<QName>,
    /// The scopes asked for (all of them must match); empty matches all.
    pub scopes: Vec<String>,
    /// The rule the scopes are compared with.
    pub match_by: String,
}

/// A `Resolve`: the prober knows a device's endpoint and wants its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveRequest {
    /// The prober's `MessageID`.
    pub message_id: Option<String>,
    /// `wsa:EndpointReference/wsa:Address` being resolved.
    pub endpoint: String,
}

/// What a datagram asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// A `Probe`.
    Probe(ProbeRequest),
    /// A `Resolve`.
    Resolve(ResolveRequest),
    /// Anything else (a `Hello`, a `Bye`, another device's `ProbeMatches`
    /// heard on the group, garbage): the responder does nothing with it.
    Ignored,
}

/// The value of attribute `name` in the text of one open tag.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0usize;
    while let Some(found) = tag.get(from..)?.find(name) {
        let at = from + found;
        let before_ok = at == 0 || tag.get(..at).is_some_and(|b| b.ends_with(char::is_whitespace));
        let rest = tag.get(at + name.len()..)?.trim_start();
        if before_ok && let Some(value) = rest.strip_prefix('=') {
            return quoted(value.trim_start());
        }
        from = at + name.len();
    }
    None
}

/// The text between the quotes `text` starts with, bounded by [`MAX_FIELD`].
fn quoted(text: &str) -> Option<&str> {
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = text.get(1..)?;
    let end = inner.find(quote)?;
    inner.get(..end.min(MAX_FIELD))
}

/// The namespace `prefix` (or the default namespace, for `None`) names where
/// the text `before` ends: the nearest earlier declaration, which is the
/// innermost one for every envelope a client writes.
fn namespace_of(before: &str, prefix: Option<&str>) -> Option<String> {
    let key = match prefix {
        Some(p) => format!("xmlns:{p}="),
        None => "xmlns=".to_owned(),
    };
    let mut end = before.len();
    loop {
        let at = before.get(..end)?.rfind(&key)?;
        let boundary = at == 0 || before.get(..at).is_some_and(|b| b.ends_with(char::is_whitespace));
        if boundary {
            let value = quoted(before.get(at + key.len()..)?.trim_start())?;
            return Some(unescape(value));
        }
        end = at;
    }
}

fn qname(token: &str, before: &str) -> QName {
    match token.split_once(':') {
        Some((prefix, local)) => QName { namespace: namespace_of(before, Some(prefix)), local: local.to_owned() },
        None => QName { namespace: namespace_of(before, None), local: token.to_owned() },
    }
}

/// The content of the first `local` element at or after `from`, with where
/// its open tag ended.
fn element<'a>(text: &'a str, local: &str, from: usize) -> Option<(&'a str, usize, usize)> {
    let (after_open, self_closing) = find_open_tag(text, local, from)?;
    if self_closing {
        return Some(("", after_open, after_open));
    }
    let close_at = find_close_tag(text, local, after_open)?;
    Some((text.get(after_open..close_at)?, after_open, close_at))
}

fn clipped(value: &str) -> String {
    unescape(value.get(..value.len().min(MAX_FIELD)).unwrap_or(value))
}

fn probe(text: &str, probe_open: usize, probe_close: usize) -> ProbeRequest {
    let message_id = tag_content(text, "MessageID", 0).map(|(t, _)| clipped(t.trim()));
    let mut request =
        ProbeRequest { message_id, types: Vec::new(), scopes: Vec::new(), match_by: MATCH_RFC3986.to_owned() };
    if let Some((content, after_open, close_at)) = element(text, "Types", probe_open)
        && close_at <= probe_close
    {
        let before = text.get(..after_open).unwrap_or_default();
        request.types = tokens(content).iter().map(|t| qname(t, before)).collect();
    }
    if let Some((content, after_open, close_at)) = element(text, "Scopes", probe_open)
        && close_at <= probe_close
    {
        request.scopes = tokens(content);
        let tag = text.get(..after_open).and_then(|b| b.rfind('<').map(|lt| b.get(lt..).unwrap_or_default()));
        if let Some(rule) = tag.and_then(|t| attribute(t, "MatchBy")) {
            request.match_by = clipped(rule);
        }
    }
    request.types.truncate(MAX_TOKENS);
    request.scopes.truncate(MAX_TOKENS);
    request
}

/// Reads one datagram. Never panics; a datagram that is not a `Probe` or a
/// `Resolve`, is not UTF-8 or is longer than [`MAX_REQUEST`] is
/// [`Request::Ignored`].
pub fn parse_request(datagram: &[u8]) -> Request {
    if datagram.len() > MAX_REQUEST {
        return Request::Ignored;
    }
    let Ok(text) = std::str::from_utf8(datagram) else { return Request::Ignored };
    if let Some((_, open, close)) = element(text, "Probe", 0) {
        return Request::Probe(probe(text, open, close));
    }
    if let Some((_, open, close)) = element(text, "Resolve", 0) {
        let inner = text.get(open..close).unwrap_or_default();
        let endpoint = tag_content(inner, "Address", 0).map(|(t, _)| clipped(t.trim()));
        let message_id = tag_content(text, "MessageID", 0).map(|(t, _)| clipped(t.trim()));
        return match endpoint {
            Some(endpoint) if !endpoint.is_empty() => Request::Resolve(ResolveRequest { message_id, endpoint }),
            _ => Request::Ignored,
        };
    }
    Request::Ignored
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
