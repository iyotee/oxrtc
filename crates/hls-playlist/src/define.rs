//! `EXT-X-DEFINE` variables (RFC 8216bis 4.4.2.3) and their substitution into
//! the lines that follow, with the expansion bounded.

use std::borrow::Cow;

use crate::attr::Attrs;
use crate::error::ParseError;
use crate::limits::Limits;

/// What a playlist may import or read from outside itself.
#[derive(Debug, Clone, Copy, Default)]
pub struct Context<'a> {
    /// The variables of the multivariant playlist this one was named by
    /// (`EXT-X-DEFINE:IMPORT="name"` takes its value from here).
    pub imports: &'a [(String, String)],
    /// The query of this playlist's own URL, without the `?`
    /// (`EXT-X-DEFINE:QUERYPARAM="name"` takes the value of that parameter, as
    /// written, percent-encoding and all).
    pub query: Option<&'a str>,
}

/// The variables of a playlist so far.
#[derive(Debug, Default)]
pub(crate) struct Variables {
    list: Vec<(String, String)>,
    produced: usize,
}

/// A name of a variable: letters, digits, `-` and `_`.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 256 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Variables {
    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.list.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// The names and values defined so far (a master hands them to the media
    /// playlists that import them).
    pub(crate) fn into_list(self) -> Vec<(String, String)> {
        self.list
    }

    fn add(&mut self, name: &str, value: &str, limits: &Limits, line: usize) -> Result<(), ParseError> {
        if !valid_name(name) {
            return Err(ParseError::line(line, "a variable with an invalid name"));
        }
        if self.get(name).is_some() {
            return Err(ParseError::line(line, "a variable defined twice"));
        }
        if self.list.len() >= limits.max_defines {
            return Err(ParseError::Limit { what: "variables", limit: limits.max_defines });
        }
        if value.len() > limits.max_expanded_line {
            return Err(ParseError::VariableBomb { line });
        }
        self.list.push((name.to_owned(), value.to_owned()));
        Ok(())
    }

    /// Handles one `EXT-X-DEFINE:` tag's attributes.
    pub(crate) fn define(
        &mut self,
        attrs: &Attrs<'_>,
        ctx: &Context<'_>,
        limits: &Limits,
        line: usize,
    ) -> Result<(), ParseError> {
        if let Some(name) = attrs.str("NAME") {
            let value = attrs.str("VALUE").ok_or(ParseError::line(line, "a variable without a value"))?;
            return self.add(name, value, limits, line);
        }
        if let Some(name) = attrs.str("IMPORT") {
            let value = ctx
                .imports
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
                .ok_or(ParseError::line(line, "an imported variable the master does not define"))?;
            return self.add(name, value, limits, line);
        }
        if let Some(name) = attrs.str("QUERYPARAM") {
            let value = ctx
                .query
                .and_then(|q| {
                    q.split('&').filter_map(|pair| pair.split_once('=')).find(|(n, _)| *n == name).map(|(_, v)| v)
                })
                .ok_or(ParseError::line(line, "a query parameter the playlist's URL does not carry"))?;
            return self.add(name, value, limits, line);
        }
        Err(ParseError::line(line, "a define with no NAME, IMPORT or QUERYPARAM"))
    }

    /// Replaces every `{$name}` of `text` by its value. A reference to a name
    /// that is not defined refuses the playlist; text that only looks like a
    /// reference (`{$` followed by something that is not a name and `}`) is
    /// kept as it is.
    pub(crate) fn substitute<'a>(
        &mut self,
        text: &'a str,
        limits: &Limits,
        line: usize,
    ) -> Result<Cow<'a, str>, ParseError> {
        if !text.contains("{$") {
            return Ok(Cow::Borrowed(text));
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find("{$") {
            let (before, from) = rest.split_at_checked(at).unwrap_or((rest, ""));
            out.push_str(before);
            let body = from.get(2..).unwrap_or("");
            match body.find('}').and_then(|end| body.split_at_checked(end)) {
                Some((name, tail)) if valid_name(name) => {
                    let value = self.get(name).ok_or(ParseError::UndefinedVariable { line })?;
                    out.push_str(value);
                    rest = tail.get(1..).unwrap_or("");
                }
                _ => {
                    out.push_str("{$");
                    rest = body;
                }
            }
            if out.len() > limits.max_expanded_line {
                return Err(ParseError::VariableBomb { line });
            }
        }
        out.push_str(rest);
        if out.len() > limits.max_expanded_line {
            return Err(ParseError::VariableBomb { line });
        }
        self.produced += out.len();
        if self.produced > limits.max_expanded_total {
            return Err(ParseError::VariableBomb { line });
        }
        Ok(Cow::Owned(out))
    }
}
