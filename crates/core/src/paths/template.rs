//! Substitution: `$G1..$Gn`, `$MTX_PATH` and `$MTX_QUERY` in a source, a
//! forward destination, a record path, decision D(E) of the paths programme.
//!
//! One function ([`Template::expand`]) does it for every user, so the safety
//! rules live in one place:
//!
//! * `$G<n>` takes the longest run of digits that names a group of the match,
//!   so `$G12` is group 12 of a pattern that has 12 and group 1 followed by a
//!   `2` of one that has two (MediaMTX replaces from the highest group down,
//!   which comes to the same); a group the pattern does not have stays as
//!   written. A group that did not take part in the match is empty.
//! * A value is pasted in the characters of a client's path (`0-9 a-z A-Z _ -
//!   / .`); any other byte of a name is written `%XX`. A capture therefore
//!   holds no `@ ? # :` or space and cannot add a source option, a credential,
//!   a port or a query to a source.
//! * `$MTX_QUERY` is the query of the first reader, bounded to 1024 bytes and
//!   percent-encoded for `#`, space, control, `\` and non-ASCII bytes. It is
//!   accepted only after a `?` of the template (a query component), never in a
//!   path or an authority: a template that uses it elsewhere is refused when
//!   it is read, not when a client arrives.
//! * The result is at most 4096 bytes.

use std::fmt::Write as _;

/// Longest template and longest expansion, in bytes.
pub const MAX_EXPANSION_LEN: usize = 4096;
/// Longest `$MTX_QUERY`, in bytes, before it is encoded.
pub const MAX_QUERY_LEN: usize = 1024;
/// Most captured groups a context holds.
pub const MAX_CAPTURES: usize = 32;

const PATH: &str = "$MTX_PATH";
const QUERY: &str = "$MTX_QUERY";

/// Why a template was refused, or could not be expanded. The text never holds
/// the template, a name or a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    /// Longer than 4096 bytes.
    #[error("a template is at most {MAX_EXPANSION_LEN} bytes")]
    TooLong,
    /// `$MTX_QUERY` before any `?`.
    #[error("$MTX_QUERY is accepted only after a `?`, in a query component")]
    QueryOutsideQuery,
    /// The expansion is longer than 4096 bytes.
    #[error("the expansion is more than {MAX_EXPANSION_LEN} bytes")]
    ExpansionTooLong,
    /// The query is longer than 1024 bytes.
    #[error("the query is more than {MAX_QUERY_LEN} bytes")]
    QueryTooLong,
}

/// What a template is expanded with: the name asked, what the pattern that
/// found it captured, and the query of the first reader.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathContext {
    name: String,
    captures: Vec<String>,
    query: String,
}

impl PathContext {
    /// A context for `name`, whose groups `1..` are `captures` (group `n` is
    /// `captures[n - 1]`; at most 32 are kept) and whose query is `query`
    /// (without its `?`).
    pub fn new(name: &str, captures: Vec<String>, query: &str) -> Self {
        let mut captures = captures;
        captures.truncate(MAX_CAPTURES);
        Self { name: name.to_owned(), captures, query: query.to_owned() }
    }

    /// The name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The groups captured, group 1 first.
    pub fn captures(&self) -> &[String] {
        &self.captures
    }

    /// The query, without its `?`.
    pub fn query(&self) -> &str {
        &self.query
    }
}

/// A text with placeholders, checked once and expanded as often as needed.
#[derive(Clone, PartialEq, Eq)]
pub struct Template {
    text: String,
}

/// A template is a source URL as often as not, and a source holds a user name
/// and a password: `Debug` shows its size, never its text.
impl std::fmt::Debug for Template {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Template(<{} bytes>)", self.text.len())
    }
}

/// One piece of a template.
enum Piece<'a> {
    Literal(&'a str),
    Group(usize),
    Path,
    Query,
}

impl Template {
    /// Checks `text` (at most 4096 bytes; `$MTX_QUERY` only after a `?`).
    pub fn parse(text: &str) -> Result<Self, TemplateError> {
        if text.len() > MAX_EXPANSION_LEN {
            return Err(TemplateError::TooLong);
        }
        let mut in_query = false;
        for (_, _, piece) in pieces(text, MAX_CAPTURES) {
            match piece {
                Piece::Literal(literal) => in_query |= literal.contains('?'),
                Piece::Query if !in_query => return Err(TemplateError::QueryOutsideQuery),
                _ => {}
            }
        }
        Ok(Self { text: text.to_owned() })
    }

    /// The text as written.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the text holds a placeholder at all.
    pub fn has_placeholders(&self) -> bool {
        pieces(&self.text, MAX_CAPTURES).any(|(_, _, piece)| !matches!(piece, Piece::Literal(_)))
    }

