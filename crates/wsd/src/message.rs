//! A bounded reader and writer for the handful of WS-Discovery elements the
//! client needs (`Probe`, `ProbeMatches`, `Hello`): not a general XML parser
//! (see the crate's top comment for why), so it never allocates per
//! attribute or tracks nesting depth the way a DOM would. It is built to
//! never panic and never loop past the length of its input on bytes a
//! hostile camera sent: [`parse_envelope`] is the target of the
//! `wsd_datagram` fuzz harness ([`crate::fuzzing`]).
//!
//! Unlike a real parser it does not strip comments or `CDATA`, so a value
//! planted inside one of those can be picked up by a tag search that is
//! only meant to see element content. That is an accepted limitation of a
//! stopgap: `THREAT_MODEL.md`'s "discovery replies are unauthenticated" row
//! already treats every field a probed device sends as untrusted display
//! text, never as something a stream is opened from.

use std::fmt::Write as _;

/// The longest envelope this module reads; matches the datagram bound of
/// `oxrtc_net::UdpListener` (65536) so nothing is ever truncated on the way
/// in, and refuses anything an attacker grew past the wire's own limit.
pub const MAX_ENVELOPE: usize = 65_536;

/// At most this many `ProbeMatch` (or `Hello`) elements are read from one
/// envelope: `PLAN-F18-ONVIF.md`'s datagram bound, so a message with
/// thousands of matches cannot make the scan (which is linear per match)
/// quadratic in practice.
pub const MAX_MATCHES: usize = 64;

/// At most this many `XAddrs`, `Types` or `Scopes` tokens are kept per
/// match; a camera that lists more (go2rtc's `DiscoveryStreamingDevices`
/// breaks on just two) still answers, only the extra tokens are dropped.
pub const MAX_TOKENS: usize = 16;

/// At most this many bytes are kept of any one captured field (an address,
/// a scope, a type): long enough for any real value, short enough that a
/// megabyte-long `<d:Scopes>` does not get copied in full.
pub const MAX_FIELD: usize = 2048;

/// The SOAP 1.2 / WS-Addressing / WS-Discovery namespaces every envelope
/// here uses, exactly as go2rtc's client and Home Assistant's `WSDiscovery`
/// write them.
pub(crate) const NS_ENVELOPE: &str = "http://www.w3.org/2003/05/soap-envelope";
pub(crate) const NS_ADDRESSING: &str = "http://schemas.xmlsoap.org/ws/2004/08/addressing";
pub(crate) const NS_DISCOVERY: &str = "http://schemas.xmlsoap.org/ws/2005/04/discovery";
pub(crate) const NS_DEVICE: &str = "http://www.onvif.org/ver10/network/wsdl";
pub(crate) const NS_DEVICE_SERVICE: &str = "http://www.onvif.org/ver10/device/wsdl";
pub(crate) const DISCOVERY_TO: &str = "urn:schemas-xmlsoap-org:ws:2005:04:discovery";
const PROBE_ACTION: &str = "http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe";

