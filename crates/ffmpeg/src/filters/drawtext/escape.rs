//! FFmpeg's two levels of escaping around a filter's options, read and written.
//!
//! A filter's options travel through the filtergraph description (level 1: the
//! characters `[ ] , ;` end the filter, `'` and `\` quote), then through the
//! option string (level 2: `:` ends an option, `=` ends its name, `'` and `\`
//! quote again). `drawtext`'s own text language is a third level the text
//! module owns. Both readers here follow `av_get_token`: a backslash makes
//! the next character literal, `'...'` is literal up to the next quote (a
//! backslash in it is literal), and white space at the end of an unquoted,
//! unescaped token is dropped.

use thiserror::Error;

/// What ends a filter inside a filtergraph description.
const GRAPH: [char; 4] = ['[', ']', ',', ';'];

/// Why the text is not one filter's option string.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SyntaxError {
    /// A `'` that is never closed.
    #[error("a quote that is never closed")]
    OpenQuote,
    /// A backslash with nothing after it.
    #[error("a backslash at the end")]
    TrailingBackslash,
    /// An unescaped `[ ] , ;`: it would end the filter and start something else.
    #[error(
        "an unescaped {0:?} would end the filter and start another in the graph; write \\{0} to mean the character"
    )]
    GraphDelimiter(char),
    /// An option with no name or with no `=`.
    #[error("an option without a name or without `=`: {0:?}")]
    Positional(String),
}

/// One token of `input` up to the first unquoted, unescaped character of
/// `delims` (or the end): the token with its quoting removed, the delimiter
/// that ended it and the text after that delimiter.
fn token<'a>(input: &'a str, delims: &[char]) -> Result<(String, Option<char>, &'a str), SyntaxError> {
    let mut out = String::new();
    // Length of `out` that trimming must keep: up to the last escaped, quoted
    // or non-white character.
    let mut keep = 0;
    let mut chars = input.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                let (_, next) = chars.next().ok_or(SyntaxError::TrailingBackslash)?;
                out.push(next);
                keep = out.len();
            }
            '\'' => {
                let mut closed = false;
                for (_, q) in chars.by_ref() {
                    if q == '\'' {
                        closed = true;
                        break;
                    }
                    out.push(q);
                }
                if !closed {
                    return Err(SyntaxError::OpenQuote);
                }
                keep = out.len();
            }
            c if delims.contains(&c) => {
                out.truncate(keep);
                return Ok((out, Some(c), input.get(at + c.len_utf8()..).unwrap_or("")));
            }
            c => {
                out.push(c);
                if !c.is_ascii_whitespace() {
                    keep = out.len();
                }
            }
        }
    }
    out.truncate(keep);
    Ok((out, None, ""))
}

/// The `name=value` pairs of a filter's option text as FFmpeg reads it, the
/// text being what follows `drawtext=` in a filtergraph description: level 1
/// first (an unescaped `[ ] , ;` is refused, not obeyed), then level 2.
///
/// # Errors
///
/// The syntax that FFmpeg would read as something else, or not read.
pub(super) fn decode_options(text: &str) -> Result<Vec<(String, String)>, SyntaxError> {
    let (options, stop, _) = token(text, &GRAPH)?;
    if let Some(c) = stop {
        return Err(SyntaxError::GraphDelimiter(c));
    }
    let mut pairs = Vec::new();
    let mut rest = options.as_str();
    while !rest.is_empty() {
        let (name, stop, after) = token(rest, &['=', ':'])?;
        if stop != Some('=') || name.is_empty() {
            return Err(SyntaxError::Positional(name));
        }
        let (value, _, after) = token(after, &[':'])?;
        pairs.push((name, value));
        rest = after;
    }
    Ok(pairs)
}

/// `text` with a backslash before each character of `special`, before each
/// backslash, and before the white space at either end (a reader drops it
/// otherwise).
fn escape(text: &str, special: &[char]) -> String {
    let lead = text.len() - text.trim_start_matches(|c: char| c.is_ascii_whitespace()).len();
    let trail_from = text.trim_end_matches(|c: char| c.is_ascii_whitespace()).len();
    let mut out = String::with_capacity(text.len() + 8);
    for (at, c) in text.char_indices() {
        if c == '\\' || special.contains(&c) || (c.is_ascii_whitespace() && (at < lead || at >= trail_from)) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A value for the option string (level 2).
pub(super) fn option_value(value: &str) -> String {
    escape(value, &['\'', ':'])
}

/// An option string for the filtergraph description (level 1).
pub(super) fn graph_text(options: &str) -> String {
    escape(options, &['\'', '[', ']', ',', ';'])
}

#[cfg(test)]
#[path = "escape_tests.rs"]
mod tests;
