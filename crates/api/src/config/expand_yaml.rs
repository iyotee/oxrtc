//! Where a substituted value lands in the YAML, and how it is put in so that it
//! is exactly the text of the scalar it stands in (F22LD2, D132).
//!
//! go2rtc pastes the value into the text: a password holding ` #` ends the
//! line there, a `: ` makes a key, a `}` closes a flow map. Here the text is
//! walked with the little a YAML reader keeps - flow depth, an open quote, a
//! block scalar - and each expression is written as its context needs it:
//!
//! - in a plain scalar, as it is when nothing in it could change the
//!   structure, else the whole scalar re-written single-quoted (the text
//!   before and after the expression included);
//! - in a double-quoted one, escaped; in a single-quoted one, `'` doubled;
//! - in a block scalar, as it is, a line break indented as the line is;
//! - never in a comment.
//!
//! A line break (or any control character but a tab) in a value is refused
//! except where it can be written down: a block scalar and a double-quoted
//! scalar. A plain scalar that runs over several lines is read one line at a
//! time, so an expression in its second line and a value that needs quoting
//! make YAML that does not parse: an error, never another structure.

use super::ConfigError;
use super::expand::{Expression, MAX_EXPANDED_BYTES, MAX_EXPRESSIONS, expression_at};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quote {
    Single,
    Double,
}

struct Walk<'r, F> {
    resolve: &'r mut F,
    out: String,
    line: usize,
    count: usize,
    /// Depth of `[` and `{`.
    flow: usize,
    /// A quoted scalar that goes on in the next line.
    quote: Option<Quote>,
    /// In a block scalar whose parent starts at this column.
    block: Option<usize>,
}

/// `text` with each expression replaced by what `resolve(name, default, line)`
/// gives (`None`: left as written).
pub(super) fn run<F>(text: &str, resolve: &mut F) -> Result<String, ConfigError>
where
    F: FnMut(&str, Option<&str>, usize) -> Result<Option<String>, ConfigError>,
{
    let mut walk =
        Walk { resolve, out: String::with_capacity(text.len()), line: 0, count: 0, flow: 0, quote: None, block: None };
    for piece in text.split_inclusive('\n') {
        walk.line += 1;
        let content = piece.strip_suffix('\n').unwrap_or(piece);
        let content = content.strip_suffix('\r').unwrap_or(content);
        walk.line_of(content)?;
        walk.out.push_str(piece.get(content.len()..).unwrap_or_default());
        if walk.out.len() > MAX_EXPANDED_BYTES {
            return Err(ConfigError::Invalid(format!("the expanded text is larger than {MAX_EXPANDED_BYTES} bytes")));
        }
    }
    Ok(walk.out)
}

fn is_sep(next: Option<&u8>) -> bool {
    matches!(next, None | Some(b' ' | b'\t'))
}

/// `|` or `>` that opens a block scalar: `|`, `>-`, `|2+`, then nothing or a space.
fn block_header(rest: &str) -> bool {
    let tail = rest.get(1..).unwrap_or_default();
    let after = tail.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-'));
    after.is_empty() || after.starts_with([' ', '\t'])
}

/// Whether `scalar`, written plain, would be read as anything but itself.
fn needs_quote(scalar: &str, flow: bool) -> bool {
    let mut chars = scalar.chars();
    let Some(first) = chars.next() else { return true };
    let second = chars.next();
    let edge = |c: char| c.is_whitespace();
    if edge(first) || scalar.ends_with(edge) || scalar.ends_with(':') {
        return true;
    }
    if matches!(first, ',' | '[' | ']' | '{' | '}' | '#' | '&' | '*' | '!' | '|' | '>' | '\'' | '"' | '%' | '@' | '`') {
        return true;
    }
    if matches!(first, '-' | '?' | ':') && second.is_none_or(edge) {
        return true;
    }
    scalar.starts_with("---")
        || scalar.starts_with("...")
        || scalar == "<<"
        || [": ", ":\t", " #", "\t#"].iter().any(|bad| scalar.contains(bad))
        || (flow && (scalar.contains([',', '[', ']', '{', '}', ':']) || matches!(first, '-' | '?')))
}

