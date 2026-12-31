//! MediaMTX's reading of a command line, without ever running it.
//!
//! MediaMTX 1.21.3 (`internal/externalcmd`) splits a `runOn*` value with
//! `shellquote.Split` (quotes and backslashes of a POSIX shell, nothing else:
//! `&`, `|`, `;` are ordinary characters) and then expands `$NAME` and
//! `${NAME}` in every word with Go's `os.Expand`, quoted or not. [`split`] and
//! [`expand`] do the same two steps; the result is text and variable names,
//! never a process.

/// One word of a command line.
pub(crate) struct Word {
    /// The text once the quotes and backslashes are gone.
    pub(crate) text: String,
    /// Whether no quote and no backslash made it: only then can it be read as
    /// an operator of a shell.
    pub(crate) plain: bool,
    /// Whether it holds a backquote or `$(` outside quotes.
    pub(crate) substitution: bool,
}

const fn is_split(c: char) -> bool {
    matches!(c, ' ' | '\n' | '\t')
}

/// The words of a command line.
///
/// # Errors
/// An unterminated quote or a backslash at the end.
pub(crate) fn split(line: &str) -> Result<Vec<Word>, &'static str> {
    let mut chars = line.chars().peekable();
    let mut words = Vec::new();
    let mut word: Option<Word> = None;
    let mut dollar = false;
    while let Some(c) = chars.next() {
        if is_split(c) {
            words.extend(word.take());
            dollar = false;
            continue;
        }
        if c == '\\' {
            let next = chars.next().ok_or("a backslash at the end")?;
            // A backslash before a newline continues the line.
            if next == '\n' {
                continue;
            }
            let at = word.get_or_insert_with(Word::new);
            at.plain = false;
            at.text.push(next);
            dollar = false;
            continue;
        }
        let at = word.get_or_insert_with(Word::new);
        match c {
            '\'' => {
                at.plain = false;
                loop {
                    match chars.next().ok_or("an unterminated single quote")? {
                        '\'' => break,
                        inner => at.text.push(inner),
                    }
                }
            }
            '"' => {
                at.plain = false;
                loop {
                    match chars.next().ok_or("an unterminated double quote")? {
                        '"' => break,
                        '\\' => match chars.next().ok_or("an unterminated double quote")? {
                            '\n' => {}
                            escaped @ ('$' | '`' | '"' | '\\') => at.text.push(escaped),
                            other => {
                                at.text.push('\\');
                                at.text.push(other);
                            }
                        },
                        inner => at.text.push(inner),
                    }
                }
            }
            _ => {
                if c == '`' || (dollar && c == '(') {
                    at.substitution = true;
                }
                at.text.push(c);
            }
        }
        dollar = c == '$';
    }
    words.extend(word);
    Ok(words)
}

impl Word {
    fn new() -> Self {
        Self { text: String::new(), plain: true, substitution: false }
    }
}

/// A piece of an expanded word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Piece {
    Text(String),
    Variable(String),
}

const fn is_special(b: u8) -> bool {
    matches!(b, b'*' | b'#' | b'$' | b'@' | b'!' | b'?' | b'-' | b'0'..=b'9')
}

/// Go's `os.Expand` over one word, the names kept instead of their values.
///
/// # Errors
/// A `${` that `os.Expand` would silently swallow.
pub(crate) fn expand(word: &str) -> Result<Vec<Piece>, &'static str> {
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut rest = word;
    while let Some((before, after)) = rest.split_once('$') {
        literal.push_str(before);
        let (name, used) = match after.as_bytes().first() {
            Some(b'{') => {
                let inside = after.get(1..).unwrap_or("");
                match inside.find('}') {
                    Some(0) | None => return Err("an empty or unclosed ${"),
                    Some(close) => (inside.get(..close).unwrap_or(""), close + 2),
                }
            }
            Some(&b) if is_special(b) => (after.get(..1).unwrap_or(""), 1),
            _ => {
                let end = after.bytes().position(|b| !(b.is_ascii_alphanumeric() || b == b'_')).unwrap_or(after.len());
                (after.get(..end).unwrap_or(""), end)
            }
        };
        if name.is_empty() {
            literal.push('$');
        } else {
            if !literal.is_empty() {
                pieces.push(Piece::Text(std::mem::take(&mut literal)));
            }
            pieces.push(Piece::Variable(name.to_owned()));
        }
        rest = after.get(used..).unwrap_or("");
    }
    literal.push_str(rest);
    if !literal.is_empty() {
        pieces.push(Piece::Text(literal));
    }
    Ok(pieces)
}

#[cfg(test)]
#[path = "split_tests.rs"]
mod tests;
