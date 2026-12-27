//! Harness of the fuzz target `source_spec` for a pulled WebRTC source (F29
//! WH1) and of the property tests that run it on stable: any text as the
//! options of a `webrtc:`, `whep://` or `wheps://` source, and as an
//! `#ice_servers=` value.
//!
//! Returns `Err` naming the invariant that broke; a panic is a defect by itself.

use std::time::Duration;

use oxrtc_core::SourceSpec;

use crate::source::ice::{MAX_ICE_SERVERS, MAX_ICE_URLS, parse_ice_servers};
use crate::source::spec::{self, MAX_PHASE_SECS, MAX_TOKEN_BYTES};
use crate::source::{DialectRegistry, PullOptions};

/// A secret that no refusal, no listing and no debug text may repeat.
const SECRET: &str = "hunter2zz";

/// What the options read must hold to, whatever the text was.
fn held(options: &PullOptions) -> Result<(), String> {
    let stall = options.stall_timeout;
    if !(Duration::from_secs(1)..=Duration::from_secs(3600)).contains(&stall) {
        return Err(format!("a stall timeout of {stall:?}"));
    }
    for phase in [options.stun_timeout, options.handshake_timeout, options.tracks_timeout].into_iter().flatten() {
        if !(Duration::from_secs(1)..=Duration::from_secs(MAX_PHASE_SECS)).contains(&phase) {
            return Err(format!("a connection timeout of {phase:?}"));
        }
    }
    if options.headers.len() > oxrtc_core::spec_options::MAX_HEADERS {
        return Err(format!("{} headers", options.headers.len()));
    }
    if options.token.as_ref().is_some_and(|token| token.expose().len() > MAX_TOKEN_BYTES) {
        return Err("a token past its bound".into());
    }
    if options.ice_servers.len() > MAX_ICE_SERVERS || options.ice_servers.iter().any(|s| s.urls.len() > MAX_ICE_URLS) {
        return Err("ICE servers past their bounds".into());
    }
    if options.insecure && options.tls_pin.is_some() {
        return Err("#insecure beside #fingerprint accepted".into());
    }
    let lines = options.offer_media();
    if lines.is_empty() || lines.iter().any(|line| line.codecs.is_empty()) {
        return Err("an offer with no media line or a line with no codec".into());
    }
    if lines.iter().any(|line| line.codecs.iter().any(|codec| codec.kind() != line.kind)) {
        return Err("a codec on a line of another kind".into());
    }
    Ok(())
}

/// Any text as the options of a pulled source: once as a whole spec, and once
/// after each address that carries a password and a token, for each spelling.
///
/// Read, a source has its address with a real scheme, options within their
/// bounds and an offer that asks for something; refused, it says why without
/// repeating a credential; and whatever it is, no listing, no debug text and no
/// second reading of the listing shows the password or the token.
pub fn pull_source(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let registry = DialectRegistry::standard();
    let mut sources = Vec::new();
    if let Ok(spec) = SourceSpec::parse(text) {
        sources.push((spec, false));
    }
    for head in [
        format!("webrtc:http://user:{SECRET}@cam.example/api/webrtc?src=a&access_token={SECRET}#token={SECRET}#"),
        format!("webrtc:wss://cam.example/ws?X-Amz-Signature={SECRET}#"),
        format!("whep://user:{SECRET}@cam.example:8889/a/whep#header=Authorization: {SECRET}#"),
        format!(
            "wheps://cam.example/a/whep#ice_servers=[{{\"urls\":\"turn:t\",\"username\":\"u\",\"credential\":\"{SECRET}\"}}]#"
        ),
    ] {
        if let Ok(spec) = SourceSpec::parse(&format!("{head}{text}")) {
            sources.push((spec, true));
        }
    }
    for (source, with_secret) in &sources {
        let listed = source.redacted();
        if *with_secret {
            // The prefix has the secret in it; the text after it may have
            // closed a bracket early or started a new option, and what is left
            // of the secret in the listing is a defect only when the text did
            // not itself spell it.
            if !text.contains(SECRET) && (listed.contains(SECRET) || format!("{source:?}").contains(SECRET)) {
                return Err(format!("a listing shows a secret: {listed}"));
            }
            if oxrtc_core::spec::redact(&listed) != listed {
                return Err(format!("redacting a listing again changes it: {listed}"));
            }
        }
        match spec::parse(source, &registry) {
            Ok(parsed) => {
                held(&parsed.options)?;
                if !["http://", "https://", "ws://", "wss://"].iter().any(|scheme| parsed.url.starts_with(scheme)) {
                    return Err(format!("an address with no real scheme: {:?}", parsed.url.get(..16)));
                }
                if *with_secret && !text.contains(SECRET) && format!("{:?}", parsed.options).contains(SECRET) {
                    return Err("the debug text of the options shows a secret".into());
                }
            }
            Err(error) => {
                if *with_secret && !text.contains(SECRET) && error.to_string().contains(SECRET) {
                    return Err(format!("a refusal repeats a secret: {error}"));
                }
                if error.to_string().len() > 400 {
                    return Err("a refusal longer than any message of the grammar".into());
                }
            }
        }
    }
    if let Ok(servers) = parse_ice_servers(text) {
        if servers.is_empty() || servers.len() > MAX_ICE_SERVERS || servers.iter().any(|s| s.urls.len() > MAX_ICE_URLS)
        {
            return Err("ICE servers past their bounds".into());
        }
        for server in &servers {
            let masked = oxrtc_core::IceServer {
                urls: server.urls.clone(),
                username: server.username.clone(),
                credential: server.credential.as_ref().map(|_| oxrtc_core::Secret::new("***")),
            };
            if format!("{server:?}") != format!("{masked:?}") {
                return Err("the debug text of an ICE server shows its credential".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_source_tests.rs"]
mod tests;