    /// The highest group the text names (`$G12` of a template read for a
    /// pattern that has 12 groups names 12): what a table checks against the
    /// pattern's group count. `0` when no group is named.
    pub fn highest_group(&self) -> usize {
        pieces(&self.text, MAX_CAPTURES)
            .filter_map(|(_, _, piece)| match piece {
                Piece::Group(n) => Some(n),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// Whether the text names a group a pattern of `groups` groups does not
    /// have and that [`Self::expand`] would leave as written (`$G7` for a
    /// pattern of three groups; `$G12` for two is group 1 and a `2`, as
    /// MediaMTX replaces, and is not one): a mistake a table refuses.
    pub fn names_missing_group(&self, groups: usize) -> bool {
        pieces(&self.text, MAX_CAPTURES).any(|(_, _, piece)| match piece {
            Piece::Group(n) => {
                let digits = n.to_string();
                n > groups
                    && !(1..=digits.len()).any(|k| {
                        digits
                            .get(..k)
                            .and_then(|prefix| prefix.parse::<usize>().ok())
                            .is_some_and(|v| (1..=groups).contains(&v))
                    })
            }
            _ => false,
        })
    }

    /// Whether the text holds `$MTX_QUERY`.
    #[must_use]
    pub fn uses_query(&self) -> bool {
        pieces(&self.text, MAX_CAPTURES).any(|(_, _, piece)| matches!(piece, Piece::Query))
    }

    /// Whether a placeholder stands in the scheme or the authority of a URL
    /// (`scheme://user:password@host:port/...`; a text with no `://` is read
    /// as if its authority began at its first byte): where a client's text
    /// would choose which machine the server connects to.
    pub fn placeholder_in_authority(&self) -> bool {
        let from = self.text.find("://").map_or(0, |at| at + 3);
        let end =
            self.text.get(from..).and_then(|rest| rest.find(['/', '?', '#'])).map_or(self.text.len(), |at| from + at);
        pieces(&self.text, MAX_CAPTURES).any(|(start, _, piece)| !matches!(piece, Piece::Literal(_)) && start < end)
    }

    /// The text with every placeholder replaced from `context`.
    pub fn expand(&self, context: &PathContext) -> Result<String, TemplateError> {
        if context.query.len() > MAX_QUERY_LEN && self.text.contains(QUERY) {
            return Err(TemplateError::QueryTooLong);
        }
        let mut out = String::with_capacity(self.text.len().min(MAX_EXPANSION_LEN));
        for (_, _, piece) in pieces(&self.text, context.captures.len()) {
            match piece {
                Piece::Literal(literal) => out.push_str(literal),
                Piece::Group(n) => {
                    if let Some(group) = context.captures.get(n - 1) {
                        push_encoded(&mut out, group, is_path_byte);
                    }
                }
                Piece::Path => push_encoded(&mut out, &context.name, is_path_byte),
                Piece::Query => push_encoded(&mut out, &context.query, is_query_byte),
            }
            if out.len() > MAX_EXPANSION_LEN {
                return Err(TemplateError::ExpansionTooLong);
            }
        }
        Ok(out)
    }
}

/// The characters of a client's path.
fn is_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/' | b'.')
}

/// What a query keeps as it is: printable ASCII but `#`, space and `\`.
fn is_query_byte(b: u8) -> bool {
    b.is_ascii_graphic() && !matches!(b, b'#' | b'\\')
}

/// Appends `value`, every byte `keep` refuses written `%XX`.
fn push_encoded(out: &mut String, value: &str, keep: fn(u8) -> bool) {
    // A name has at most 256 bytes and a query 1024 (checked by the callers
    // that pass one); a bound here keeps a value of a hostile context cheap.
    for b in value.bytes().take(MAX_EXPANSION_LEN + 1) {
        if keep(b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
}

/// The pieces of `text` with the byte range of each, groups numbered up to
/// `groups`.
fn pieces(text: &str, groups: usize) -> impl Iterator<Item = (usize, usize, Piece<'_>)> {
    let bytes = text.as_bytes();
    let mut at = 0;
    let mut literal_from = 0;
    let mut pending: Option<(usize, usize, Piece<'_>)> = None;
    std::iter::from_fn(move || {
        if let Some(piece) = pending.take() {
            return Some(piece);
        }
        while at < bytes.len() {
            if bytes.get(at) != Some(&b'$') {
                at += 1;
                continue;
            }
            let rest = text.get(at..).unwrap_or_default();
            let (piece, length) = if rest.starts_with(PATH) {
                (Piece::Path, PATH.len())
            } else if rest.starts_with(QUERY) {
                (Piece::Query, QUERY.len())
            } else if let Some(group) = group_at(rest, groups) {
                group
            } else {
                at += 1;
                continue;
            };
            let found = (at, at + length, piece);
            let literal = (literal_from, at);
            at += length;
            literal_from = at;
            if literal.0 == literal.1 {
                return Some(found);
            }
            pending = Some(found);
            return Some((literal.0, literal.1, Piece::Literal(text.get(literal.0..literal.1).unwrap_or_default())));
        }
        if literal_from < bytes.len() {
            let from = literal_from;
            literal_from = bytes.len();
            return Some((from, bytes.len(), Piece::Literal(text.get(from..).unwrap_or_default())));
        }
        None
    })
}

/// `$G<n>` at the start of `rest`: the longest run of digits (no leading
/// zero) that is a group from 1 to `groups`, and the bytes it takes.
fn group_at(rest: &str, groups: usize) -> Option<(Piece<'_>, usize)> {
    let digits = rest.strip_prefix("$G")?;
    let run = digits.bytes().take_while(u8::is_ascii_digit).count().min(3);
    (1..=run).rev().find_map(|len| {
        let number = digits.get(..len)?;
        let n: usize = number.parse().ok()?;
        (!number.starts_with('0') && (1..=groups).contains(&n)).then_some((Piece::Group(n), 2 + len))
    })
}

#[cfg(test)]
#[path = "template_tests.rs"]
mod tests;
