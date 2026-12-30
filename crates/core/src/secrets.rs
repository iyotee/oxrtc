//! The secrets of a source or a destination that are not user information: an
//! RTMP stream key, and the values of options and query keys named like one.
//!
//! A service's ingest address (`rtmps://a.rtmps.youtube.com/live2/<key>`)
//! holds its only credential in the **path**. So in every RTMP URL (`rtmp`,
//! `rtmps`, `rtmpx` and FFmpeg's other `rtmp*`) what follows the application,
//! query included, is hidden; an address of one segment hides it, since
//! nothing says whether it is the application or the key. A mistyped one that
//! no `//` follows (`rtmp:/host/app/<key>`) is hidden whole.
//!
//! Over-redaction is accepted, as in [`crate::spec::redact`], which applies
//! these rules after its own.

use std::ops::Range;

use crate::spec::{SECRET_KEYS, SourceSpec};

/// A secret shorter than this is not searched for in a free text: hiding
/// every `true` or `live` of an error message would say nothing.
const MIN_SCRUBBED: usize = 5;

/// Where a URL ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Within {
    /// The text is one source spec: a URL runs to its first `#`, spaces
    /// included.
    Spec,
    /// The text is a message: a URL ends at a space or a quote too.
    Text,
}

impl Within {
    fn ends_url(self, c: char) -> bool {
        match self {
            Self::Spec => c == '#',
            Self::Text => c == '#' || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'),
        }
    }
}

/// The bytes of `text` that follow `://` in each of its RTMP URLs, in order.
fn rtmp_urls(text: &str, within: Within) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(colon) = text.get(at..).and_then(|rest| rest.find("://")).map(|n| at + n) {
        at = colon + 3;
        let before = text.get(..colon).unwrap_or_default();
        let scheme = before.rsplit(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))).next();
        if !scheme.and_then(|s| s.get(..4)).is_some_and(|head| head.eq_ignore_ascii_case("rtmp")) {
            continue;
        }
        let tail = text.get(at..).unwrap_or_default();
        let end = at + tail.find(|c| within.ends_url(c)).unwrap_or(tail.len());
        found.push(at..end);
        at = end;
    }
    found
}

/// The schemes of RTMP and its variants, as FFmpeg names them.
const RTMP_SCHEMES: [&str; 7] = ["rtmp", "rtmps", "rtmpx", "rtmpe", "rtmpt", "rtmpte", "rtmpts"];

/// What follows the colon of each RTMP scheme that no `//` follows: an address
/// mistyped, whose key is somewhere in it. A host named `rtmp` (after a `/` or
/// an `@`), a path (`rtmp::Error`) and a word in a sentence are left alone.
fn rtmp_mistyped(text: &str, within: Within) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    for (colon, _) in text.match_indices(':') {
        let before = text.get(..colon).unwrap_or_default();
        let scheme = RTMP_SCHEMES.iter().find(|scheme| {
            let Some(at) = before.len().checked_sub(scheme.len()) else { return false };
            before.get(at..).is_some_and(|end| end.eq_ignore_ascii_case(scheme))
                && !before
                    .get(..at)
                    .and_then(|head| head.chars().next_back())
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | '_' | '/' | '@'))
        });
        let from = colon + 1;
        if scheme.is_none() || found.last().is_some_and(|last| last.end > from) {
            continue;
        }
        let tail = text.get(from..).unwrap_or_default();
        let nothing = tail.chars().next().is_none_or(|c| c.is_whitespace() || c == ':' || within.ends_url(c));
        let end = tail.find(|c| within.ends_url(c)).unwrap_or(tail.len());
        // Already hidden: redacting twice changes nothing.
        if nothing || tail.starts_with("//") || tail.get(..end) == Some("***") {
            continue;
        }
        found.push(from..from + end);
    }
    found
}

