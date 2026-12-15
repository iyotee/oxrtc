//! The harness of the inline-argument checker, for the fuzz target
//! `ffmpeg_rawargs` (`fuzz/`) and the property tests: any text is read or
//! refused without a panic, the same way twice; what is accepted is a vector
//! of options of the table with values of their kinds, none of them a path or
//! a second input, and reading the vector again gives the same vector.

use super::{Checker, INPUT, MAX_TOKENS, table};
use crate::filters::drawtext::FontSet;

/// The checker of the harness: fonts under the temporary directory (they need
/// not exist), codecs of any shape.
fn checker(with_fonts: bool) -> Checker {
    let checker = Checker::new();
    if with_fonts {
        let dir = std::env::temp_dir().join("oxrtc-fuzz-fonts");
        checker.with_fonts(FontSet::new([dir.join("Arial.ttf")]))
    } else {
        checker
    }
}

/// Tokens as a text that [`crate::split::quote_split`] reads back as them.
pub(super) fn join(tokens: &[String]) -> Option<String> {
    let mut parts = Vec::with_capacity(tokens.len());
    for token in tokens {
        let plain = !token.is_empty() && !token.starts_with(['"', '\'']) && !token.contains([' ', '\t', '\r', '\n']);
        if plain {
            parts.push(token.clone());
        } else if !token.contains('"') && !token.is_empty() {
            parts.push(format!("\"{token}\""));
        } else if !token.contains('\'') && !token.is_empty() {
            parts.push(format!("'{token}'"));
        } else {
            return None;
        }
    }
    Some(parts.join(" "))
}

/// Whether a value is a path as FFmpeg would open it.
fn path_like(value: &str) -> bool {
    let drive = {
        let mut bytes = value.bytes();
        bytes.next().is_some_and(|b| b.is_ascii_alphabetic()) && bytes.next() == Some(b':')
    };
    value.starts_with(['/', '.', '~', '\\']) || value.contains(['\\', '@']) || value.contains("://") || drive
}

fn check_vector(out: &[String], input: bool) -> Result<(), String> {
    if out.len() > MAX_TOKENS + 2 {
        return Err(format!("{} tokens", out.len()));
    }
    let end = if input { out.len().saturating_sub(2) } else { out.len() };
    if input && (out.get(end).map(String::as_str) != Some("-i") || out.get(end + 1).map(String::as_str) != Some(INPUT))
    {
        return Err(format!("an input that does not end with -i {{input}}: {out:?}"));
    }
    let mut at = 0;
    while let Some(option) = out.get(..end).and_then(|o| o.get(at)) {
        at += 1;
        let def = table::lookup(option).ok_or_else(|| format!("{option:?} is not an option of the table"))?;
        if option == "-i" {
            return Err("a second -i".into());
        }
        if matches!(def.kind, table::Kind::Flag) {
            continue;
        }
        let value = out.get(at).ok_or_else(|| format!("{option:?} has no value"))?;
        at += 1;
        let chain = matches!(def.kind, table::Kind::VideoFilter | table::Kind::AudioFilter);
        if !chain && path_like(value) {
            return Err(format!("a path-like value for {option}: {value:?}"));
        }
        if value.starts_with('-') && !value.as_bytes().get(1).is_some_and(u8::is_ascii_digit) {
            return Err(format!("a value that is an option for {option}: {value:?}"));
        }
        if value.len() > super::MAX_TOKEN * 2 {
            return Err(format!("a value of {} bytes", value.len()));
        }
    }
    Ok(())
}

/// The first byte is the flags: bit 0 reads `#input=` instead of `#raw=`,
/// bit 1 gives the checker a font.
///
/// # Errors
///
/// The invariant that broke.
pub(crate) fn rawargs_bytes(data: &[u8]) -> Result<(), String> {
    let (flags, rest) = data.split_first().map_or((0, &[][..]), |(f, r)| (*f, r));
    let (input, fonts) = (flags & 1 != 0, flags & 2 != 0);
    let text = String::from_utf8_lossy(rest);
    let checker = checker(fonts);
    let read = |text: &str| if input { checker.input(text) } else { checker.raw(text) };
    let first = read(&text);
    if first != read(&text) {
        return Err("two readings of the same text differ".into());
    }
    let Ok(out) = first else { return Ok(()) };
    check_vector(&out, input)?;
    if let Some(again) = join(&out) {
        match read(&again) {
            Ok(second) if second == out => {}
            other => return Err(format!("{out:?} written as {again:?} reads as {other:?}")),
        }
    }
    Ok(())
}
