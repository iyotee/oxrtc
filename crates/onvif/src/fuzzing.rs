//! The harness of this crate's XML and SOAP parsers, for the fuzz target
//! (`fuzz/fuzz_targets/soap_xml.rs`) and its proptest twin: any bytes
//! through the reader, the bounded tree builder, the envelope parser and
//! the fault parser never panic, whatever the bounds given (an error is
//! always a normal outcome); and an element the writer builds reads back
//! as it was written.

use crate::clock::{DeviceClock, format_utc, parse_posix_tz, parse_xs_datetime};
use crate::fault::Fault;
use crate::op::Operation;
use crate::soap::Envelope;
use crate::tree;
use crate::tree::Node;
use crate::writer::Writer;
use crate::wsse::{self, AuthFault, NonceCache, PasswordForm, Token, Window};
use crate::xml::{Event, Limits, Reader};
use crate::{device, device_net, device_sys, device_time, media, media_cfg, media_opt, media2, media2_cfg, uri, value};

pub use crate::fuzzing_wsd::wsd_message;

/// `data` through the pull reader alone, to its end or its first error.
pub fn reader_bytes(data: &[u8], limits: Limits) -> Result<(), String> {
    let mut reader = match Reader::new(data, limits) {
        Ok(reader) => reader,
        Err(_) => return Ok(()),
    };
    loop {
        match reader.next() {
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => return Ok(()),
        }
    }
}

/// `data` through the bounded tree builder.
pub fn tree_bytes(data: &[u8], limits: Limits, max_nodes: usize) {
    let _ = tree::tree(data, limits, max_nodes);
}

/// `data` through [`Envelope::parse`] and, when it reads as one SOAP
/// envelope, through [`Fault::parse`] as well.
pub fn envelope_bytes(data: &[u8], limits: Limits) {
    if let Ok(envelope) = Envelope::parse(data, limits) {
        let _ = Fault::parse(&envelope);
    }
}

/// The fuzz target's entry point: `data`'s first byte picks small depth,
/// attribute and node bounds (so a short input still reaches them), the
/// rest is read as a document by every entry point above. Never panics;
/// always returns `Ok`, which is the point - the parsers are the thing
/// under test, not this wrapper.
pub fn soap_xml(data: &[u8]) -> Result<(), String> {
    let Some((&pick, rest)) = data.split_first() else { return Ok(()) };
    let mut limits = Limits::DEFAULT;
    limits.max_depth = 1 + usize::from(pick % 16);
    limits.max_attrs = 1 + usize::from(pick % 8);
    reader_bytes(rest, limits)?;
    tree_bytes(rest, limits, 1 + usize::from(pick % 64));
    envelope_bytes(rest, limits);
    Ok(())
}

/// Writes one element named `local`, with `text` as its content, and reads
/// it back: the events the reader gives for it must be the `Start` and
/// (when `text` is not empty) `Text` and `End` the writer meant to write,
/// never more, never fewer. `local` and `text` are the caller's
/// responsibility to keep to what the writer and the reader both accept
/// (no `<`, `&` or control character in `local`; any text in `text`, which
/// the writer escapes).
pub fn roundtrip(local: &str, text: &str) -> Result<(), String> {
    if local.is_empty() || local.contains(['<', '&', '>', ' ', ':', '"', '\'']) {
        return Ok(());
    }
    let mut writer = Writer::new();
    writer.element("", local, &[], text);
    let built = writer.finish();
    let mut reader =
        Reader::new(built.as_bytes(), Limits::DEFAULT).map_err(|e| format!("{built:?} did not read back: {e}"))?;
    let start = reader.next().map_err(|e| format!("{built:?}: {e}"))?;
    let Some(Event::Start { name, .. }) = start else { return Err(format!("{built:?}: no start event")) };
    if name.local != local {
        return Err(format!("wrote {local:?}, read back {:?}", name.local));
    }
    if !text.is_empty() {
        let next = reader.next().map_err(|e| format!("{built:?}: {e}"))?;
        let Some(Event::Text(read_text)) = next else { return Err(format!("{built:?}: no text event for {text:?}")) };
        // A character XML 1.0 forbids is written as U+FFFD, everything else as it was.
        let expected: String =
            text.chars().map(|c| if crate::writer::is_xml_char(c) { c } else { '\u{FFFD}' }).collect();
        if read_text != expected {
            return Err(format!("wrote text {text:?}, read back {read_text:?}"));
        }
    }
    let end = reader.next().map_err(|e| format!("{built:?}: {e}"))?;
    let Some(Event::End { name: end_name }) = end else { return Err(format!("{built:?}: no end event")) };
    if end_name.local != local {
        return Err(format!("end tag named {:?}, start tag named {local:?}", end_name.local));
    }
    if reader.next().map_err(|e| format!("{built:?}: {e}"))?.is_some() {
        return Err(format!("{built:?}: more events than written"));
    }
    Ok(())
}