/// A random `urn:uuid:` text good enough for a `MessageID`: WS-Discovery
/// only needs it unique among the probes in flight, never cryptographic.
/// `fastrand` is already in the workspace's graph (`oxrtc-core`'s backoff,
/// `oxrtc-rtsp-server`'s session and SSRC ids): no `uuid` crate is added for
/// one random-looking string.
pub fn random_message_id() -> String {
    let mut bytes = [0u8; 16];
    for b in &mut bytes {
        *b = fastrand::u8(..);
    }
    if let Some(b6) = bytes.get_mut(6) {
        *b6 = (*b6 & 0x0f) | 0x40; // version 4
    }
    if let Some(b8) = bytes.get_mut(8) {
        *b8 = (*b8 & 0x3f) | 0x80; // RFC 4122 variant
    }
    let mut out = String::with_capacity(45);
    out.push_str("urn:uuid:");
    for (i, b) in bytes.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(crate) fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

pub(crate) fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.get(..amp).unwrap_or_default());
        let after = rest.get(amp..).unwrap_or_default();
        let (replacement, skip) = if after.starts_with("&amp;") {
            ("&", 5)
        } else if after.starts_with("&lt;") {
            ("<", 4)
        } else if after.starts_with("&gt;") {
            (">", 4)
        } else if after.starts_with("&quot;") {
            ("\"", 6)
        } else if after.starts_with("&apos;") {
            ("'", 6)
        } else {
            ("&", 1)
        };
        out.push_str(replacement);
        rest = after.get(skip..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// Builds a `Probe` envelope: `types` and `scopes` are written verbatim
/// (already-valid ONVIF tokens, e.g. `dn:NetworkVideoTransmitter`), space
/// separated, as the spec's `QNameListType` and `UriListType` want.
pub fn build_probe(message_id: &str, types: &[&str], scopes: &[&str]) -> Vec<u8> {
    let mut id = String::with_capacity(64);
    escape(message_id, &mut id);
    let mut body = String::with_capacity(512);
    body.push_str(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = write!(
        body,
        r#"<e:Envelope xmlns:e="{NS_ENVELOPE}" xmlns:w="{NS_ADDRESSING}" xmlns:d="{NS_DISCOVERY}" xmlns:dn="{NS_DEVICE}" xmlns:tds="{NS_DEVICE_SERVICE}">"#
    );
    body.push_str("<e:Header>");
    let _ = write!(body, "<w:MessageID>{id}</w:MessageID>");
    let _ = write!(body, "<w:To>{DISCOVERY_TO}</w:To>");
    let _ = write!(body, "<w:Action>{PROBE_ACTION}</w:Action>");
    body.push_str("</e:Header><e:Body><d:Probe>");
    if !types.is_empty() {
        body.push_str("<d:Types>");
        for (i, t) in types.iter().enumerate() {
            if i > 0 {
                body.push(' ');
            }
            escape(t, &mut body);
        }
        body.push_str("</d:Types>");
    }
    if !scopes.is_empty() {
        body.push_str("<d:Scopes>");
        for (i, s) in scopes.iter().enumerate() {
            if i > 0 {
                body.push(' ');
            }
            escape(s, &mut body);
        }
        body.push_str("</d:Scopes>");
    }
    body.push_str("</d:Probe></e:Body></e:Envelope>");
    body.into_bytes()
}

/// One `ProbeMatch` or `Hello` element, read back: every field is already
/// unescaped and bounded ([`MAX_FIELD`], [`MAX_TOKENS`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawMatch {
    /// `wsa:EndpointReference/wsa:Address`, the device's stable identity.
    pub endpoint: Option<String>,
    /// `d:Types`, split on whitespace.
    pub types: Vec<String>,
    /// `d:Scopes`, split on whitespace.
    pub scopes: Vec<String>,
    /// `d:XAddrs`, split on whitespace; every one is kept (go2rtc keeps only
    /// the whole string, so a two-address camera breaks its client).
    pub xaddrs: Vec<String>,
    /// `d:MetadataVersion`, when present and a valid, in-range number.
    pub metadata_version: Option<u64>,
}

/// An envelope read back: the header's `RelatesTo` (how a [`crate::probe`]
/// knows the datagram answers ITS probe and not a stale or spoofed one) and
/// the body's matches, whichever element held them (`ProbeMatches` or a
/// standalone `Hello`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedEnvelope {
    /// The header's `RelatesTo`, absent on a `Hello` (which answers nothing).
    pub relates_to: Option<String>,
    /// `ProbeMatch` or `Hello` elements, in the order found, bounded by
    /// [`MAX_MATCHES`].
    pub matches: Vec<RawMatch>,
    /// Whether the body held a `Bye` (the matches list is then the devices
    /// leaving, by endpoint only: types/scopes/xaddrs are typically absent).
    pub bye: bool,
}

/// Finds the next open tag named `local` (any or no namespace prefix,
/// case-insensitively) at or after `from`. Returns the index just past its
/// `>` and whether it was self-closing (`<d:Scopes/>`). `None` once no more
/// matching tag is found; every call advances past at least the `<` it
/// looked at, so a caller looping on the returned index cannot spin forever
/// on adversarial input.
pub(crate) fn find_open_tag(hay: &str, local: &str, from: usize) -> Option<(usize, bool)> {
    let mut i = from;
    loop {
        let window = hay.get(i..)?;
        let lt = window.find('<')?;
        let abs = i + lt;
        let after = hay.get(abs + 1..)?;
        if after.starts_with(['/', '!', '?']) {
            i = abs + 1;
            continue;
        }
        let name_end = after.find(|c: char| c.is_whitespace() || c == '/' || c == '>')?;
        let name = after.get(..name_end)?;
        let local_of = name.rsplit(':').next().unwrap_or(name);
        let gt = after.find('>')?;
        if local_of.eq_ignore_ascii_case(local) {
            let tag_text = after.get(..gt)?;
            let self_closing = tag_text.trim_end().ends_with('/');
            return Some((abs + 1 + gt + 1, self_closing));
        }
        i = abs + 1 + gt + 1;
    }
}