impl<F> Walk<'_, F>
where
    F: FnMut(&str, Option<&str>, usize) -> Result<Option<String>, ConfigError>,
{
    fn line_of(&mut self, line: &str) -> Result<(), ConfigError> {
        let indent = line.len() - line.trim_start_matches(' ').len();
        if let Some(parent) = self.block {
            if line.trim().is_empty() || indent > parent {
                return self.block_line(line, indent);
            }
            self.block = None;
        }
        let start = match self.quote {
            Some(quote) => self.quoted(line, 0, quote)?,
            None => 0,
        };
        self.tokens(line, start, indent)
    }

    /// The value of `found`, or `None` to leave it as written.
    fn value(&mut self, found: &Expression<'_>) -> Result<Option<String>, ConfigError> {
        self.count += 1;
        if self.count > MAX_EXPRESSIONS {
            return Err(ConfigError::Invalid(format!("more than {MAX_EXPRESSIONS} ${{}} expressions")));
        }
        let value = (self.resolve)(found.name, found.default, self.line)?;
        if let Some(value) = &value
            && let Some(bad) = value.chars().find(|c| c.is_control() && *c != '\t' && *c != '\n')
        {
            return Err(ConfigError::Invalid(format!(
                "the value of ${{{}}} holds the control character U+{:04X}, line {}",
                found.name,
                u32::from(bad),
                self.line
            )));
        }
        Ok(value)
    }

    fn no_break(&self, name: &str, value: &str) -> Result<(), ConfigError> {
        if value.contains('\n') {
            return Err(ConfigError::Invalid(format!(
                "the value of ${{{name}}} holds a line break, line {}: only a block scalar or a double-quoted scalar may",
                self.line
            )));
        }
        Ok(())
    }

    fn tokens(&mut self, line: &str, start: usize, indent: usize) -> Result<(), ConfigError> {
        let b = line.as_bytes();
        let (mut dash, mut key_col): (Option<usize>, Option<usize>) = (None, None);
        let mut i = start;
        while let Some(&c) = b.get(i) {
            let after_space = i == 0 || matches!(b.get(i - 1), Some(b' ' | b'\t'));
            match c {
                b'#' if after_space => {
                    self.out.push_str(line.get(i..).unwrap_or_default());
                    return Ok(());
                }
                b' ' | b'\t' | b'[' | b'{' | b']' | b'}' | b',' | b':' | b'-' | b'?'
                    if self.is_indicator(c, b.get(i + 1)) =>
                {
                    match c {
                        b'[' | b'{' => self.flow += 1,
                        b']' | b'}' => self.flow = self.flow.saturating_sub(1),
                        b'-' => (dash, key_col) = (Some(i), None),
                        _ => {}
                    }
                    self.out.push(char::from(c));
                    i += 1;
                }
                b'"' | b'\'' => {
                    key_col.get_or_insert(i);
                    self.out.push(char::from(c));
                    let quote = if c == b'"' { Quote::Double } else { Quote::Single };
                    i = self.quoted(line, i + 1, quote)?;
                }
                b'|' | b'>' if self.flow == 0 && block_header(line.get(i..).unwrap_or_default()) => {
                    self.block = Some(key_col.or(dash).unwrap_or(indent));
                    self.out.push_str(line.get(i..).unwrap_or_default());
                    return Ok(());
                }
                b'&' | b'*' | b'!' => {
                    let end = line.get(i..).and_then(|r| r.find([' ', '\t'])).map_or(line.len(), |n| i + n);
                    self.out.push_str(line.get(i..end).unwrap_or_default());
                    i = end;
                }
                _ => {
                    key_col.get_or_insert(i);
                    i = self.plain(line, i)?;
                }
            }
        }
        Ok(())
    }

    /// Whether `c` (with `next` after it) is punctuation of the document here,
    /// not the start of a plain scalar.
    fn is_indicator(&self, c: u8, next: Option<&u8>) -> bool {
        match c {
            b' ' | b'\t' | b'[' | b'{' => true,
            b']' | b'}' | b',' => self.flow > 0 || c != b',',
            b':' => is_sep(next) || (self.flow > 0 && matches!(next, Some(b',' | b']' | b'}'))),
            _ => self.flow == 0 && is_sep(next),
        }
    }

    /// A plain scalar that starts at `start`: written as it is, or, when an
    /// expression changed it, as it must be. Returns where it ends.
    fn plain(&mut self, line: &str, start: usize) -> Result<usize, ConfigError> {
        let b = line.as_bytes();
        let mut j = start;
        let mut has_expression = false;
        while let Some(&c) = b.get(j) {
            if c == b'$'
                && let Some(found) = expression_at(line, j)
            {
                (has_expression, j) = (true, found.end);
                continue;
            }
            let ends = match c {
                b'#' => j > start && matches!(b.get(j - 1), Some(b' ' | b'\t')),
                b':' => is_sep(b.get(j + 1)) || (self.flow > 0 && matches!(b.get(j + 1), Some(b',' | b']' | b'}'))),
                b',' | b'[' | b']' | b'{' | b'}' => self.flow > 0,
                _ => false,
            };
            if ends && j > start {
                break;
            }
            j += 1;
        }
        let mut end = j;
        while end > start && matches!(b.get(end - 1), Some(b' ' | b'\t')) {
            end -= 1;
        }
        let raw = line.get(start..end).unwrap_or_default();
        if !has_expression {
            self.out.push_str(raw);
            return Ok(end);
        }
        let mut scalar = String::with_capacity(raw.len());
        let (mut changed, mut at) = (false, 0);
        while let Some(found) = (at..raw.len()).find_map(|k| expression_at(raw, k)) {
            scalar.push_str(raw.get(at..found.start).unwrap_or_default());
            match self.value(&found)? {
                Some(value) => {
                    self.no_break(found.name, &value)?;
                    scalar.push_str(&value);
                    changed = true;
                }
                None => scalar.push_str(raw.get(found.start..found.end).unwrap_or_default()),
            }
            at = found.end;
        }
        scalar.push_str(raw.get(at..).unwrap_or_default());
        if changed && needs_quote(&scalar, self.flow > 0) {
            self.out.push('\'');
            self.out.push_str(&scalar.replace('\'', "''"));
            self.out.push('\'');
        } else {
            self.out.push_str(&scalar);
        }
        Ok(end.max(start + 1).min(line.len()))
    }

    /// The inside of a quoted scalar from `start`: written out, expressions
    /// replaced and escaped. Returns after the closing quote, or the end of
    /// the line (the quote stays open for the next one).
    fn quoted(&mut self, line: &str, start: usize, quote: Quote) -> Result<usize, ConfigError> {
        self.quote = Some(quote);
        let b = line.as_bytes();
        let mut j = start;
        while j < b.len() {
            let special = line.get(j..).and_then(|r| r.find(['\\', '$', '"', '\''])).map_or(b.len(), |n| j + n);
            self.out.push_str(line.get(j..special).unwrap_or_default());
            j = special;
            let Some(&c) = b.get(j) else { break };
            match (c, quote) {
                (b'\\', Quote::Double) => {
                    let next = line.get(j + 1..).and_then(|r| r.chars().next()).map_or(0, char::len_utf8);
                    self.out.push_str(line.get(j..j + 1 + next).unwrap_or_default());
                    j += 1 + next;
                }
                (b'$', _) => {
                    let Some(found) = expression_at(line, j) else {
                        self.out.push('$');
                        j += 1;
                        continue;
                    };
                    match self.value(&found)? {
                        Some(value) if quote == Quote::Double => self.out.push_str(&escape_double(&value)),
                        Some(value) => {
                            self.no_break(found.name, &value)?;
                            self.out.push_str(&value.replace('\'', "''"));
                        }
                        None => self.out.push_str(line.get(found.start..found.end).unwrap_or_default()),
                    }
                    j = found.end;
                }
                (b'"', Quote::Double) => {
                    self.out.push('"');
                    self.quote = None;
                    return Ok(j + 1);
                }
                (b'\'', Quote::Single) if b.get(j + 1) == Some(&b'\'') => {
                    self.out.push_str("''");
                    j += 2;
                }
                (b'\'', Quote::Single) => {
                    self.out.push('\'');
                    self.quote = None;
                    return Ok(j + 1);
                }
                _ => {
                    self.out.push(char::from(c));
                    j += 1;
                }
            }
        }
        Ok(b.len())
    }

    /// A line of a block scalar: literal text, a value's line breaks indented
    /// as the line is.
    fn block_line(&mut self, line: &str, indent: usize) -> Result<(), ConfigError> {
        let pad = " ".repeat(indent);
        let mut at = 0;
        while let Some(found) = (at..line.len()).find_map(|k| expression_at(line, k)) {
            self.out.push_str(line.get(at..found.start).unwrap_or_default());
            match self.value(&found)? {
                Some(value) => {
                    let lines: Vec<&str> = value.split('\n').collect();
                    for (n, piece) in lines.iter().enumerate() {
                        if n > 0 {
                            self.out.push('\n');
                            if !piece.is_empty() {
                                self.out.push_str(&pad);
                            }
                        }
                        self.out.push_str(piece);
                    }
                }
                None => self.out.push_str(line.get(found.start..found.end).unwrap_or_default()),
            }
            at = found.end;
        }
        self.out.push_str(line.get(at..).unwrap_or_default());
        Ok(())
    }
}

/// `value` as the inside of a double-quoted scalar.
fn escape_double(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\x{:02X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}