/// The fuzz target's entry point for the WS-Security header: `data` is read
/// as a `wsse:Security` element and, when it reads as a token, verified
/// against two passwords, with and without plain text allowed, at times
/// taken from its own bytes; the date and time-zone readers get it as text
/// too. Never panics, and a token must never verify against a password its
/// digest was not made with (the check that the verifier is not too lax).
pub fn wsse_token(data: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(data);
    let _ = parse_xs_datetime(&text);
    let _ = parse_posix_tz(&text, data.len().is_multiple_of(2));
    let Ok(token) = Token::parse_bytes(data) else { return Ok(()) };
    let now = data.iter().fold(0i64, |acc, b| acc.wrapping_mul(31).wrapping_add(i64::from(*b)));
    let mut cache = NonceCache::with_capacity(4);
    for (user, pass, allow_text) in [("admin", "pw", true), ("admin", "pw", false), ("", "", true)] {
        let r = wsse::verify(&token, user, pass, now, Window::default(), &mut cache, allow_text);
        if let (Ok(()), wsse::Password::Digest(d)) = (&r, &token.password) {
            // A digest that verified must be the one the expected password makes.
            let (Some(nonce), Some(created)) = (&token.nonce, &token.created) else {
                return Err(format!("verified a digest with no nonce or created: {token:?}"));
            };
            if &wsse::password_digest(&nonce.bytes, created, pass) != d {
                return Err(format!("verified a digest the password does not make: {token:?}"));
            }
        }
    }
    Ok(())
}

/// A header built by [`wsse::build_header`] reads back as a token and
/// verifies against the password it was built with, once, and then is
/// refused as a replay; the same header at a time outside the window is
/// refused. `skew` shifts the camera's clock; `now` is the verifier's.
pub fn wsse_roundtrip(user: &str, pass: &str, nonce: [u8; 16], now: i64, skew: i64, text: bool) -> Result<(), String> {
    let now = now.clamp(-1_000_000_000, 4_000_000_000);
    let skew = skew.clamp(-100_000, 100_000);
    let clock = DeviceClock::new(skew);
    let form = if text { PasswordForm::Text } else { PasswordForm::Digest };
    let built = wsse::build_header(user, pass, form, &nonce, now, clock);
    let token = Token::parse_bytes(built.as_bytes()).map_err(|e| format!("{built:?} did not read back: {e}"))?;
    if token.username != user.trim() {
        return Err(format!("user {user:?} read back as {:?}", token.username));
    }
    if token.created.as_deref().is_some_and(|c| c != format_utc(clock.device_time(now))) {
        return Err(format!("created is not the camera's time: {token:?}"));
    }
    if user.trim() != user || pass.trim() != pass {
        return Ok(()); // surrounding whitespace is trimmed on read, by design
    }
    let mut cache = NonceCache::new();
    // The camera verifies at its own time.
    let at = clock.device_time(now);
    let first = wsse::verify(&token, user, pass, at, Window::default(), &mut cache, true);
    if first != Ok(()) {
        return Err(format!("a header built for {user:?} did not verify: {first:?} ({built:?})"));
    }
    if !text && wsse::verify(&token, user, pass, at, Window::default(), &mut cache, true) != Err(AuthFault::Replay) {
        return Err(format!("a replay was not refused: {built:?}"));
    }
    if !text
        && wsse::verify(&token, user, pass, at + 1000, Window::default(), &mut NonceCache::new(), true)
            != Err(AuthFault::Skew)
    {
        return Err(format!("a token 1000 s old was not refused: {built:?}"));
    }
    Ok(())
}

/// Feeds `node` to the request and response parser of every typed message.
macro_rules! feed_all {
    ($node:expr, $($op:ty),* $(,)?) => {
        $( let _ = <$op as Operation>::parse_request($node); let _ = <$op as Operation>::parse_response($node); )*
    };
}

