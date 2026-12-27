//! The text `drawtext` draws, as the third level of escaping and its
//! expansions: `%{localtime[:format]}`, `%{gmtime[:format]}`, `%{n}`,
//! `%{frame_num}` and `%{pts[:hms|:flt]}`. Every other expansion (`metadata`,
//! `eif`, `expr`, `e`, ...) is refused. The text is read as `drawtext` reads
//! it (a backslash makes the next character literal, a `%` that does not open
//! an expansion is a literal one) and written back canonically.

use std::iter::Peekable;
use std::str::Chars;

use thiserror::Error;

/// Longest text, in bytes, as the plan says.
pub(super) const MAX_BYTES: usize = 200;

/// Longest `strftime` format, in bytes.
const MAX_FORMAT_BYTES: usize = 64;

/// go2rtc's default text, a timestamp, as `drawtext` receives it.
pub(super) const DEFAULT: &str = "%{localtime:%Y-%m-%d %X}";

/// The `strftime` conversions that print the same thing through the C library
/// of Linux and the one of Windows (measured on FFmpeg 8.0.1 for Windows: `%D`,
/// `%e`, `%F`, `%h`, `%R`, `%r`, `%T` and `%u` print nothing there, no word
/// said). `%#d`, `%E*`, `%O*`, `%n`, `%t` and `%s` are left out too: a
/// conversion the library does not know can end the process on Windows.
pub(super) const CONVERSIONS: &str = "aAbBcdHIjmMpSUwWxXyYZz%";

/// The conversions that work on one system and not on the other, written out
/// with the ones that work, so that the picture is the same everywhere. `%e`
/// (day padded with a space) and `%u` (weekday from 1) have no such form and
/// are refused.
pub(super) const EXPANDED: [(char, &str); 6] =
    [('D', "%m/%d/%y"), ('F', "%Y-%m-%d"), ('h', "%b"), ('R', "%H:%M"), ('r', "%I:%M:%S %p"), ('T', "%H:%M:%S")];

/// Why a text is not drawn.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TextError {
    /// Nothing to draw.
    #[error("the text is empty")]
    Empty,
    /// More than [`MAX_BYTES`].
    #[error("the text is longer than 200 bytes")]
    TooLong,
    /// A control character (a line break, a tab, NUL).
    #[error("the text holds a control character")]
    Control,
    /// An expansion the filter would run a function for that this builder does not allow.
    #[error("%{{{0}}} is not allowed: only localtime, gmtime, n, frame_num and pts")]
    Expansion(String),
    /// An allowed expansion with arguments it does not take.
    #[error("%{{{0}}} does not take these arguments: {1}")]
    Arguments(&'static str, String),
    /// A `%{` that is never closed, or a backslash at the end.
    #[error("an expansion or an escape that is never finished")]
    Unfinished,
    /// A conversion of the format that is not in the list.
    #[error(
        "the format has a conversion that is not allowed ({0:?}); allowed: % followed by one of aAbBcdDFhHIjmMpRrSTUwWxXyYZz%"
    )]
    Conversion(char),
    /// A format longer than [`MAX_FORMAT_BYTES`].
    #[error("the format is longer than 64 bytes")]
    LongFormat,
}

fn check(text: &str) -> Result<(), TextError> {
    if text.is_empty() {
        return Err(TextError::Empty);
    }
    if text.len() > MAX_BYTES {
        return Err(TextError::TooLong);
    }
    if text.chars().any(char::is_control) {
        return Err(TextError::Control);
    }
    Ok(())
}

/// The text for `expansion=none`: drawn as it is.
///
/// # Errors
///
/// When it is empty, long, or holds a control character.
pub(super) fn literal(text: &str) -> Result<String, TextError> {
    check(text)?;
    Ok(text.to_owned())
}

/// `text` as `drawtext` reads it with the default `expansion=normal`, written
/// canonically: literal `\` and `%` escaped, each expansion in its one form.
///
/// # Errors
///
/// What makes it unsafe or unreadable.
pub(super) fn canonical(text: &str) -> Result<String, TextError> {
    check(text)?;
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => push_literal(&mut out, chars.next().ok_or(TextError::Unfinished)?),
            '%' if chars.next_if_eq(&'{').is_some() => out.push_str(&expansion(&mut chars)?),
            c => push_literal(&mut out, c),
        }
    }
    Ok(out)
}

fn push_literal(out: &mut String, c: char) {
    if matches!(c, '\\' | '%') {
        out.push('\\');
    }
    out.push(c);
}

/// What follows `%{`, up to and including the closing `}`, written as `%{...}`.
fn expansion(chars: &mut Peekable<Chars<'_>>) -> Result<String, TextError> {
    let mut parts = vec![String::new()];
    loop {
        match chars.next().ok_or(TextError::Unfinished)? {
            '}' => break,
            '\\' => {
                let escaped = chars.next().ok_or(TextError::Unfinished)?;
                if let Some(part) = parts.last_mut() {
                    part.push(escaped);
                }
            }
            ':' => parts.push(String::new()),
            c => {
                if let Some(part) = parts.last_mut() {
                    part.push(c);
                }
            }
        }
    }
    let mut parts = parts.into_iter();
    let name = parts.next().unwrap_or_default();
    let args: Vec<String> = parts.collect();
    match (name.as_str(), args.as_slice()) {
        ("n", []) => Ok("%{n}".into()),
        ("frame_num", []) => Ok("%{frame_num}".into()),
        ("pts", []) => Ok("%{pts}".into()),
        ("pts", [kind]) if kind == "hms" || kind == "flt" => Ok(format!("%{{pts:{kind}}}")),
        ("localtime" | "gmtime", []) => Ok(format!("%{{{name}}}")),
        // A colon inside the format is written `\:` for `drawtext`, and
        // `drawtext` accepts one argument only: the extra colons are the
        // format's own (`%H:%M:%S`), whichever way they were written.
        ("localtime" | "gmtime", _) => Ok(format!("%{{{name}:{}}}", format(&args.join(":"))?)),
        ("n" | "frame_num", _) => Err(TextError::Arguments("n", args.join(":"))),
        ("pts", _) => Err(TextError::Arguments("pts", args.join(":"))),
        _ => Err(TextError::Expansion(name.chars().take(24).collect())),
    }
}

/// A `strftime` format written for the argument of an expansion.
fn format(format: &str) -> Result<String, TextError> {
    if format.len() > MAX_FORMAT_BYTES {
        return Err(TextError::LongFormat);
    }
    let mut out = String::with_capacity(format.len() + 4);
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            push_format(&mut out, c);
            continue;
        }
        let conversion = chars.next().ok_or(TextError::Unfinished)?;
        if let Some((_, written)) = EXPANDED.iter().find(|(known, _)| *known == conversion) {
            written.chars().for_each(|w| push_format(&mut out, w));
        } else if CONVERSIONS.contains(conversion) {
            out.push('%');
            out.push(conversion);
        } else {
            return Err(TextError::Conversion(conversion));
        }
    }
    Ok(out)
}

/// One character of a format for the argument of an expansion: `\`, `}` and
/// `:` are escaped for `drawtext`.
fn push_format(out: &mut String, c: char) {
    if matches!(c, '\\' | '}' | ':') {
        out.push('\\');
    }
    out.push(c);
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
