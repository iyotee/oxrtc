//! A bounded `Key: Value\r\n` block, shared by [`crate::head`] (an HTTP
//! response's own headers) and [`crate::multipart`] (one part's headers):
//! both are CRLF-terminated lines up to a blank line, from a camera that is
//! not trusted to send either a block within the bound or well-formed
//! lines.

use thiserror::Error;

/// Longest a header's name or value may be, to keep one line from using the
/// whole header-block budget.
const MAX_HEADER_LINE: usize = 1024;

/// Why a header block could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(crate) enum HeaderError {
    /// More header lines than this reader accepts.
    #[error("more than {0} header lines")]
    TooMany(usize),
    /// A line with no `:`, or longer than [`MAX_HEADER_LINE`].
    #[error("a malformed header line")]
    Malformed,
}

/// `block` with its trailing blank-line CRLF already removed: one
/// `name: value` pair per line, at most `max` of them. Names and values are
/// trimmed; a line with no `:` is [`HeaderError::Malformed`].
pub(crate) fn parse(block: &[u8], max: usize) -> Result<Vec<(String, String)>, HeaderError> {
    let text = String::from_utf8_lossy(block);
    let mut headers = Vec::new();
    for line in text.split("\r\n").filter(|l| !l.is_empty()) {
        if headers.len() >= max {
            return Err(HeaderError::TooMany(max));
        }
        if line.len() > MAX_HEADER_LINE {
            return Err(HeaderError::Malformed);
        }
        let (name, value) = line.split_once(':').ok_or(HeaderError::Malformed)?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    Ok(headers)
}

/// The value of `name` (case-insensitive), the first match.
pub(crate) fn get<'h>(headers: &'h [(String, String)], name: &str) -> Option<&'h str> {
    headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
}

/// The first position of `needle` in `haystack`, bounded only by
/// `haystack`'s own length: `head` and `multipart` each cap `haystack`
/// first, so this never scans more than their own bound allows.
pub(crate) fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|window| window == needle)
}

#[cfg(test)]
#[path = "headers_tests.rs"]
mod tests;
