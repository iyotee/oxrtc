//! The harness of the probe's two readers of FFmpeg's text, for the fuzz
//! target `ffmpeg_encoders` (`fuzz/`) and the property tests: the encoder
//! listing (`ffmpeg -encoders`) and the error output a failed probe leaves.
//! Both read what a program we do not control writes, so neither may panic,
//! and the reason, which reaches the log and `GET /api/ffmpeg/hardware`, must
//! never carry a credential.

use super::run::{WHY_BYTES, cut, parse_encoders, reason_of};

/// A password the harness plants in the first line of the error output; the
/// reason must not show it.
const SECRET: &str = "hunter2pw";

/// The first byte says whether a line with a credential goes in front of the
/// error output; the rest is the text both readers are given (bytes that are
/// not UTF-8 are replaced the way the process readers replace them).
///
/// # Errors
///
/// The invariant that broke.
pub(crate) fn listing_bytes(data: &[u8]) -> Result<(), String> {
    let Some((flags, rest)) = data.split_first() else { return Ok(()) };
    let text = String::from_utf8_lossy(rest);
    check_listing(&text)?;
    check_reason(flags & 1 != 0, rest, &text)
}

fn check_listing(text: &str) -> Result<(), String> {
    let names = parse_encoders(text);
    if names != parse_encoders(text) {
        return Err("two listings for the same text".into());
    }
    let words: std::collections::BTreeSet<&str> = text.split_whitespace().collect();
    for name in &names {
        if name.is_empty() || name == "=" || name.contains(char::is_whitespace) {
            return Err(format!("an encoder named {name:?}"));
        }
        if !words.contains(name.as_str()) {
            return Err(format!("the encoder {name:?} is not a word of the listing"));
        }
    }
    if names.len() > text.lines().count() {
        return Err(format!("{} encoders from {} lines", names.len(), text.lines().count()));
    }
    // One line is one encoder at most: the listing is the sum of its lines.
    let by_line: std::collections::BTreeSet<String> = text.lines().flat_map(parse_encoders).collect();
    if by_line != names {
        return Err("the listing is not the sum of its lines".into());
    }
    Ok(())
}

fn check_reason(planted: bool, rest: &[u8], text: &str) -> Result<(), String> {
    let mut output = Vec::new();
    if planted {
        output.extend_from_slice(format!("Cannot open rtsp://admin:{SECRET}@10.0.0.9/s\n").as_bytes());
    }
    output.extend_from_slice(rest);
    let reason = reason_of(&output);
    if !planted && reason.is_none() != text.trim().is_empty() {
        return Err(format!("reason {reason:?} for an output that is blank: {}", text.trim().is_empty()));
    }
    let Some(reason) = reason else { return Ok(()) };
    if reason.contains(['\n', '\r']) {
        return Err(format!("a reason over several lines: {reason:?}"));
    }
    if planted && !text.contains(SECRET) && reason.contains(SECRET) {
        return Err(format!("a credential in the reason: {reason:?}"));
    }
    let shown = cut(&reason, WHY_BYTES);
    if shown.len() > WHY_BYTES || !reason.starts_with(&shown) || (reason.len() <= WHY_BYTES && shown != reason) {
        return Err(format!("a reason cut wrong: {} bytes into {}", reason.len(), shown.len()));
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzz_tests.rs"]
mod tests;
