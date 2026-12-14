//! The harness of this crate's XML and SOAP parsers, for the fuzz target
//! (`fuzz/fuzz_targets/soap_xml.rs`) and its proptest twin: any bytes
//! through the reader, the bounded tree builder, the envelope parser and
//! the fault parser never panic, whatever the bounds given (an error is
//! always a normal outcome); and an element the writer builds reads back
//! as it was written.

use crate::clock::{DeviceClock, format_utc, parse_posix_tz, parse_xs_datetime};
use crate::fault::Fault;
use crate::soap::Envelope;
use crate::tree;
use crate::writer::Writer;
use crate::wsse::{self, AuthFault, NonceCache, PasswordForm, Token, Window};
use crate::xml::{Event, Limits, Reader};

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
        if read_text != text {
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

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
