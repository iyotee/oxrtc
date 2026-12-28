//! What of a receiver's answer may be kept. The excerpt of the delivery log is
//! text a stranger wrote: it can echo the request back (a URL with its token, a
//! header), so everything that looks like a secret is cut out and nothing is
//! trusted to be printable.

/// The longest excerpt, in bytes.
pub const EXCERPT_MAX: usize = 1024;
/// A run of this many token characters is taken for a secret.
pub const SECRET_RUN: usize = 20;
/// The text that stands where a secret was.
pub const REDACTED: &str = "[redacted]";

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '/' | '=' | '.' | '~')
}

/// Replaces every occurrence of a needle (four bytes or more) by [`REDACTED`].
fn remove_needles(text: String, needles: &[&str]) -> String {
    let mut text = text;
    for needle in needles.iter().filter(|n| n.len() >= 4) {
        if text.contains(needle) {
            text = text.replace(needle, REDACTED);
        }
    }
    text
}

/// `scheme://user:pass@host` becomes `scheme://[redacted]@host`.
fn remove_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let authority_end = tail.find(['/', '?', '#', ' ', '"', '\'', '<', '>']).unwrap_or(tail.len());
        let (authority, after) = tail.split_at(authority_end);
        match authority.rfind('@') {
            Some(i) => {
                out.push_str(REDACTED);
                out.push_str(authority.get(i..).unwrap_or_default());
            }
            None => out.push_str(authority),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Replaces the long runs of token characters.
fn remove_runs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if run.chars().count() >= SECRET_RUN {
            out.push_str(REDACTED);
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in text.chars() {
        if is_token_char(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// The text a delivery log may keep of an answer's first bytes.
///
/// `needles` are values that must never appear (the secrets read from the
/// environment, the pieces of the request's own URL): each is cut out first.
#[must_use]
pub fn scrub_excerpt(raw: &[u8], needles: &[&str]) -> String {
    let lossy = String::from_utf8_lossy(raw.get(..raw.len().min(EXCERPT_MAX * 2)).unwrap_or_default()).into_owned();
    let text = remove_needles(lossy, needles);
    let text = remove_userinfo(&text);
    let text = remove_runs(&text);
    let mut text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if text.len() > EXCERPT_MAX {
        let mut end = EXCERPT_MAX;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// The pieces of a URL a receiver may echo back: its path segments and query
/// values of six bytes or more (a token is rarely shorter), for
/// [`scrub_excerpt`]'s needles.
#[must_use]
pub fn url_needles(url: &str) -> Vec<String> {
    let after_authority = url.split_once("://").map_or(url, |(_, rest)| rest);
    let tail = after_authority.find(['/', '?']).map_or("", |at| after_authority.get(at..).unwrap_or_default());
    tail.split(['/', '?', '&', '=', '#']).filter(|piece| piece.len() >= 6).map(str::to_owned).collect()
}

#[cfg(test)]
#[path = "scrub_tests.rs"]
mod tests;