/// What an answer or request that was read is written back as: well-formed
/// XML (a camera client's parser refuses the whole document otherwise), that
/// the parser reads again, and that writing and reading once more changes
/// nothing. A parser may be lenient and lossy on its first read (a ver10
/// answer given to the ver20 reader), a builder never writes what the parser
/// would not read and settles after one round.
macro_rules! rebuilt {
    ($node:expr, $($op:ty),* $(,)?) => {{
        $(
            if let Ok(read) = <$op as Operation>::parse_response($node) {
                let text = <$op as Operation>::build_response(&read);
                match tree::tree(text.as_bytes(), Limits::DEFAULT, 100_000) {
                    Err(e) => return Err(format!("{} wrote ill-formed XML ({e}): {text:?}", <$op as Operation>::NAME)),
                    Ok(back) => match <$op as Operation>::parse_response(&back) {
                        Err(e) => return Err(format!("{} wrote what it cannot read ({e}): {text:?}", <$op as Operation>::NAME)),
                        Ok(once) => {
                            let again = <$op as Operation>::build_response(&once);
                            let twice = tree::tree(again.as_bytes(), Limits::DEFAULT, 100_000)
                                .ok()
                                .and_then(|t| <$op as Operation>::parse_response(&t).ok());
                            if twice.as_ref() != Some(&once) {
                                return Err(format!("{} is not stable once written: {again:?}", <$op as Operation>::NAME));
                            }
                        }
                    },
                }
            }
            if let Ok(read) = <$op as Operation>::parse_request($node) {
                let text = <$op as Operation>::build_request(&read);
                match tree::tree(text.as_bytes(), Limits::DEFAULT, 100_000) {
                    Err(e) => return Err(format!("{} request is ill-formed XML ({e}): {text:?}", <$op as Operation>::NAME)),
                    Ok(back) => match <$op as Operation>::parse_request(&back) {
                        Err(e) => return Err(format!("{} request cannot be read back ({e}): {text:?}", <$op as Operation>::NAME)),
                        Ok(once) => {
                            let again = <$op as Operation>::build_request(&once);
                            let twice = tree::tree(again.as_bytes(), Limits::DEFAULT, 100_000)
                                .ok()
                                .and_then(|t| <$op as Operation>::parse_request(&t).ok());
                            if twice.as_ref() != Some(&once) {
                                return Err(format!("{} request is not stable once written: {again:?}", <$op as Operation>::NAME));
                            }
                        }
                    },
                }
            }
        )*
    }};
}

// Declared after `rebuilt!`, which it uses.
#[path = "fuzzing_events.rs"]
mod events_harness;
pub use events_harness::onvif_events;

