//! Harnesses of the fuzz targets `whep_link` and `whep_response_head` (F29
//! WH2) and of the property tests that run them on stable: what a WHEP
//! server's answer makes this client read, for the headers it hands out and
//! the head and body it answers an offer with.
//!
//! Each returns `Err` naming the invariant that broke; a panic is a defect by
//! itself.

use crate::source::link::{MAX_ICE_SERVERS, MAX_URL_BYTES, ice_servers};
use crate::source::whep_wire::{allows_patch, answer_of, resolve_location, trickle_fragment, with_candidates};

/// The address the answers of the harness are read against.
const BASE: &str = "http://cam.example:8889/hall/whep";

/// Any text as the `Link` header lines of an answer (one per line of the
/// input): at most [`MAX_ICE_SERVERS`] servers, each a `stun:`, `stuns:`,
/// `turn:` or `turns:` address within its bound, and no credential in the
/// debug text of a server.
pub fn whep_link(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let servers = ice_servers(text.split('\n'));
    if servers.len() > MAX_ICE_SERVERS {
        return Err(format!("{} ICE servers", servers.len()));
    }
    let debug = format!("{servers:?}");
    for server in &servers {
        for url in &server.urls {
            let scheme = url.split(':').next().unwrap_or_default().to_ascii_lowercase();
            if !matches!(scheme.as_str(), "stun" | "stuns" | "turn" | "turns") || url.len() > MAX_URL_BYTES {
                return Err("an ICE server address that is not one".into());
            }
            if !url.bytes().all(|b| b.is_ascii_graphic()) {
                return Err("an ICE server address with a space or a control character".into());
            }
        }
        if let Some(credential) = &server.credential {
            let secret = credential.expose();
            let elsewhere = server.urls.iter().any(|u| u.contains(secret))
                || server.username.as_deref().is_some_and(|u| u.contains(secret));
            if secret.len() >= 8 && !elsewhere && debug.contains(secret) {
                return Err("a credential in the debug text of a server".into());
            }
        }
    }
    Ok(())
}

/// Any bytes as what a server answers an offer with: each line of the input is
/// one field (the status, the `Content-Type`, the `Location`, the `ETag`, the
/// address answered), the rest the body.
///
/// A taken answer names a `Location` on the authority that answered, with no
/// credential in it; a refusal never repeats the address it refused; the
/// fragment of a trickled candidate is made of `m=` and `a=` lines only; and a
/// complete offer keeps what it held and gains the candidate asked.
pub fn whep_response_head(data: &[u8]) -> Result<(), String> {
    let mut lines = data.split(|b| *b == b'\n');
    let mut next = || String::from_utf8_lossy(lines.next().unwrap_or_default()).trim_end_matches('\r').to_owned();
    let status: u16 = next().trim().parse().unwrap_or(201);
    let (content_type, location, etag) = (next(), next(), next());
    let base = match next() {
        text if text.starts_with("http") => text,
        _ => BASE.to_owned(),
    };
    let body: Vec<u8> = lines.collect::<Vec<_>>().join(&b'\n');
    let sdp_text = String::from_utf8_lossy(&body).into_owned();
    match answer_of(status, Some(&content_type), Some(&location), Some(&etag), &body, &base) {
        Ok(answer) => {
            if let Some(resolved) = answer.location {
                let (b, r) = (url::Url::parse(&base), url::Url::parse(&resolved));
                let (Ok(b), Ok(r)) = (b, r) else { return Err("a Location that does not parse".into()) };
                if (b.scheme(), b.host_str(), b.port_or_known_default())
                    != (r.scheme(), r.host_str(), r.port_or_known_default())
                {
                    return Err("a Location on another authority was taken".into());
                }
                if !r.username().is_empty() || r.password().is_some() {
                    return Err("a Location with a credential was taken".into());
                }
            }
        }
        Err(error) => {
            let shown = error.to_string();
            if let Some((_, rest)) = location.split_once("://")
                && rest.len() >= 8
                && shown.contains(rest)
            {
                return Err("a refusal repeats the address it refused".into());
            }
        }
    }
    if let Err(error) = resolve_location(&base, &location)
        && location.len() >= 8
        && error.to_string().contains(location.trim())
    {
        return Err("a refused Location is repeated".into());
    }
    if let Some(fragment) = trickle_fragment(&sdp_text, &etag) {
        if !fragment.ends_with("\r\n")
            || fragment.split("\r\n").filter(|l| !l.is_empty()).any(|l| !(l.starts_with("m=") || l.starts_with("a=")))
        {
            return Err("a trickle fragment with a line that is not m= or a=".into());
        }
        if fragment.matches('\n').count() != fragment.matches("\r\n").count() {
            return Err("a bare line feed in a trickle fragment".into());
        }
    }
    let complete = with_candidates(&sdp_text, std::slice::from_ref(&etag));
    let mut kept = complete.lines();
    if sdp_text.lines().any(|line| !kept.any(|c| c == line)) {
        return Err("a complete offer lost or reordered a line of the offer".into());
    }
    let _ = allows_patch(&content_type);
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_whep_tests.rs"]
mod tests;
