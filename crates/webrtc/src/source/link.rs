//! The `Link` headers of a WHEP server's answer (RFC 8288), read for the ICE
//! servers it hands out: `<turn:host:3478>; rel="ice-server"; username="u";
//! credential="p"; credential-type="password"` (the WHEP draft, section 4.4).
//!
//! MediaMTX reads one link per header line in that exact order and refuses
//! the whole answer at the first line it does not understand. This reader is
//! tolerant where that costs nothing and strict where it matters: the
//! parameters come in any order, several links may share a line, a quoted
//! string may hold escapes, `rel` may list more than one relation, and a link
//! that is not an ICE server (`rel="next"`, a CORS preload) or is one this
//! engine cannot use (`credential-type="oauth"`, a URL that is not `stun:`,
//! `stuns:`, `turn:` or `turns:`) is skipped, not an error. What a peer can
//! make this server hold or dial is bounded: [`MAX_ICE_SERVERS`] servers,
//! [`MAX_LINK_BYTES`] bytes read of any header line, [`MAX_URL_BYTES`] bytes
//! of an address.

use oxrtc_core::{IceServer, Secret};

/// Most ICE servers one answer may add to a session.
pub const MAX_ICE_SERVERS: usize = 8;
/// Longest header line read; the rest of a longer one is ignored.
pub const MAX_LINK_BYTES: usize = 8 * 1024;
/// Longest ICE server address kept.
pub const MAX_URL_BYTES: usize = 512;

/// The ICE servers the `Link` header lines `values` name, at most
/// [`MAX_ICE_SERVERS`], in the order given.
pub fn ice_servers<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<IceServer> {
    let mut servers = Vec::new();
    for value in values {
        let value = cut(value, MAX_LINK_BYTES);
        for link in split_top_level(value, ',') {
            if servers.len() == MAX_ICE_SERVERS {
                return servers;
            }
            if let Some(server) = server_of(link) {
                servers.push(server);
            }
        }
    }
    servers
}

/// `text` cut to at most `bound` bytes, on a character boundary.
fn cut(text: &str, bound: usize) -> &str {
    let mut end = text.len().min(bound);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

/// `text` split at each `separator` that is neither inside `<...>` nor inside
/// a quoted string.
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quoted, mut angled, mut escaped) = (0, false, false, false);
    for (at, c) in text.char_indices() {
        if quoted {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => quoted = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '<' => angled = true,
            '>' => angled = false,
            c if c == separator && !angled => {
                parts.push(text.get(start..at).unwrap_or_default());
                start = at + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(text.get(start..).unwrap_or_default());
    parts
}

/// A parameter value: a quoted string with its escapes, or a bare token.
fn value_of(raw: &str) -> String {
    let raw = raw.trim();
    let Some(inner) = raw.strip_prefix('"') else { return raw.to_owned() };
    let mut out = String::new();
    let mut escaped = false;
    for c in inner.chars() {
        match (escaped, c) {
            (true, c) => {
                out.push(c);
                escaped = false;
            }
            (false, '\\') => escaped = true,
            (false, '"') => break,
            (false, c) => out.push(c),
        }
    }
    out
}

fn is_ice_url(url: &str) -> bool {
    let scheme = url.split_once(':').map_or("", |(scheme, _)| scheme);
    ["stun", "stuns", "turn", "turns"].iter().any(|s| scheme.eq_ignore_ascii_case(s))
        && url.len() > scheme.len() + 1
        && url.len() <= MAX_URL_BYTES
        && url.bytes().all(|b| b.is_ascii_graphic())
}

/// The server one link names, if it names one this engine can use.
fn server_of(link: &str) -> Option<IceServer> {
    let link = link.trim().strip_prefix('<')?;
    let (url, params) = link.split_once('>')?;
    let (mut rel, mut username, mut credential, mut kind) = (None, None, None, None);
    for param in split_top_level(params, ';') {
        let Some((name, value)) = param.split_once('=') else { continue };
        let slot = match name.trim().to_ascii_lowercase().as_str() {
            "rel" => &mut rel,
            "username" => &mut username,
            "credential" => &mut credential,
            "credential-type" => &mut kind,
            _ => continue,
        };
        slot.get_or_insert_with(|| value_of(value));
    }
    if !rel?.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("ice-server")) {
        return None;
    }
    if kind.as_deref().is_some_and(|k| !k.eq_ignore_ascii_case("password")) {
        return None;
    }
    let url = url.trim();
    is_ice_url(url).then(|| IceServer {
        urls: vec![url.to_owned()],
        username: username.filter(|u| !u.is_empty()),
        credential: credential.map(Secret::new),
    })
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