fn typed(node: &Node) -> Result<(), String> {
    rebuilt!(
        node,
        device::GetDeviceInformation,
        device::GetServices,
        device::GetCapabilities,
        device_net::GetHostname,
        device_net::GetDns,
        device_net::GetNtp,
        device_net::GetNetworkInterfaces,
        device_net::GetNetworkProtocols,
        device_net::GetNetworkDefaultGateway,
        device_sys::GetScopes,
        device_sys::AddScopes,
        device_sys::SetScopes,
        device_sys::RemoveScopes,
        device_sys::GetDiscoveryMode,
        device_sys::SetDiscoveryMode,
        device_sys::GetEndpointReference,
        device_sys::GetWsdlUrl,
        device_sys::GetUsers,
        device_time::GetSystemDateAndTime,
        device_time::SetSystemDateAndTime,
        media::GetProfile,
        media::GetStreamUri,
        media::GetSnapshotUri,
        media2::GetProfiles,
        media2::GetStreamUri,
        media2::GetSnapshotUri,
        media_cfg::GetVideoSources,
        media_cfg::GetAudioSources,
        media_cfg::GetVideoSourceConfigurations,
        media_cfg::GetAudioSourceConfigurations,
        media_cfg::GetVideoEncoderConfigurations,
        media_cfg::GetAudioEncoderConfigurations,
        media_cfg::GetMetadataConfigurations,
        media_cfg::GetVideoEncoderConfiguration,
        media_opt::GetVideoEncoderConfigurationOptions,
        media_opt::GetAudioEncoderConfigurationOptions,
        media_opt::v20::GetVideoEncoderConfigurationOptions,
        media2_cfg::GetVideoEncoderConfigurations,
    );
    feed_all!(
        node,
        device::GetDeviceInformation,
        device::GetServices,
        device::GetCapabilities,
        device_net::GetHostname,
        device_net::GetDns,
        device_net::GetNtp,
        device_net::GetNetworkInterfaces,
        device_net::GetNetworkProtocols,
        device_net::GetNetworkDefaultGateway,
        device_sys::GetServiceCapabilities,
        device_sys::GetScopes,
        device_sys::AddScopes,
        device_sys::SetScopes,
        device_sys::RemoveScopes,
        device_sys::GetDiscoveryMode,
        device_sys::SetDiscoveryMode,
        device_sys::GetEndpointReference,
        device_sys::GetWsdlUrl,
        device_sys::GetUsers,
        device_sys::SystemReboot,
        device_time::GetSystemDateAndTime,
        device_time::SetSystemDateAndTime,
        media::GetProfile,
        media::GetStreamUri,
        media::GetSnapshotUri,
        media::GetServiceCapabilities,
        media2::GetProfiles,
        media2::GetStreamUri,
        media2::GetSnapshotUri,
        media2::GetServiceCapabilities,
        media_cfg::GetVideoSources,
        media_cfg::GetAudioSources,
        media_cfg::GetVideoSourceConfigurations,
        media_cfg::GetAudioSourceConfigurations,
        media_cfg::GetVideoEncoderConfigurations,
        media_cfg::GetAudioEncoderConfigurations,
        media_cfg::GetMetadataConfigurations,
        media_cfg::GetVideoSourceConfiguration,
        media_cfg::GetAudioSourceConfiguration,
        media_cfg::GetVideoEncoderConfiguration,
        media_cfg::GetAudioEncoderConfiguration,
        media_opt::GetVideoEncoderConfigurationOptions,
        media_opt::GetAudioEncoderConfigurationOptions,
        media_opt::GetVideoSourceConfigurationOptions,
        media_opt::GetAudioSourceConfigurationOptions,
        media_opt::v20::GetVideoEncoderConfigurationOptions,
        media_opt::v20::GetAudioEncoderConfigurationOptions,
        media2_cfg::GetVideoEncoderConfigurations,
        media2_cfg::GetVideoSourceConfigurations,
        media2_cfg::GetAudioEncoderConfigurations,
        media2_cfg::GetMetadataConfigurations,
    );
    // The lists the plan bounds hold their bounds, and say when they cut.
    if let Ok(l) = media::GetProfiles::parse_response(node)
        && (l.profiles.len() > value::MAX_PROFILES || (l.truncated && l.profiles.len() != value::MAX_PROFILES))
    {
        return Err(format!("{} profiles, truncated {}", l.profiles.len(), l.truncated));
    }
    if let Ok(l) = device::GetServices::parse_response(node)
        && l.services.len() > value::MAX_SERVICES
    {
        return Err(format!("{} services", l.services.len()));
    }
    if let Ok(l) = device_sys::GetScopes::parse_response(node)
        && l.scopes.len() > value::MAX_SCOPES
    {
        return Err(format!("{} scopes", l.scopes.len()));
    }
    for uri in [media::GetStreamUri::parse_response(node).map(|u| u.uri), media2::GetStreamUri::parse_response(node)]
        .into_iter()
        .flatten()
    {
        if uri.is_empty() || uri.contains(['\n', '\r', '\t']) {
            return Err(format!("an unclean uri: {uri:?}"));
        }
        // Cutting and rebasing a URI never panics and keeps its shape.
        if let Some(p) = uri::split(&uri) {
            let rebased = p.with_host("h.example");
            let again = uri::split(&rebased);
            if again.is_none_or(|a| a.rest != p.rest || a.scheme != p.scheme) {
                return Err(format!("with_host changed {uri:?}"));
            }
        }
    }
    Ok(())
}

fn walk(node: &Node, budget: &mut usize) -> Result<(), String> {
    if *budget == 0 {
        return Ok(());
    }
    *budget -= 1;
    typed(node)?;
    node.children.iter().try_for_each(|c| walk(c, budget))
}

/// The fuzz target's entry point for the typed messages (F18 OVA3): `data`
/// as an envelope, then every element of it, body or not, as the body of
/// every typed request and answer; no parser panics, the bounded lists stay
/// bounded and say so, and a URI read is clean and survives a host swap.
pub fn onvif_response(data: &[u8]) -> Result<(), String> {
    let Some((&pick, rest)) = data.split_first() else { return Ok(()) };
    let mut limits = Limits::DEFAULT;
    limits.max_depth = 4 + usize::from(pick % 60);
    let Ok(root) = tree::tree(rest, limits, 4000) else { return Ok(()) };
    if let Ok(envelope) = Envelope::parse(rest, limits) {
        typed(&envelope.body)?;
    }
    walk(&root, &mut 400)
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