/// What of one URL (the part after `://`) is the stream key: everything after
/// the application, or the only segment there is.
fn key_of(url: &str) -> Option<Range<usize>> {
    let path = url.find(['/', '?'])?;
    let after = path + 1;
    let rest = url.get(after..).unwrap_or_default();
    let from = match rest.find(['/', '?']) {
        // `/app/key`, `/app?query`: the application stays.
        Some(app) if app > 0 && url.get(path..after) == Some("/") => after + app + 1,
        _ => after,
    };
    (from < url.len()).then_some(from..url.len())
}

/// `text` with the bytes of each of `hidden` (in order, apart) replaced.
fn hide(text: &str, hidden: impl Iterator<Item = Range<usize>>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for range in hidden {
        out.push_str(text.get(done..range.start).unwrap_or_default());
        out.push_str("***");
        done = range.end;
    }
    out.push_str(text.get(done..).unwrap_or_default());
    out
}

/// `text` with every RTMP URL that has an `@` after its first `/` hidden
/// whole: it is a key with an `@`, or a password with a `/`, and which part is
/// the host cannot be told. Applied before the user information is hidden,
/// which would otherwise take the end of such a key for the host.
pub(crate) fn redact_ambiguous(text: &str, within: Within) -> String {
    let ambiguous = rtmp_urls(text, within).into_iter().filter(|url| {
        let url = text.get(url.clone()).unwrap_or_default();
        url.split_once('/').is_some_and(|(_, path)| path.contains('@'))
    });
    hide(text, ambiguous)
}

/// `text` with the stream key of every RTMP URL replaced by `***`.
pub(crate) fn redact_stream_keys(text: &str, within: Within) -> String {
    let text = &hide(text, rtmp_mistyped(text, within).into_iter());
    let keys = rtmp_urls(text, within).into_iter().filter_map(|url| {
        let key = key_of(text.get(url.clone()).unwrap_or_default())?;
        Some(url.start + key.start..url.start + key.end)
    });
    hide(text, keys)
}