/// Finds the matching `</prefix:local>` for a tag opened at `from`, within
/// `hay`. Bounded the same way as [`find_open_tag`].
pub(crate) fn find_close_tag(hay: &str, local: &str, from: usize) -> Option<usize> {
    let mut i = from;
    loop {
        let window = hay.get(i..)?;
        let lt = window.find("</")?;
        let abs = i + lt;
        let after = hay.get(abs + 2..)?;
        let gt = after.find('>')?;
        let name = after.get(..gt)?;
        let local_of = name.rsplit(':').next().unwrap_or(name).trim();
        if local_of.eq_ignore_ascii_case(local) {
            return Some(abs);
        }
        i = abs + 2 + gt + 1;
    }
}

/// The text content of the first `<...local>...</...local>` at or after
/// `from`, and the index just past its close tag (or just past the tag
/// itself, if self-closing).
pub(crate) fn tag_content<'a>(hay: &'a str, local: &str, from: usize) -> Option<(&'a str, usize)> {
    let (after_open, self_closing) = find_open_tag(hay, local, from)?;
    if self_closing {
        return Some(("", after_open));
    }
    let close_at = find_close_tag(hay, local, after_open)?;
    let content = hay.get(after_open..close_at)?;
    let end = hay.get(close_at + 2..)?.find('>').map(|p| close_at + 2 + p + 1)?;
    Some((content, end))
}

pub(crate) fn tokens(text: &str) -> Vec<String> {
    text.split_whitespace().take(MAX_TOKENS).map(|t| unescape(t.get(..t.len().min(MAX_FIELD)).unwrap_or(t))).collect()
}

/// Reads the sub-fields of one `ProbeMatch`-shaped element (also used for
/// `Hello`, which has the same children).
fn read_match_body(body: &str) -> RawMatch {
    let endpoint = tag_content(body, "Address", 0).map(|(t, _)| unescape(t.get(..t.len().min(MAX_FIELD)).unwrap_or(t)));
    let types = tag_content(body, "Types", 0).map(|(t, _)| tokens(t)).unwrap_or_default();
    let scopes = tag_content(body, "Scopes", 0).map(|(t, _)| tokens(t)).unwrap_or_default();
    let xaddrs = tag_content(body, "XAddrs", 0).map(|(t, _)| tokens(t)).unwrap_or_default();
    let metadata_version =
        tag_content(body, "MetadataVersion", 0).and_then(|(t, _)| t.trim().get(..t.trim().len().min(20))?.parse().ok());
    RawMatch { endpoint, types, scopes, xaddrs, metadata_version }
}

/// Reads an envelope: `Probe`, `ProbeMatches`, `Hello` or `Bye`. Bounded by
/// [`MAX_ENVELOPE`] and [`MAX_MATCHES`]; never panics on any byte string
/// (invalid UTF-8 included, where it reads nothing rather than fail).
pub fn parse_envelope(datagram: &[u8]) -> ParsedEnvelope {
    if datagram.len() > MAX_ENVELOPE {
        return ParsedEnvelope::default();
    }
    let Ok(text) = std::str::from_utf8(datagram) else { return ParsedEnvelope::default() };
    let relates_to =
        tag_content(text, "RelatesTo", 0).map(|(t, _)| unescape(t.get(..t.len().min(MAX_FIELD)).unwrap_or(t)));

    let mut out = ParsedEnvelope { relates_to, matches: Vec::new(), bye: false };

    if let Some((probe_matches, _)) = tag_content(text, "ProbeMatches", 0) {
        let mut at = 0usize;
        while out.matches.len() < MAX_MATCHES {
            let Some((after_open, self_closing)) = find_open_tag(probe_matches, "ProbeMatch", at) else { break };
            if self_closing {
                out.matches.push(RawMatch::default());
                at = after_open;
                continue;
            }
            let Some(close_at) = find_close_tag(probe_matches, "ProbeMatch", after_open) else { break };
            let body = probe_matches.get(after_open..close_at).unwrap_or_default();
            out.matches.push(read_match_body(body));
            at = probe_matches.get(close_at + 2..).and_then(|r| r.find('>')).map_or(close_at, |p| close_at + 2 + p + 1);
        }
        return out;
    }

    if let Some((hello, _)) = tag_content(text, "Hello", 0) {
        out.matches.push(read_match_body(hello));
        return out;
    }

    if tag_content(text, "Bye", 0).is_some() {
        out.bye = true;
        if let Some((bye, _)) = tag_content(text, "Bye", 0) {
            out.matches.push(read_match_body(bye));
        }
    }
    out
}

#[cfg(test)]
#[path = "message_tests.rs"]
mod tests;
