//! What the support bundle hides beyond what the effective configuration
//! already does (F21D4).
//!
//! `GET /api/config?effective` masks every key the registry marks secret and
//! every value the process registered as a secret. A user name is neither (it
//! is not a credential, `ssh -v` prints one), but a bundle goes to a stranger
//! with a bug report: the values of the keys whose name holds `user` are
//! masked in the configuration text, and each name found there is then hidden
//! wherever it appears in the bundle as a whole word (the log, the sessions).
//! A name of fewer than [`MIN_WORD`] characters is masked in the
//! configuration only: replacing `a` everywhere would break every line.

/// What replaces a value.
pub(crate) const MASK: &str = "***";
/// Shortest user name hidden as a word everywhere; shorter ones only where the
/// configuration states them.
pub(crate) const MIN_WORD: usize = 3;
/// Most names remembered, and longest.
const MAX_NAMES: usize = 64;
const MAX_NAME: usize = 128;

/// The user names the configuration holds.
#[derive(Debug, Default)]
pub(crate) struct Names(Vec<String>);

/// Where a scalar written by the effective configuration ends: the closing
/// quote of a quoted one, else the comment that follows it.
fn value_end(rest: &str) -> usize {
    let mut chars = rest.char_indices();
    match chars.next() {
        Some((_, quote @ ('"' | '\''))) => {
            let mut escaped = false;
            for (at, c) in chars {
                if quote == '"' && c == '\\' && !escaped {
                    escaped = true;
                    continue;
                }
                if c == quote && !escaped {
                    return at + 1;
                }
                escaped = false;
            }
            rest.len()
        }
        _ => rest.find("  # ").unwrap_or(rest.len()),
    }
}

/// The key of a YAML line (`  - username: x` is `username`) and where its
/// value starts.
fn key_of(line: &str) -> Option<(&str, usize)> {
    let indent = line.len() - line.trim_start().len();
    let body = line.get(indent..)?;
    let after_dash = body.strip_prefix("- ").unwrap_or(body);
    let start = indent + (body.len() - after_dash.len());
    let colon = after_dash.find(": ")?;
    let key = after_dash.get(..colon)?.trim_matches(|c| c == '"' || c == '\'');
    Some((key, start + colon + 2))
}

impl Names {
    /// The configuration text with every `...user...` key's value masked,
    /// and the names that were there.
    pub(crate) fn mask_config(config: &str) -> (Self, String) {
        let mut names = Vec::new();
        let mut out = String::with_capacity(config.len());
        for line in config.lines() {
            match key_of(line) {
                Some((key, value_at)) if key.to_ascii_lowercase().contains("user") => {
                    let rest = line.get(value_at..).unwrap_or("");
                    let end = value_end(rest);
                    let value = rest.get(..end).unwrap_or("").trim_matches(|c| c == '"' || c == '\'');
                    if !value.is_empty() && value != MASK && names.len() < MAX_NAMES {
                        names.push(value.chars().take(MAX_NAME).collect());
                    }
                    out.push_str(line.get(..value_at).unwrap_or(""));
                    out.push_str(MASK);
                    out.push_str(rest.get(end..).unwrap_or(""));
                }
                _ => out.push_str(line),
            }
            out.push('\n');
        }
        names.sort();
        names.dedup();
        (Self(names), out)
    }

    /// `text` with each name hidden where it stands as a whole word.
    pub(crate) fn scrub(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for name in self.0.iter().filter(|n| n.chars().count() >= MIN_WORD) {
            text = hide_word(&text, name);
        }
        text
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn hide_word(text: &str, word: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (at, _) in text.match_indices(word) {
        if at < last {
            continue;
        }
        let before = text.get(..at).and_then(|t| t.chars().next_back());
        let after = text.get(at + word.len()..).and_then(|t| t.chars().next());
        if before.is_some_and(is_word) || after.is_some_and(is_word) {
            continue;
        }
        out.push_str(text.get(last..at).unwrap_or(""));
        out.push_str(MASK);
        last = at + word.len();
    }
    out.push_str(text.get(last..).unwrap_or(""));
    out
}

#[cfg(test)]
#[path = "mask_tests.rs"]
mod tests;