/// `text` with the value of every option named like a secret (`#key=`,
/// `#password=`...) replaced by `***`.
pub(crate) fn redact_secret_options(text: &str, within: Within, extra: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(hash) = rest.find('#') {
        let (head, tail) = rest.split_at(hash + 1);
        out.push_str(head);
        rest = tail;
        let Some((name, value)) = tail.split_once('=') else { continue };
        if !is_secret(name, extra) {
            continue;
        }
        let end = match json_end(value) {
            // Text goes on after the bracket that closes it: closed too early
            // (`[{}],{"credential": ...}`), so what follows is the secret still.
            Some(end) if !value.get(end..).unwrap_or_default().starts_with(|c| within.ends_url(c)) => value.len(),
            Some(end) => end,
            None => value.find(|c| within.ends_url(c)).unwrap_or(value.len()),
        };
        out.push_str(name);
        out.push_str("=***");
        rest = value.get(end..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// Where an option value that is a JSON array or object ends (`#ice_servers=
/// [{"urls": ...}]`): its closing bracket, past quoted text, which holds spaces
/// and quotes that would end a URL. To the end of the text when it is not
/// closed, hiding too much rather than too little. `None` for a value that
/// is not one.
fn json_end(value: &str) -> Option<usize> {
    if !value.starts_with(['[', '{']) {
        return None;
    }
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for (at, c) in value.char_indices() {
        match (quoted, escaped, c) {
            (true, true, _) => escaped = false,
            (true, false, '\\') => escaped = true,
            (true, false, '"') => quoted = false,
            (true, false, _) => {}
            (false, _, '"') => quoted = true,
            (false, _, '[' | '{') => depth += 1,
            (false, _, ']' | '}') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(at + c.len_utf8());
                }
            }
            _ => {}
        }
    }
    Some(value.len())
}

fn is_secret(name: &str, extra: &[&str]) -> bool {
    SECRET_KEYS.iter().chain(extra).any(|secret| name.eq_ignore_ascii_case(secret))
}

/// The keys of a pulled WebRTC source that are secrets besides
/// [`SECRET_KEYS`] (`token` is one of them already): the ICE servers' own
/// credentials in `#ice_servers=`, and what a presigned signalling address
/// carries in its query (Amazon Kinesis: `X-Amz-Signature`,
/// `X-Amz-Credential`, `X-Amz-Security-Token`; others: `access_token`,
/// `signature`). Hidden only in text that names a source of one of these
/// schemes: the same key under `http:` stays visible (F28's C-REDACT).
pub(crate) const SECRET_KEYS_BY_SCHEME: [(&str, &[&str]); 3] =
    [("webrtc", &WEBRTC_SECRET_KEYS), ("whep", &WEBRTC_SECRET_KEYS), ("wheps", &WEBRTC_SECRET_KEYS)];

const WEBRTC_SECRET_KEYS: [&str; 6] =
    ["ice_servers", "x-amz-signature", "x-amz-credential", "x-amz-security-token", "access_token", "signature"];

/// The extra secret keys of the schemes `text` names: a scheme at the start
/// of a word followed by its colon (`webrtc:`, `whep://`), whichever case.
pub(crate) fn extra_secret_keys(text: &str) -> &'static [&'static str] {
    let lower = text.to_ascii_lowercase();
    for (scheme, keys) in SECRET_KEYS_BY_SCHEME {
        let needle = format!("{scheme}:");
        let mut from = 0;
        while let Some(at) = lower.get(from..).and_then(|rest| rest.find(&needle)).map(|n| from + n) {
            let word_start = lower
                .get(..at)
                .and_then(|head| head.chars().next_back())
                .is_none_or(|c| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')));
            if word_start {
                return keys;
            }
            from = at + needle.len();
        }
    }
    &[]
}

/// The pieces of `spec` that a message must not repeat on their own (a server
/// that answers `stream <key> is not allowed`): the password of its user
/// information, the stream key of an RTMP address and each part of it, and the
/// values of its secret query keys and options. The longest come first.
pub fn secrets_of(spec: &SourceSpec) -> Vec<String> {
    let base = spec.base();
    let mut found: Vec<&str> = Vec::new();
    if let Some((info, _)) = base.split_once("://").and_then(|(_, rest)| rest.rsplit_once('@')) {
        let password = info.split_once(':').map_or(info, |(_, password)| password);
        found.push(password);
        found.extend(password.split(['/', '?', '@']));
    }
    for url in rtmp_urls(base, Within::Spec) {
        let url = base.get(url).unwrap_or_default();
        let Some(key) = key_of(url).and_then(|key| url.get(key)) else { continue };
        found.push(key);
        found.extend(key.split(['?', '&', '/']).map(|part| part.rsplit('=').next().unwrap_or(part)));
        found.extend(key.split(['?', '&', '/', ':', '@']));
    }
    for address in rtmp_mistyped(base, Within::Spec) {
        let address = base.get(address).unwrap_or_default();
        found.push(address);
        found.extend(address.split(['/', '\\', '?', '&', '=', ':', '@']));
    }
    let extra = extra_secret_keys(base);
    let query = base.split_once('?').map_or("", |(_, query)| query);
    for (name, value) in query.split('&').filter_map(|pair| pair.split_once('=')).chain(spec.fragments()) {
        if is_secret(name, extra) {
            found.push(value);
        }
    }
    let mut secrets: Vec<String> =
        found.into_iter().filter(|s| s.len() >= MIN_SCRUBBED && *s != "***").map(str::to_owned).collect();
    // The longest first, so that a whole key is replaced before its parts.
    secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    secrets.dedup();
    secrets
}

/// `message` about `spec`, with every URL in it redacted and every secret of
/// `spec` it repeats on its own replaced.
pub fn scrub(message: &str, spec: &SourceSpec) -> String {
    secrets_of(spec).iter().fold(crate::spec::redact(message), |text, secret| text.replace(secret.as_str(), "***"))
}

#[cfg(test)]
#[path = "secrets_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "secrets_webrtc_tests.rs"]
mod webrtc_tests;
